use foundry_proto::ids::MachineId;
use serde_json::{Value, json};

use super::*;
use crate::factory::ledger::events::Event;
use crate::factory::ledger::read::events;
use crate::factory::ledger::testing::{
    T0, ledger, open_store, put, run as run_of, scripted, test_cause,
};

const MINUTE: u64 = 60_000;

#[test]
fn a_launched_run_whose_ledger_machine_is_no_target_names_no_stuck_machine() {
    let seen = Seen {
        thread_id: Some(SessionId::random().to_string()),
        machine: Some("kubernetes".into()),
        ..Seen::default()
    };
    assert!(session_of(&seen).is_some());
    assert_eq!(stuck_machine(&seen), None);
}

#[derive(Clone)]
struct Line {
    ms: u64,
    event: String,
    data: Value,
    cause: Option<Value>,
}

fn line(ms: u64, event: &str, data: Value) -> Line {
    Line {
        ms,
        event: event.into(),
        data,
        cause: None,
    }
}

fn with_cause(mut line: Line, cause: Value) -> Line {
    line.cause = Some(cause);
    line
}

fn step(ms: u64, text: &str) -> Line {
    line(ms, "step_changed", json!({ "step": text }))
}

fn moved(ms: u64, from: &str, to: &str) -> Line {
    line(ms, "state_changed", json!({ "from": from, "to": to }))
}

fn launched(ms: u64) -> Line {
    line(
        ms,
        "session_launched",
        json!({
            "thread_id": "thread-1",
            "worktree": "/t3/wt",
            "branch": "t3code/abc",
            "model_instance": null,
            "model": null,
            "resumed_from": null,
        }),
    )
}

fn read_lines(lines: &[Line]) -> Vec<RunEvent> {
    let (_dir, store) = open_store();
    let owner = MachineId::random();
    let id = run_of(8);
    for (version, line) in (1..).zip(lines) {
        put(
            &store,
            owner,
            version,
            &id,
            1,
            line.ms,
            &line.event,
            line.data.clone(),
            line.cause.clone(),
        );
    }
    events(&store.lock().unwrap(), &id).unwrap()
}

fn seen_of(lines: &[Line]) -> Seen {
    read_progress(&read_lines(lines))
}

fn plus(base: &[Line], more: Vec<Line>) -> Vec<Line> {
    [base, &more].concat()
}

mod a_build_name_read_back {
    use super::*;

    const REPO: &str = "rawphp/softfac";

    #[test]
    fn is_the_run_it_was_made_from() {
        let run = RunId::new(REPO, 1304, 3).unwrap();
        assert_eq!(run_of_build_name(REPO, &build_name(&run)), Some(run));
    }

    #[test]
    fn is_no_run_when_the_name_is_not_a_builds() {
        for name in [
            "8-1",
            "fac/8",
            "fac/8-",
            "fac/-1",
            "fac/8-1-s2",
            "fac/08-1",
            "my-8-1",
            "",
        ] {
            assert_eq!(run_of_build_name(REPO, name), None, "{name}");
        }
    }

    #[test]
    fn of_a_prefixed_key_is_its_run() {
        let run = RunId::new(REPO, "ISS-123".parse::<IssueKey>().unwrap(), 1).unwrap();
        assert_eq!(build_name(&run), "fac/ISS-123-1");
        assert_eq!(run_of_build_name(REPO, "fac/ISS-123-1"), Some(run));
        for name in [
            "fac/iss-123-1",
            "fac/ISS-0123-1",
            "fac/ISS123-1",
            "fac/ISS-123",
            "fac/ISS-123-1-s2",
            "fac/ISS-1-2-3",
            "fac/release-manager",
        ] {
            assert_eq!(run_of_build_name(REPO, name), None, "{name}");
        }
    }

    #[test]
    fn a_factory_workspace_is_any_name_a_run_gives_one() {
        let run = RunId::new(REPO, 8, 1).unwrap();
        for name in [
            build_name(&run),
            resume_name(&run, 1),
            feedback_name(&run, 2),
        ] {
            assert!(names_a_factory_workspace(&name), "{name}");
        }
        assert!(!names_a_factory_workspace("my-branch"));
    }
}

mod the_pull_request {
    use super::*;

    const URL: &str = "https://github.com/rawphp/softfac/pull/12";

    #[test]
    fn keeps_every_pull_request_the_run_reported_and_the_newest_one_with_its_url() {
        let seen = seen_of(&[
            line(
                1,
                "pr_opened",
                json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
            ),
            line(
                2,
                "pr_opened",
                json!({"pr": 14, "url": "https://github.com/rawphp/softfac/pull/14"}),
            ),
        ]);
        assert_eq!(seen.opened, [12, 14]);
        assert_eq!(
            seen.last_pr,
            Some(PullRequest {
                pr: 14,
                url: "https://github.com/rawphp/softfac/pull/14".into()
            })
        );
    }

    #[test]
    fn has_none_before_the_first() {
        let seen = seen_of(&[]);
        assert_eq!(seen.opened, Vec::<u64>::new());
        assert_eq!(seen.last_pr, None);
        assert!(!seen.pr_reported);
    }

    #[test]
    fn keeps_a_pull_request_a_stopping_session_left_apart_from_the_ones_the_run_reported() {
        let seen = seen_of(&[line(1, "pr_left", json!({"pr": 12, "url": URL}))]);
        assert_eq!(
            seen.left,
            [PullRequest {
                pr: 12,
                url: URL.into()
            }]
        );
        assert_eq!(seen.opened, Vec::<u64>::new());
        assert_eq!(seen.last_pr, None);
        assert!(!seen.pr_reported);
    }

    #[test]
    fn reports_a_pull_request_the_session_reports_after_a_stuck_exit_recorded_it_as_left() {
        let seen = seen_of(&[
            line(1, "pr_left", json!({"pr": 12, "url": URL})),
            line(2, "pr_opened", json!({"pr": 12, "url": URL})),
        ]);
        assert_eq!(seen.opened, [12]);
        assert_eq!(
            seen.last_pr,
            Some(PullRequest {
                pr: 12,
                url: URL.into()
            })
        );
        assert!(seen.pr_reported);
    }

    #[test]
    fn keeps_a_pull_request_reported_again_after_a_send_back_once_and_reported() {
        let seen = seen_of(&[
            line(1, "pr_opened", json!({"pr": 12, "url": URL})),
            line(2, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
            line(3, "pr_opened", json!({"pr": 12, "url": URL})),
        ]);
        assert_eq!(seen.opened, [12]);
        assert!(seen.pr_reported);
    }

    fn reported_at(ms: u64) -> Line {
        line(ms, "pr_opened", json!({"pr": 12, "url": URL}))
    }

    #[test]
    fn is_not_reported_from_the_intent_of_a_forward_until_the_session_reports_again() {
        let intent = "send-intent forward-comment 101 1";
        let typed = "send-typed forward-comment 101";
        let mut lines = vec![reported_at(1), step(2, intent)];
        assert!(!seen_of(&lines).pr_reported);
        assert_eq!(seen_of(&lines).pr_reported_ms, None);
        lines.push(step(3, typed));
        assert!(!seen_of(&lines).pr_reported);
        lines.push(reported_at(4));
        assert!(seen_of(&lines).pr_reported);
        assert_eq!(seen_of(&lines).pr_reported_ms, Some(4));
    }

    #[test]
    fn is_reported_again_as_it_was_when_every_try_of_the_forward_was_refused() {
        let intent = "send-intent forward-comment 101 1";
        let refused = "send-refused forward-comment 101";
        let seen = seen_of(&[
            reported_at(1),
            step(2, intent),
            step(3, intent),
            step(4, refused),
            step(5, refused),
        ]);
        assert!(seen.pr_reported);
        assert_eq!(seen.pr_reported_ms, Some(1));
        assert!(
            !seen_of(&[
                reported_at(1),
                step(2, intent),
                step(3, intent),
                step(4, refused)
            ])
            .pr_reported
        );
    }

    #[test]
    fn is_reported_again_by_a_turn_read_with_nothing_recorded_since_the_forward() {
        let forwarded = vec![
            reported_at(1),
            step(2, "send-intent forward-comment 101 1"),
            step(3, "send-typed forward-comment 101"),
            line(4, "comment_forwarded", json!({"comment_id": "101"})),
        ];
        let read = seen_of(&plus(&forwarded, vec![step(5, "turn-read 2")]));
        assert!(read.pr_reported);
        assert_eq!(read.pr_reported_ms, Some(1));
    }

    #[test]
    fn is_reported_again_by_a_turn_read_right_after_a_forwarded_body_edit() {
        let edit = "body-edit-forwarded 2026-07-29T10:00:00Z";
        let read = seen_of(&[
            reported_at(1),
            step(2, &format!("send-intent forward-{edit} 1")),
            step(3, &format!("send-typed forward-{edit}")),
            step(4, edit),
            step(5, "turn-read 2"),
        ]);
        assert!(read.pr_reported);
        assert_eq!(read.pr_reported_ms, Some(1));
    }

    #[test]
    fn is_not_reported_by_a_refusal_of_a_send_to_the_session_before_the_newest() {
        let taken_back = vec![
            reported_at(1),
            step(2, "send-intent forward-comment 101 1"),
            launched(3),
        ];
        let refused = step(4, "send-refused forward-comment 101");
        let seen = seen_of(&plus(&taken_back, vec![refused]));
        assert!(!seen.pr_reported);
        assert!(seen.sends.is_empty());
    }

    #[test]
    fn is_not_reported_by_a_refusal_after_one_a_try_already_had() {
        let seen = seen_of(&[
            reported_at(1),
            step(2, "send-intent forward-comment 101 1"),
            step(3, "send-intent forward-comment 101 1"),
            step(4, "send-refused forward-comment 101"),
        ]);
        assert!(!seen.pr_reported);
        assert!(seen.sends["forward-comment 101"].may_have_typed());
    }

    #[test]
    fn is_not_reported_by_a_turn_read_whose_answer_the_session_was_asked_for_again() {
        for asked in [
            "result-line-reminding 2",
            "server-error-retry 1 3 2",
            "send-intent forward-comment 102 2",
        ] {
            let seen = seen_of(&[
                reported_at(1),
                step(2, "send-intent forward-comment 101 1"),
                step(3, "send-typed forward-comment 101"),
                step(4, asked),
                step(5, "turn-read 2"),
            ]);
            assert!(!seen.pr_reported, "{asked}");
        }
    }

    #[test]
    fn stays_reported_over_a_send_that_forwards_nothing() {
        let seen = seen_of(&[reported_at(1), step(2, "send-intent nudge-1 1")]);
        assert!(seen.pr_reported);
    }

    #[test]
    fn has_its_gate_asked_for_from_the_first_wait_until_the_session_works_again() {
        assert!(!seen_of(&[reported_at(1)]).gate_asked);
        for asked in [
            "gate-queued 1 gate 1000",
            "gate-waiting 1",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
            "checks-waiting 1 1000",
            "gate-could-not-run 1 1 5 - disk full",
            "gate-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
            "gate-session-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
            "review-session-requested 1 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 00000000-0000-0000-0000-000000000002 00000000-0000-0000-0000-000000000b02",
        ] {
            assert!(
                seen_of(&[reported_at(1), step(2, asked)]).gate_asked,
                "{asked}"
            );
        }
        let queued = vec![reported_at(1), step(2, "gate-queued 1 gate 1000")];
        for again in [
            line(3, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
            reported_at(3),
            moved(3, "pr-open", "building"),
            line(
                3,
                "session_interrupted",
                json!({"resumes": 1, "run_ordinal": 1, "branch": "fac/8-1", "relaunch": false, "ended_in_pass": 0}),
            ),
        ] {
            assert!(
                !seen_of(&plus(&queued, vec![again.clone()])).gate_asked,
                "{}",
                again.event
            );
        }
    }

    #[test]
    fn is_reported_from_pr_opened_until_the_run_is_building_again() {
        let opened = line(1, "pr_opened", json!({"pr": 12, "url": URL}));
        assert!(seen_of(std::slice::from_ref(&opened)).pr_reported);
        assert!(seen_of(&[opened.clone(), moved(2, "building", "pr-open")]).pr_reported);
        assert!(
            !seen_of(&[
                opened,
                moved(2, "building", "pr-open"),
                moved(3, "pr-open", "building")
            ])
            .pr_reported
        );
    }
}

mod the_questions {
    use super::*;

    #[test]
    fn are_posted_from_questions_posted_until_the_run_is_building_again() {
        let posted = line(1, "questions_posted", json!({"questions": "q"}));
        assert!(seen_of(std::slice::from_ref(&posted)).questions_posted);
        assert!(!seen_of(&[posted.clone(), moved(2, "needs-info", "building")]).questions_posted);
        assert!(seen_of(&[posted, moved(2, "building", "needs-info")]).questions_posted);
    }
}

mod the_director_stop {
    use super::*;

    fn posted(ms: u64, reason: Option<&str>) -> Line {
        let line = line(ms, "questions_posted", json!({"questions": "q"}));
        match reason {
            Some(reason) => with_cause(line, json!({"step": "gate", "reason": reason})),
            None => line,
        }
    }

    fn sent_back(ms: u64, attempt: u32) -> Line {
        line(
            ms,
            "gate_sent_back",
            json!({"attempt": attempt, "run_ordinal": attempt}),
        )
    }

    #[test]
    fn the_questions_cause_is_the_reason_on_the_newest_questions_posted_line() {
        assert_eq!(seen_of(&[]).questions_cause, None);
        assert_eq!(seen_of(&[posted(1, None)]).questions_cause, None);
        assert_eq!(
            seen_of(&[posted(1, Some("no-acceptance-criteria"))])
                .questions_cause
                .as_deref(),
            Some("no-acceptance-criteria")
        );
        assert_eq!(
            seen_of(&[
                posted(1, Some("no-acceptance-criteria")),
                posted(2, Some("session-stopped"))
            ])
            .questions_cause
            .as_deref(),
            Some("session-stopped")
        );
        assert_eq!(
            seen_of(&[posted(1, Some("no-acceptance-criteria")), posted(2, None)]).questions_cause,
            None
        );
    }

    #[test]
    fn the_questions_are_the_whole_text_of_the_newest_questions_posted_line() {
        assert_eq!(seen_of(&[]).questions, None);
        let long = "q".repeat(400);
        assert_eq!(
            seen_of(&[
                posted(1, None),
                line(2, "questions_posted", json!({"questions": long}))
            ])
            .questions,
            Some(long)
        );
    }

    #[test]
    fn the_last_send_back_names_the_failing_kind_of_its_attempt() {
        assert_eq!(seen_of(&[]).sent_back_kind, None);
        let review = [step(1, "gate-failing 1 review"), sent_back(2, 1)];
        assert_eq!(seen_of(&review).sent_back_kind.as_deref(), Some("review"));
        let then_command = plus(
            &review,
            vec![step(3, "gate-failing 2 command"), sent_back(4, 2)],
        );
        assert_eq!(
            seen_of(&then_command).sent_back_kind.as_deref(),
            Some("command")
        );
        let then_review = plus(
            &[step(1, "gate-failing 1 command"), sent_back(2, 1)],
            vec![step(3, "gate-failing 2 review"), sent_back(4, 2)],
        );
        assert_eq!(
            seen_of(&then_review).sent_back_kind.as_deref(),
            Some("review")
        );
    }

    #[test]
    fn a_send_back_with_no_failing_step_for_its_attempt_names_no_kind() {
        let lines = [
            step(1, "gate-failing 1 review"),
            sent_back(2, 1),
            sent_back(3, 2),
        ];
        assert_eq!(seen_of(&lines).sent_back_kind, None);
        assert_eq!(seen_of(&[sent_back(1, 1)]).sent_back_kind, None);
    }

    #[test]
    fn a_failing_step_with_no_send_back_names_no_kind() {
        assert_eq!(
            seen_of(&[step(1, "gate-failing 1 review")]).sent_back_kind,
            None
        );
    }
}

mod the_comment_intents {
    use super::*;

    #[test]
    fn hold_the_id_each_intent_names_and_a_bare_intent_is_zero() {
        let seen = seen_of(&[
            step(1, "questions-commenting 7"),
            step(2, "stuck-commenting 8"),
            step(3, "gate-results-commenting 9"),
        ]);
        assert_eq!(seen.questions_commenting, Some(7));
        assert_eq!(seen.stuck_commenting, Some(8));
        assert_eq!(seen.gate_commenting, Some(9));
        assert_eq!(
            seen_of(&[step(1, "questions-commenting")]).questions_commenting,
            Some(0)
        );
        assert_eq!(
            seen_of(&[step(1, "gate-results-commenting")]).gate_commenting,
            Some(0)
        );
    }

    #[test]
    fn a_gate_results_intent_ends_when_the_results_are_posted_and_a_new_one_starts_again() {
        let posted = [
            step(1, "gate-results-commenting 9"),
            step(2, "gate-results-posted"),
        ];
        let seen = seen_of(&posted);
        assert_eq!(seen.gate_commenting, None);
        assert!(seen.results_posted);
        let again = seen_of(&plus(&posted, vec![step(3, "gate-results-commenting 12")]));
        assert_eq!(again.gate_commenting, Some(12));
    }

    #[test]
    fn a_questions_intent_ends_when_they_are_posted_or_the_run_is_building_again() {
        let intended = step(1, "questions-commenting 7");
        let posted = line(2, "questions_posted", json!({"questions": "q"}));
        assert_eq!(
            seen_of(&[intended.clone(), posted]).questions_commenting,
            None
        );
        assert_eq!(
            seen_of(&[intended, moved(2, "needs-info", "building")]).questions_commenting,
            None
        );
    }
}

mod the_turn_read {
    use super::*;

    fn read(steps: &[&str]) -> Option<u64> {
        let lines: Vec<Line> = steps
            .iter()
            .zip(1..)
            .map(|(text, ms)| step(ms, text))
            .collect();
        seen_of(&lines).turn_read
    }

    #[test]
    fn is_the_step_text_the_building_pass_writes() {
        assert_eq!(Step::TurnRead { n: 7 }.to_string(), "turn-read 7");
    }

    #[test]
    fn is_none_before_any_turn_is_read() {
        assert_eq!(seen_of(&[]).turn_read, None);
    }

    #[test]
    fn is_the_highest_turn_whatever_the_order() {
        assert_eq!(read(&["turn-read 2", "turn-read 3"]), Some(3));
        assert_eq!(read(&["turn-read 3", "turn-read 2"]), Some(3));
        assert_eq!(read(&["turn-read 0"]), Some(0));
    }

    #[test]
    fn starts_again_at_a_launch() {
        let seen = seen_of(&[step(1, "turn-read 4"), launched(2)]);
        assert_eq!(seen.turn_read, None);
        let again = seen_of(&[step(1, "turn-read 4"), launched(2), step(3, "turn-read 1")]);
        assert_eq!(again.turn_read, Some(1));
    }

    #[test]
    fn starts_again_at_a_launch_that_names_no_thread() {
        let bare = line(2, "session_launched", json!({}));
        assert_eq!(seen_of(&[step(1, "turn-read 4"), bare]).turn_read, None);
    }

    #[test]
    fn ignores_a_number_not_written_the_way_the_step_writes_it() {
        for text in [
            "turn-read 01",
            "turn-read +1",
            "turn-read x",
            "turn-read ",
            "turn-read",
            "turn-read 1 ",
            "turn-read -1",
        ] {
            assert_eq!(read(&[text]), None, "{text:?}");
        }
        assert_eq!(read(&["turn-read 2", "turn-read 01"]), Some(2));
    }
}

mod the_questions_intent_and_the_launch {
    use super::*;

    fn since_launch(lines: &[Line]) -> bool {
        seen_of(lines).questions_intent_since_launch
    }

    #[test]
    fn is_false_with_no_intent() {
        assert!(!since_launch(&[]));
        assert!(!since_launch(&[launched(1)]));
    }

    #[test]
    fn holds_for_an_intent_with_no_launch() {
        assert!(since_launch(&[step(1, "questions-commenting 7")]));
    }

    #[test]
    fn holds_for_an_intent_after_the_launch() {
        assert!(since_launch(&[
            launched(1),
            step(2, "questions-commenting 7")
        ]));
    }

    #[test]
    fn ends_at_a_launch_after_the_intent() {
        assert!(!since_launch(&[
            step(1, "questions-commenting 7"),
            launched(2)
        ]));
        assert!(since_launch(&[
            step(1, "questions-commenting 7"),
            launched(2),
            step(3, "questions-commenting 8"),
        ]));
    }

    #[test]
    fn counts_a_bare_intent_and_one_with_an_id_that_is_not_a_number() {
        assert!(since_launch(&[step(1, "questions-commenting")]));
        assert!(since_launch(&[step(1, "questions-commenting x")]));
        assert!(!since_launch(&[step(1, "questions-commentingx")]));
    }

    #[test]
    fn is_not_cleared_by_posting_the_questions_or_entering_building() {
        let intended = step(1, "questions-commenting 7");
        let posted = line(2, "questions_posted", json!({"questions": "q"}));
        let seen = seen_of(&[intended.clone(), posted]);
        assert_eq!(seen.questions_commenting, None);
        assert!(seen.questions_intent_since_launch);
        let seen = seen_of(&[intended, moved(2, "needs-info", "building")]);
        assert_eq!(seen.questions_commenting, None);
        assert!(seen.questions_intent_since_launch);
    }
}

mod the_stuck_detail {
    use super::*;

    #[test]
    fn is_the_newest_stuck_detail_step_whole() {
        assert_eq!(seen_of(&[]).stuck_detail, None);
        let seen = seen_of(&[
            step(1, "stuck-detail first"),
            step(2, "stuck-detail refused: a b\nc"),
        ]);
        assert_eq!(seen.stuck_detail.as_deref(), Some("refused: a b\nc"));
    }
}

mod a_launch_decision {
    use super::*;

    #[test]
    fn taken_again_forgets_the_base_and_the_resume_of_one_cut_short() {
        let cut_short = [
            step(1, "launch-model m"),
            step(2, "launch-base release/2"),
            step(
                3,
                "launch-pull-request fac/8-1 https://github.com/o/r/pull/3",
            ),
            step(4, "launch-resuming fac/8-1"),
        ];
        let seen = seen_of(&cut_short);
        assert_eq!(seen.launch_base.as_deref(), Some("release/2"));
        assert_eq!(seen.launch_resumed_from.as_deref(), Some("fac/8-1"));
        let again = seen_of(&plus(&cut_short, vec![step(5, "launch-model m")]));
        assert_eq!(again.launch_base, None);
        assert_eq!(again.launch_resumed_from, None);
        assert_eq!(again.launch_resumed_pr, None);
        let resumed_again = seen_of(&plus(
            &cut_short,
            vec![
                step(5, "launch-model m"),
                step(6, "launch-resuming fac/8-1"),
            ],
        ));
        assert_eq!(resumed_again.launch_resumed_pr, None);
    }
}

mod the_provider_a_run_started_on {
    use super::*;

    fn codex(model: &str, effort: &str) -> Option<LaunchedOn> {
        Some(LaunchedOn {
            provider: Provider::Codex,
            model: model.into(),
            effort: effort.into(),
        })
    }

    #[test]
    fn a_ledger_with_no_provider_step_has_none() {
        assert_eq!(seen_of(&[step(1, "launch-model m")]).launch_provider, None);
    }

    #[test]
    fn the_newest_provider_step_is_kept() {
        let first = [
            step(1, "launch-model m"),
            step(2, "launch-provider codex gpt-5.5-codex high"),
        ];
        assert_eq!(
            seen_of(&first).launch_provider,
            codex("gpt-5.5-codex", "high")
        );
        let newer = plus(&first, vec![step(3, "launch-provider codex gpt-5.6 low")]);
        assert_eq!(seen_of(&newer).launch_provider, codex("gpt-5.6", "low"));
    }

    #[test]
    fn a_resumed_attempt_with_a_provider_step_alone_keeps_it() {
        let seen = seen_of(&[step(1, "launch-provider codex gpt-5.5-codex high")]);
        assert_eq!(seen.launch_provider, codex("gpt-5.5-codex", "high"));
        assert_eq!(seen.launch_model, None);
    }

    #[test]
    fn a_new_launch_model_drops_it_so_a_run_started_again_on_claude_is_not_codex() {
        let seen = seen_of(&[
            step(1, "launch-model m"),
            step(2, "launch-provider codex gpt-5.5-codex high"),
            step(3, "launch-model m"),
        ]);
        assert_eq!(seen.launch_provider, None);
        assert_eq!(seen.launch_model.as_deref(), Some("m"));
    }
}

mod the_current_workspace {
    use super::*;

    const BUILD: &str = "0b0b0b0b-0000-4000-8000-000000000001";
    const ROUND: &str = "0f0f0f0f-0000-4000-8000-000000000002";
    const RESUME: &str = "0e0e0e0e-0000-4000-8000-000000000003";
    const MACHINE: &str = "0a0a0a0a-0000-4000-8000-000000000004";

    fn sent_with_no_session() -> Vec<Line> {
        vec![
            step(1, "workspace-requested fac/8-1"),
            step(2, &format!("workspace-created {BUILD}")),
            step(3, "launch-sending"),
        ]
    }

    fn build() -> Vec<Line> {
        plus(
            &sent_with_no_session(),
            vec![line(
                4,
                "session_launched",
                json!({"thread_id": "thread-1", "worktree": BUILD, "branch": "fac/8-1"}),
            )],
        )
    }

    fn round_decided() -> Vec<Line> {
        plus(
            &build(),
            vec![line(
                5,
                "feedback_relaunching",
                json!({"n": 1, "branch": "fac/8-1", "items": ["review:1"], "message": "fix it"}),
            )],
        )
    }

    fn round_with_workspace() -> Vec<Line> {
        plus(
            &round_decided(),
            vec![
                step(6, &format!("feedback-machine 1 {MACHINE}")),
                step(7, &format!("feedback-workspace 1 {ROUND}")),
            ],
        )
    }

    fn interrupted(ms: u64, relaunch: bool) -> Line {
        line(
            ms,
            "session_interrupted",
            json!({"resumes": 1, "run_ordinal": 1, "branch": "fac/8-1", "relaunch": relaunch, "ended_in_pass": 0}),
        )
    }

    fn resume_workspace(ms: u64) -> Vec<Line> {
        vec![
            step(ms, &format!("resume-machine 1 {MACHINE}")),
            step(ms + 1, &format!("resume-workspace 1 {RESUME}")),
        ]
    }

    fn resume_with_workspace() -> Vec<Line> {
        [build(), vec![interrupted(5, false)], resume_workspace(6)].concat()
    }

    fn current(workspace: &str, session: Option<&str>, launch_sent: bool) -> Option<Current> {
        Some(Current {
            workspace: workspace.to_owned(),
            session: session.map(str::to_owned),
            launch_sent,
        })
    }

    fn cases() -> Vec<(&'static str, Vec<Line>, Option<Current>)> {
        let build_live = current(BUILD, Some("thread-1"), true);
        vec![
                ("build only", build(), build_live.clone()),
                (
                    "launch sent with no session",
                    sent_with_no_session(),
                    current(BUILD, None, true),
                ),
                ("feedback round with no workspace", round_decided(), None),
                (
                    "feedback round with a workspace",
                    round_with_workspace(),
                    current(ROUND, Some("thread-1"), true),
                ),
                (
                    "feedback round sending",
                    plus(&round_with_workspace(), vec![step(8, "feedback-sending 1")]),
                    current(ROUND, Some("thread-1"), true),
                ),
                (
                    "feedback round given up on its machine",
                    plus(
                        &round_with_workspace(),
                        vec![step(8, &format!("feedback-machine-given-up 1 {MACHINE}"))],
                    ),
                    None,
                ),
                (
                    "resume with its workspace",
                    resume_with_workspace(),
                    current(RESUME, None, false),
                ),
                (
                    "resume sending",
                    plus(&resume_with_workspace(), vec![step(8, "resume-sending 1")]),
                    current(RESUME, None, true),
                ),
                (
                    "resume ending sessions",
                    plus(
                        &resume_with_workspace(),
                        vec![step(8, "resume-ending-sessions 1")],
                    ),
                    current(RESUME, None, true),
                ),
                (
                    "resume given up on its machine",
                    plus(
                        &resume_with_workspace(),
                        vec![step(8, &format!("resume-machine-given-up 1 {MACHINE}"))],
                    ),
                    build_live.clone(),
                ),
                (
                    "resume sent and launched",
                    [
                        resume_with_workspace(),
                        vec![
                            step(8, "resume-sending 1"),
                            line(
                                9,
                                "session_launched",
                                json!({"thread_id": "thread-2", "worktree": RESUME, "branch": "fac/8-1"}),
                            ),
                        ],
                    ]
                    .concat(),
                    current(RESUME, Some("thread-2"), true),
                ),
                (
                    "a second interruption before its resume has a workspace",
                    [
                        resume_with_workspace(),
                        vec![line(
                            8,
                            "session_interrupted",
                            json!({"resumes": 2, "run_ordinal": 2, "branch": "fac/8-1", "relaunch": false, "ended_in_pass": 0}),
                        )],
                    ]
                    .concat(),
                    build_live.clone(),
                ),
                (
                    "relaunch",
                    [
                        build(),
                        vec![interrupted(5, false), interrupted(6, true)],
                        resume_workspace(7),
                    ]
                    .concat(),
                    build_live.clone(),
                ),
                (
                    "rate-limited resume",
                    [
                        build(),
                        vec![
                            interrupted(5, false),
                            line(
                                6,
                                "session_rate_limited",
                                json!({"resumes": 1, "run_ordinal": 2, "branch": "fac/8-1"}),
                            ),
                        ],
                        resume_workspace(7),
                    ]
                    .concat(),
                    build_live,
                ),
            ]
    }

    #[test]
    fn is_where_each_kind_of_round_left_the_run() {
        for (label, lines, expected) in cases() {
            assert_eq!(seen_of(&lines).current, expected, "{label}");
        }
    }
}

mod the_sends_to_the_session {
    use super::*;

    fn tries(lines: &[Line]) -> Option<SendTries> {
        seen_of(lines).sends.get("forward-comment c1").cloned()
    }

    fn intent(ms: u64, count: u64) -> Line {
        step(ms, &format!("send-intent forward-comment c1 {count}"))
    }

    fn refused(ms: u64) -> Line {
        step(ms, "send-refused forward-comment c1")
    }

    #[test]
    fn a_try_with_no_refusal_after_it_may_have_typed() {
        let sent = tries(&[intent(1, 3)]).unwrap();
        assert_eq!(sent.count, 3);
        assert!(sent.may_have_typed());
    }

    #[test]
    fn a_refused_try_typed_nothing() {
        assert!(!tries(&[intent(1, 3), refused(2)]).unwrap().may_have_typed());
    }

    #[test]
    fn a_refused_repeat_leaves_an_earlier_try_that_may_have_typed() {
        let sent = tries(&[intent(1, 3), intent(2, 3), refused(3)]).unwrap();
        assert_eq!((sent.count, sent.tries, sent.refused), (3, 2, 1));
        assert!(sent.may_have_typed());
    }

    #[test]
    fn a_new_count_starts_the_tries_again() {
        let sent = tries(&[intent(1, 3), refused(2), intent(3, 4)]).unwrap();
        assert_eq!((sent.count, sent.tries, sent.refused), (4, 1, 0));
        let refused_at_the_new_count =
            tries(&[intent(1, 3), refused(2), intent(3, 4), refused(4)]).unwrap();
        assert!(!refused_at_the_new_count.may_have_typed());
    }

    #[test]
    fn a_refusal_with_no_try_before_it_counts_for_nothing() {
        assert_eq!(tries(&[refused(1)]), None);
        let sent = tries(&[intent(1, 3), refused(2), refused(3), intent(4, 3)]).unwrap();
        assert!(sent.may_have_typed());
    }

    #[test]
    fn a_send_typed_step_resolves_the_key() {
        let typed = tries(&[intent(1, 3), step(2, "send-typed forward-comment c1")]).unwrap();
        assert!(typed.typed);
        assert!(!typed.pending());
        let unknown = tries(&[intent(1, 3)]).unwrap();
        assert!(!unknown.typed);
        assert!(unknown.pending());
        assert!(!tries(&[intent(1, 3), refused(2)]).unwrap().pending());
    }

    #[test]
    fn a_new_session_has_no_sends() {
        assert!(seen_of(&[intent(1, 3), launched(2)]).sends.is_empty());
        assert!(!seen_of(&[launched(1), intent(2, 3)]).sends.is_empty());
    }

    #[test]
    fn keeps_each_key_apart_and_ignores_an_intent_with_no_count() {
        let seen = seen_of(&[
            intent(1, 3),
            step(2, "send-intent gate-failure 1 1 5"),
            step(3, "send-refused gate-failure 1 1"),
            step(4, "send-intent forward-comment c2 x"),
        ]);
        assert!(seen.sends["forward-comment c1"].may_have_typed());
        assert!(!seen.sends["gate-failure 1 1"].may_have_typed());
        assert_eq!(seen.sends["gate-failure 1 1"].count, 5);
        assert!(!seen.sends.contains_key("forward-comment c2"));
    }
}

mod the_reminder_and_the_wait_for_a_newer_run {
    use super::*;

    #[test]
    fn reads_the_ordinal_of_a_reminder_that_was_started_and_that_it_was_sent() {
        let started = seen_of(&[step(1, "result-line-reminding 3")]);
        assert_eq!(started.reminding, Some(3));
        assert!(!started.reminded);
        let sent = seen_of(&[
            step(1, "result-line-reminding 3"),
            step(2, "result-line-reminded"),
        ]);
        assert_eq!(sent.reminding, Some(3));
        assert!(sent.reminded);
    }

    #[test]
    fn waits_for_a_run_newer_than_the_reminders_or_a_forwards() {
        assert_eq!(
            seen_of(&[step(1, "result-line-reminding 3")]).waiting_after,
            Some(3)
        );
        assert_eq!(seen_of(&[step(1, "forward-wait 2")]).waiting_after, Some(2));
        assert_eq!(seen_of(&[]).waiting_after, None);
    }

    #[test]
    fn never_waits_for_an_older_run_than_before() {
        assert_eq!(
            seen_of(&[
                step(1, "forward-wait 4"),
                step(2, "result-line-reminding 2")
            ])
            .waiting_after,
            Some(4)
        );
        assert_eq!(
            seen_of(&[
                step(1, "forward-wait 2"),
                step(2, "result-line-reminding 2")
            ])
            .waiting_after,
            Some(2)
        );
    }

    #[test]
    fn does_not_read_a_forwards_wait_as_a_reminder() {
        let seen = seen_of(&[step(1, "forward-wait 1")]);
        assert_eq!(seen.reminding, None);
        assert!(!seen.reminded);
    }

    #[test]
    fn ignores_steps_whose_number_is_not_one() {
        let seen = seen_of(&[
            step(1, "result-line-reminding"),
            step(2, "result-line-reminding x"),
            step(3, "result-line-reminding 01"),
            step(4, "result-line-reminding 1 2"),
        ]);
        assert_eq!(seen.reminding, None);
        assert_eq!(seen.waiting_after, None);
    }

    #[test]
    fn starts_again_for_a_new_session_each_thread_has_one_reminder_and_its_own_run_numbers() {
        let seen = seen_of(&[
            step(1, "result-line-reminding 3"),
            step(2, "result-line-reminded"),
            line(3, "session_paused", json!({"run_ordinal": 3})),
            launched(4),
        ]);
        assert_eq!(seen.reminding, None);
        assert!(!seen.reminded);
        assert_eq!(seen.waiting_after, None);
        assert_eq!(seen.paused, None);
    }
}

mod a_stop_by_hand {
    use super::*;

    #[test]
    fn keeps_the_newest_pause_with_the_run_it_stopped() {
        assert_eq!(seen_of(&[]).paused, None);
        assert_eq!(
            seen_of(&[line(1, "session_paused", json!({"run_ordinal": 2}))]).paused,
            Some(Paused {
                run_ordinal: Some(2)
            })
        );
        assert_eq!(
            seen_of(&[
                line(1, "session_paused", json!({"run_ordinal": 2})),
                line(2, "session_paused", json!({"run_ordinal": null})),
            ])
            .paused,
            Some(Paused { run_ordinal: None })
        );
    }

    #[test]
    fn is_requested_from_the_stop_requested_line_on_whatever_follows() {
        assert!(!seen_of(&[]).stop_requested);
        let requested = line(1, "stop_requested", json!({"by": "operator"}));
        assert!(seen_of(std::slice::from_ref(&requested)).stop_requested);
        assert!(
            seen_of(&[
                requested,
                step(2, "launch-sending"),
                moved(3, "triage", "building")
            ])
            .stop_requested
        );
    }
}

mod gate_queue_hold;

mod clock_resume_and_daemon_visibility {
    use super::*;

    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

    fn building_to_pr() -> Vec<Line> {
        vec![
            line(0, "claimed", json!({})),
            moved(0, "ready", "triage"),
            moved(0, "triage", "building"),
            line(
                10 * MINUTE,
                "pr_opened",
                json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
            ),
        ]
    }

    fn ci_waiting() -> Line {
        step(12 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main"))
    }

    fn checkout() -> Line {
        line(
            12 * MINUTE,
            "gate_checkout",
            json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": ""}),
        )
    }

    fn gate_passed() -> Line {
        step(12 * MINUTE, &format!("gate-passed {HEAD} 1"))
    }

    fn interrupted(ms: u64, relaunch: bool) -> Line {
        line(
            ms,
            "session_interrupted",
            json!({"resumes": 1, "run_ordinal": 1, "branch": "fac/8-1", "relaunch": relaunch, "ended_in_pass": 0}),
        )
    }

    fn held_then(hold: Line, then: Vec<Line>) -> Seen {
        seen_of(&plus(&plus(&building_to_pr(), vec![hold]), then))
    }

    #[test]
    fn a_resume_after_the_clock_was_held_starts_it_again() {
        for hold in [ci_waiting(), checkout(), gate_passed()] {
            let seen = held_then(hold, vec![interrupted(30 * MINUTE, false)]);
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, Some(30 * MINUTE));
        }
    }

    #[test]
    fn a_relaunch_interruption_leaves_the_clock_to_the_launch_that_follows() {
        let interrupted_only = held_then(ci_waiting(), vec![interrupted(30 * MINUTE, true)]);
        assert_eq!(interrupted_only.working_since, None);
        let relaunched = held_then(
            ci_waiting(),
            vec![interrupted(30 * MINUTE, true), launched(31 * MINUTE)],
        );
        assert_eq!(relaunched.worked_ms, 12 * MINUTE);
        assert_eq!(relaunched.working_since, Some(31 * MINUTE));
    }

    #[test]
    fn a_session_launched_after_the_clock_was_held_starts_it_again() {
        for hold in [ci_waiting(), checkout(), gate_passed()] {
            let seen = held_then(hold, vec![launched(40 * MINUTE)]);
            assert_eq!(seen.worked_ms, 12 * MINUTE);
            assert_eq!(seen.working_since, Some(40 * MINUTE));
        }
    }

    #[test]
    fn a_send_that_wakes_the_session_after_the_clock_was_held_starts_it_again() {
        for send in ["gate-sending 1 1", "send-typed forward-comment c1"] {
            for hold in [ci_waiting(), checkout(), gate_passed()] {
                let seen = held_then(hold, vec![step(50 * MINUTE, send)]);
                assert_eq!(seen.worked_ms, 12 * MINUTE, "{send}");
                assert_eq!(seen.working_since, Some(50 * MINUTE), "{send}");
            }
        }
    }

    #[test]
    fn a_clock_already_running_keeps_its_start() {
        for then in [
            interrupted(5 * MINUTE, false),
            launched(5 * MINUTE),
            step(5 * MINUTE, "gate-sending 1 1"),
            step(5 * MINUTE, "send-typed forward-comment c1"),
        ] {
            let seen = seen_of(&plus(&building_to_pr(), vec![then]));
            assert_eq!(seen.worked_ms, 0);
            assert_eq!(seen.working_since, Some(0));
        }
    }

    #[test]
    fn a_run_that_is_not_working_is_not_started() {
        for then in [
            interrupted(40 * MINUTE, false),
            launched(40 * MINUTE),
            step(40 * MINUTE, "gate-sending 1 1"),
            step(40 * MINUTE, "send-typed forward-comment c1"),
        ] {
            let seen = held_then(
                ci_waiting(),
                vec![moved(20 * MINUTE, "building", "pr-open"), then],
            );
            assert_eq!(seen.working_since, None);
        }
    }

    fn wakes(ms: u64) -> [Line; 4] {
        [
            interrupted(ms, false),
            launched(ms),
            step(ms, "gate-sending 1 1"),
            step(ms, "send-typed forward-comment c1"),
        ]
    }

    #[test]
    fn a_woken_turn_read_while_the_hold_is_open_holds_the_clock_again() {
        for hold in [ci_waiting(), checkout(), gate_passed()] {
            for (k, wake) in wakes(30 * MINUTE).into_iter().enumerate() {
                let seen = held_then(
                    hold.clone(),
                    vec![
                        wake,
                        step(32 * MINUTE, "turn-read 5"),
                        step(90 * MINUTE, &format!("gate-passed {HEAD} 2")),
                    ],
                );
                assert_eq!(seen.worked_ms, 14 * MINUTE, "wake {k}");
                assert_eq!(seen.working_since, None, "wake {k}");
            }
        }
    }

    #[test]
    fn a_turn_read_once_the_hold_ended_leaves_the_clock_running() {
        let sent_back = line(
            31 * MINUTE,
            "gate_sent_back",
            json!({"attempt": 1, "run_ordinal": 1}),
        );
        let seen = held_then(
            ci_waiting(),
            vec![
                step(30 * MINUTE, "send-typed forward-comment c1"),
                sent_back,
                step(32 * MINUTE, "turn-read 5"),
            ],
        );
        assert_eq!(seen.worked_ms, 13 * MINUTE);
        assert_eq!(seen.working_since, Some(31 * MINUTE));
    }

    #[test]
    fn a_turn_read_with_no_wake_leaves_the_clock_as_it_was() {
        let running = seen_of(&plus(
            &building_to_pr(),
            vec![step(11 * MINUTE, "turn-read 5")],
        ));
        assert_eq!(running.working_since, Some(0));
        let held = held_then(ci_waiting(), vec![step(20 * MINUTE, "turn-read 5")]);
        assert_eq!(held.worked_ms, 12 * MINUTE);
        assert_eq!(held.working_since, None);
    }

    fn reminded(ms: u64, n: u64) -> Vec<Line> {
        vec![
            step(ms, &format!("result-line-reminding {n}")),
            step(ms, &format!("send-typed result-line-reminder {n}")),
            step(ms, &format!("turn-read {n}")),
            step(ms, "result-line-reminded"),
        ]
    }

    #[test]
    fn the_turn_read_of_a_reminded_turn_leaves_a_woken_clock_running_for_the_answer() {
        for hold in [ci_waiting(), checkout(), gate_passed()] {
            for (k, wake) in wakes(30 * MINUTE).into_iter().enumerate() {
                let reminded_only = held_then(
                    hold.clone(),
                    plus(std::slice::from_ref(&wake), reminded(33 * MINUTE, 5)),
                );
                assert_eq!(reminded_only.worked_ms, 12 * MINUTE, "wake {k}");
                assert_eq!(reminded_only.working_since, Some(30 * MINUTE), "wake {k}");
                let answered = held_then(
                    hold.clone(),
                    plus(
                        &plus(&[wake], reminded(33 * MINUTE, 5)),
                        vec![step(40 * MINUTE, "turn-read 6")],
                    ),
                );
                assert_eq!(answered.worked_ms, 22 * MINUTE, "wake {k}");
                assert_eq!(answered.working_since, None, "wake {k}");
            }
        }
    }

    #[test]
    fn a_reminder_that_wakes_a_held_clock_keeps_it_running_for_the_answer() {
        let seen = held_then(ci_waiting(), reminded(30 * MINUTE, 5));
        assert_eq!(seen.worked_ms, 12 * MINUTE);
        assert_eq!(seen.working_since, Some(30 * MINUTE));
    }
}

mod the_time_worked;

mod forwarded_comments_and_body_edits {
    use super::*;

    #[test]
    fn keeps_the_id_of_every_comment_forwarded_line() {
        assert!(seen_of(&[]).forwarded.is_empty());
        let seen = seen_of(&[
            line(1, "comment_forwarded", json!({"comment_id": "102"})),
            line(2, "comment_forwarded", json!({"comment_id": "101"})),
            line(3, "comment_forwarded", json!({"comment_id": "102"})),
        ]);
        assert_eq!(
            seen.forwarded.into_iter().collect::<Vec<_>>(),
            ["101", "102"]
        );
    }

    #[test]
    fn keeps_the_time_of_every_body_edit_forwarded_step_whatever_follows_the_space() {
        let seen = seen_of(&[
            step(1, "body-edit-forwarded 2026-10-04T10:15:00Z"),
            step(2, "body-edit-forwarded x"),
        ]);
        assert_eq!(
            seen.body_edits.into_iter().collect::<Vec<_>>(),
            ["2026-10-04T10:15:00Z", "x"]
        );
    }

    #[test]
    fn keeps_the_time_of_every_body_edit_dropped_step_with_the_forwarded_ones() {
        let seen = seen_of(&[
            step(1, "body-edit-forwarded A"),
            step(2, "body-edit-dropped B"),
            step(3, "body-edit-droppedC"),
        ]);
        assert_eq!(seen.body_edits.into_iter().collect::<Vec<_>>(), ["A", "B"]);
    }

    #[test]
    fn does_not_count_a_step_that_only_looks_like_a_forwarded_edit() {
        let seen = seen_of(&[
            step(1, "body-edit-forwarded2026-10-04T10:15:00Z"),
            step(2, "body-edit-forward 2026-10-04T10:15:00Z"),
            step(3, "Body-edit-forwarded 2026-10-04T10:15:00Z"),
            step(4, "xbody-edit-forwarded 2026-10-04T10:15:00Z"),
        ]);
        assert!(seen.body_edits.is_empty());
    }

    #[test]
    fn keeps_the_id_of_every_comment_dropped_step() {
        assert!(seen_of(&[]).dropped.is_empty());
        let seen = seen_of(&[
            step(1, "comment-dropped 8"),
            step(2, "comment-dropped IC_kwDO1"),
            step(3, "comment-dropped 8"),
        ]);
        assert_eq!(
            seen.dropped.into_iter().collect::<Vec<_>>(),
            ["8", "IC_kwDO1"]
        );
    }

    #[test]
    fn a_comment_dropped_id_is_one_plain_token() {
        let texts = [
            "comment-dropped ",
            "comment-dropped a b",
            "comment-dropped a\tb",
            "comment-dropped a\u{7}b",
            "comment-dropped a\n",
            "comment-dropped7",
        ];
        let lines: Vec<Line> = (1..).zip(texts).map(|(i, t)| step(i, t)).collect();
        assert!(seen_of(&lines).dropped.is_empty());
    }
}

mod the_last_wait_marker {
    use super::*;

    fn sent_back(ms: u64, ordinal: u32) -> Line {
        line(
            ms,
            "gate_sent_back",
            json!({"attempt": 1, "run_ordinal": ordinal}),
        )
    }

    fn command(ms: u64) -> Line {
        line(
            ms,
            "gate_command",
            json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
        )
    }

    #[test]
    fn is_none_before_any_marker() {
        assert_eq!(seen_of(&[launched(1)]).last_wait, None);
    }

    #[test]
    fn is_the_ordinal_of_a_forward_wait_a_reminder_or_a_send_back_whichever_is_the_newest() {
        assert_eq!(seen_of(&[step(1, "forward-wait 3")]).last_wait, Some(3));
        assert_eq!(
            seen_of(&[step(1, "result-line-reminding 2")]).last_wait,
            Some(2)
        );
        assert_eq!(seen_of(&[sent_back(1, 4)]).last_wait, Some(4));
        assert_eq!(
            seen_of(&[step(1, "forward-wait 1"), sent_back(2, 2)]).last_wait,
            Some(2)
        );
    }

    #[test]
    fn never_goes_down_when_a_marker_for_an_older_run_is_written_later() {
        let seen = seen_of(&[step(1, "forward-wait 3"), sent_back(2, 2)]);
        assert_eq!(seen.last_wait, Some(3));
        assert_eq!(seen.waiting_after, Some(3));
    }

    #[test]
    fn is_kept_after_a_gate_command_drops_a_send_backs_marker() {
        let seen = seen_of(&[sent_back(1, 2), command(2)]);
        assert_eq!(seen.waiting_after, None);
        assert_eq!(seen.last_wait, Some(2));
    }

    #[test]
    fn starts_again_with_a_new_session() {
        let seen = seen_of(&[step(1, "forward-wait 5"), launched(2)]);
        assert_eq!(seen.last_wait, None);
        assert_eq!(seen.waiting_after, None);
    }

    #[test]
    fn ignores_a_step_that_only_looks_like_a_wait_marker() {
        for bad in [
            "forward-wait 007",
            "forward-wait -1",
            "forward-wait 1 ",
            "forward-wait x",
        ] {
            let seen = seen_of(&[step(1, bad)]);
            assert_eq!(seen.last_wait, None, "{bad}");
            assert_eq!(seen.waiting_after, None, "{bad}");
        }
    }
}

mod an_interruption {
    use super::*;

    fn interrupted_with(ms: u64, over: Value) -> Line {
        let mut data = json!({
            "resumes": 1,
            "relaunch": false,
            "run_ordinal": 2,
            "branch": "t3code/abc",
            "t3_error": null,
            "ended_in_pass": 2,
        });
        for (key, value) in over.as_object().unwrap() {
            data[key] = value.clone();
        }
        line(ms, "session_interrupted", data)
    }

    fn interrupted(ms: u64) -> Line {
        interrupted_with(ms, json!({}))
    }

    #[test]
    fn is_none_before_the_first_line() {
        let seen = seen_of(&[launched(1)]);
        assert_eq!(seen.interruption, None);
        assert_eq!(seen.last_branch.as_deref(), Some("t3code/abc"));
    }

    #[test]
    fn keeps_the_newest_line_owed_its_send_until_the_matching_step() {
        let owed = seen_of(&[launched(1), interrupted(2)]);
        assert_eq!(
            owed.interruption,
            Some(Interruption {
                resumes: 1,
                relaunch: false,
                run_ordinal: Some(2),
                branch: Some("t3code/abc".into()),
                sent: false,
                rate_limited: false,
                model: None,
            })
        );
        let sent = seen_of(&[launched(1), interrupted(2), step(3, "interruption-sent 1")]);
        assert!(sent.interruption.unwrap().sent);
        let other = seen_of(&[launched(1), interrupted(2), step(3, "interruption-sent 2")]);
        assert!(!other.interruption.unwrap().sent);
    }

    #[test]
    fn is_a_wait_marker_for_the_run_that_ended_as_a_forwards_is() {
        let seen = seen_of(&[launched(1), interrupted(2)]);
        assert_eq!(seen.waiting_after, Some(2));
        assert_eq!(seen.last_wait, Some(2));
        let relaunch = seen_of(&[
            launched(1),
            interrupted_with(2, json!({"relaunch": true, "run_ordinal": null})),
        ]);
        assert_eq!(relaunch.waiting_after, None);
        assert!(relaunch.interruption.unwrap().relaunch);
    }

    #[test]
    fn names_the_newest_branch_a_launch_or_an_interruption_line_carries() {
        let seen = seen_of(&[
            launched(1),
            interrupted_with(2, json!({"branch": "t3code/def"})),
            interrupted_with(3, json!({"branch": null})),
        ]);
        assert_eq!(seen.last_branch.as_deref(), Some("t3code/def"));
        assert_eq!(seen.interruption.unwrap().branch, None);
    }

    #[test]
    fn carries_a_relaunchs_branch_and_count_which_the_next_attempt_reads() {
        let seen = seen_of(&[
            launched(1),
            interrupted_with(
                2,
                json!({"resumes": 2, "relaunch": true, "run_ordinal": null, "branch": "t3code/def"}),
            ),
        ]);
        assert_eq!(
            seen.interruption,
            Some(Interruption {
                resumes: 2,
                relaunch: true,
                run_ordinal: None,
                branch: Some("t3code/def".into()),
                sent: false,
                rate_limited: false,
                model: None,
            })
        );
        let odd = seen_of(&[
            launched(1),
            interrupted_with(2, json!({"relaunch": true, "run_ordinal": null})),
            interrupted_with(
                3,
                json!({"resumes": "two", "relaunch": true, "run_ordinal": null, "branch": "t3code/x"}),
            ),
        ]);
        let kept = odd.interruption.unwrap();
        assert_eq!(kept.resumes, 1);
        assert_eq!(kept.branch.as_deref(), Some("t3code/abc"));
        assert_eq!(odd.last_branch.as_deref(), Some("t3code/abc"));
    }

    #[test]
    fn owes_nothing_to_a_new_session_its_thread_has_its_own_runs() {
        let seen = seen_of(&[launched(1), interrupted(2), launched(3)]);
        assert!(seen.interruption.unwrap().sent);
        assert_eq!(seen.waiting_after, None);
    }
}

mod the_approval {
    use super::*;

    fn approved(ms: u64, actor: Option<&str>) -> Line {
        let mut cause = json!({"step": "start", "reason": "approved"});
        if let Some(actor) = actor {
            cause["actor"] = json!(actor);
        }
        with_cause(step(ms, "approved 2026-10-04T10:00:00Z"), cause)
    }

    #[test]
    fn names_the_moment_and_the_instructor_on_the_first_approved_step() {
        let seen = seen_of(&[approved(1, Some("tomkaczocha")), approved(2, Some("other"))]);
        assert_eq!(seen.approved_at.as_deref(), Some("2026-10-04T10:00:00Z"));
        assert_eq!(seen.approved_by.as_deref(), Some("tomkaczocha"));
    }

    #[test]
    fn names_no_instructor_when_the_cause_has_none_or_has_an_empty_one() {
        assert_eq!(seen_of(&[approved(1, None)]).approved_by, None);
        assert_eq!(seen_of(&[approved(1, Some(""))]).approved_by, None);
        assert_eq!(seen_of(&[]).approved_by, None);
    }
}

mod the_build_workspace {
    use foundry_proto::ids::WorkspaceId;

    use super::*;
    use crate::factory::ledger::events::ResumedFrom;
    use crate::factory::runs::testing::{Rig, run_id, workspace_record};
    use crate::factory::worker::StoreView;

    const OLD_WS: &str = "00000000-0000-0000-0000-000000000a11";
    const NEW_WS: &str = "00000000-0000-0000-0000-000000000a22";

    fn resumed_launch(worktree: &str) -> Line {
        line(
            3,
            "session_launched",
            json!({
                "thread_id": "thread-2",
                "worktree": worktree,
                "branch": "fac/8-1",
                "model_instance": null,
                "model": null,
                "resumed_from": {"run": "rawphp__softfac__8__1", "branch": "fac/8-1"},
            }),
        )
    }

    fn in_place() -> Vec<Line> {
        vec![line(1, "claimed", json!({})), resumed_launch(OLD_WS)]
    }

    fn branch_resume() -> Vec<Line> {
        vec![
            line(1, "claimed", json!({})),
            step(2, "workspace-requested fac/8-2"),
            step(2, &format!("workspace-created {NEW_WS}")),
            resumed_launch(NEW_WS),
        ]
    }

    fn rig_holding(names: &[(&str, u128)]) -> Rig {
        let mut rig = Rig::new();
        let mut view = StoreView::builder().online(rig.machine);
        for (name, id) in names {
            view = view.workspace(workspace_record(
                rig.machine,
                WorkspaceId(uuid::Uuid::from_u128(*id)),
                name,
            ));
        }
        rig.view = view.build();
        rig
    }

    fn launch_event(worktree: &str) -> Event {
        Event::SessionLaunched {
            thread_id: "thread-2".into(),
            worktree: Some(worktree.into()),
            branch: Some("fac/8-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: Some(ResumedFrom {
                run: run_id(1).to_string(),
                branch: "fac/8-1".into(),
            }),
            base: None,
            title: None,
        }
    }

    #[test]
    fn a_run_resumed_in_place_keeps_the_workspace_its_launch_names() {
        let seen = seen_of(&in_place());
        assert_eq!(
            kept_workspace(&run_id(2), &seen),
            Some(WorkspaceId(uuid::Uuid::from_u128(0xa11)))
        );
    }

    #[test]
    fn a_plain_run_keeps_none() {
        let seen = seen_of(&[line(1, "claimed", json!({})), launched(2)]);
        assert_eq!(kept_workspace(&run_id(2), &seen), None);
    }

    #[test]
    fn a_branch_resume_keeps_none() {
        let seen = seen_of(&branch_resume());
        assert_eq!(kept_workspace(&run_id(2), &seen), None);
    }

    #[test]
    fn live_workspaces_finds_n_workspace_for_n_plus_one() {
        let rig = rig_holding(&[("fac/8-1", 0xa11)]);
        let run = run_id(2);
        rig.write(&run, launch_event(OLD_WS));
        let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
        let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
        assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa11))]);
    }

    #[test]
    fn live_workspaces_finds_the_resume_workspace_n_was_stuck_in() {
        let rig = rig_holding(&[("fac/8-1-r1", 0xa11)]);
        let run = run_id(2);
        rig.write(&run, launch_event(OLD_WS));
        let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
        let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
        assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa11))]);
    }

    #[test]
    fn live_workspaces_finds_the_first_workspace_after_a_second_resume_in_a_row() {
        let rig = rig_holding(&[("fac/8-1", 0xa11)]);
        let run = run_id(3);
        let Event::SessionLaunched {
            thread_id,
            worktree,
            branch,
            ..
        } = launch_event(OLD_WS)
        else {
            unreachable!()
        };
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id,
                worktree,
                branch,
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: Some(ResumedFrom {
                    run: run_id(2).to_string(),
                    branch: "fac/8-1".into(),
                }),
                base: None,
                title: None,
            },
        );
        let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
        let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
        assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa11))]);
    }

    #[test]
    fn live_workspaces_of_a_branch_resume_hold_its_own_and_not_the_older_ones() {
        let rig = rig_holding(&[("fac/8-1", 0xa11), ("fac/8-2", 0xa22)]);
        let run = run_id(2);
        rig.step(&run, "workspace-requested fac/8-2");
        rig.step(&run, &format!("workspace-created {NEW_WS}"));
        rig.write(&run, launch_event(NEW_WS));
        let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
        let ids: Vec<WorkspaceId> = live.iter().map(|live| live.id).collect();
        assert_eq!(ids, [WorkspaceId(uuid::Uuid::from_u128(0xa22))]);
    }
}
mod the_branch_a_launch_resumed_from {
    use super::*;

    fn the_run() -> RunId {
        RunId::new("rawphp/softfac", 10, 2).unwrap()
    }

    fn resumed_launch(ms: u64, run: &str, branch: &str) -> Line {
        line(
            ms,
            "session_launched",
            json!({
                "thread_id": "thread-2",
                "worktree": "/t3/wt2",
                "branch": "t3code/own",
                "model_instance": null,
                "model": null,
                "resumed_from": {"run": run, "branch": branch},
            }),
        )
    }

    #[test]
    fn is_none_for_a_plain_launch() {
        let seen = seen_of(&[launched(1)]);
        assert_eq!(seen.resumed_from, None);
        assert_eq!(seen.resumed_from_run, None);
        assert_eq!(regate_branch(&seen, &the_run()), None);
    }

    #[test]
    fn names_the_run_and_the_branch_of_the_launch_lines_resumed_from() {
        let seen = seen_of(&[resumed_launch(1, "rawphp__softfac__10__1", "t3code/old")]);
        assert_eq!(seen.resumed_from.as_deref(), Some("t3code/old"));
        assert_eq!(
            seen.resumed_from_run.as_deref(),
            Some("rawphp__softfac__10__1")
        );
        assert_eq!(seen.last_branch.as_deref(), Some("t3code/own"));
    }

    #[test]
    fn is_the_pull_requests_branch_only_for_a_re_gate_session_which_resumed_from_the_run_itself() {
        let regate = seen_of(&[resumed_launch(1, "rawphp__softfac__10__2", "feat/pr-12")]);
        assert_eq!(regate_branch(&regate, &the_run()), Some("feat/pr-12"));
        let resumed = seen_of(&[resumed_launch(1, "rawphp__softfac__10__1", "t3code/old")]);
        assert_eq!(regate_branch(&resumed, &the_run()), None);
    }

    #[test]
    fn is_the_newest_launch_lines() {
        let seen = seen_of(&[
            resumed_launch(1, "rawphp__softfac__10__2", "feat/pr-12"),
            launched(2),
        ]);
        assert_eq!(seen.resumed_from, None);
        assert_eq!(seen.resumed_from_run, None);
        assert_eq!(regate_branch(&seen, &the_run()), None);
    }
}

mod the_launch_sending_step_of_a_resume {
    use super::*;

    #[test]
    fn reads_the_branch_of_a_resume_from_an_earlier_runs_branch_with_no_pull_request() {
        let seen = seen_of(&[step(1, "launch-sending resumed-from t3code/abc")]);
        assert!(seen.launch_sent);
        assert_eq!(seen.launch_resumed_from.as_deref(), Some("t3code/abc"));
        assert_eq!(seen.launch_resumed_pr, None);
    }

    #[test]
    fn reads_the_pull_request_of_a_resume_onto_an_open_pull_request_from_the_step_before() {
        let seen = seen_of(&[
            step(
                1,
                "launch-pull-request t3code/abc https://github.com/rawphp/softfac/pull/12",
            ),
            step(2, "launch-sending resumed-from t3code/abc"),
        ]);
        assert_eq!(seen.launch_resumed_from.as_deref(), Some("t3code/abc"));
        assert_eq!(
            seen.launch_resumed_pr.as_deref(),
            Some("https://github.com/rawphp/softfac/pull/12")
        );
    }

    #[test]
    fn takes_no_pull_request_decided_for_another_branch_or_with_no_launch_sending_step_after_it() {
        let other = seen_of(&[
            step(
                1,
                "launch-pull-request t3code/abc https://github.com/rawphp/softfac/pull/12",
            ),
            step(2, "launch-sending resumed-from t3code/def"),
        ]);
        assert_eq!(other.launch_resumed_from.as_deref(), Some("t3code/def"));
        assert_eq!(other.launch_resumed_pr, None);
        let unsent = seen_of(&[step(
            1,
            "launch-pull-request t3code/abc https://github.com/rawphp/softfac/pull/12",
        )]);
        assert!(!unsent.launch_sent);
        assert_eq!(unsent.launch_resumed_pr, None);
    }

    #[test]
    fn is_none_for_a_plain_launch() {
        let seen = seen_of(&[step(1, "launch-sending")]);
        assert!(seen.launch_sent);
        assert_eq!(seen.launch_resumed_from, None);
        assert_eq!(seen.launch_resumed_pr, None);
    }
}

mod the_workspace_a_launch_asks_for {
    use super::*;

    fn rounds_of(steps: &[&str]) -> Vec<(String, Option<String>)> {
        let lines: Vec<Line> = steps
            .iter()
            .enumerate()
            .map(|(i, text)| step(i as u64 + 1, text))
            .collect();
        seen_of(&lines)
            .round_workspaces
            .into_iter()
            .map(|round| (round.workspace, round.machine))
            .collect()
    }

    #[test]
    fn reads_a_round_workspace_with_the_machine_the_round_named_before_it() {
        assert_eq!(
            rounds_of(&["resume-machine 1 A", "resume-workspace 1 w"]),
            vec![("w".to_owned(), Some("A".to_owned()))]
        );
    }

    #[test]
    fn keeps_the_machines_of_resume_and_feedback_rounds_apart() {
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 A",
                "feedback-machine 1 B",
                "resume-workspace 1 w"
            ]),
            vec![("w".to_owned(), Some("A".to_owned()))]
        );
    }

    #[test]
    fn forgets_the_workspace_and_the_machine_of_a_round_that_gave_its_machine_up() {
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 M2",
                "resume-workspace 1 W2",
                "resume-machine-given-up 1 M2",
                "resume-machine 1 M3",
                "resume-workspace 1 W3",
            ]),
            vec![("W3".to_owned(), Some("M3".to_owned()))]
        );
        assert_eq!(
            rounds_of(&[
                "feedback-machine 2 M2",
                "feedback-workspace 2 W2",
                "resume-workspace 1 W1",
                "feedback-machine-given-up 2 M2",
            ]),
            vec![("W1".to_owned(), None)]
        );
    }

    #[test]
    fn a_given_up_step_drops_only_the_round_of_its_own_kind_and_count() {
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 A",
                "resume-workspace 1 W1",
                "feedback-machine 1 B",
                "feedback-workspace 1 F1",
                "feedback-machine-given-up 1 B",
            ]),
            vec![("W1".to_owned(), Some("A".to_owned()))]
        );
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 A",
                "resume-workspace 1 W1",
                "resume-machine 2 B",
                "resume-workspace 2 W2",
                "resume-machine-given-up 2 B",
            ]),
            vec![("W1".to_owned(), Some("A".to_owned()))]
        );
    }

    #[test]
    fn a_workspace_made_after_its_machine_was_given_up_names_no_machine() {
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 M2",
                "resume-machine-given-up 1 M2",
                "resume-workspace 1 W3",
            ]),
            vec![("W3".to_owned(), None)]
        );
    }

    #[test]
    fn reads_the_round_workspaces_in_ledger_order_whatever_their_kind() {
        assert_eq!(
            rounds_of(&[
                "feedback-machine 1 B",
                "feedback-workspace 1 F1",
                "resume-machine 1 A",
                "resume-workspace 1 W1",
            ]),
            vec![
                ("F1".to_owned(), Some("B".to_owned())),
                ("W1".to_owned(), Some("A".to_owned())),
            ]
        );
    }

    #[test]
    fn a_new_machine_step_of_a_round_drops_the_workspace_the_round_made_before_it() {
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 A",
                "resume-workspace 1 W1",
                "resume-machine 1 B",
            ]),
            vec![]
        );
        assert_eq!(
            rounds_of(&[
                "feedback-machine 1 A",
                "feedback-workspace 1 W1",
                "feedback-machine 1 B",
                "feedback-workspace 1 W2",
            ]),
            vec![("W2".to_owned(), Some("B".to_owned()))]
        );
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 A",
                "resume-workspace 1 W1",
                "resume-machine 2 B",
                "resume-workspace 2 W2",
            ]),
            vec![
                ("W1".to_owned(), Some("A".to_owned())),
                ("W2".to_owned(), Some("B".to_owned())),
            ],
            "a machine step of another round keeps this round's workspace"
        );
    }

    #[test]
    fn a_rounds_newer_workspace_step_takes_the_place_of_its_older_one() {
        assert_eq!(
            rounds_of(&[
                "resume-machine 1 A",
                "resume-workspace 1 W1",
                "feedback-machine 1 B",
                "feedback-workspace 1 F1",
                "resume-workspace 1 W2",
            ]),
            vec![
                ("F1".to_owned(), Some("B".to_owned())),
                ("W2".to_owned(), Some("A".to_owned())),
            ]
        );
    }

    #[test]
    fn does_not_read_a_round_workspace_of_a_count_that_is_not_canonical() {
        assert_eq!(rounds_of(&["resume-workspace 01 x"]), vec![]);
    }

    #[test]
    fn reads_the_machine_of_the_first_claimed_line() {
        let seen = seen_of(&[
            line(
                1,
                "claimed",
                json!({"machine": "6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b", "github_user": "rawphp"}),
            ),
            line(
                2,
                "claimed",
                json!({"machine": "other", "github_user": "x"}),
            ),
        ]);
        assert_eq!(
            seen.machine.as_deref(),
            Some("6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b")
        );
    }

    #[test]
    fn reads_the_request_and_the_answer_and_forgets_an_answer_to_an_older_request() {
        let asked = seen_of(&[step(1, "workspace-requested fac/8-1")]);
        assert_eq!(asked.workspace_requested.as_deref(), Some("fac/8-1"));
        assert_eq!(asked.workspace, None);
        let answered = seen_of(&[
            step(1, "workspace-requested fac/8-1"),
            step(2, "workspace-created 3a1b"),
        ]);
        assert_eq!(answered.workspace.as_deref(), Some("3a1b"));
        let asked_again = seen_of(&[
            step(1, "workspace-requested fac/8-1"),
            step(2, "workspace-created 3a1b"),
            step(3, "workspace-requested fac/8-1-r1"),
        ]);
        assert_eq!(
            asked_again.workspace_requested.as_deref(),
            Some("fac/8-1-r1")
        );
        assert_eq!(asked_again.workspace, None);
    }

    #[test]
    fn a_resume_decided_before_the_workspace_is_asked_for_is_no_launch_sent() {
        let seen = seen_of(&[
            step(
                1,
                "launch-pull-request fac/8-1 https://github.com/rawphp/softfac/pull/12",
            ),
            step(2, "launch-resuming fac/8-1"),
        ]);
        assert!(!seen.launch_sent);
        assert_eq!(seen.launch_resumed_from.as_deref(), Some("fac/8-1"));
        assert_eq!(
            seen.launch_resumed_pr.as_deref(),
            Some("https://github.com/rawphp/softfac/pull/12")
        );
    }

    #[test]
    fn the_launch_sending_step_of_the_same_branch_keeps_the_pull_request_decided_before() {
        let seen = seen_of(&[
            step(
                1,
                "launch-pull-request fac/8-1 https://github.com/rawphp/softfac/pull/12",
            ),
            step(2, "launch-resuming fac/8-1"),
            step(3, "workspace-requested fac/8-2"),
            step(4, "launch-sending resumed-from fac/8-1"),
        ]);
        assert!(seen.launch_sent);
        assert_eq!(
            seen.launch_resumed_pr.as_deref(),
            Some("https://github.com/rawphp/softfac/pull/12")
        );
    }
}

mod a_cancelled_forward_wait {
    use super::*;

    fn sent_back(ms: u64, ordinal: u32) -> Line {
        line(
            ms,
            "gate_sent_back",
            json!({"attempt": 1, "run_ordinal": ordinal}),
        )
    }

    #[test]
    fn a_forward_wait_no_send_follows_is_idle() {
        assert_eq!(
            seen_of(&[step(1, "forward-wait 2")]).idle_forward_wait,
            Some(2)
        );
        assert_eq!(
            seen_of(&[
                step(1, "forward-wait 2"),
                line(2, "comment_forwarded", json!({"comment_id": "5"}))
            ])
            .idle_forward_wait,
            None
        );
        assert_eq!(
            seen_of(&[step(1, "forward-wait 2"), step(2, "body-edit-forwarded x")])
                .idle_forward_wait,
            None
        );
        assert_eq!(
            seen_of(&[step(1, "forward-wait 2"), step(2, "comment-dropped 7")]).idle_forward_wait,
            Some(2)
        );
    }

    #[test]
    fn a_cancel_for_the_idle_marker_clears_the_wait_and_restores_the_last_wait() {
        let seen = seen_of(&[
            step(1, "forward-wait 2"),
            step(2, "forward-wait-cancelled 2"),
        ]);
        assert_eq!(seen.waiting_after, None);
        assert_eq!(seen.last_wait, None);
        assert_eq!(seen.idle_forward_wait, None);

        let after = seen_of(&[
            sent_back(1, 1),
            step(2, "forward-wait 2"),
            step(3, "forward-wait-cancelled 2"),
        ]);
        assert_eq!(after.waiting_after, None);
        assert_eq!(after.last_wait, Some(1));
    }

    #[test]
    fn a_cancel_does_not_undo_a_marker_a_send_used() {
        let seen = seen_of(&[
            step(1, "forward-wait 2"),
            line(2, "comment_forwarded", json!({"comment_id": "5"})),
            step(3, "forward-wait-cancelled 2"),
        ]);
        assert_eq!(seen.waiting_after, Some(2));
        assert_eq!(seen.last_wait, Some(2));
    }

    #[test]
    fn a_cancel_for_another_ordinal_or_one_that_only_looks_like_one_changes_nothing() {
        let other = seen_of(&[
            step(1, "forward-wait 2"),
            step(2, "forward-wait-cancelled 3"),
        ]);
        assert_eq!(other.waiting_after, Some(2));
        for bad in [
            "forward-wait-cancelled 02",
            "forward-wait-cancelled x",
            "forward-wait-cancelled 2 ",
        ] {
            let seen = seen_of(&[step(1, "forward-wait 2"), step(2, bad)]);
            assert_eq!(seen.waiting_after, Some(2), "{bad}");
            assert_eq!(seen.last_wait, Some(2), "{bad}");
        }
    }

    #[test]
    fn an_idle_marker_is_proven_refused_only_when_every_send_under_it_has_a_refused_line() {
        fn sending(text: &str, command: Option<&str>) -> Line {
            let mut line = step(1, text);
            line.cause = command
                .map(|command| json!({"step": "forward", "reason": "seed", "command": command}));
            line
        }
        const A: &str = "softfac:rawphp/softfac#10:comment:7";
        const B: &str = "softfac:rawphp/softfac#10:body:x";
        let proven = |lines: Vec<Line>| seen_of(&lines).refused_forward_wait;
        assert_eq!(proven(vec![sending("forward-wait 2", Some(A))]), None);
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(A))
            ]),
            Some(2)
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(B)),
                sending("body-edit-refused x", Some(B))
            ]),
            Some(2)
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(A)),
                sending("forward-wait 2", Some(B)),
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(A)),
                sending("forward-wait 2", Some(B)),
                sending("body-edit-refused x", Some(B)),
            ]),
            Some(2)
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("forward-wait 2", Some(B)),
                sending("body-edit-refused x", Some(B)),
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(A)),
            ]),
            Some(2)
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(B))
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", None),
                sending("comment-refused 7", Some(A))
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", None),
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(A)),
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", None)
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-dropped 7", Some(A))
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                line(2, "comment_forwarded", json!({"comment_id": "5"})),
                sending("comment-refused 7", Some(A)),
            ]),
            None
        );
        assert_eq!(
            proven(vec![
                sending("forward-wait 2", Some(A)),
                sending("comment-refused 7", Some(A)),
                step(3, "forward-wait-cancelled 2"),
            ]),
            None
        );
        assert_eq!(proven(vec![sending("comment-refused 7", Some(A))]), None);
    }

    #[test]
    fn a_cancel_after_markers_written_again_restores_the_wait_from_before_the_first() {
        let seen = seen_of(&[
            sent_back(1, 1),
            step(2, "forward-wait 2"),
            step(3, "comment-refused 7"),
            step(4, "forward-wait 2"),
            step(5, "body-edit-refused x"),
            step(6, "forward-wait-cancelled 2"),
        ]);
        assert_eq!(seen.waiting_after, None);
        assert_eq!(seen.last_wait, Some(1));
        assert_eq!(seen.idle_forward_wait, None);
    }

    #[test]
    fn a_new_session_forgets_an_idle_marker() {
        let seen = seen_of(&[step(1, "forward-wait 2"), launched(2)]);
        assert_eq!(seen.idle_forward_wait, None);
    }
}

mod the_checks_read {
    use super::*;

    const SHA: &str = "0123456789ABCDEF0123456789abcdef01234567";

    fn checks_read(ms: u64, checks: &[(&str, &str)]) -> Line {
        let checks: Vec<Value> = checks
            .iter()
            .map(|(name, state)| json!({"name": name, "state": state}))
            .collect();
        line(ms, "checks_read", json!({"sha": SHA, "checks": checks}))
    }

    fn failed_check(name: &str) -> CheckStatus {
        CheckStatus {
            name: name.into(),
            state: CheckState::Failed,
            conclusion: String::new(),
            url: None,
        }
    }

    #[test]
    fn checks_passed_is_the_newest_all_passed_checks_reads_lower_case_sha_and_null_for_any_other_read()
     {
        let mixed = checks_read(1, &[("gate", "passed"), ("lint", "failed")]);
        let all_passed = checks_read(2, &[("gate", "passed"), ("lint", "passed")]);
        let later_mixed = checks_read(3, &[("gate", "passed"), ("lint", "pending")]);
        assert_eq!(seen_of(std::slice::from_ref(&mixed)).checks_passed, None);
        assert_eq!(
            seen_of(&[mixed.clone(), all_passed.clone()]).checks_passed,
            Some(SHA.to_lowercase())
        );
        assert_eq!(
            seen_of(&[mixed, all_passed.clone(), later_mixed]).checks_passed,
            None
        );
        assert_eq!(
            seen_of(&[all_passed, checks_read(4, &[])]).checks_passed,
            None
        );
    }

    #[test]
    fn a_pass_recorded_after_a_read_clears_it_the_new_passs_checks_are_read_afresh() {
        let all_passed = checks_read(1, &[("gate", "passed")]);
        let failed = checks_read(1, &[("gate", "failed")]);
        let passed_again = step(2, &format!("gate-passed {} 2", SHA.to_lowercase()));
        assert_eq!(
            seen_of(&[all_passed, passed_again.clone()]).checks_passed,
            None
        );
        assert_eq!(seen_of(&[failed, passed_again]).checks_failed, None);
    }

    #[test]
    fn checks_failed_names_the_failed_checks_of_the_newest_failing_read_and_a_later_read_keeps_it()
    {
        let failing = checks_read(
            1,
            &[("gate", "failed"), ("lint", "pending"), ("docs", "failed")],
        );
        let want = ChecksFailed {
            sha: SHA.to_lowercase(),
            attempt: None,
            failed: vec![failed_check("gate"), failed_check("docs")],
        };
        assert_eq!(
            seen_of(std::slice::from_ref(&failing)).checks_failed,
            Some(want.clone())
        );
        let later_passed = checks_read(
            2,
            &[("gate", "passed"), ("lint", "passed"), ("docs", "passed")],
        );
        assert_eq!(seen_of(&[failing, later_passed]).checks_failed, Some(want));
        assert_eq!(
            seen_of(&[checks_read(1, &[("gate", "pending")])]).checks_failed,
            None
        );
    }

    #[test]
    fn checks_timed_out_is_the_read_the_wait_running_out_wrote_and_no_other_unfinished_read() {
        let pending = [("gate", "passed"), ("lint", "pending")];
        let timed_out = |checks: &[(&str, &str)]| {
            with_cause(
                checks_read(1, checks),
                json!({"step": "gate", "reason": "checks-timed-out", "attempt": 1}),
            )
        };
        assert_eq!(
            seen_of(&[timed_out(&pending)]).checks_timed_out,
            Some(ChecksTimedOut {
                sha: SHA.to_lowercase(),
                attempt: Some(1),
                missing: false
            })
        );
        assert_eq!(
            seen_of(&[timed_out(&[("gate", "missing")])]).checks_timed_out,
            Some(ChecksTimedOut {
                sha: SHA.to_lowercase(),
                attempt: Some(1),
                missing: true
            })
        );
        assert_eq!(seen_of(&[checks_read(1, &pending)]).checks_timed_out, None);
        let recorded = with_cause(
            checks_read(1, &pending),
            json!({"step": "gate", "reason": "progress"}),
        );
        assert_eq!(seen_of(&[recorded]).checks_timed_out, None);
    }

    #[test]
    fn a_decision_is_kept_for_the_attempt_its_cause_names_and_a_passed_read_keeps_its_details() {
        let cause = |reason: &str, attempt: u32| json!({"step": "gate", "reason": reason, "attempt": attempt});
        let failed = with_cause(
            checks_read(1, &[("gate", "failed")]),
            cause("required-checks-failed", 2),
        );
        let timed_out = with_cause(
            checks_read(2, &[("gate", "missing")]),
            cause(causes::CHECKS_TIMED_OUT, 3),
        );
        let pending = with_cause(checks_read(3, &[("gate", "pending")]), cause("x", 4));
        let seen = seen_of(&[failed, timed_out, pending]);
        assert_eq!(
            seen.checks_failed.map(|failed| failed.attempt),
            Some(Some(2))
        );
        assert_eq!(
            seen.checks_timed_out,
            Some(ChecksTimedOut {
                sha: SHA.to_lowercase(),
                attempt: Some(3),
                missing: true
            })
        );
        let detailed = line(
            4,
            "checks_read",
            json!({"sha": SHA, "checks": [{"name": "gate", "state": "passed",
                    "conclusion": "success", "url": "https://github.com/o/r/actions/runs/1"}]}),
        );
        let seen = seen_of(std::slice::from_ref(&detailed));
        assert_eq!(
            seen.checks_passed_read,
            [CheckStatus {
                name: "gate".into(),
                state: CheckState::Passed,
                conclusion: "success".into(),
                url: Some("https://github.com/o/r/actions/runs/1".into()),
            }]
        );
        let later = seen_of(&[detailed, checks_read(5, &[("gate", "pending")])]);
        assert!(later.checks_passed_read.is_empty());
    }
}

mod gating_again;

mod moved_since_whether_the_head_moved_since_the_recorded_pass {
    use super::*;

    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const PUSHED: &str = "7e6d5c4b3a291807f6e5d4c3b2a190817263a4b5";
    const BASE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
    const MOVED: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";

    #[test]
    fn is_nothing_without_a_pass_on_record_whatever_the_head_and_tip_are() {
        assert_eq!(moved_since("", "", HEAD, BASE), None);
    }

    #[test]
    fn is_nothing_when_only_the_tip_differs_with_or_without_a_head_on_record() {
        assert_eq!(moved_since("", BASE, HEAD, MOVED), None);
        assert_eq!(moved_since(HEAD, BASE, HEAD, MOVED), None);
    }

    #[test]
    fn is_the_head_when_only_the_head_differs_and_no_base_is_on_record() {
        assert_eq!(moved_since(HEAD, "", PUSHED, BASE), Some(Moved::Head));
        assert_eq!(moved_since(HEAD, BASE, PUSHED, BASE), Some(Moved::Head));
    }

    #[test]
    fn is_both_when_both_differ() {
        assert_eq!(moved_since(HEAD, BASE, PUSHED, MOVED), Some(Moved::Both));
    }

    #[test]
    fn is_nothing_for_a_pass_with_a_head_and_no_base_when_the_head_did_not_move() {
        assert_eq!(moved_since(HEAD, "", HEAD, MOVED), None);
        assert_eq!(moved_since(HEAD, "", HEAD, BASE), None);
    }

    #[test]
    fn compares_commit_ids_without_regard_to_case() {
        assert_eq!(
            moved_since(HEAD, BASE, &HEAD.to_uppercase(), &BASE.to_uppercase()),
            None
        );
    }
}

mod the_rest_of_the_read {
    use super::*;

    #[test]
    fn reads_the_claim_the_launch_and_the_ledger_end() {
        let seen = seen_of(&[
            line(
                5,
                "claimed",
                json!({"machine": "mac-mini", "github_user": "rawphp"}),
            ),
            line(
                6,
                "claimed",
                json!({"machine": "other", "github_user": "late"}),
            ),
            line(
                7,
                "session_launched",
                json!({
                    "thread_id": "t1", "worktree": "/w", "branch": "fac/10-1",
                    "model_instance": "claudeAgent", "model": "claude-sonnet-5-5",
                    "model_options": [{"id": "effort", "value": "high"}],
                    "resumed_from": null, "base": "main"
                }),
            ),
            line(8, "worktree_removed", json!({"path": "/w"})),
            line(9, "stuck", json!({"reason": "no result"})),
            line(10, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
            line(11, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
            line(12, "finished", json!({})),
        ]);
        assert!(seen.claimed);
        assert_eq!(seen.claimed_ms, Some(5));
        assert_eq!(seen.github_user.as_deref(), Some("rawphp"));
        assert_eq!(seen.thread_id.as_deref(), Some("t1"));
        assert_eq!(seen.base.as_deref(), Some("main"));
        assert_eq!(seen.worktree.as_deref(), Some("/w"));
        assert!(seen.worktree_done);
        assert_eq!(seen.stuck.as_deref(), Some("no result"));
        assert_eq!(seen.bound_branches, ["feat/x"]);
        assert!(seen.finished);
        let model = seen.model.unwrap();
        assert_eq!(model.instance_id, "claudeAgent");
        assert_eq!(model.model, "claude-sonnet-5-5");
        assert_eq!(model.options.unwrap().len(), 1);
    }

    #[test]
    fn keeps_the_time_of_the_first_pr_opened() {
        let seen = seen_of(&[
            line(3, "pr_opened", json!({"pr": 12, "url": "u"})),
            line(4, "pr_opened", json!({"pr": 13, "url": "v"})),
        ]);
        assert_eq!(seen.pr_opened_ms, Some(3));
        assert_eq!(seen_of(&[]).pr_opened_ms, None);
    }

    #[test]
    fn keeps_the_time_of_the_newest_pr_adopted() {
        let seen = seen_of(&[
            line(
                3,
                "pr_adopted",
                json!({"pr": 12, "branch": "b", "run": "r"}),
            ),
            line(
                6,
                "pr_adopted",
                json!({"pr": 12, "branch": "b", "run": "r"}),
            ),
        ]);
        assert_eq!(seen.pr_adopted_ms, Some(6));
        assert_eq!(seen_of(&[]).pr_adopted_ms, None);
    }

    #[test]
    fn keeps_the_time_of_the_newest_gate_checkout() {
        let seen = seen_of(&[
            line(
                3,
                "gate_checkout",
                json!({"attempt": 1, "dir": "/d", "sha": "a1", "base_sha": "b1"}),
            ),
            line(
                8,
                "gate_checkout",
                json!({"attempt": 2, "dir": "/d", "sha": "a2", "base_sha": "b1"}),
            ),
        ]);
        assert_eq!(seen.gate_checkout_ms, Some(8));
        assert_eq!(seen_of(&[]).gate_checkout_ms, None);
    }

    #[test]
    fn keeps_the_time_of_the_newest_stuck() {
        let seen = seen_of(&[
            line(3, "stuck", json!({"reason": "first"})),
            line(7, "stuck", json!({"reason": "second"})),
        ]);
        assert_eq!(seen.stuck_ms, Some(7));
        assert_eq!(seen_of(&[]).stuck_ms, None);
    }

    #[test]
    fn keeps_the_time_of_the_newest_questions_posted() {
        let seen = seen_of(&[
            line(3, "questions_posted", json!({"questions": "q"})),
            line(9, "questions_posted", json!({"questions": "r"})),
        ]);
        assert_eq!(seen.questions_ms, Some(9));
        assert_eq!(seen_of(&[]).questions_ms, None);
    }

    #[test]
    fn a_rate_limited_resume_moves_the_model_on_the_same_instance() {
        let seen = seen_of(&[
            line(
                1,
                "session_launched",
                json!({
                    "thread_id": "t1", "worktree": "/w", "branch": "fac/10-1",
                    "model_instance": "claudeAgent", "model": "a", "resumed_from": null
                }),
            ),
            line(
                2,
                "session_rate_limited",
                json!({"run_ordinal": 3, "branch": "fac/10-1", "resumes": 1, "model": "b"}),
            ),
        ]);
        assert_eq!(seen.model.unwrap().model, "b");
        let limited = seen.interruption.unwrap();
        assert!(limited.rate_limited);
        assert_eq!(limited.model.as_deref(), Some("b"));
        assert_eq!(seen.waiting_after, Some(3));
        let sent = seen_of(&[
            line(
                2,
                "session_rate_limited",
                json!({"run_ordinal": 3, "branch": null, "resumes": 1}),
            ),
            step(3, "rate-limited-sent 3"),
        ]);
        assert!(sent.interruption.unwrap().sent);
    }

    #[test]
    fn reads_the_launch_decisions_and_the_gate_steps() {
        let seen = seen_of(&[
            step(1, "launch-model claude-x"),
            step(2, "launch-base release"),
            step(3, "approval-rechecked"),
            step(4, "gate-sending 1 2"),
            step(5, "gate-sending 1"),
            step(6, "gate-passed nothex 1"),
            step(7, &format!("gate-passed {} 0", "a".repeat(40))),
        ]);
        assert_eq!(seen.launch_base.as_deref(), Some("release"));
        assert_eq!(seen.launch_model.as_deref(), Some("claude-x"));
        assert!(seen.rechecked);
        assert_eq!(
            seen.sending,
            Some(Sending {
                attempt: 1,
                run_ordinal: 2
            })
        );
        assert_eq!(seen.pass, None);
    }

    #[test]
    fn a_pass_keeps_its_commands_its_base_and_its_lower_case_sha() {
        let sha = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
        let seen = seen_of(&[
            line(
                1,
                "gate_checkout",
                json!({"attempt": 1, "dir": "/d", "sha": sha, "base_sha": "b1"}),
            ),
            line(
                2,
                "gate_command",
                json!({"attempt": 1, "command": "make", "exit_code": 0, "duration_ms": 9}),
            ),
            with_cause(
                step(3, &format!("gate-passed {sha} 1")),
                json!({"step": "gate", "reason": "gate-passed", "attempt": 1}),
            ),
        ]);
        assert_eq!(
            seen.pass,
            Some(PassRecord {
                attempt: 1,
                sha: sha.to_lowercase(),
                base_sha: "b1".into(),
                at_ms: 3,
                lines: vec![CommandLine {
                    attempt: 1,
                    command: "make".into(),
                    exit_code: 0,
                    duration_ms: 9
                }],
                count: 1,
            })
        );
        assert_eq!(seen.passed_attempts.into_iter().collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn without_check_reads_drops_what_the_checks_said() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let seen = seen_of(&[line(
            1,
            "checks_read",
            json!({"sha": sha, "checks": [{"name": "gate", "state": "passed"}]}),
        )]);
        assert!(seen.checks_passed.is_some());
        let cleared = without_check_reads(seen);
        assert_eq!(cleared.checks_passed, None);
        assert_eq!(cleared.checks_failed, None);
        assert_eq!(cleared.checks_timed_out, None);
    }

    #[test]
    fn a_gate_attempt_with_commands_that_was_never_sent_back_or_passed_is_made_again() {
        let command = |ms, attempt: u32| {
            line(
                ms,
                "gate_command",
                json!({"attempt": attempt, "command": "c", "exit_code": 1, "duration_ms": 1}),
            )
        };
        assert_eq!(next_gate_attempt(&seen_of(&[])), 1);
        assert_eq!(next_gate_attempt(&seen_of(&[command(1, 1)])), 1);
        assert_eq!(
            next_gate_attempt(&seen_of(&[
                command(1, 1),
                line(2, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
            ])),
            2
        );
    }

    #[test]
    fn names_every_branch_and_pull_request_the_ledger_names() {
        let lines = [
            step(1, "launch-sending resumed-from old/branch"),
            line(
                2,
                "session_launched",
                json!({
                    "thread_id": "t", "worktree": "/w", "branch": "fac/10-1",
                    "model_instance": null, "model": null,
                    "resumed_from": {"run": "r", "branch": "earlier"}
                }),
            ),
            line(3, "stuck", json!({"reason": "x", "branch": "fac/10-1-r1"})),
            line(4, "pr_opened", json!({"pr": 12, "url": "u"})),
            line(5, "pr_left", json!({"pr": 9, "url": "u"})),
            line(6, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
        ];
        let read = read_lines(&lines);
        let names = run_names(&read, &read_progress(&read));
        assert_eq!(
            names.branches.into_iter().collect::<Vec<_>>(),
            ["earlier", "fac/10-1", "fac/10-1-r1", "feat/x", "old/branch"]
        );
        assert_eq!(names.prs.into_iter().collect::<Vec<_>>(), [9, 12]);
    }

    #[test]
    fn names_a_pull_request_only_a_bound_or_an_adopted_line_names() {
        let read = read_lines(&[
            line(1, "branch_bound", json!({"pr": 12, "branch": "feat/x"})),
            line(
                2,
                "pr_adopted",
                json!({"pr": 9, "branch": "feat/y", "run": "acme/app#10/1"}),
            ),
        ]);
        let names = run_names(&read, &read_progress(&read));
        assert_eq!(names.prs.into_iter().collect::<Vec<_>>(), [9, 12]);
        assert_eq!(
            names.branches.into_iter().collect::<Vec<_>>(),
            ["feat/x", "feat/y"]
        );
    }
}

mod the_ledger_readers {
    use super::*;

    #[test]
    fn step_text_is_the_step_of_a_step_changed_line_only() {
        let events = read_lines(&[
            step(0, "resume-workspace 1 abc"),
            line(1, "session_launched", json!({ "step": "not a step" })),
            line(2, "step_changed", json!({ "step": 3 })),
        ]);
        let texts: Vec<Option<String>> = events.iter().map(step_text).collect();
        assert_eq!(texts, [Some("resume-workspace 1 abc".into()), None, None]);
    }

    #[test]
    fn highest_is_the_largest_count_of_the_event_and_0_for_none() {
        let events = read_lines(&[
            line(
                0,
                names::SESSION_INTERRUPTED,
                json!({ "resumes": 2, "relaunch": false, "ended_in_pass": 0 }),
            ),
            line(
                1,
                names::SESSION_INTERRUPTED,
                json!({ "resumes": 5, "relaunch": false, "ended_in_pass": 0 }),
            ),
            line(
                2,
                names::SESSION_INTERRUPTED,
                json!({ "resumes": 3, "relaunch": false, "ended_in_pass": 0 }),
            ),
            line(3, names::SESSION_INTERRUPTED, json!({ "resumes": "7" })),
            line(
                4,
                names::FEEDBACK_RELAUNCHING,
                json!({ "n": 9, "branch": "fac/8-1", "items": [], "message": "Look again." }),
            ),
        ]);
        assert_eq!(highest_resumes(&events), 5);
        assert_eq!(highest_feedback_round(&events), 9);
        assert_eq!(highest_resumes(&[]), 0);
    }

    #[test]
    fn highest_past_a_u32_is_0() {
        let events = read_lines(&[line(
            0,
            names::FEEDBACK_RELAUNCHING,
            json!({ "n": u64::from(u32::MAX) + 5, "branch": "fac/8-1", "items": [], "message": "Look again." }),
        )]);
        assert_eq!(highest_feedback_round(&events), 0);
    }

    mod typed_state {
        use super::*;

        #[test]
        fn a_state_line_whose_from_this_build_does_not_know_leaves_the_state_unknown() {
            let opened = moved(1, "building", "pr-open");
            assert_eq!(
                seen_of(std::slice::from_ref(&opened)).state,
                Some(State::PrOpen)
            );
            let seen = seen_of(&[opened, moved(2, "drafting", "pr-open")]);
            assert_eq!(seen.state, None);
        }
    }

    mod typed_counts {
        use super::*;

        #[test]
        fn highest_counts_no_line_that_does_not_decode() {
            let events = read_lines(&[
                line(
                    0,
                    names::SESSION_INTERRUPTED,
                    json!({ "resumes": 2, "relaunch": false, "ended_in_pass": 0 }),
                ),
                line(1, names::SESSION_INTERRUPTED, json!({ "resumes": 7 })),
                line(2, names::FEEDBACK_RELAUNCHING, json!({ "n": 4 })),
            ]);
            assert_eq!(highest_resumes(&events), 2);
            assert_eq!(highest_feedback_round(&events), 0);
        }
    }

    #[test]
    fn the_workspace_names_are_the_builds_a_resumes_and_a_rounds() {
        let run = run_of(8);
        assert_eq!(build_name(&run), "fac/8-1");
        assert_eq!(resume_name(&run, 2), "fac/8-1-r2");
        assert_eq!(feedback_name(&run, 3), "fac/8-1-f3");
    }
}
mod the_text_of_a_building_run {
    use super::*;
    use crate::factory::runs::testing::{
        APP_BOT, APP_SLUG, ISSUE, LABELED_AT, Rig, approval_answer, with_the_bot,
    };

    fn seen() -> Seen {
        Seen {
            approved_at: Some(LABELED_AT.into()),
            ..Seen::default()
        }
    }

    #[test]
    fn stands_after_an_edit_by_the_projects_app_bot() {
        let edited_by_the_bot = || {
            with_the_bot(&approval_answer(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T10:30:00Z", APP_SLUG)],
            ))
        };
        let mut rig = Rig::new();
        rig.project.bot = Some(APP_BOT.into());
        rig.sim.set_approval(edited_by_the_bot());
        assert_eq!(text_stop(&rig.ctx(), ISSUE.into(), &seen()).unwrap(), None);

        let rig = Rig::new();
        rig.sim.set_approval(edited_by_the_bot());
        assert_eq!(
            text_stop(&rig.ctx(), ISSUE.into(), &seen()).unwrap(),
            Some((StuckCode::TextChangedDuringBuild, CHANGED_DURING_BUILD))
        );
    }

    #[test]
    fn the_first_director_accepted_step_names_the_stopped_run() {
        assert_eq!(read_progress(&read_lines(&[])).director_accepted, None);
        let events = read_lines(&[
            step(0, &format!("director-accepted {}", run_of(8))),
            step(1, &format!("director-accepted {}", run_of(9))),
        ]);
        assert_eq!(read_progress(&events).director_accepted, Some(run_of(8)));
    }

    fn answered_with_the_app_recorded(rig: &Rig) -> RunId {
        let stopped = run_of(ISSUE);
        rig.ctx()
            .director
            .write(crate::factory::director_records::New {
                run: stopped.clone(),
                stop: foundry_proto::factory::DirectorStop::NeedsInfo {
                    mode: foundry_proto::settings::NeedsInfoMode::Draft,
                },
                title: "Fix it",
                body: "Do the thing.",
                approved_at: LABELED_AT,
                approved_by: "tom",
                apps: &[APP_BOT.into()],
                state: foundry_proto::factory::DirectorState::Waiting,
                reason: None,
            })
            .unwrap();
        stopped
    }

    #[test]
    fn stands_after_the_recorded_app_s_edit_only_in_a_run_the_director_answered() {
        for (accepted, editor, stands) in [
            (true, APP_SLUG, true),
            (false, APP_SLUG, false),
            (true, "another-app", false),
        ] {
            let rig = Rig::new();
            let stopped = answered_with_the_app_recorded(&rig);
            rig.sim.set_approval(
                approval_answer(
                    "2026-10-04T12:00:00Z",
                    "tom",
                    &[("2026-10-04T10:30:00Z", APP_SLUG)],
                )
                .replace(
                    &format!(r#""__typename":"User","login":"{APP_SLUG}""#),
                    &format!(r#""__typename":"Bot","login":"{editor}""#),
                ),
            );
            let seen = Seen {
                director_accepted: accepted.then_some(stopped),
                ..seen()
            };
            assert_eq!(
                text_stop(&rig.ctx(), ISSUE.into(), &seen)
                    .unwrap()
                    .is_none(),
                stands,
                "{accepted} {editor}"
            );
        }
    }
}

mod placement {
    use super::*;

    fn machine(n: u128) -> MachineId {
        MachineId(uuid::Uuid::from_u128(n))
    }

    fn claimed(ms: u64, on: MachineId) -> Line {
        line(
            ms,
            "claimed",
            json!({ "machine": on.0.to_string(), "github_user": "someone" }),
        )
    }

    fn read(lines: &[Line]) -> Placement {
        read_placement(&read_lines(lines))
    }

    fn placed(count: usize, given_up: bool, waiting: Option<(MachineId, bool)>) -> Placement {
        Placement {
            count,
            given_up,
            waiting,
        }
    }

    #[test]
    fn nothing_is_placed_without_a_placement_step() {
        assert_eq!(read(&[]), Placement::default());
        assert_eq!(read(&[step(0, "resume-sending 1")]), Placement::default());
    }

    #[test]
    fn a_claim_line_alone_waits_on_its_machine() {
        let a = machine(1);
        assert_eq!(read(&[claimed(0, a)]), placed(1, false, Some((a, true))));
    }

    #[test]
    fn a_claim_move_waits_on_the_new_machine() {
        let (a, b) = (machine(1), machine(2));
        let lines = [claimed(0, a), step(1, &format!("claim-moved {b}"))];
        assert_eq!(read(&lines), placed(2, false, Some((b, true))));
    }

    #[test]
    fn a_resume_machine_step_waits_on_its_target_and_is_not_the_claim() {
        let (a, b) = (machine(1), machine(2));
        let lines = [claimed(0, a), step(1, &format!("resume-machine 1 {b}"))];
        assert_eq!(read(&lines), placed(2, false, Some((b, false))));
    }

    #[test]
    fn a_feedback_machine_step_waits_on_its_target_and_is_not_the_claim() {
        let (a, b) = (machine(1), machine(2));
        let lines = [claimed(0, a), step(1, &format!("feedback-machine 3 {b}"))];
        assert_eq!(read(&lines), placed(2, false, Some((b, false))));
    }

    #[test]
    fn a_claim_give_up_names_no_machine() {
        let (a, b) = (machine(1), machine(2));
        let lines = [
            claimed(0, a),
            step(1, &format!("claim-moved {b}")),
            step(2, &format!("claim-moved-given-up {b}")),
        ];
        assert_eq!(read(&lines), placed(2, true, None));
    }

    #[test]
    fn a_resume_give_up_names_no_machine() {
        let (a, b) = (machine(1), machine(2));
        let lines = [
            claimed(0, a),
            step(1, &format!("resume-machine 1 {b}")),
            step(2, &format!("resume-machine-given-up 1 {b}")),
        ];
        assert_eq!(read(&lines), placed(2, true, None));
    }

    #[test]
    fn a_feedback_give_up_names_no_machine() {
        let (a, b) = (machine(1), machine(2));
        let lines = [
            claimed(0, a),
            step(1, &format!("feedback-machine 1 {b}")),
            step(2, &format!("feedback-machine-given-up 1 {b}")),
        ];
        assert_eq!(read(&lines), placed(2, true, None));
    }

    #[test]
    fn a_placement_after_a_give_up_decides_again() {
        let (a, b, c) = (machine(1), machine(2), machine(3));
        let lines = [
            claimed(0, a),
            step(1, &format!("resume-machine 1 {b}")),
            step(2, &format!("resume-machine-given-up 1 {b}")),
            step(3, &format!("resume-machine 1 {c}")),
        ];
        assert_eq!(read(&lines), placed(3, false, Some((c, false))));
    }

    #[test]
    fn a_launch_ends_the_wait() {
        let a = machine(1);
        let lines = [claimed(0, a), launched(1)];
        assert_eq!(read(&lines), placed(1, false, None));
    }

    #[test]
    fn a_launch_clears_a_give_up_too() {
        let (a, b) = (machine(1), machine(2));
        let lines = [
            claimed(0, a),
            step(1, &format!("claim-moved-given-up {b}")),
            launched(2),
        ];
        assert_eq!(read(&lines), placed(1, false, None));
    }

    #[test]
    fn a_round_target_that_is_not_a_machine_id_counts_and_nothing_waits() {
        let a = machine(1);
        let lines = [claimed(0, a), step(1, "resume-machine 1 not-a-machine")];
        assert_eq!(read(&lines), placed(2, false, None));
    }

    mod a_typed_claim {
        use super::*;

        #[test]
        fn a_claim_line_that_does_not_decode_counts_clears_a_give_up_and_names_no_machine() {
            let (a, b) = (machine(1), machine(2));
            let lines = [
                claimed(0, a),
                step(1, &format!("claim-moved-given-up {b}")),
                line(2, "claimed", json!({ "machine": 7 })),
            ];
            assert_eq!(read(&lines), placed(2, false, None));
        }
    }

    #[test]
    fn placement_step_reads_each_kind() {
        assert_eq!(
            placement_step(&Step::parse("claim-moved m")),
            Some(PlacementStep::ClaimMoved("m"))
        );
        assert_eq!(
            placement_step(&Step::parse("claim-moved-given-up m")),
            Some(PlacementStep::ClaimGivenUp("m"))
        );
        assert_eq!(
            placement_step(&Step::parse("resume-machine 2 m")),
            Some(PlacementStep::Round {
                kind: RoundKind::Resume,
                count: 2,
                target: "m",
            })
        );
        assert_eq!(
            placement_step(&Step::parse("feedback-machine 0 m")),
            Some(PlacementStep::Round {
                kind: RoundKind::Feedback,
                count: 0,
                target: "m",
            })
        );
        assert_eq!(
            placement_step(&Step::parse("resume-machine-given-up 2 m")),
            Some(PlacementStep::RoundGivenUp {
                kind: RoundKind::Resume,
                count: 2,
                target: "m",
            })
        );
        assert_eq!(
            placement_step(&Step::parse("feedback-machine-given-up 7")),
            Some(PlacementStep::RoundGivenUp {
                kind: RoundKind::Feedback,
                count: 7,
                target: "",
            })
        );
    }

    #[test]
    fn placement_step_ignores_a_count_that_is_not_canonical_and_other_steps() {
        assert_eq!(placement_step(&Step::parse("resume-machine 01 x")), None);
        assert_eq!(placement_step(&Step::parse("resume-machine +1 x")), None);
        assert_eq!(placement_step(&Step::parse("resume-machine x y")), None);
        assert_eq!(placement_step(&Step::parse("resume-workspace 1 x")), None);
        assert_eq!(placement_step(&Step::parse("feedback-sending 1")), None);
        assert_eq!(placement_step(&Step::parse("claim-movedx")), None);
        assert_eq!(placement_step(&Step::parse("")), None);
    }
}

mod the_shared_rules {
    use super::*;

    fn interrupted(sent: bool) -> Seen {
        Seen {
            interruption: Some(Interruption {
                resumes: 1,
                relaunch: false,
                run_ordinal: Some(1),
                branch: Some("fac/8-1".into()),
                sent,
                rate_limited: false,
                model: None,
            }),
            ..Seen::default()
        }
    }

    #[test]
    fn no_resume_is_owed_without_an_interruption() {
        assert!(!resume_owed(&Seen::default()));
    }

    #[test]
    fn a_resume_is_owed_for_an_interruption_not_yet_sent() {
        assert!(resume_owed(&interrupted(false)));
    }

    #[test]
    fn no_resume_is_owed_for_an_interruption_already_sent() {
        assert!(!resume_owed(&interrupted(true)));
    }

    #[test]
    fn worked_ms_at_is_the_finished_stretches_with_none_under_way() {
        let seen = Seen {
            worked_ms: 10 * MINUTE,
            ..Seen::default()
        };
        assert_eq!(worked_ms_at(&seen, T0 + 60 * MINUTE, &[]), 10 * MINUTE);
    }

    #[test]
    fn worked_ms_at_adds_the_stretch_under_way_at_now() {
        let seen = Seen {
            worked_ms: 10 * MINUTE,
            working_since: Some(T0),
            ..Seen::default()
        };
        assert_eq!(worked_ms_at(&seen, T0 + 120 * MINUTE, &[]), 130 * MINUTE);
    }

    #[test]
    fn worked_ms_at_adds_nothing_for_a_now_before_the_stretch_began() {
        let seen = Seen {
            worked_ms: 10 * MINUTE,
            working_since: Some(T0),
            ..Seen::default()
        };
        assert_eq!(worked_ms_at(&seen, T0 - MINUTE, &[]), 10 * MINUTE);
    }

    #[test]
    fn worked_ms_at_leaves_out_the_excused_part_of_the_stretch_under_way() {
        let seen = Seen {
            worked_ms: 10 * MINUTE,
            working_since: Some(T0),
            ..Seen::default()
        };
        let waited = [(T0 + 30 * MINUTE, T0 + 90 * MINUTE)];
        assert_eq!(worked_ms_at(&seen, T0 + 120 * MINUTE, &waited), 70 * MINUTE);
    }

    #[test]
    fn worked_ms_at_saturates_rather_than_overflowing() {
        let seen = Seen {
            worked_ms: u64::MAX - 1,
            working_since: Some(T0),
            ..Seen::default()
        };
        assert_eq!(worked_ms_at(&seen, T0 + MINUTE, &[]), u64::MAX);
    }
}

mod the_owed_send {
    use super::*;

    const SENDING: Sending = Sending {
        attempt: 2,
        run_ordinal: 3,
    };

    #[test]
    fn nothing_is_owed_without_a_sending() {
        let seen = Seen {
            sent_back_attempts: BTreeSet::from([1]),
            ..Seen::default()
        };
        assert_eq!(seen.owed_send(), None);
    }

    #[test]
    fn a_sending_whose_attempt_is_not_sent_back_is_owed() {
        let seen = Seen {
            sending: Some(SENDING),
            sent_back_attempts: BTreeSet::from([1]),
            ..Seen::default()
        };
        assert_eq!(seen.owed_send(), Some(SENDING));
    }

    #[test]
    fn a_sending_whose_attempt_is_sent_back_is_not_owed() {
        let seen = Seen {
            sending: Some(SENDING),
            sent_back_attempts: BTreeSet::from([1, 2]),
            ..Seen::default()
        };
        assert_eq!(seen.owed_send(), None);
    }
}

mod typed_step {
    use super::*;
    use crate::factory::ledger::steps::gate_forms::{ACCEPTED, LENIENT, REJECTED};

    fn each<'a>(
        rows: impl Iterator<Item = &'a (&'static str, &'static str)>,
        variant: &str,
    ) -> Vec<&'static str> {
        rows.filter(|(name, _)| *name == variant)
            .map(|(_, text)| *text)
            .collect()
    }

    fn forms(variant: &str) -> (Vec<&'static str>, Vec<&'static str>) {
        let accepted = each(ACCEPTED.iter().chain(LENIENT), variant);
        let rejected = each(REJECTED.iter(), variant);
        assert!(!accepted.is_empty(), "{variant}");
        assert!(!rejected.is_empty(), "{variant}");
        (accepted, rejected)
    }

    #[test]
    fn a_gate_sending_step_is_read_when_it_is_one() {
        let (accepted, rejected) = forms("GateSending");
        for text in accepted {
            assert!(sending_of(&Step::parse(text)).is_some(), "{text:?}");
            assert!(seen_of(&[step(1, text)]).sending.is_some(), "{text:?}");
        }
        for text in rejected {
            assert!(sending_of(&Step::parse(text)).is_none(), "{text:?}");
            assert!(seen_of(&[step(1, text)]).sending.is_none(), "{text:?}");
        }
    }

    #[test]
    fn a_gate_passed_step_is_read_when_it_is_one() {
        let (accepted, rejected) = forms("GatePassed");
        for text in accepted {
            assert!(passed_of(&Step::parse(text)).is_some(), "{text:?}");
        }
        for text in rejected {
            assert!(passed_of(&Step::parse(text)).is_none(), "{text:?}");
        }
    }

    #[test]
    fn a_ci_waiting_step_is_read_when_it_is_one() {
        let (accepted, rejected) = forms("CiWaiting");
        for text in accepted {
            assert!(ci_waiting_of(&Step::parse(text)).is_some(), "{text:?}");
        }
        for text in rejected {
            assert!(ci_waiting_of(&Step::parse(text)).is_none(), "{text:?}");
        }
    }

    #[test]
    fn a_gate_results_commenting_step_is_read_when_it_is_one() {
        let (accepted, rejected) = forms("GateResultsCommenting");
        for text in accepted {
            assert!(
                seen_of(&[step(1, text)]).gate_commenting.is_some(),
                "{text:?}"
            );
        }
        for text in rejected {
            assert!(
                seen_of(&[step(1, text)]).gate_commenting.is_none(),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_gate_results_posted_step_is_read_when_it_is_one() {
        let (accepted, rejected) = forms("GateResultsPosted");
        for text in accepted {
            assert!(seen_of(&[step(1, text)]).results_posted, "{text:?}");
        }
        for text in rejected {
            assert!(!seen_of(&[step(1, text)]).results_posted, "{text:?}");
        }
    }
}

mod typed_round_step {
    use super::*;
    use crate::factory::ledger::steps::round_forms::{ACCEPTED, LENIENT, REJECTED};

    const A: &str = "00000000-0000-0000-0000-00000000000a";
    const W: &str = "00000000-0000-0000-0000-0000000000f0";
    const KS: &[u32] = &[0, 1, 2, 5, u32::MAX];

    fn event_of(text: &str) -> RunEvent {
        let event = RunEvent {
            run: run_of(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        };
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn events_of(texts: &[String]) -> Vec<RunEvent> {
        texts.iter().map(|text| event_of(text)).collect()
    }

    fn rows(table: &'static [(&'static str, &'static str)], variant: &str) -> Vec<&'static str> {
        let rows: Vec<&'static str> = table
            .iter()
            .filter(|(name, _)| *name == variant)
            .map(|(_, text)| *text)
            .collect();
        assert!(!rows.is_empty(), "{variant}");
        rows
    }

    fn accepted(variant: &str) -> Vec<&'static str> {
        [ACCEPTED, LENIENT]
            .into_iter()
            .flat_map(|table| table.iter())
            .filter(|(name, _)| *name == variant)
            .map(|(_, text)| *text)
            .collect()
    }

    fn kind_and_count(text: &str) -> (&str, u32) {
        let (name, rest) = text.split_once(' ').unwrap();
        let count = rest.split(' ').next().unwrap().parse().unwrap();
        (name.split('-').next().unwrap(), count)
    }

    fn tail(text: &str) -> Option<&str> {
        text.splitn(3, ' ').nth(2)
    }

    fn rounds(texts: &[String]) -> Vec<(String, Option<String>)> {
        read_progress(&events_of(texts))
            .round_workspaces
            .into_iter()
            .map(|round| (round.workspace, round.machine))
            .collect()
    }

    #[test]
    fn a_round_machine_step_names_the_machine_of_its_rounds_workspace() {
        let forms = accepted("RoundMachine");
        assert!(!forms.is_empty());
        for text in forms {
            let (kind, k) = kind_and_count(text);
            let texts = [text.to_owned(), format!("{kind}-workspace {k} {W}")];
            let machine = tail(text).unwrap_or("").to_owned();
            assert_eq!(rounds(&texts), [(W.to_owned(), Some(machine))], "{text:?}");
        }
    }

    #[test]
    fn a_round_machine_given_up_step_drops_the_machine_of_its_round() {
        let forms = accepted("RoundMachineGivenUp");
        assert!(!forms.is_empty());
        for text in forms {
            let (kind, k) = kind_and_count(text);
            let texts = [
                format!("{kind}-machine {k} {A}"),
                text.to_owned(),
                format!("{kind}-workspace {k} {W}"),
            ];
            assert_eq!(rounds(&texts), [(W.to_owned(), None)], "{text:?}");
        }
    }

    #[test]
    fn a_round_workspace_step_with_a_tail_is_its_rounds_workspace() {
        let forms = accepted("RoundWorkspace");
        assert!(!forms.is_empty());
        for text in forms {
            let (kind, k) = kind_and_count(text);
            let texts = [format!("{kind}-machine {k} {A}"), text.to_owned()];
            let expected: Vec<(String, Option<String>)> = tail(text)
                .map(|id| (id.to_owned(), Some(A.to_owned())))
                .into_iter()
                .collect();
            assert_eq!(rounds(&texts), expected, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_round_step_leaves_every_rounds_workspace_as_it_was() {
        let primed: Vec<String> = KS
            .iter()
            .flat_map(|k| {
                ["resume", "feedback"].map(|kind| {
                    [
                        format!("{kind}-machine {k} {A}"),
                        format!("{kind}-workspace {k} {W}"),
                    ]
                })
            })
            .flatten()
            .collect();
        let before = rounds(&primed);
        assert_eq!(before.len(), 2 * KS.len());
        assert!(!REJECTED.is_empty());
        for (_, text) in REJECTED {
            let texts = [primed.clone(), vec![(*text).to_owned()]].concat();
            assert_eq!(rounds(&texts), before, "{text:?}");
        }
    }

    #[test]
    fn an_accepted_placement_step_is_a_placement_and_a_rejected_one_is_none() {
        for variant in ["RoundMachine", "ClaimMoved"] {
            for text in accepted(variant) {
                let placement = read_placement(&events_of(&[text.to_owned()]));
                assert_eq!(placement.count, 1, "{text:?}");
                assert!(!placement.given_up, "{text:?}");
            }
        }
        for variant in ["RoundMachineGivenUp", "ClaimMovedGivenUp"] {
            for text in accepted(variant) {
                let placement = read_placement(&events_of(&[text.to_owned()]));
                assert_eq!(placement.count, 0, "{text:?}");
                assert!(placement.given_up, "{text:?}");
            }
        }
        for variant in [
            "RoundMachine",
            "RoundMachineGivenUp",
            "ClaimMoved",
            "ClaimMovedGivenUp",
        ] {
            for text in rows(REJECTED, variant) {
                let placement = read_placement(&events_of(&[text.to_owned()]));
                assert_eq!(placement, Placement::default(), "{text:?}");
            }
        }
    }

    #[test]
    fn no_other_round_step_is_a_placement() {
        for (variant, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            if [
                "RoundMachine",
                "RoundMachineGivenUp",
                "ClaimMoved",
                "ClaimMovedGivenUp",
            ]
            .contains(variant)
            {
                continue;
            }
            let placement = read_placement(&events_of(&[(*text).to_owned()]));
            assert_eq!(placement, Placement::default(), "{text:?}");
        }
    }
}

mod typed_launch_step {
    use super::*;
    use crate::factory::ledger::steps::launch_forms::{ACCEPTED, LENIENT, REJECTED};

    const PRIMED: &[&str] = &[
        "approved 2026-12-01T00:00:00Z",
        "stuck-commenting 3",
        "stuck-stop {}",
        "stuck-detail kept",
        "questions-commenting 4",
        "workspace-requested o-r-1-1",
        "workspace-created w1",
        "launch-model m",
        "launch-base b",
        "launch-pull-request fac/1-1 https://github.com/o/r/pull/1",
    ];

    fn rest(text: &str) -> String {
        text.split_once(' ').map_or("", |(_, rest)| rest).to_owned()
    }

    fn seen_after(before: &[&str], text: &str, after: &[&str]) -> Seen {
        let lines: Vec<Line> = before
            .iter()
            .chain([&text])
            .chain(after)
            .zip(1..)
            .map(|(text, ms)| step(ms, text))
            .collect();
        seen_of(&lines)
    }

    fn alone(text: &str) -> Seen {
        seen_after(&[], text, &[])
    }

    fn read_alone(name: &str, text: &str) -> Seen {
        let mut seen = alone("not-a-step");
        let rest = rest(text);
        match name {
            "LaunchSending" => seen.launch_sent = true,
            "LaunchSendingResumed" => {
                seen.launch_sent = true;
                seen.launch_resumed_from =
                    Some(rest.strip_prefix("resumed-from ").unwrap().to_owned());
            }
            "Builder" => seen.builder = rest,
            "LaunchBase" => seen.launch_base = Some(rest),
            "LaunchModel" => seen.launch_model = Some(rest),
            "LaunchProvider" => {
                let words: Vec<&str> = rest.split(' ').collect();
                seen.launch_provider = Some(LaunchedOn {
                    provider: match words[0] {
                        "claude" => Provider::Claude,
                        _ => Provider::Codex,
                    },
                    model: words[1].to_owned(),
                    effort: words[2].to_owned(),
                });
            }
            "LaunchResuming" => seen.launch_resumed_from = Some(rest),
            "WorkspaceRequested" => seen.workspace_requested = Some(rest),
            "WorkspaceCreated" => {
                seen.workspace = Some(rest.clone());
                seen.current = Some(Current {
                    workspace: rest,
                    session: None,
                    launch_sent: false,
                });
            }
            "Approved" => seen.approved_at = Some(rest),
            "ApprovalWithdrawn" => seen.withdrawn = true,
            "ApprovalRechecked" => seen.rechecked = true,
            "ResumeByComment" => seen.resume_by_comment = true,
            "StuckCommenting" => seen.stuck_commenting = Some(rest.parse().unwrap_or(0)),
            "StuckStop" => seen.stuck_stop = Some(rest),
            "StuckDetail" => seen.stuck_detail = Some(rest),
            "QuestionsCommenting" => {
                seen.questions_intent_since_launch = true;
                seen.questions_commenting = if text == "questions-commenting" {
                    Some(0)
                } else {
                    rest.parse().ok()
                };
            }
            "LaunchPullRequest"
            | "LaunchResending"
            | "LaunchEndingSessions"
            | "SandboxWaiting"
            | "MachineWaiting"
            | "MachineWaitOver"
            | "LaunchTaken"
            | "LaunchResent" => {}
            other => panic!("{other} has no reading here"),
        }
        seen
    }

    #[test]
    fn an_accepted_launch_step_alone_is_read_into_its_field_and_no_other() {
        let rows: Vec<_> = ACCEPTED.iter().chain(LENIENT).collect();
        assert!(!rows.is_empty());
        for (name, text) in rows {
            assert_eq!(alone(text), read_alone(name, text), "{text:?}");
        }
    }

    #[test]
    fn an_accepted_launch_pull_request_step_is_the_pull_request_of_the_branch_it_names() {
        let rows: Vec<&str> = ACCEPTED
            .iter()
            .chain(LENIENT)
            .filter(|(name, _)| *name == "LaunchPullRequest")
            .map(|(_, text)| *text)
            .collect();
        assert!(!rows.is_empty());
        for text in rows {
            let rest = rest(text);
            let (branch, url) = match rest.split_once(' ') {
                Some((branch, url)) => (branch.to_owned(), Some(url.to_owned())),
                None => (rest.clone(), None),
            };
            let resuming = format!("launch-resuming {branch}");
            let seen = seen_after(&[], text, &[&resuming]);
            assert_eq!(seen.launch_resumed_from, Some(branch.clone()), "{text:?}");
            assert_eq!(seen.launch_resumed_pr, url, "{text:?}");
            let sending = format!("launch-sending resumed-from {branch}");
            let seen = seen_after(&[], text, &[&sending]);
            assert_eq!(seen.launch_resumed_pr, url, "{text:?}");
        }
    }

    #[test]
    fn a_later_accepted_launch_pull_request_step_replaces_a_pending_one() {
        let resuming = ["launch-resuming fac/1-1"];
        let primed = seen_after(PRIMED, "not-a-step", &resuming);
        assert_eq!(
            primed.launch_resumed_pr.as_deref(),
            Some("https://github.com/o/r/pull/1")
        );
        for (name, text) in ACCEPTED.iter().chain(LENIENT) {
            if *name != "LaunchPullRequest" {
                continue;
            }
            let seen = seen_after(PRIMED, text, &resuming);
            let expected = rest(text).strip_prefix("fac/1-1 ").map(str::to_owned);
            assert_eq!(seen.launch_resumed_pr, expected, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_launch_step_reads_as_no_step() {
        assert!(!REJECTED.is_empty());
        let nothing = alone("not-a-step");
        for (_, text) in REJECTED {
            assert_eq!(alone(text), nothing, "{text:?}");
        }
    }

    #[test]
    fn an_accepted_questions_commenting_step_keeps_the_earlier_id_when_its_own_is_no_number() {
        let primed = seen_after(PRIMED, "not-a-step", &[]);
        assert_eq!(primed.questions_commenting, Some(4));
        let rows: Vec<&str> = ACCEPTED
            .iter()
            .chain(LENIENT)
            .filter(|(name, _)| *name == "QuestionsCommenting")
            .map(|(_, text)| *text)
            .collect();
        assert!(
            rows.iter()
                .any(|text| rest(text).parse::<u64>().is_err() && *text != "questions-commenting")
        );
        for text in rows {
            let seen = seen_after(PRIMED, text, &[]);
            let id = if text == "questions-commenting" {
                Some(0)
            } else {
                rest(text).parse().ok().or(Some(4))
            };
            assert_eq!(seen.questions_commenting, id, "{text:?}");
            assert!(seen.questions_intent_since_launch, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_launch_step_leaves_a_read_ledger_as_it_was() {
        let after: &[&[&str]] = &[
            &[],
            &["launch-resuming fac/1-1"],
            &["launch-sending resumed-from fac/1-1"],
        ];
        for after in after {
            let before = seen_after(PRIMED, "not-a-step", after);
            for (_, text) in REJECTED {
                assert_eq!(seen_after(PRIMED, text, after), before, "{text:?}");
            }
        }
    }

    #[test]
    fn only_the_first_accepted_approved_step_is_the_approval_and_its_actor_is_the_approver() {
        let rows: Vec<&str> = ACCEPTED
            .iter()
            .chain(LENIENT)
            .filter(|(name, _)| *name == "Approved")
            .map(|(_, text)| *text)
            .collect();
        assert!(!rows.is_empty());
        for text in rows {
            let lines = [
                with_cause(
                    step(1, text),
                    json!({"step": "start", "reason": "approved", "actor": "octo"}),
                ),
                with_cause(
                    step(2, "approved later"),
                    json!({"step": "start", "reason": "approved", "actor": "other"}),
                ),
            ];
            let seen = seen_of(&lines);
            assert_eq!(seen.approved_at, Some(rest(text)), "{text:?}");
            assert_eq!(seen.approved_by.as_deref(), Some("octo"), "{text:?}");
        }
    }
}

mod typed_send_step {
    use super::*;
    use crate::factory::ledger::steps::send_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::runs::{TurnMode, turn_mode};

    const COMMAND: &str = "softfac:o/r#1:comment:7";

    fn rest(text: &str) -> String {
        text.split_once(' ').map_or("", |(_, rest)| rest).to_owned()
    }

    fn number(text: &str) -> u32 {
        rest(text).parse().unwrap()
    }

    fn accepted(name: &str) -> Vec<&'static str> {
        let rows: Vec<&str> = ACCEPTED
            .iter()
            .chain(LENIENT)
            .filter(|(tag, _)| *tag == name)
            .map(|(_, text)| *text)
            .collect();
        assert!(!rows.is_empty(), "{name}");
        rows
    }

    fn sending(ms: u64, text: &str) -> Line {
        with_cause(
            step(ms, text),
            json!({"step": "forward", "reason": "seed", "command": COMMAND}),
        )
    }

    fn alone(text: &str) -> Seen {
        seen_of(&[step(1, text)])
    }

    fn read_alone(name: &str, text: &str) -> Seen {
        let mut seen = alone("not-a-step");
        let rest = rest(text);
        match name {
            "SendIntent" => {
                let (key, count) = rest.rsplit_once(' ').unwrap();
                seen.sends.insert(
                    key.to_owned(),
                    SendTries {
                        count: count.parse().unwrap(),
                        tries: 1,
                        refused: 0,
                        typed: false,
                    },
                );
            }
            "TurnRead" => seen.turn_read = Some(rest.parse().unwrap()),
            "ResultLineReminding" => {
                if let Ok(k) = rest.parse::<u32>() {
                    seen.reminding = Some(k);
                    seen.waiting_after = Some(k);
                    seen.last_wait = Some(k);
                }
            }
            "ResultLineReminded" => seen.reminded = true,
            "AgentDiedResumed" => {
                let k = rest.parse().unwrap();
                seen.waiting_after = Some(k);
                seen.last_wait = Some(k);
            }
            "ForwardWait" => {
                let k = rest.parse().unwrap();
                seen.idle_forward_wait = Some(k);
                seen.waiting_after = Some(k);
                seen.last_wait = Some(k);
            }
            "BodyEditForwarded" | "BodyEditDropped" => {
                seen.body_edits.insert(rest);
            }
            "CommentDropped" => {
                seen.dropped.insert(rest);
            }
            "CommentsUnreadFrom" => {
                seen.comments_unread_from = Some(rest.parse().unwrap());
            }
            "SendRefused"
            | "SendTyped"
            | "InterruptionSent"
            | "RateLimitedSent"
            | "ServerErrorRetry"
            | "ForwardWaitCancelled"
            | "CommentRefused"
            | "BodyEditRefused"
            | "ClaimRepairedFinished"
            | "ClaimRepairedReleased"
            | "ClaimAssigning"
            | "TurnModeRelay" => {}
            other => panic!("{other} has no reading here"),
        }
        seen
    }

    fn primed() -> Vec<Line> {
        vec![
            step(1, "send-intent k 3"),
            step(2, "turn-read 4"),
            step(3, "body-edit-dropped kept"),
            step(4, "comment-dropped 9"),
            line(
                5,
                "session_interrupted",
                json!({"resumes": 1, "run_ordinal": 2, "relaunch": false, "ended_in_pass": 0}),
            ),
            sending(6, "forward-wait 2"),
        ]
    }

    #[test]
    fn an_accepted_send_step_alone_is_read_into_its_field_and_no_other() {
        for (name, text) in ACCEPTED.iter().chain(LENIENT) {
            assert_eq!(alone(text), read_alone(name, text), "{text:?}");
        }
    }

    #[test]
    fn a_rejected_send_step_reads_as_no_step() {
        assert!(!REJECTED.is_empty());
        let nothing = alone("not-a-step");
        for (_, text) in REJECTED {
            assert_eq!(alone(text), nothing, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_send_step_leaves_a_read_ledger_as_it_was() {
        let primed = primed();
        let before = seen_of(&primed);
        assert!(before.interruption.is_some());
        assert_eq!(before.idle_forward_wait, Some(2));
        for (_, text) in REJECTED {
            for line in [step(7, text), sending(7, text)] {
                let lines = plus(&primed, vec![line]);
                assert_eq!(seen_of(&lines), before, "{text:?}");
            }
        }
    }

    #[test]
    fn an_accepted_send_refused_or_typed_step_is_of_the_send_its_key_names() {
        for text in accepted("SendRefused") {
            let key = rest(text);
            let intent = format!("send-intent {key} 3");
            let seen = seen_of(&[step(1, &intent), step(2, text)]);
            let sent = &seen.sends[&key];
            assert_eq!(
                (sent.tries, sent.refused, sent.typed),
                (1, 1, false),
                "{text:?}"
            );
        }
        for text in accepted("SendTyped") {
            let key = rest(text);
            let intent = format!("send-intent {key} 3");
            let seen = seen_of(&[step(1, &intent), step(2, text)]);
            let sent = &seen.sends[&key];
            assert_eq!(
                (sent.tries, sent.refused, sent.typed),
                (1, 0, true),
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_accepted_turn_read_step_keeps_the_highest_turn_read() {
        for text in accepted("TurnRead") {
            let n: u64 = rest(text).parse().unwrap();
            let seen = seen_of(&plus(&primed(), vec![step(7, text)]));
            assert_eq!(seen.turn_read, Some(n.max(4)), "{text:?}");
        }
    }

    #[test]
    fn an_accepted_forward_wait_cancelled_step_cancels_only_the_wait_it_names() {
        for text in accepted("ForwardWaitCancelled") {
            let k = number(text);
            let wait = format!("forward-wait {k}");
            let seen = seen_of(&[step(1, &wait), step(2, text)]);
            assert_eq!(seen.idle_forward_wait, None, "{text:?}");
            assert_eq!(seen.waiting_after, None, "{text:?}");
            assert_eq!(seen.last_wait, None, "{text:?}");
            let other = format!("forward-wait {}", k.wrapping_add(1));
            let seen = seen_of(&[step(1, &other), step(2, text)]);
            assert_eq!(seen.idle_forward_wait, Some(k.wrapping_add(1)), "{text:?}");
        }
    }

    #[test]
    fn an_accepted_refusal_step_proves_the_idle_wait_refused() {
        let rows: Vec<&str> = accepted("CommentRefused")
            .into_iter()
            .chain(accepted("BodyEditRefused"))
            .collect();
        for text in rows {
            let seen = seen_of(&[sending(1, "forward-wait 2"), sending(2, text)]);
            assert_eq!(seen.refused_forward_wait, Some(2), "{text:?}");
        }
    }

    #[test]
    fn an_accepted_interruption_sent_step_marks_sent_only_the_interruption_it_names() {
        for text in accepted("InterruptionSent") {
            let k = number(text);
            let interrupted = |resumes: u32| {
                line(
                    1,
                    "session_interrupted",
                    json!({"resumes": resumes, "run_ordinal": 2, "relaunch": false, "ended_in_pass": 0}),
                )
            };
            let seen = seen_of(&[interrupted(k), step(2, text)]);
            assert!(seen.interruption.unwrap().sent, "{text:?}");
            let seen = seen_of(&[interrupted(k.wrapping_add(1)), step(2, text)]);
            assert!(!seen.interruption.unwrap().sent, "{text:?}");
        }
    }

    #[test]
    fn an_accepted_rate_limited_sent_step_marks_sent_only_the_run_it_names() {
        for text in accepted("RateLimitedSent") {
            let k = number(text);
            let limited = |ordinal: u32| {
                line(
                    1,
                    "session_rate_limited",
                    json!({"resumes": 0, "run_ordinal": ordinal}),
                )
            };
            let seen = seen_of(&[limited(k), step(2, text)]);
            assert!(seen.interruption.unwrap().sent, "{text:?}");
            let seen = seen_of(&[limited(k.wrapping_add(1)), step(2, text)]);
            assert!(!seen.interruption.unwrap().sent, "{text:?}");
        }
    }

    #[test]
    fn an_accepted_body_edit_forwarded_step_ends_the_idle_wait() {
        for text in accepted("BodyEditForwarded") {
            let seen = seen_of(&[step(1, "forward-wait 2"), step(2, text)]);
            assert_eq!(seen.idle_forward_wait, None, "{text:?}");
            assert!(seen.body_edits.contains(&rest(text)), "{text:?}");
        }
    }

    #[test]
    fn only_an_accepted_turn_mode_relay_step_makes_the_run_a_relay() {
        for text in accepted("TurnModeRelay") {
            assert_eq!(turn_mode(&read_lines(&[step(1, text)])), TurnMode::Relay);
        }
        for (_, text) in REJECTED {
            let mode = turn_mode(&read_lines(&[step(1, text)]));
            assert_eq!(mode, TurnMode::Headless, "{text:?}");
        }
    }
}

mod arbiter;

mod relaunch_after_gate_send_back {
    use super::*;

    fn feedback_relaunching(ms: u64, n: u32) -> Line {
        line(
            ms,
            "feedback_relaunching",
            json!({
                "n": n,
                "branch": "t3code/abc",
                "items": ["review:11"],
                "message": "fix it"
            }),
        )
    }

    fn regate_relaunching(ms: u64, attempt: u32) -> Line {
        line(
            ms,
            "regate_relaunching",
            json!({
                "attempt": attempt,
                "branch": "t3code/abc",
                "message": "boom"
            }),
        )
    }

    fn pr_opened(ms: u64) -> Line {
        line(
            ms,
            "pr_opened",
            json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
        )
    }

    fn gate_sent_back(ms: u64, attempt: u32, run_ordinal: u32) -> Line {
        line(
            ms,
            "gate_sent_back",
            json!({"attempt": attempt, "run_ordinal": run_ordinal}),
        )
    }

    #[test]
    fn feedback_relaunch_followed_by_gate_send_back_does_not_reopen_pending_relaunch() {
        let decided = vec![
            launched(1),
            moved(2, "triage", "building"),
            pr_opened(3),
            moved(4, "building", "pr-open"),
            feedback_relaunching(5, 1),
            moved(6, "pr-open", "building"),
            feedback_relaunching(7, 1),
        ];
        let seen_decided = seen_of(&decided);
        assert!(pending_relaunch(&seen_decided).is_some());

        let after_launch = plus(&decided, vec![launched(8)]);
        let seen_launched = seen_of(&after_launch);
        assert!(seen_launched.relaunch_launched);
        assert!(seen_launched.relaunch.is_some());
        assert_eq!(pending_relaunch(&seen_launched), None);
        assert_eq!(committing_feedback(&seen_launched), None);

        let after_send_back = plus(
            &after_launch,
            vec![
                pr_opened(9),
                step(10, "turn-read 1"),
                step(11, "gate-sending 2 1"),
                gate_sent_back(12, 2, 1),
            ],
        );
        let seen = seen_of(&after_send_back);
        assert!(seen.relaunch_launched);
        assert!(seen.relaunch.is_some());
        assert_eq!(pending_relaunch(&seen), None);
        assert_eq!(committing_feedback(&seen), None);
    }

    #[test]
    fn regate_relaunch_in_building_followed_by_gate_send_back_does_not_reopen_pending_relaunch() {
        let events = vec![
            launched(1),
            moved(2, "triage", "building"),
            regate_relaunching(3, 2),
            launched(4),
            pr_opened(5),
            step(6, "turn-read 1"),
            step(7, "gate-sending 3 1"),
            gate_sent_back(8, 3, 1),
        ];
        let seen = seen_of(&events);
        assert!(seen.relaunch_launched);
        assert!(seen.relaunch.is_some());
        assert_eq!(pending_relaunch(&seen), None);
    }

    #[test]
    fn a_subsequent_relaunch_after_gate_send_back_is_pending_until_launched() {
        let after_second_round = vec![
            launched(1),
            moved(2, "triage", "building"),
            pr_opened(3),
            moved(4, "building", "pr-open"),
            feedback_relaunching(5, 1),
            moved(6, "pr-open", "building"),
            feedback_relaunching(7, 1),
            launched(8),
            pr_opened(9),
            step(10, "turn-read 1"),
            step(11, "gate-sending 2 1"),
            gate_sent_back(12, 2, 1),
            pr_opened(13),
            step(14, "turn-read 2"),
            moved(15, "building", "pr-open"),
            feedback_relaunching(16, 2),
            moved(17, "pr-open", "building"),
            feedback_relaunching(18, 2),
        ];
        let seen_pending = seen_of(&after_second_round);
        assert_eq!(
            pending_relaunch(&seen_pending),
            Some(&Relaunch {
                fixes: Fixes::Feedback { n: 2 },
                branch: "t3code/abc".into(),
                message: "fix it".into(),
            })
        );
        let seen_launched = seen_of(&plus(&after_second_round, vec![launched(19)]));
        assert_eq!(pending_relaunch(&seen_launched), None);
    }

    #[test]
    fn legacy_pr_open_launch_stays_committing_even_if_gate_sending_follows() {
        let events = vec![
            launched(1),
            moved(2, "building", "pr-open"),
            feedback_relaunching(3, 1),
            launched(4),
            step(5, "gate-sending 2 1"),
        ];
        let seen = seen_of(&events);
        assert_eq!(pending_relaunch(&seen), None);
        assert_ne!(committing_feedback(&seen), None);
    }
}

mod round_resets_and_workspace_machine {
    use super::*;

    #[test]
    fn sent_back_kind_clears_when_a_run_returns_to_building() {
        let lines = vec![
            launched(1),
            step(2, "gate-failing 1 review"),
            line(3, "gate_sent_back", json!({"attempt": 1, "run_ordinal": 1})),
            moved(4, "building", "pr-open"),
            moved(5, "pr-open", "building"),
        ];
        assert_eq!(seen_of(&lines).sent_back_kind, None);
    }

    #[test]
    fn the_build_workspace_is_on_the_claim_machine_whatever_machine_a_later_round_is_on() {
        let claim = MachineId(uuid::Uuid::from_u128(0xa1));
        let round = MachineId(uuid::Uuid::from_u128(0xb2));
        let build = WorkspaceId(uuid::Uuid::from_u128(0xc3));
        let fresh = WorkspaceId(uuid::Uuid::from_u128(0xd4));
        let lines = vec![
            line(
                1,
                "claimed",
                json!({"machine": claim.0.to_string(), "github_user": "someone"}),
            ),
            step(2, &format!("workspace-created {build}")),
            launched(3),
            step(4, &format!("feedback-machine 1 {round}")),
            step(5, &format!("feedback-workspace 1 {fresh}")),
        ];
        let seen = seen_of(&lines);
        assert_eq!(workspace_machine(&seen, build), Some(claim));
        assert_eq!(workspace_machine(&seen, fresh), Some(round));
    }

    #[test]
    fn the_build_workspace_of_a_moved_claim_is_on_the_machine_the_claim_moved_to() {
        let claim = MachineId(uuid::Uuid::from_u128(0xa1));
        let moved = MachineId(uuid::Uuid::from_u128(0xe5));
        let round = MachineId(uuid::Uuid::from_u128(0xb2));
        let build = WorkspaceId(uuid::Uuid::from_u128(0xc3));
        let fresh = WorkspaceId(uuid::Uuid::from_u128(0xd4));
        let lines = vec![
            line(
                1,
                "claimed",
                json!({"machine": claim.0.to_string(), "github_user": "someone"}),
            ),
            step(2, "workspace-requested fac/8-1"),
            step(3, &format!("claim-moved {moved}")),
            step(4, &format!("workspace-created {build}")),
            launched(5),
            step(6, &format!("feedback-machine 1 {round}")),
            step(7, &format!("feedback-workspace 1 {fresh}")),
        ];
        let seen = seen_of(&lines);
        assert_eq!(workspace_machine(&seen, build), Some(moved));
        assert_eq!(workspace_machine(&seen, fresh), Some(round));
    }
}
