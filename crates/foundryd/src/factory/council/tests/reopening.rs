use super::*;

fn says(ready: &str, lines: &[&str]) -> String {
    let ready = format!("COUNCIL-READY: {ready}");
    let mut all = vec![ready.as_str(), "WIN: high", "RISK: low"];
    all.extend(lines);
    block(&all)
}

fn ids() -> Ids {
    let (_dir, _ledger, record) = held();
    Ids::new(&record, &owned(&["c5"]))
}

#[test]
fn a_closed_id_on_either_line_is_kept_and_the_verdict_is_not_ready() {
    for ready in ["yes", "no"] {
        let still = parse(&says(ready, &["STILL-OPEN: C3, c1"]), &ids()).unwrap();
        assert_eq!(still.still_open, Some(owned(&["c3", "c1"])));
        assert!(!still.ready);

        let found = parse(
            &says(ready, &["FINDING: c3 | - | it is back", "STILL-OPEN: none"]),
            &ids(),
        )
        .unwrap();
        assert_eq!(found.findings[0].id, FindingId::Known("c3".to_owned()));
        assert!(!found.ready);
    }
}

#[test]
fn a_closed_id_turn_one_gave_again_may_still_stand_on_a_still_open_line() {
    let (_dir, _ledger, record) = held();
    let ids = Ids::new(&record, &owned(&["c3"]));
    let got = parse(&says("no", &["STILL-OPEN: c3"]), &ids).unwrap();
    assert_eq!(got.still_open, Some(owned(&["c3"])));
}

#[test]
fn closed_findings_alone_do_not_ask_for_a_still_open_line() {
    let (_dir, ledger) = open_ledger();
    write(
        &ledger,
        &attempt(1),
        &[raised("c1", "one"), saved(1, &[], &["c1"], &[])],
    );
    let ids = Ids::new(&read(&ledger, CouncilKind::Review), &[]);
    assert!(parse(&says("yes", &[]), &ids).unwrap().ready);
}

#[test]
fn a_settled_id_on_a_still_open_line_is_left_out() {
    let got = parse(&says("no", &["STILL-OPEN: c4, c1"]), &ids()).unwrap();
    assert_eq!(got.still_open, Some(owned(&["c1"])));
    assert!(!got.ready);
}

#[test]
fn a_yes_whose_still_open_names_only_settled_ids_is_ready() {
    let got = parse(&says("yes", &["STILL-OPEN: c4"]), &ids()).unwrap();
    assert_eq!(got.still_open, Some(Vec::new()));
    assert!(got.ready);
}

#[test]
fn a_no_that_names_only_settled_ids_is_a_no_with_no_finding() {
    let settled_only = malformed(&says("no", &["STILL-OPEN: c4"]), &ids());
    let nothing = malformed(&says("no", &["STILL-OPEN: none"]), &ids());
    assert_eq!(settled_only, nothing);
}

#[test]
fn the_rest_of_a_still_open_line_is_still_malformed() {
    for (line, names) in [
        ("STILL-OPEN: c9", "STILL-OPEN names c9"),
        ("STILL-OPEN: c5", "STILL-OPEN names c5"),
        ("STILL-OPEN: c3, c3", "STILL-OPEN names c3 twice"),
        ("STILL-OPEN: c4, C4", "STILL-OPEN names c4 twice"),
        ("STILL-OPEN: c4, c1, c4", "STILL-OPEN names c4 twice"),
        ("STILL-OPEN: c3, none", "none beside an id"),
        ("STILL-OPEN: c4, none", "none beside an id"),
        ("STILL-OPEN: none, c4", "none beside an id"),
    ] {
        for ready in ["yes", "no"] {
            let why = malformed(&says(ready, &[line]), &ids());
            assert!(why.contains(names), "{line}: {why}");
        }
    }
}

#[test]
fn a_number_no_finding_took_is_malformed_even_below_the_next_free_one() {
    let (_dir, ledger) = open_ledger();
    write(
        &ledger,
        &attempt(1),
        &[
            raised("c1", "one"),
            raised("c8", "eight"),
            saved(1, &["c1"], &["c8"], &[]),
        ],
    );
    let record = read(&ledger, CouncilKind::Review);
    assert_eq!(record.next_free(), 9);
    let ids = Ids::new(&record, &[]);
    malformed(&says("no", &["STILL-OPEN: c5"]), &ids);
    malformed(
        &says("no", &["FINDING: c5 | - | t", "STILL-OPEN: none"]),
        &ids,
    );
    assert!(parse(&says("no", &["STILL-OPEN: c8"]), &ids).is_ok());
}

#[test]
fn saving_a_named_closed_id_opens_the_finding_it_was() {
    let named_by: [&[&str]; 2] = [
        &["STILL-OPEN: c3"],
        &["FINDING: c3 | - | three", "STILL-OPEN: none"],
    ];
    for lines in named_by {
        let (_dir, ledger, record) = held();
        let before = record.get("c3").unwrap().clone();
        assert_eq!(before.state, State::Closed);
        let seat = parse(&says("no", lines), &Ids::new(&record, &[])).unwrap();
        let quiet = parse(&says("yes", &["STILL-OPEN: none"]), &Ids::new(&record, &[])).unwrap();

        let steps = complete(
            &record,
            &Completed {
                review: 3,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                given_closed: record.closed(),
                next_free: record.next_free(),
                passed_in_turn_one: false,
                turn_one: Vec::new(),
                seats: vec![quiet.clone(), seat, quiet],
            },
        );
        assert!(
            matches!(
                &steps[..],
                [Step::CouncilSaved { open, closed, clean: false, .. }]
                    if *open == owned(&["c3"]) && *closed == owned(&["c1", "c2"])
            ),
            "{steps:?}"
        );
        write(&ledger, &attempt(1), &steps);

        let after = read(&ledger, CouncilKind::Review);
        let now = after.get("c3").unwrap();
        assert_eq!(now.state, State::Open);
        assert_eq!(
            (&now.id, &now.text, &now.head),
            (&before.id, &before.text, &before.head)
        );
        assert_eq!(now.site, before.site);
        assert_eq!(after.open(), owned(&["c3"]));
        assert_eq!(after.get("c4").unwrap().state, State::Settled);
    }
}

fn ended(record: &Record, blocks: [&[&str]; 3]) -> Completed {
    let ids = Ids::new(record, &owned(&["c5"]));
    Completed {
        review: 3,
        head: NEXT.to_owned(),
        base: BASE.to_owned(),
        given_closed: owned(&["c3"]),
        next_free: record.next_free(),
        passed_in_turn_one: false,
        turn_one: Vec::new(),
        seats: blocks
            .iter()
            .map(|lines| parse(&says("no", lines), &ids).unwrap())
            .collect(),
    }
}

fn new_ones(steps: &[Step]) -> Vec<(&str, &str, Option<u32>, &str)> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::CouncilFinding {
                id,
                head,
                site,
                text,
                ..
            } => Some((
                id.as_str(),
                head.as_str(),
                site.as_ref().map(|site| site.line),
                text.as_str(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn new_words_on_a_closed_id_are_kept_as_a_finding_of_their_own() {
    let (_dir, ledger, record) = held();
    let holds: &[&str] = &["STILL-OPEN: c1"];
    let steps = complete(
        &record,
        &ended(
            &record,
            [
                holds,
                &["FINDING: c3 | src/b.rs:9 | said again", "STILL-OPEN: none"],
                holds,
            ],
        ),
    );
    assert_eq!(new_ones(&steps), [("c5", NEXT, Some(9), "said again")]);
    write(&ledger, &attempt(1), &steps);
    let after = read(&ledger, CouncilKind::Review);
    assert_eq!(after.open(), owned(&["c1", "c3", "c5"]));
    assert_eq!(
        after.get("c3"),
        Some(&Held {
            state: State::Open,
            ..record.get("c3").unwrap().clone()
        })
    );
}

#[test]
fn a_closed_findings_words_at_another_place_are_a_new_finding() {
    let (_dir, _ledger, record) = held();
    let moved: &[&str] = &["FINDING: c3 | src/b.rs:9 | three", "STILL-OPEN: none"];
    let steps = complete(&record, &ended(&record, [moved, moved, moved]));
    assert_eq!(new_ones(&steps), [("c5", NEXT, Some(9), "three")]);
}

#[test]
fn new_words_are_kept_when_another_seat_only_lists_the_closed_id() {
    let (_dir, _ledger, record) = held();
    let lists: &[&str] = &["STILL-OPEN: c3"];
    let repeats: &[&str] = &["FINDING: c3 | - | three", "STILL-OPEN: none"];
    let says_more: &[&str] = &["FINDING: c3 | src/b.rs:9 | more", "STILL-OPEN: none"];
    let steps = complete(&record, &ended(&record, [lists, repeats, says_more]));
    assert_eq!(new_ones(&steps), [("c5", NEXT, Some(9), "more")]);
}

#[test]
fn one_closed_id_gives_one_new_finding_numbered_after_what_the_seats_raised() {
    let (_dir, _ledger, record) = held();
    let steps = complete(
        &record,
        &ended(
            &record,
            [
                &["FINDING: c3 | src/b.rs:9 | first", "STILL-OPEN: none"],
                &["FINDING: c5 | src/c.rs:2 | raised", "STILL-OPEN: none"],
                &["FINDING: c3 | src/b.rs:8 | second", "STILL-OPEN: none"],
            ],
        ),
    );
    assert_eq!(
        new_ones(&steps),
        [
            ("c5", NEXT, Some(2), "raised"),
            ("c6", NEXT, Some(9), "first")
        ]
    );
}

#[test]
fn a_review_saved_again_after_a_crash_writes_the_new_finding_once() {
    let (_dir, ledger, record) = held();
    let holds: &[&str] = &["STILL-OPEN: c1"];
    let blocks: [&[&str]; 3] = [
        holds,
        &["FINDING: c3 | src/b.rs:9 | said again", "STILL-OPEN: none"],
        holds,
    ];
    let completed = ended(&record, blocks);
    let steps = complete(&record, &completed);
    write(&ledger, &attempt(1), &steps[..1]);

    let again = complete(&read(&ledger, CouncilKind::Review), &completed);
    assert_eq!(again, steps[1..]);
}

fn after_turn_one(record: &Record, one: &[&str], last: [&[&str]; 3]) -> Completed {
    let said = ended(record, [one, &["STILL-OPEN: c1"], &["STILL-OPEN: c1"]]);
    Completed {
        turn_one: said
            .seats
            .into_iter()
            .flat_map(|verdict| verdict.findings)
            .collect(),
        ..ended(record, last)
    }
}

#[test]
fn turn_one_words_on_a_closed_id_the_last_turn_lists_are_written_once() {
    let (_dir, ledger, record) = held();
    let completed = after_turn_one(
        &record,
        &[
            "FINDING: c3 | src/b.rs:9 | token is logged",
            "STILL-OPEN: c1",
        ],
        [
            &["STILL-OPEN: c1"],
            &["STILL-OPEN: c3"],
            &["STILL-OPEN: c1"],
        ],
    );
    let steps = complete(&record, &completed);
    assert_eq!(new_ones(&steps), [("c5", NEXT, Some(9), "token is logged")]);
    write(&ledger, &attempt(1), &steps[..1]);
    let again = complete(&read(&ledger, CouncilKind::Review), &completed);
    assert_eq!(again, steps[1..]);
    write(&ledger, &attempt(1), &again);
    assert_eq!(
        read(&ledger, CouncilKind::Review).open(),
        owned(&["c1", "c3", "c5"])
    );
}

#[test]
fn a_last_turn_that_repeats_the_closed_words_keeps_what_turn_one_added() {
    let (_dir, _ledger, record) = held();
    let completed = after_turn_one(
        &record,
        &[
            "FINDING: c3 | src/b.rs:9 | token is logged",
            "STILL-OPEN: c1",
        ],
        [
            &["FINDING: c3 | - | three", "STILL-OPEN: c1"],
            &["STILL-OPEN: c1"],
            &["STILL-OPEN: c1"],
        ],
    );
    assert_eq!(
        new_ones(&complete(&record, &completed)),
        [("c5", NEXT, Some(9), "token is logged")]
    );
}

#[test]
fn new_words_in_the_last_turn_replace_those_of_turn_one() {
    let (_dir, _ledger, record) = held();
    let completed = after_turn_one(
        &record,
        &[
            "FINDING: c3 | src/b.rs:9 | token is logged",
            "STILL-OPEN: c1",
        ],
        [
            &["STILL-OPEN: c1, c3"],
            &["STILL-OPEN: c1"],
            &[
                "FINDING: c3 | src/b.rs:12 | key is logged",
                "STILL-OPEN: c1",
            ],
        ],
    );
    assert_eq!(
        new_ones(&complete(&record, &completed)),
        [("c5", NEXT, Some(12), "key is logged")]
    );
}

#[test]
fn turn_one_words_on_a_closed_id_no_last_turn_names_are_dropped_with_it() {
    let (_dir, _ledger, record) = held();
    let holds: &[&str] = &["STILL-OPEN: c1"];
    let completed = after_turn_one(
        &record,
        &[
            "FINDING: c3 | src/b.rs:9 | token is logged",
            "STILL-OPEN: c1",
        ],
        [holds, holds, holds],
    );
    let steps = complete(&record, &completed);
    assert_eq!(new_ones(&steps), []);
    assert_eq!(record.after(&steps).open(), ["c1"]);
}

#[test]
fn a_settle_during_the_review_keeps_new_words_only_of_an_id_that_was_closed() {
    for (settled, new) in [("c3", vec![("c5", NEXT, Some(9), "again")]), ("c1", vec![])] {
        let (_dir, ledger, record) = held();
        let line = format!("FINDING: {settled} | src/b.rs:9 | again");
        let lines: &[&str] = &[&line, "STILL-OPEN: c2"];
        let holds: &[&str] = &["STILL-OPEN: c2"];
        let said = ended(&record, [lines, holds, holds]);
        let settling = || {
            let mut now = read(&ledger, CouncilKind::Review);
            now.settle(vec![Settle {
                id: settled.to_owned(),
                login: "tom".into(),
                reason: "intended".into(),
            }]);
            now
        };
        let now = settling();
        let completed = Completed {
            given_closed: now.closed_before_settles(),
            ..said
        };
        assert_eq!(completed.given_closed, owned(&["c3"]));
        let steps = complete(&now, &completed);
        assert_eq!(new_ones(&steps), new);
        let after = now.after(&steps);
        assert_eq!(after.get(settled).unwrap().state, State::Settled);
        let mut open = vec!["c2"];
        open.extend(new.iter().map(|(id, ..)| *id));
        assert_eq!(after.open(), owned(&open));
        let (saved, before) = steps.split_last().unwrap();
        write(&ledger, &attempt(1), before);
        assert_eq!(
            complete(&settling(), &completed),
            std::slice::from_ref(saved)
        );
    }
}

#[test]
fn a_settle_a_newer_review_saved_keeps_new_words_only_of_an_id_that_was_closed() {
    for (settled, new) in [("c3", vec![("c5", NEXT, Some(9), "again")]), ("c1", vec![])] {
        let (_dir, ledger, record) = held();
        let line = format!("FINDING: {settled} | src/b.rs:9 | again");
        let lines: &[&str] = &[&line, "STILL-OPEN: c2"];
        let holds: &[&str] = &["STILL-OPEN: c2"];
        let completed = ended(&record, [lines, holds, holds]);
        write(&ledger, &attempt(1), &[saved(4, &["c2"], &[], &[settled])]);
        let now = read(&ledger, CouncilKind::Review);
        assert_eq!(now.get(settled).unwrap().state, State::Settled);
        let steps = complete(&now, &completed);
        assert_eq!(new_ones(&steps), new, "{settled}");
        let after = now.after(&steps);
        assert_eq!(after.get(settled).unwrap().state, State::Settled);
        let (saved, before) = steps.split_last().unwrap();
        write(&ledger, &attempt(1), before);
        assert_eq!(
            complete(&read(&ledger, CouncilKind::Review), &completed),
            std::slice::from_ref(saved)
        );
    }
}

#[test]
fn a_shadow_was_given_closed_what_was_closed_when_that_run_last_asked_for_it() {
    let (_dir, ledger) = open_ledger();
    let of_the_shadow = |id: &str| Step::CouncilFinding {
        pr: PR,
        kind: CouncilKind::Shadow,
        id: id.to_owned(),
        head: HEAD.to_owned(),
        site: None,
        text: "text".to_owned(),
    };
    let saved_as = |review: u32, open: &[&str], closed: &[&str]| Step::CouncilSaved {
        pr: PR,
        kind: CouncilKind::Shadow,
        review,
        head: HEAD.to_owned(),
        base: BASE.to_owned(),
        clean: false,
        open: owned(open),
        closed: owned(closed),
        settled: Vec::new(),
    };
    let asked = |k: u32| Step::CouncilShadowAsked {
        k,
        workspace: "ws".to_owned(),
        base: BASE.to_owned(),
        given: Vec::new(),
        machine: None,
    };
    write(
        &ledger,
        &attempt(1),
        &[
            of_the_shadow("c1"),
            of_the_shadow("c2"),
            of_the_shadow("c3"),
            saved_as(1, &["c2", "c3"], &["c1"]),
            asked(2),
            saved_as(3, &["c3"], &["c2"]),
            asked(4),
        ],
    );
    write(&ledger, &attempt(2), &[saved_as(1, &[], &["c3"]), asked(2)]);
    let history = ledger.council_history(REPO, ISSUE.into()).unwrap();
    let given = |n: u32, k: u32| closed_when_shadow_asked(&history, &attempt(n), PR, k);
    assert_eq!(given(1, 2), ["c1"]);
    assert_eq!(given(1, 4), ["c1", "c2"]);
    assert_eq!(given(2, 2), ["c1", "c2", "c3"]);
    assert!(given(1, 9).is_empty());
}

#[test]
fn new_words_on_two_closed_ids_are_two_findings_written_once_each() {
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
            saved(2, &["c1"], &["c2", "c3"], &["c4"]),
        ],
    );
    let record = read(&ledger, CouncilKind::Review);
    let completed = Completed {
        given_closed: owned(&["c2", "c3"]),
        ..ended(
            &record,
            [
                &["FINDING: c3 | src/b.rs:9 | third again", "STILL-OPEN: none"],
                &["FINDING: c2 | src/c.rs:2 | second again", "STILL-OPEN: c1"],
                &["STILL-OPEN: c1"],
            ],
        )
    };
    let steps = complete(&record, &completed);
    assert_eq!(
        new_ones(&steps),
        [
            ("c5", NEXT, Some(2), "second again"),
            ("c6", NEXT, Some(9), "third again")
        ]
    );
    write(&ledger, &attempt(1), &steps[..1]);
    let again = complete(&read(&ledger, CouncilKind::Review), &completed);
    assert_eq!(again, steps[1..]);
    write(&ledger, &attempt(1), &again);
    assert_eq!(
        read(&ledger, CouncilKind::Review).open(),
        owned(&["c1", "c2", "c3", "c5", "c6"])
    );
}

#[test]
fn words_on_an_id_the_review_was_given_open_are_not_a_new_finding() {
    let (_dir, _ledger, record) = held();
    let says_c3: &[&str] = &["FINDING: c3 | src/b.rs:9 | said again", "STILL-OPEN: none"];
    let steps = complete(
        &record,
        &Completed {
            given_closed: Vec::new(),
            ..ended(&record, [says_c3, says_c3, says_c3])
        },
    );
    assert!(new_ones(&steps).is_empty(), "{steps:?}");
}

#[test]
fn a_finding_line_with_an_id_it_may_not_name_says_which_it_may() {
    let why = malformed(
        &says("no", &["FINDING: c9 | - | t", "STILL-OPEN: none"]),
        &ids(),
    );
    assert_eq!(
        why,
        "c9 is not an open id of this pull request, nor a closed one, nor one turn 1 gave"
    );
}
