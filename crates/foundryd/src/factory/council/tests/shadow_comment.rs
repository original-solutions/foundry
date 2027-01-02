use super::*;

const YES: &str = "Shadow council: decides nothing\n\
            This change is 4 lines.\n\
            Would merge with review: council and autonomy: merge: yes.\n\
            As they stood:\n\
            - 3. Gated in CI: yes. Required checks: lint passed, web pending, e2e failed, \
            docs not reported. Built on Vims: no. The checks' workflow runs: not from this pull \
            request for docs. It fails: the required check e2e failed.\n\
            - 8. The default branch is still the reviewed base: yes. Its rulesets require checks \
            and up-to-date branches: yes. Whether the merging login can bypass them: main never. \
            It holds.\n\
            - 9. Mergeable: yes.\n\
            - 10. Unresolved review threads: 0. Reviews that request changes: 0. It holds.\n\
            - 11. The factory pause: off. The project's Factory switch: on. The pause on this \
            machine: off.\n\
            - 12. Acceptance criteria that need a person: 0. It holds.\n\
            \n\
            The seats:\n\
            \n\
            - <lens> (model opus): COUNCIL-READY yes, WIN high, RISK low\n\
            \n\
            No open findings.";

fn modified(path: &str, additions: u64, deletions: u64) -> Vec<u8> {
    format!(":100644 100644 1111111 2222222 M\0{path}\0{additions}\t{deletions}\t{path}\0")
        .into_bytes()
}

fn check(name: &str, state: Option<CheckState>) -> RequiredCheck {
    RequiredCheck {
        name: name.to_owned(),
        bound: state.is_some(),
        branch_gone: false,
        state,
    }
}

fn facts() -> MergeFacts {
    MergeFacts {
        clean_pass: Some(true),
        seats: Some(
            CouncilLens::ALL
                .map(|lens| SeatVerdict {
                    lens,
                    win: Win::High,
                    risk: Risk::Low,
                })
                .to_vec(),
        ),
        every_seat_ran: true,
        ci_attempt: Some(true),
        built_on_vims: Some(false),
        checks: Some(vec![
            check("lint", Some(CheckState::Green)),
            check(
                "web",
                Some(CheckState::Pending {
                    within_checks_minutes: true,
                }),
            ),
            check("e2e", Some(CheckState::Red)),
            check("docs", None),
        ]),
        settled_by_person_or_ruling: Some(false),
        diff_facts: Some(modified("src/lib.rs", 3, 1)),
        protected: vec!["src/auth".to_owned()],
        max_lines: 400,
        own: Some(true),
        open: Some(true),
        draft: Some(true),
        same_repo: Some(true),
        targets_default: Some(true),
        base_is_tip: Some(true),
        rules_require_checks_and_up_to_date: Some(true),
        rulesets: Some(vec![Ruleset {
            name: "main".to_owned(),
            current_user_can_bypass: Some("never".to_owned()),
        }]),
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

fn text(facts: &MergeFacts, open: &[&Held]) -> String {
    hidden(facts, open, &str::to_owned)
}

fn hidden(facts: &MergeFacts, open: &[&Held], hide: &dyn Fn(&str) -> String) -> String {
    let seats = [CouncilSeatEnd {
        lens: CouncilLens::ALL[0],
        model: "opus".to_owned(),
        effort: "high".to_owned(),
        ready: true,
        win: Some(Win::High),
        risk: Some(Risk::Low),
    }];
    shadow_text(facts, &seats, &[], &[], open, hide)
}

fn held(id: &str, text: &str) -> Held {
    Held {
        id: id.to_owned(),
        text: text.to_owned(),
        site: Site::At {
            path: "src/a.rs".to_owned(),
            line: 9,
        },
        state: State::Open,
        head: HEAD.to_owned(),
        raised_ms: 0,
    }
}

fn line<'a>(text: &'a str, start: &str) -> &'a str {
    text.lines()
        .find(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no line starts {start:?} in {text}"))
}

#[test]
fn a_pull_request_that_would_merge_says_yes_and_how_the_rest_stood() {
    assert_eq!(
        text(&facts(), &[]),
        YES.replace("<lens>", CouncilLens::ALL[0].as_str())
    );
}

#[test]
fn a_no_gives_the_words_of_each_failing_condition() {
    let mut failing = facts();
    failing.max_lines = 3;
    failing.seats = Some(
        CouncilLens::ALL
            .map(|lens| SeatVerdict {
                lens,
                win: Win::High,
                risk: Risk::High,
            })
            .to_vec(),
    );
    let expected = YES
        .replace("<lens>", CouncilLens::ALL[0].as_str())
        .replace(
            "merge: yes.",
            "merge: no. the council did not pass this commit. a seat rated the risk high. \
                     the change is 4 lines, over the limit of 3.",
        )
        .replace(
            "No open findings.",
            "Open findings:\n\n- c1 | src/a.rs:9 | it loses the row",
        );
    assert_eq!(
        text(&failing, &[&held("c1", "it loses\nthe row")]),
        expected
    );
}

#[test]
fn only_the_counted_conditions_make_it_a_no() {
    type Change = fn(&mut MergeFacts);
    let counted: [(Change, &str); 6] = [
        (|f| f.clean_pass = Some(false), PASS_SECOND_TURN),
        (|f| f.seats.as_mut().unwrap()[1].win = Win::Low, WIN_LOW),
        (|f| f.settled_by_person_or_ruling = Some(true), SETTLED),
        (
            |f| f.protected = vec!["src".to_owned()],
            "the change touches the protected path src/lib.rs.",
        ),
        (
            |f| f.max_lines = 1,
            "the change is 4 lines, over the limit of 1.",
        ),
        (|f| f.open = Some(false), CLOSED),
    ];
    for (change, words) in counted {
        let mut facts = facts();
        change(&mut facts);
        assert_eq!(
            line(&text(&facts, &[]), "Would merge"),
            format!("Would merge with review: council and autonomy: merge: no. {words}")
        );
    }
    let only_told: [Change; 7] = [
        |f| f.checks = Some(vec![]),
        |f| f.built_on_vims = Some(true),
        |f| f.base_is_tip = Some(false),
        |f| f.mergeable = Some(Mergeable::Conflicting),
        |f| f.unresolved_threads = Some(3),
        |f| f.factory_paused = Some(true),
        |f| f.draft = None,
    ];
    for change in only_told {
        let mut facts = facts();
        change(&mut facts);
        assert_eq!(
            line(&text(&facts, &[]), "Would merge"),
            "Would merge with review: council and autonomy: merge: yes."
        );
    }
}

#[test]
fn a_line_count_that_cannot_be_read_says_so() {
    for raw in [None, Some(b"nonsense".to_vec())] {
        let mut facts = facts();
        facts.diff_facts = raw;
        let text = text(&facts, &[]);
        assert_eq!(
            text.lines().nth(1),
            Some("This change's line count could not be read.")
        );
        assert!(line(&text, "Would merge").contains("merge: no. "), "{text}");
    }
}

#[test]
fn the_uncounted_conditions_are_told_as_they_stood() {
    let mut other = facts();
    other.ci_attempt = Some(false);
    other.built_on_vims = Some(true);
    other.base_is_tip = Some(false);
    other.mergeable = Some(Mergeable::Conflicting);
    other.factory_paused = Some(true);
    other.factory_switch_on = Some(false);
    other.coordinator_paused = Some(true);
    let told = text(&other, &[]);
    assert_eq!(
        line(&told, "- 3."),
        "- 3. Gated in CI: no. Built on Vims: yes. It fails: the run was not gated in CI."
    );
    assert!(line(&told, "- 8.").contains("the reviewed base: no."));
    assert_eq!(line(&told, "- 9."), "- 9. Mergeable: no, it conflicts.");
    assert_eq!(
        line(&told, "- 11."),
        "- 11. The factory pause: on. The project's Factory switch: off. The pause on \
                 this machine: on."
    );

    let mut unread = facts();
    unread.checks = None;
    unread.base_is_tip = None;
    unread.mergeable = None;
    let told = text(&unread, &[]);
    assert!(line(&told, "- 3.").contains("Required checks: could not be read."));
    assert!(line(&told, "- 8.").contains("the reviewed base: could not be read."));
    assert_eq!(line(&told, "- 9."), "- 9. Mergeable: could not be read.");

    unread.checks = Some(vec![]);
    unread.mergeable = Some(Mergeable::Unknown { passes: 1 });
    let told = text(&unread, &[]);
    assert!(line(&told, "- 3.").contains("Required checks: none is set."));
    assert_eq!(line(&told, "- 9."), "- 9. Mergeable: GitHub has not said.");
}

#[test]
fn conditions_3_8_10_and_12_are_each_shown_with_their_result() {
    type Change = fn(&mut MergeFacts);
    let one = |state, bound| {
        Some(vec![RequiredCheck {
            name: "lint".to_owned(),
            state: Some(state),
            bound,
            branch_gone: false,
        }])
    };
    let mut bound = facts();
    bound.checks = one(CheckState::Green, true);
    assert!(
        line(&text(&bound, &[]), "- 3.")
            .ends_with("The checks' workflow runs: all from this pull request. It holds.")
    );
    bound.checks = one(CheckState::Green, false);
    assert!(line(&text(&bound, &[]), "- 3.").ends_with(
        "The checks' workflow runs: not from this pull request for lint. It fails: the \
                 required check lint is not from a workflow run of this pull request."
    ));
    for check in bound.checks.iter_mut().flatten() {
        check.branch_gone = true;
    }
    assert!(line(&text(&bound, &[]), "- 3.").ends_with(
        "The checks' workflow runs: not known, because the pull request's branch was \
                 deleted. It fails: the pull request's branch was deleted, so GitHub can no \
                 longer show that the required check lint ran on it."
    ));
    let told: [(Change, &str, &str); 12] = [
        (
            |f| f.needs_person = Some(1),
            "- 12.",
            "that need a person: 1. It fails: 1 acceptance criterion needs a person.",
        ),
        (
            |f| f.needs_person = Some(3),
            "- 12.",
            "that need a person: 3. It fails: 3 acceptance criteria need a person.",
        ),
        (
            |f| f.needs_person = None,
            "- 12.",
            "that need a person: could not be read. It fails: the criteria that need a \
                     person could not be read.",
        ),
        (
            |f| f.checks = None,
            "- 3.",
            "The checks' workflow runs: could not be read. It fails: the required checks \
                     could not be read.",
        ),
        (
            |f| f.checks = Some(vec![]),
            "- 3.",
            "The checks' workflow runs: none is set. It fails: no required check is set \
                     for the default branch.",
        ),
        (
            |f| f.base_is_tip = Some(false),
            "- 8.",
            "main never. It fails: the default branch moved after the review.",
        ),
        (
            |f| f.rules_require_checks_and_up_to_date = Some(false),
            "- 8.",
            "up-to-date branches: no. Whether the merging login can bypass them: main \
                     never. It fails: the default branch has no ruleset requiring checks and \
                     up-to-date branches.",
        ),
        (
            |f| {
                f.rulesets.as_mut().unwrap()[0].current_user_can_bypass = Some("always".to_owned());
            },
            "- 8.",
            "bypass them: main always. It fails: the ruleset main can be bypassed by the \
                     merging login.",
        ),
        (
            |f| f.rulesets.as_mut().unwrap()[0].current_user_can_bypass = None,
            "- 8.",
            "bypass them: main does not say. It fails: the ruleset main does not say \
                     whether the merging login can bypass it.",
        ),
        (
            |f| f.rulesets = None,
            "- 8.",
            "bypass them: could not be read. It fails: the rulesets could not be read.",
        ),
        (
            |f| f.unresolved_threads = Some(2),
            "- 10.",
            "- 10. Unresolved review threads: 2. Reviews that request changes: 0. It \
                     fails: the pull request has an unresolved review thread.",
        ),
        (
            |f| f.changes_requested = None,
            "- 10.",
            "Reviews that request changes: could not be read. It fails: the pull \
                     request's reviews could not be read.",
        ),
    ];
    for (change, start, end) in told {
        let mut facts = facts();
        change(&mut facts);
        let text = text(&facts, &[]);
        assert!(line(&text, start).ends_with(end), "{end}: {text}");
    }
}

#[test]
fn an_incomplete_review_gives_its_reason_and_no_would_merge_line() {
    assert_eq!(
        shadow_incomplete_text("the seat ended\nwith no verdict.", &str::to_owned),
        "Shadow council: decides nothing\n\
                 This shadow review could not run: the seat ended with no verdict."
    );
}

#[test]
fn nothing_shown_holds_a_secret_a_mention_or_the_marker() {
    let secret = "s3cr3t-value-0123456789";
    let hide = |text: &str| text.replace(secret, "[hidden]");
    let marker = shadow_marker(&attempt(1), 2, HEAD);
    let forged = format!("@octocat {marker} {secret}");
    let mut facts = facts();
    facts.checks = Some(vec![check(&forged, Some(CheckState::Green))]);
    facts.diff_facts = Some(modified(&format!("src/auth/{secret}"), 1, 1));
    for text in [
        hidden(&facts, &[&held("c1", &forged)], &hide),
        shadow_incomplete_text(&forged, &hide),
    ] {
        assert!(!text.contains(secret), "{text}");
        assert!(!text.contains("@octocat"), "{text}");
        assert!(!text.contains(&marker), "{text}");
    }
}

#[test]
fn the_marker_names_the_run_the_request_and_the_head() {
    assert_eq!(
        shadow_marker(&attempt(3), 2, HEAD),
        format!("<!-- foundry-council-shadow 8-3 s2 {HEAD} -->")
    );
}

#[test]
fn a_record_after_a_review_holds_what_the_review_opened_and_closed() {
    let mut record = Record::new(PR, CouncilKind::Shadow);
    record.fold(&raised_on(PR, CouncilKind::Shadow, "c1", "one"), 1);
    record.fold(&saved_on(PR, CouncilKind::Shadow, 1, &["c1"], &[], &[]), 2);
    let after = record.after(&[
        raised_on(PR, CouncilKind::Shadow, "c2", "two"),
        raised_on(PR, CouncilKind::Review, "c3", "three"),
        saved_on(PR, CouncilKind::Shadow, 2, &["c2"], &["c1"], &[]),
    ]);
    assert_eq!(after.open(), ["c2"]);
    assert_eq!(after.get("c1").unwrap().state, State::Closed);
    assert_eq!(after.next_free(), 3);
    assert_eq!(record.open(), ["c1"]);
}

#[test]
fn a_reason_with_an_account_and_a_machine_reaches_no_comment() {
    use foundry_proto::director_thread::CouncilAbsent;
    use foundry_proto::factory::Provider;
    use foundry_proto::settings::CouncilLens;

    let absent = |provider, reason: &str| CouncilAbsent {
        provider,
        reason: reason.to_owned(),
    };
    let missing = [
        absent(
            Provider::Grok,
            "work@example.com is not signed in on studio-mac",
        ),
        absent(
            Provider::Grok,
            "home@example.com is not signed in on studio-mac",
        ),
        absent(Provider::Codex, "studio-mac has no Codex CLI"),
    ];
    let started = [CouncilLens::Correctness, CouncilLens::Intent].map(|lens| CouncilSeatStart {
        lens,
        provider: Provider::Claude,
        model: "opus".to_owned(),
        effort: "high".to_owned(),
        account: None,
        added: None,
    });
    let same = str::to_owned;
    let review = record_text(
        &Posted {
            repo: REPO,
            review: 1,
            head: HEAD,
            base: BASE,
            seats: &[],
            started: &started,
            missing: &missing,
            open: &[],
            passed: true,
        },
        &same,
    );
    for comment in [
        review,
        shadow_text(&facts(), &[], &started, &missing, &[], &same),
        shadow_text_while_queued(None, &[], &started, &missing, &[], &same),
    ] {
        assert!(
            comment.contains("2 of 5 seats ran. Grok: not available. Codex: not available."),
            "{comment}"
        );
        for private in ["example.com", "studio-mac", "signed in"] {
            assert!(!comment.contains(private), "{private}: {comment}");
        }
    }
}
