use super::*;

const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
const PUSHED: &str = "7e6d5c4b3a291807f6e5d4c3b2a190817263a4b5";
const BASE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
const MOVED: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";

fn the_run() -> RunId {
    RunId::new("rawphp/softfac", 10, 1).unwrap()
}

fn checkout(ms: u64, base: &str) -> Line {
    line(
        ms,
        "gate_checkout",
        json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": base}),
    )
}

fn command(ms: u64) -> Line {
    line(
        ms,
        "gate_command",
        json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
    )
}

fn passed(ms: u64) -> Line {
    with_cause(
        step(ms, &format!("gate-passed {HEAD} 1")),
        json!({"step": "gate", "reason": "gate-passed", "attempt": 1}),
    )
}

fn pass() -> Vec<Line> {
    vec![
        launched(1),
        line(
            2,
            "pr_opened",
            json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
        ),
        checkout(3, BASE),
        command(4),
        passed(5),
        step(6, "gate-results-posted"),
        moved(7, "building", "pr-open"),
    ]
}

fn regated(ms: u64, sha: &str, base: &str, previous: &str) -> Line {
    line(
        ms,
        "gate_regate",
        json!({"sha": sha, "base_sha": base, "previous_base_sha": previous, "conflict": true}),
    )
}

fn regated_before(ms: u64, sha: &str, base: &str, previous: &str) -> Line {
    line(
        ms,
        "gate_regate",
        json!({"sha": sha, "base_sha": base, "previous_base_sha": previous}),
    )
}

fn relaunching(ms: u64) -> Line {
    line(
        ms,
        "regate_relaunching",
        json!({"attempt": 2, "branch": "t3code/abc", "message": "boom"}),
    )
}

#[test]
fn has_no_re_gate_under_way_before_a_gate_regate_line() {
    let seen = seen_of(&pass());
    assert!(!seen.regating);
    assert_eq!(seen.regate_moved, None);
    assert!(!seen.regate_passed);
    assert!(!seen.regate_sent_back);
    assert_eq!(seen.relaunch, None);
}

#[test]
fn is_under_way_from_a_gate_regate_line_and_says_what_started_it() {
    let seen = seen_of(&plus(&pass(), vec![regated(8, HEAD, MOVED, BASE)]));
    assert!(seen.regating);
    assert_eq!(seen.regate_moved, Some(Moved::Conflict));
    assert_eq!(
        seen_of(&plus(&pass(), vec![regated(8, PUSHED, BASE, BASE)])).regate_moved,
        Some(Moved::Head)
    );
    assert_eq!(
        seen_of(&plus(&pass(), vec![regated(8, PUSHED, MOVED, BASE)])).regate_moved,
        Some(Moved::Both)
    );
}

#[test]
fn says_a_conflict_when_a_pass_is_on_record_and_nothing_moved_and_nothing_with_no_pass() {
    assert_eq!(
        seen_of(&plus(&pass(), vec![regated(8, HEAD, BASE, BASE)])).regate_moved,
        Some(Moved::Conflict)
    );
    assert_eq!(
        seen_of(&[launched(1), regated(2, HEAD, BASE, BASE)]).regate_moved,
        None
    );
}

#[test]
fn says_an_earlier_factory_began_it_for_an_older_line_with_the_head_unchanged() {
    assert_eq!(
        seen_of(&plus(&pass(), vec![regated_before(8, HEAD, MOVED, BASE)])).regate_moved,
        Some(Moved::Earlier)
    );
    assert_eq!(
        seen_of(&plus(&pass(), vec![regated_before(8, HEAD, BASE, BASE)])).regate_moved,
        Some(Moved::Earlier)
    );
    assert_eq!(
        seen_of(&plus(&pass(), vec![regated_before(8, PUSHED, MOVED, BASE)])).regate_moved,
        Some(Moved::Both)
    );
    assert_eq!(
        seen_of(&[launched(1), regated_before(2, HEAD, BASE, BASE)]).regate_moved,
        None
    );
}

#[test]
fn keeps_the_newest_lines_answer_when_another_line_follows() {
    let seen = seen_of(&plus(
        &pass(),
        vec![
            regated(8, HEAD, MOVED, BASE),
            regated(9, PUSHED, BASE, BASE),
        ],
    ));
    assert_eq!(seen.regate_moved, Some(Moved::Head));
}

#[test]
fn records_a_pass_of_the_re_gate_and_drops_it_with_the_posted_results() {
    let again = plus(
        &pass(),
        vec![regated(8, HEAD, MOVED, BASE), command(9), passed(10)],
    );
    assert!(seen_of(&again).regate_passed);
    assert!(seen_of(&again).regating);
    let posted = seen_of(&plus(&again, vec![step(11, "gate-results-posted")]));
    assert!(!posted.regating);
    assert!(!posted.regate_passed);
    assert!(!seen_of(&[launched(1), command(2), passed(3)]).regate_passed);
}

#[test]
fn a_re_gate_pass_owes_the_ready_state_again_unless_its_cause_says_it_is_clean() {
    let before = plus(&pass(), vec![regated(8, HEAD, MOVED, BASE), command(9)]);
    let clean = with_cause(
        passed(10),
        json!({"step": "gate", "reason": "gate-passed-clean", "attempt": 1}),
    );
    assert!(!seen_of(&plus(&before, vec![clean])).regate_pass_reassert);
    assert!(seen_of(&plus(&before, vec![passed(10)])).regate_pass_reassert);
    let mut no_cause = passed(10);
    no_cause.cause = None;
    assert!(seen_of(&plus(&before, vec![no_cause])).regate_pass_reassert);
}

#[test]
fn records_a_failure_of_the_re_gate_as_sent_back_until_the_state_changes() {
    let sent = plus(
        &pass(),
        vec![
            regated(8, HEAD, MOVED, BASE),
            line(9, "gate_sent_back", json!({"attempt": 2, "run_ordinal": 0})),
        ],
    );
    assert!(seen_of(&sent).regate_sent_back);
    let back = seen_of(&plus(&sent, vec![moved(10, "pr-open", "building")]));
    assert!(!back.regate_sent_back);
    assert!(!back.regating);
    assert!(
        !seen_of(&plus(
            &pass(),
            vec![line(
                8,
                "gate_sent_back",
                json!({"attempt": 2, "run_ordinal": 3})
            )]
        ))
        .regate_sent_back
    );
}

#[test]
fn holds_a_relaunch_from_its_decision_until_the_state_changes() {
    let seen = seen_of(&plus(
        &pass(),
        vec![regated(8, HEAD, MOVED, BASE), relaunching(9)],
    ));
    assert_eq!(
        seen.relaunch,
        Some(Relaunch {
            fixes: Fixes::Regate { attempt: 2 },
            branch: "t3code/abc".into(),
            message: "boom".into(),
        })
    );
    assert_eq!(
        seen.sending,
        Some(Sending {
            attempt: 2,
            run_ordinal: 0
        })
    );
    assert!(!seen.relaunch_launched);
    assert_eq!(pending_relaunch(&seen), seen.relaunch.as_ref());
    assert_eq!(
        seen_of(&plus(
            &pass(),
            vec![relaunching(9), moved(10, "pr-open", "building")]
        ))
        .relaunch,
        None
    );
}

#[test]
fn is_no_longer_pending_once_a_session_is_launched_after_the_decision() {
    let seen = seen_of(&plus(&pass(), vec![relaunching(9), launched(10)]));
    assert!(seen.relaunch_launched);
    assert_eq!(pending_relaunch(&seen), None);
    assert!(seen.relaunch.is_some());
    assert_eq!(pending_relaunch(&seen_of(&pass())), None);
}

#[test]
fn forgets_a_relaunch_launch_on_a_later_relaunch_decision_but_not_gate_sending() {
    let launched_after = plus(&pass(), vec![relaunching(8), launched(9)]);
    assert!(seen_of(&launched_after).relaunch_launched);
    let after_gate_sending = seen_of(&plus(&launched_after, vec![step(10, "gate-sending 2 1")]));
    assert!(after_gate_sending.relaunch_launched);
    assert_eq!(pending_relaunch(&after_gate_sending), None);
    let after_relaunch = seen_of(&plus(&launched_after, vec![relaunching(10)]));
    assert!(!after_relaunch.relaunch_launched);
    assert!(pending_relaunch(&after_relaunch).is_some());
}

#[test]
fn reads_a_feedback_relaunch_which_is_no_attempt_and_no_gate_sending() {
    let seen = seen_of(&plus(
        &pass(),
        vec![line(
            8,
            "feedback_relaunching",
            json!({"n": 3, "branch": "t3code/abc", "items": ["review:1"], "message": "fix it"}),
        )],
    ));
    let relaunch = seen.relaunch.clone().unwrap();
    assert_eq!(
        relaunch,
        Relaunch {
            fixes: Fixes::Feedback { n: 3 },
            branch: "t3code/abc".into(),
            message: "fix it".into(),
        }
    );
    assert_eq!(seen.sending, None);
    assert_eq!(regate_attempt(&relaunch), None);
    assert_eq!(
        relaunch_command_id(&relaunch, &the_run()),
        "softfac:rawphp__softfac__10__1:feedback:3"
    );
}

#[test]
fn names_a_re_gate_relaunchs_attempt_and_command_id() {
    let seen = seen_of(&plus(&pass(), vec![relaunching(8)]));
    let relaunch = seen.relaunch.unwrap();
    assert_eq!(regate_attempt(&relaunch), Some(2));
    assert_eq!(
        relaunch_command_id(&relaunch, &the_run()),
        "softfac:rawphp__softfac__10__1:regate:2"
    );
}

mod the_report_window {
    use super::*;

    const REPORT_URL: &str = "https://github.com/rawphp/softfac/pull/12";

    fn reported(ms: u64) -> Line {
        line(ms, "pr_opened", json!({"pr": 12, "url": REPORT_URL}))
    }

    fn sent_back(ms: u64) -> Line {
        line(
            ms,
            "gate_sent_back",
            json!({"attempt": 1, "run_ordinal": 1}),
        )
    }

    fn without_a_report() -> Vec<Line> {
        vec![
            launched(1),
            checkout(3, BASE),
            command(4),
            passed(5),
            step(6, "gate-results-posted"),
            moved(7, "building", "pr-open"),
        ]
    }

    #[test]
    fn records_the_time_of_the_newest_report_and_clears_it_with_the_report() {
        assert_eq!(seen_of(&[]).pr_reported_ms, None);
        assert_eq!(seen_of(&[launched(1), reported(2)]).pr_reported_ms, Some(2));
        assert_eq!(
            seen_of(&[launched(1), reported(2), reported(9)]).pr_reported_ms,
            Some(9)
        );
        let sent = seen_of(&[launched(1), reported(2), sent_back(4)]);
        assert!(!sent.pr_reported);
        assert_eq!(sent.pr_reported_ms, None);
        let building = seen_of(&plus(&pass(), vec![moved(8, "pr-open", "building")]));
        assert!(!building.pr_reported);
        assert_eq!(building.pr_reported_ms, None);
    }

    #[test]
    fn starts_at_the_report_when_it_came_before_the_gate_pass() {
        let seen = seen_of(&pass());
        assert_eq!(seen.pass.as_ref().map(|p| p.at_ms), Some(5));
        assert_eq!(seen.pr_open_since, Some(2));
    }

    fn with_a_step_after_the_report(text: &str) -> Vec<Line> {
        let mut lines = pass();
        let at = lines
            .iter()
            .position(|line| line.event == "pr_opened")
            .unwrap();
        lines.insert(at + 1, step(2, text));
        lines
    }

    #[test]
    fn starts_at_the_moment_comments_are_unread_from_when_it_is_before_the_report() {
        let seen = seen_of(&with_a_step_after_the_report("comments-unread-from 1"));
        assert_eq!(seen.pr_open_since, Some(1));
        assert_eq!(seen.pr_open_reached_ms, Some(5));
    }

    #[test]
    fn starts_at_the_report_when_comments_are_unread_from_a_later_moment() {
        let seen = seen_of(&with_a_step_after_the_report("comments-unread-from 3"));
        assert_eq!(seen.pr_open_since, Some(2));
    }

    #[test]
    fn starts_at_the_earliest_moment_comments_are_unread_from() {
        let mut lines = with_a_step_after_the_report("comments-unread-from 1");
        let at = lines
            .iter()
            .position(|line| line.event == "pr_opened")
            .unwrap();
        lines.insert(at + 2, step(2, "comments-unread-from 2"));
        assert_eq!(seen_of(&lines).pr_open_since, Some(1));
    }

    #[test]
    fn starts_at_the_second_report_though_comments_were_unread_at_the_first() {
        let seen = seen_of(&[
            launched(1),
            reported(3),
            step(3, "comments-unread-from 2"),
            checkout(4, BASE),
            command(5),
            sent_back(6),
            reported(10),
            checkout(11, BASE),
            command(12),
            passed(13),
            step(14, "gate-results-posted"),
            moved(15, "building", "pr-open"),
        ]);
        assert_eq!(seen.pr_open_since, Some(10));
    }

    #[test]
    fn starts_at_the_gate_pass_when_no_report_is_on_record() {
        assert_eq!(seen_of(&without_a_report()).pr_open_since, Some(5));
    }

    #[test]
    fn starts_at_the_gate_pass_when_it_is_earlier_than_the_report() {
        let seen = seen_of(&[
            launched(1),
            checkout(3, BASE),
            command(4),
            passed(5),
            reported(6),
            moved(7, "building", "pr-open"),
        ]);
        assert_eq!(seen.pr_open_since, Some(5));
    }

    #[test]
    fn starts_at_the_second_report_after_a_send_back() {
        let seen = seen_of(&[
            launched(1),
            reported(2),
            checkout(3, BASE),
            command(4),
            sent_back(5),
            reported(10),
            checkout(11, BASE),
            command(12),
            passed(13),
            step(14, "gate-results-posted"),
            moved(15, "building", "pr-open"),
        ]);
        assert_eq!(seen.pr_reported_ms, Some(10));
        assert_eq!(seen.pr_open_since, Some(10));
    }

    #[test]
    fn starts_at_the_report_on_a_pr_open_reached_again_after_a_feedback_relaunch() {
        let relaunched = plus(
            &pass(),
            vec![
                line(
                    8,
                    "feedback_relaunching",
                    json!({"n": 1, "branch": "t3code/abc", "items": ["review:11"], "message": "Feedback 1 of 1"}),
                ),
                launched(9),
                moved(10, "pr-open", "building"),
            ],
        );
        let again = plus(
            &relaunched,
            vec![
                reported(20),
                checkout(21, BASE),
                command(22),
                passed(25),
                step(26, "gate-results-posted"),
                moved(27, "building", "pr-open"),
            ],
        );
        let seen = seen_of(&again);
        assert_eq!(seen.pr_open_since, Some(20));
        assert_eq!(seen.pr_open_reached_ms, Some(25));
        let report_after_the_pass = plus(
            &relaunched,
            vec![
                checkout(21, BASE),
                command(22),
                passed(25),
                reported(26),
                step(27, "gate-results-posted"),
                moved(28, "building", "pr-open"),
            ],
        );
        let seen = seen_of(&report_after_the_pass);
        assert_eq!(seen.pr_open_since, Some(25));
        assert_eq!(seen.pr_open_reached_ms, Some(25));
    }
}

mod instructor_feedback {
    use super::*;

    fn deciding(ms: u64, n: u32, items: &[&str]) -> Line {
        line(
            ms,
            "feedback_relaunching",
            json!({"n": n, "branch": "t3code/abc", "items": items, "message": "Feedback 1 of 1"}),
        )
    }

    mod that_leaves_items_out {
        use super::*;

        fn leaving(ms: u64, n: u32, left: &[&str]) -> Line {
            line(
                ms,
                "feedback_relaunching",
                json!({"n": n, "branch": "t3code/abc", "items": ["review:11"], "left": left, "message": "m"}),
            )
        }

        fn open_again(ms: u64) -> Vec<Line> {
            vec![
                moved(ms, "pr-open", "building"),
                line(
                    ms + 1,
                    "pr_opened",
                    json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
                ),
                passed(ms + 5),
                moved(ms + 6, "building", "pr-open"),
            ]
        }

        #[test]
        fn keeps_their_ids_and_the_report_they_were_read_from() {
            let before = seen_of(&pass()).pr_open_since;
            assert!(before.is_some());
            let seen = seen_of(&plus(
                &pass(),
                vec![
                    leaving(8, 1, &["review:9", "issue-comment:4"]),
                    leaving(9, 1, &["review:9", "issue-comment:4"]),
                ],
            ));
            assert_eq!(seen.feedback_left, ["review:9", "issue-comment:4"]);
            assert_eq!(seen.feedback_left_since, before);
            assert!(!seen.feedback_sent.contains("review:9"));
        }

        #[test]
        fn keeps_the_first_report_when_the_next_round_leaves_some_too() {
            let first = plus(&pass(), vec![leaving(8, 1, &["review:9", "review:10"])]);
            let second = plus(
                &plus(&first, open_again(20)),
                vec![leaving(40, 2, &["review:10"])],
            );
            let seen = seen_of(&second);
            assert_eq!(seen.feedback_left, ["review:10"]);
            assert_eq!(seen.feedback_left_since, seen_of(&pass()).pr_open_since);
        }

        #[test]
        fn is_forgotten_once_a_round_leaves_none() {
            let first = plus(&pass(), vec![leaving(8, 1, &["review:9"])]);
            let second = plus(
                &plus(&first, open_again(20)),
                vec![deciding(40, 2, &["review:9"])],
            );
            let seen = seen_of(&second);
            assert!(seen.feedback_left.is_empty());
            assert_eq!(seen.feedback_left_since, None);
        }

        #[test]
        fn is_undelivered_from_its_decision_until_a_session_is_launched() {
            let since_ms = seen_of(&pass()).pr_open_since.unwrap();
            let undelivered = |items: &[&str]| {
                Some(FeedbackUndelivered {
                    items: items.iter().map(|id| id.to_string()).collect(),
                    since_ms,
                })
            };
            let decided = plus(&pass(), vec![deciding(8, 1, &["review:9"])]);
            assert_eq!(
                seen_of(&decided).feedback_undelivered,
                undelivered(&["review:9"])
            );
            let again = plus(&decided, vec![deciding(9, 1, &["review:9", "review:10"])]);
            assert_eq!(
                seen_of(&again).feedback_undelivered,
                undelivered(&["review:9", "review:10"])
            );
            let stuck = plus(&again, vec![moved(10, "pr-open", "stuck")]);
            assert_eq!(
                seen_of(&stuck).feedback_undelivered,
                undelivered(&["review:9", "review:10"])
            );
            let session = plus(&again, vec![launched(10)]);
            assert_eq!(seen_of(&session).feedback_undelivered, None);
        }

        #[test]
        fn is_undelivered_from_the_report_the_run_it_resumes_read_it_from() {
            let carried = line(
                1,
                "feedback_left",
                json!({"items": ["review:9"], "since_ms": 1}),
            );
            let resumed = plus(
                &plus(&[carried], pass()),
                vec![deciding(8, 1, &["review:9"])],
            );
            assert_eq!(
                seen_of(&resumed).feedback_undelivered,
                Some(FeedbackUndelivered {
                    items: vec!["review:9".into()],
                    since_ms: 1
                })
            );
        }

        #[test]
        fn is_restored_in_the_run_that_resumes_it_until_a_round_leaves_none() {
            let carried = line(
                1,
                "feedback_left",
                json!({"items": ["review:9", "issue-comment:4"], "since_ms": 1}),
            );
            let resumed = plus(&[carried], pass());
            let seen = seen_of(&resumed);
            assert_eq!(seen.feedback_left, ["review:9", "issue-comment:4"]);
            assert_eq!(seen.feedback_left_since, Some(1));

            let some = seen_of(&plus(&resumed, vec![leaving(8, 1, &["review:9"])]));
            assert_eq!(some.feedback_left, ["review:9"]);
            assert_eq!(some.feedback_left_since, Some(1));

            let none = seen_of(&plus(&resumed, vec![deciding(8, 1, &["review:9"])]));
            assert!(none.feedback_left.is_empty());
            assert_eq!(none.feedback_left_since, None);
        }
    }

    #[test]
    fn is_a_relaunch_that_is_pending_until_the_session_is_recorded_then_only_the_transition_is_left()
     {
        let decided = seen_of(&plus(
            &pass(),
            vec![deciding(8, 1, &["review:11", "issue-comment:42"])],
        ));
        assert_eq!(
            pending_relaunch(&decided),
            Some(&Relaunch {
                fixes: Fixes::Feedback { n: 1 },
                branch: "t3code/abc".into(),
                message: "Feedback 1 of 1".into(),
            })
        );
        assert_eq!(committing_feedback(&decided), None);
        assert_eq!(
            decided.feedback_sent.iter().cloned().collect::<Vec<_>>(),
            ["issue-comment:42", "review:11"]
        );
        assert_eq!(decided.feedback_relaunches, 1);
        assert_eq!(decided.feedback_last_items, 2);

        let launched_seen = seen_of(&plus(
            &pass(),
            vec![
                deciding(8, 1, &["review:11", "issue-comment:42"]),
                launched(9),
            ],
        ));
        assert_eq!(pending_relaunch(&launched_seen), None);
        assert_ne!(committing_feedback(&launched_seen), None);

        let committed = seen_of(&plus(
            &pass(),
            vec![
                deciding(8, 1, &["review:11", "issue-comment:42"]),
                launched(9),
                moved(10, "pr-open", "building"),
            ],
        ));
        assert_eq!(pending_relaunch(&committed), None);
        assert_eq!(committing_feedback(&committed), None);
        assert_eq!(committed.feedback_relaunches, 1);
        assert_eq!(committed.feedback_sent.len(), 2);
    }

    #[test]
    fn is_not_committing_for_a_re_gate_relaunch() {
        let seen = seen_of(&plus(&pass(), vec![relaunching(8), launched(9)]));
        assert_eq!(committing_feedback(&seen), None);
    }

    #[test]
    fn counts_the_highest_relaunch_and_takes_the_item_count_of_the_newest() {
        let seen = seen_of(&plus(
            &pass(),
            vec![
                deciding(8, 1, &["review:1", "review:2"]),
                deciding(9, 2, &["review:3"]),
            ],
        ));
        assert_eq!(seen.feedback_relaunches, 2);
        assert_eq!(seen.feedback_last_items, 1);
        assert_eq!(seen.feedback_sent.len(), 3);
        assert_eq!(seen_of(&pass()).feedback_relaunches, 0);
        assert_eq!(seen_of(&pass()).feedback_last_items, 0);
    }

    #[test]
    fn names_the_items_a_forward_sent_into_a_paused_session_as_sent_too() {
        let seen = seen_of(&plus(
            &pass(),
            vec![line(
                8,
                "feedback_forwarding",
                json!({"n": 1, "run_ordinal": 2, "items": ["issue-comment:7"], "message": "m"}),
            )],
        ));
        assert_eq!(
            seen.feedback_sent.into_iter().collect::<Vec<_>>(),
            ["issue-comment:7"]
        );
        assert_eq!(seen.feedback_relaunches, 0);
    }

    #[test]
    fn is_no_gate_attempt_and_no_re_gate() {
        let before = seen_of(&pass());
        let seen = seen_of(&plus(
            &pass(),
            vec![
                deciding(8, 1, &["review:11"]),
                launched(9),
                moved(10, "pr-open", "building"),
            ],
        ));
        assert_eq!(seen.sending, before.sending);
        assert_eq!(seen.sent_back_attempts, before.sent_back_attempts);
        assert_eq!(seen.command_attempts, before.command_attempts);
        assert_eq!(next_gate_attempt(&seen), next_gate_attempt(&before));
        assert!(!(seen.regating || seen.regate_passed || seen.regate_sent_back));
    }

    #[test]
    fn closes_a_passed_attempt_so_the_next_gate_is_a_new_attempt() {
        let seen = seen_of(&pass());
        assert_eq!(seen.pass.as_ref().map(|p| p.attempt), Some(1));
        assert_eq!(next_gate_attempt(&seen), 2);
    }

    #[test]
    fn counts_the_retry_budget_from_the_last_pass_before_the_attempt() {
        let seen = seen_of(&pass());
        assert_eq!(attempts_since_pass(&seen, 1), 1);
        assert_eq!(attempts_since_pass(&seen, 2), 1);
        assert_eq!(attempts_since_pass(&seen, 3), 2);
    }

    #[test]
    fn reads_the_issue_from_the_report_and_the_pull_request_from_the_pass_the_run_reached_pr_open_on()
     {
        let seen = seen_of(&pass());
        assert_eq!(seen.pass.as_ref().map(|p| p.at_ms), Some(5));
        assert_eq!(seen.pr_open_since, Some(2));
        assert_eq!(seen.pr_open_reached_ms, Some(5));
        assert_eq!(seen_of(&[]).pr_open_since, None);
        assert_eq!(seen_of(&[]).pr_open_reached_ms, None);
        assert_eq!(
            seen_of(&[moved(40, "triage", "pr-open")]).pr_open_since,
            Some(40)
        );
        assert_eq!(
            seen_of(&[moved(40, "triage", "pr-open")]).pr_open_reached_ms,
            Some(40)
        );
    }

    #[test]
    fn keeps_the_cursor_through_a_re_gate_on_a_moved_base_and_through_a_trip_via_building() {
        let regated = plus(
            &pass(),
            vec![
                line(
                    8,
                    "gate_regate",
                    json!({"sha": HEAD, "base_sha": MOVED, "previous_base_sha": BASE}),
                ),
                command(9),
                passed(10),
                step(11, "gate-results-posted"),
            ],
        );
        assert_eq!(seen_of(&regated).pr_open_since, Some(2));
        assert_eq!(seen_of(&regated).pr_open_reached_ms, Some(5));
        let tripped = plus(
            &regated,
            vec![
                moved(12, "pr-open", "building"),
                moved(13, "building", "pr-open"),
            ],
        );
        assert_eq!(seen_of(&tripped).pr_open_since, Some(2));
        assert_eq!(seen_of(&tripped).pr_open_reached_ms, Some(5));
    }

    #[test]
    fn resets_the_cursor_on_a_feedback_relaunch_and_the_next_pr_open_sets_it_again() {
        let decided = plus(&pass(), vec![deciding(8, 1, &["review:11"])]);
        assert_eq!(seen_of(&decided).pr_open_since, None);
        assert_eq!(seen_of(&decided).pr_open_reached_ms, None);
        let building = plus(
            &decided,
            vec![launched(9), moved(10, "pr-open", "building")],
        );
        assert_eq!(seen_of(&building).pr_open_since, None);
        let back = plus(&building, vec![moved(5_000, "building", "pr-open")]);
        assert_eq!(seen_of(&back).pr_open_since, Some(5_000));
        assert_eq!(seen_of(&back).pr_open_reached_ms, Some(5_000));
        let tripped = plus(
            &back,
            vec![
                moved(9_000, "pr-open", "building"),
                moved(12_000, "building", "pr-open"),
            ],
        );
        assert_eq!(seen_of(&tripped).pr_open_since, Some(5_000));
    }

    #[test]
    fn launches_under_a_command_id_of_what_the_relaunch_fixes() {
        let regate = Relaunch {
            fixes: Fixes::Regate { attempt: 2 },
            branch: "t3code/abc".into(),
            message: "boom".into(),
        };
        let feedback = Relaunch {
            fixes: Fixes::Feedback { n: 3 },
            ..regate.clone()
        };
        assert_eq!(
            relaunch_command_id(&regate, &the_run()),
            "softfac:rawphp__softfac__10__1:regate:2"
        );
        assert_eq!(
            relaunch_command_id(&feedback, &the_run()),
            "softfac:rawphp__softfac__10__1:feedback:3"
        );
    }
}
