use super::*;
use crate::factory::ledger::events::Outcome;

fn workspace_of(issue: IssueKey, attempt: u32) -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(
        0xb000 + u128::from(issue.number()) * 0x10 + u128::from(attempt),
    ))
}

fn said_at(rig: &Rig, run: &RunId, name: &str) -> Option<u64> {
    let events = rig.store.lock().unwrap().run_events(run).unwrap();
    events.iter().rev().find(|e| e.event == name).map(|e| e.ms)
}

pub(super) fn held_up_run(rig: &Rig, issue: u64, attempt: u32, to: State, reason: &str) -> RunId {
    let run = rig.run_in(issue, attempt, State::Building);
    finish_held_up(rig, &run, to, reason, &[]);
    run
}

fn finish_held_up(rig: &Rig, run: &RunId, to: State, reason: &str, told: &[&str]) {
    let cause = Cause::new(CauseStep::Start, "test");
    let created = format!(
        "workspace-created {}",
        workspace_of(run.issue(), run.attempt())
    );
    for step in [created.as_str()].iter().chain(told) {
        rig.ledger
            .write(
                run,
                &Event::StepChanged {
                    step: (*step).into(),
                },
                &cause,
            )
            .unwrap();
    }
    let (said, outcome) = if to == State::Stuck {
        let said = Event::Stuck {
            reason: reason.into(),
            branch: None,
            commits_ahead: None,
        };
        (said, Outcome::Stuck)
    } else {
        let said = Event::QuestionsPosted {
            questions: reason.into(),
        };
        (said, Outcome::NeedsInfo)
    };
    for event in [
        said,
        Event::StateChanged {
            from: State::Building,
            to,
        },
        Event::Finished {
            outcome,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
    ] {
        rig.ledger.write(run, &event, &cause).unwrap();
    }
}

mod the_directors_question {
    use super::*;

    const ASKED: &str = r#"director-asked {"k":1,"head":"cb6b77800000000000000000000000000000000a","pr":12,"url":"https://github.com/o/r/pull/12","questions":[{"id":"F2","text":"Keep it?","choices":[{"kind":"settle","text":"Keep it."},{"kind":"fix","text":"Drop it."}]}],"decided":[{"id":"F1","stands":true,"reason":"no test"}]}"#;

    #[test]
    fn is_on_the_held_up_run_that_stopped_on_it() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = rig.run_in(5, 1, State::Building);
        finish_held_up(&rig, &run, State::Stuck, "unsure", &[ASKED]);
        rig.pass();
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        let decision = held[0].decision.as_ref().unwrap();
        assert_eq!(decision.pr_url, "https://github.com/o/r/pull/12");
        assert_eq!(decision.questions[0].question, "Keep it?");
        assert_eq!(decision.questions[0].choices.len(), 2);
        assert_eq!(decision.decided[0].ruling, "stands");
    }

    #[test]
    fn is_on_the_live_run_its_answer_started() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = rig.run_in(5, 2, State::Building);
        let asked = ASKED.trim_start_matches("director-asked ");
        let step = format!(
            r#"director-answered {{"run":"o__r__5__1","asked":{asked},"answers":[{{"id":"F2","kind":"fix","text":"Drop it.","by":"tom"}}]}}"#
        );
        rig.ledger
            .write(
                &run,
                &Event::StepChanged { step },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.pass();
        let status = rig.status();
        let live = status.runs.iter().find(|live| live.run == run).unwrap();
        let answer = live.decision.as_ref().unwrap().questions[0].answer.as_ref();
        assert_eq!(answer.unwrap().text, "Drop it.");
    }
}

#[test]
fn a_run_finished_stuck_is_held_up_while_its_issue_is_stuck() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
    rig.pass();
    assert_eq!(
        rig.status().held_up,
        vec![HeldUp {
            draft: None,
            code: None,
            run: run.clone(),
            kind: HeldUpKind::Stuck,
            reason: "the gate failed 3 times".into(),
            workspaces: vec![workspace_of(5.into(), 1)],
            pr_url: None,
            session: None,
            retryable: false,
            approved_at: Some(LABELED_AT.into()),
            machine: None,
            held_since: said_at(&rig, &run, "stuck"),
            title: Some("Issue 5".into()),
            resume: None,
            decision: None,
        }]
    );
}

#[test]
fn a_run_finished_needs_info_is_held_up_while_its_issue_needs_info() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:needs-info"]);
    let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
    rig.pass();
    assert_eq!(
        rig.status().held_up,
        vec![HeldUp {
            draft: None,
            code: None,
            run: run.clone(),
            kind: HeldUpKind::NeedsInfo,
            reason: "Which login?".into(),
            workspaces: vec![workspace_of(5.into(), 1)],
            pr_url: None,
            session: None,
            retryable: false,
            approved_at: Some(LABELED_AT.into()),
            machine: None,
            held_since: said_at(&rig, &run, "questions_posted"),
            title: Some("Issue 5".into()),
            resume: None,
            decision: None,
        }]
    );
}

#[test]
fn a_held_up_run_whose_events_cannot_be_read_names_no_workspace() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
    rig.pass();
    super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        rig.status().held_up,
        vec![HeldUp {
            draft: None,
            code: None,
            run,
            kind: HeldUpKind::Stuck,
            reason: "the gate failed 3 times".into(),
            workspaces: vec![],
            pr_url: None,
            session: None,
            retryable: false,
            approved_at: None,
            machine: None,
            held_since: None,
            title: Some("Issue 5".into()),
            resume: None,
            decision: None,
        }]
    );
}

#[test]
fn a_stuck_run_not_finished_yet_names_its_workspace() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = rig.run_in(5, 1, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    for event in [
        Event::StepChanged {
            step: format!("workspace-created {}", workspace_of(5.into(), 1)),
        },
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    rig.pass();
    let held = rig.status().held_up;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].run, run);
    assert_eq!(held[0].workspaces, vec![workspace_of(5.into(), 1)]);
}

const PR: &str = "https://github.com/o/foundry/pull/40";
const FINISHED_PR: &str = "https://github.com/o/foundry/pull/41";

fn thread_of(issue: u64) -> SessionId {
    SessionId(uuid::Uuid::from_u128(0xd000 + u128::from(issue)))
}

fn stuck_run_reporting(
    rig: &Rig,
    issue: u64,
    opened: bool,
    finished: Option<Option<&str>>,
) -> RunId {
    let run = rig.run_in(issue, 1, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    let mut events = vec![
        Event::StepChanged {
            step: format!("workspace-created {}", workspace_of(issue.into(), 1)),
        },
        Event::SessionLaunched {
            thread_id: thread_of(issue).to_string(),
            worktree: None,
            branch: Some(format!("fac/{issue}-1")),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: None,
        },
    ];
    if opened {
        events.push(Event::PrOpened {
            pr: 40,
            url: PR.into(),
        });
    }
    events.push(Event::StateChanged {
        from: State::Building,
        to: State::Stuck,
    });
    if let Some(pr_url) = finished {
        events.push(Event::Stuck {
            reason: "no".into(),
            branch: None,
            commits_ahead: None,
        });
        events.push(Event::Finished {
            outcome: Outcome::Stuck,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: pr_url.map(str::to_owned),
            pr_end: None,
        });
    }
    for event in events {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    run
}

fn held_of(rig: &mut Rig, issue: u64) -> HeldUp {
    rig.hub.issue(issue, &["factory:stuck"]);
    rig.pass();
    let held = rig.status().held_up;
    assert_eq!(held.len(), 1, "{held:?}");
    held.into_iter().next().unwrap()
}

fn decided(rig: &Rig, run: &RunId, code: &str) {
    let decision = crate::factory::runs::StuckStop {
        code: crate::factory::runs::StuckCode::from(code),
        stop: crate::factory::runs::Stop::new("why"),
    };
    let step = format!("stuck-stop {}", serde_json::to_string(&decision).unwrap());
    let cause = Cause::new(CauseStep::Start, "test");
    rig.ledger
        .write(run, &Event::StepChanged { step }, &cause)
        .unwrap();
}

const TEXT_STOPS: [&str; 5] = [
    "text-changed-during-build",
    "text-changed-before-start",
    "edits-unverifiable",
    "approval-unconfirmed",
    "resume-approval-unconfirmed",
];

#[test]
fn a_stuck_run_is_retryable_only_when_its_recorded_stop_is_not_on_its_issue_text() {
    for (code, retryable) in TEXT_STOPS
        .iter()
        .map(|code| (*code, false))
        .chain([("gate-failed", true), ("time-limit", true)])
    {
        let mut rig = Rig::new();
        let run = stuck_run_reporting(&rig, 5, false, None);
        decided(&rig, &run, code);
        let held = held_of(&mut rig, 5);
        assert_eq!(held.retryable, retryable, "{code}");
        assert_eq!(held.approved_at.as_deref(), Some(LABELED_AT), "{code}");
    }
}

#[test]
fn a_stuck_run_with_no_recorded_stop_or_one_that_does_not_read_is_not_retryable() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, false, None);
    assert!(!held_of(&mut rig, 5).retryable);
    let mut rig = Rig::new();
    let run = stuck_run_reporting(&rig, 5, false, None);
    let cause = Cause::new(CauseStep::Start, "test");
    let step = "stuck-stop not json".to_owned();
    rig.ledger
        .write(&run, &Event::StepChanged { step }, &cause)
        .unwrap();
    assert!(!held_of(&mut rig, 5).retryable);
}

#[test]
fn a_finished_stuck_run_is_retryable_by_the_same_rule() {
    for (code, retryable) in [(TEXT_STOPS[0], false), ("gate-failed", true)] {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        decided(&rig, &run, code);
        let cause = Cause::new(CauseStep::Start, "test");
        for event in [
            Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
            Event::Stuck {
                reason: "no".into(),
                branch: None,
                commits_ahead: None,
            },
            Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        ] {
            rig.ledger.write(&run, &event, &cause).unwrap();
        }
        assert_eq!(held_of(&mut rig, 5).retryable, retryable, "{code}");
    }
}

fn ended_as(rig: &Rig, run: &RunId, to: State, finished: bool) {
    let cause = Cause::new(CauseStep::Start, "test");
    let mut events = vec![Event::StateChanged {
        from: State::Building,
        to,
    }];
    if finished {
        let (said, outcome) = if to == State::Stuck {
            let said = Event::Stuck {
                reason: "no".into(),
                branch: None,
                commits_ahead: None,
            };
            (said, Outcome::Stuck)
        } else {
            let said = Event::QuestionsPosted {
                questions: "Which login?".into(),
            };
            (said, Outcome::NeedsInfo)
        };
        events.push(said);
        events.push(Event::Finished {
            outcome,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        });
    }
    for event in events {
        rig.ledger.write(run, &event, &cause).unwrap();
    }
    if !finished {
        let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER no_finish BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.record LIKE '%\"finished\"%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;",
        )
        .unwrap();
    }
}

#[test]
fn a_stuck_run_carries_the_code_of_its_recorded_stop_whether_or_not_it_finished() {
    for finished in [false, true] {
        let mut rig = Rig::new();
        let run = rig.run_in(5, 1, State::Building);
        decided(&rig, &run, "session-waiting");
        ended_as(&rig, &run, State::Stuck, finished);
        assert_eq!(
            held_of(&mut rig, 5).code,
            Some(crate::factory::runs::StuckCode::SessionWaiting),
            "finished: {finished}"
        );
    }
}

#[test]
fn a_run_that_asked_questions_carries_no_code_even_with_a_recorded_stop() {
    for finished in [false, true] {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:needs-info"]);
        let run = rig.run_in(5, 1, State::Building);
        decided(&rig, &run, "session-waiting");
        ended_as(&rig, &run, State::NeedsInfo, finished);
        rig.pass();
        let held = rig.status().held_up;
        assert_eq!(held.len(), 1, "finished: {finished}, {held:?}");
        assert_eq!(held[0].kind, HeldUpKind::NeedsInfo, "finished: {finished}");
        assert_eq!(held[0].code, None, "finished: {finished}");
    }
}

#[test]
fn a_live_stuck_run_names_its_pull_request_and_session() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, true, None);
    let held = held_of(&mut rig, 5);
    assert_eq!(held.pr_url.as_deref(), Some(PR));
    assert_eq!(held.session, Some(thread_of(5)));
}

#[test]
fn a_live_stuck_run_that_reported_no_pull_request_names_none() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, false, None);
    let held = held_of(&mut rig, 5);
    assert_eq!(held.pr_url, None);
    assert_eq!(held.session, Some(thread_of(5)));
}

#[test]
fn a_stuck_run_names_the_machine_its_session_ran_on() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, false, None);
    assert_eq!(
        held_of(&mut rig, 5).machine,
        Some(Target::Machine(builder_machine()))
    );
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, false, Some(None));
    assert_eq!(
        held_of(&mut rig, 5).machine,
        Some(Target::Machine(builder_machine()))
    );
}

#[test]
fn a_stuck_run_resumed_on_another_machine_names_the_new_one() {
    let mut rig = Rig::new();
    let run = stuck_run_reporting(&rig, 5, false, None);
    steps(&rig, &run, &resumed(5));
    assert_eq!(held_of(&mut rig, 5).machine, Some(Target::Machine(mover())));
}

#[test]
fn a_stuck_run_whose_last_round_was_feedback_on_another_machine_names_that_machine() {
    let mut rig = Rig::new();
    let run = stuck_run_reporting(&rig, 5, false, None);
    steps(
        &rig,
        &run,
        &[
            format!("feedback-machine 1 {}", mover()),
            format!("feedback-workspace 1 {}", round_workspace(5, 2)),
        ],
    );
    assert_eq!(held_of(&mut rig, 5).machine, Some(Target::Machine(mover())));
}

#[test]
fn a_stuck_run_whose_claim_moved_to_another_machine_names_the_machine_it_moved_to() {
    let mut rig = Rig::new();
    let run = stuck_run_reporting(&rig, 5, false, None);
    steps(&rig, &run, &[format!("claim-moved {}", mover())]);
    assert_eq!(held_of(&mut rig, 5).machine, Some(Target::Machine(mover())));
    let mut rig = Rig::new();
    let run = stuck_run_reporting(&rig, 5, false, None);
    steps(
        &rig,
        &run,
        &[
            format!("claim-moved {}", mover()),
            format!("claim-moved-given-up {}", mover()),
        ],
    );
    assert_eq!(
        held_of(&mut rig, 5).machine,
        Some(Target::Machine(builder_machine()))
    );
}

#[test]
fn a_stuck_run_that_placed_no_session_names_no_machine() {
    let mut rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    let event = Event::StateChanged {
        from: State::Building,
        to: State::Stuck,
    };
    rig.ledger.write(&run, &event, &cause).unwrap();
    assert_eq!(held_of(&mut rig, 5).machine, None);
}

#[test]
fn a_finished_stuck_run_names_its_pull_request_and_session() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, true, Some(Some(FINISHED_PR)));
    let held = held_of(&mut rig, 5);
    assert_eq!(held.pr_url.as_deref(), Some(PR), "the events win");
    assert_eq!(held.session, Some(thread_of(5)));
}

#[test]
fn a_finished_stuck_run_with_no_reported_pull_request_falls_back_to_its_finished_one() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, false, Some(Some(FINISHED_PR)));
    let held = held_of(&mut rig, 5);
    assert_eq!(held.pr_url.as_deref(), Some(FINISHED_PR));
    assert_eq!(held.session, Some(thread_of(5)));
}

#[test]
fn a_held_up_run_whose_events_cannot_be_read_keeps_its_finished_pull_request() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = stuck_run_reporting(&rig, 5, false, Some(Some(FINISHED_PR)));
    rig.pass();
    super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let held = rig.status().held_up;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].pr_url.as_deref(), Some(FINISHED_PR));
    assert!(held[0].workspaces.is_empty() && held[0].session.is_none());
}

#[test]
fn a_finished_stuck_run_with_no_pull_request_at_all_names_none() {
    let mut rig = Rig::new();
    stuck_run_reporting(&rig, 5, false, Some(None));
    let held = held_of(&mut rig, 5);
    assert_eq!(held.pr_url, None);
    assert_eq!(held.session, Some(thread_of(5)));
}

fn mover() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn other_mover() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x4))
}

fn round_workspace(issue: u64, name: u128) -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(
        0xc000 + u128::from(issue) * 0x10 + name,
    ))
}

fn steps(rig: &Rig, run: &RunId, steps: &[String]) {
    let cause = Cause::new(CauseStep::Start, "test");
    for step in steps {
        let event = Event::StepChanged { step: step.clone() };
        rig.ledger.write(run, &event, &cause).unwrap();
    }
}

fn resumed(issue: u64) -> Vec<String> {
    vec![
        format!("resume-machine 1 {}", mover()),
        format!("resume-workspace 1 {}", round_workspace(issue, 1)),
    ]
}

#[test]
fn a_live_run_resumed_on_another_machine_names_both_workspaces_and_the_new_machine() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            vec![format!("workspace-created {}", workspace_of(5.into(), 1))],
            resumed(5),
        ]
        .concat(),
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(
        live[0].workspaces,
        vec![workspace_of(5.into(), 1), round_workspace(5, 1)]
    );
    assert_eq!(live[0].machine, mover());
}

#[test]
fn a_live_run_with_a_feedback_round_names_the_feedback_workspace() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            format!("workspace-created {}", workspace_of(5.into(), 1)),
            format!("feedback-machine 1 {}", mover()),
            format!("feedback-workspace 1 {}", round_workspace(5, 2)),
        ],
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(
        live[0].workspaces,
        vec![workspace_of(5.into(), 1), round_workspace(5, 2)]
    );
    assert_eq!(live[0].machine, mover());
}

#[test]
fn a_run_names_a_round_workspace_once_and_keeps_the_claims_machine_without_a_round_machine() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            format!("workspace-created {}", workspace_of(5.into(), 1)),
            format!("resume-workspace 1 {}", workspace_of(5.into(), 1)),
            format!("feedback-workspace 1 {}", round_workspace(5, 2)),
            format!("feedback-workspace 1 {}", round_workspace(5, 2)),
        ],
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(
        live[0].workspaces,
        vec![workspace_of(5.into(), 1), round_workspace(5, 2)]
    );
    assert_eq!(live[0].machine, builder_machine());
}

#[test]
fn a_run_whose_round_gave_up_its_machine_forgets_the_workspace_made_there() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            format!("workspace-created {}", workspace_of(5.into(), 1)),
            format!("resume-machine 1 {}", mover()),
            format!("resume-workspace 1 {}", round_workspace(5, 1)),
            format!("resume-machine-given-up 1 {}", mover()),
            format!("resume-machine 1 {}", other_mover()),
            format!("resume-workspace 1 {}", round_workspace(5, 2)),
        ],
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(
        live[0].workspaces,
        vec![workspace_of(5.into(), 1), round_workspace(5, 2)]
    );
    assert_eq!(live[0].machine, other_mover());
}

#[test]
fn a_run_whose_round_gave_up_its_machine_after_the_workspace_names_only_the_build_workspace() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    let mut given_up = resumed(5);
    given_up.push(format!("resume-machine-given-up 1 {}", mover()));
    steps(
        &rig,
        &run,
        &[
            vec![format!("workspace-created {}", workspace_of(5.into(), 1))],
            given_up,
        ]
        .concat(),
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0].workspaces, vec![workspace_of(5.into(), 1)]);
    assert_eq!(live[0].machine, builder_machine());
}

#[test]
fn a_round_workspace_that_is_the_build_workspace_keeps_the_claims_machine() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            format!("workspace-created {}", workspace_of(5.into(), 1)),
            format!("resume-machine 1 {}", mover()),
            format!("resume-workspace 1 {}", workspace_of(5.into(), 1)),
        ],
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0].workspaces, vec![workspace_of(5.into(), 1)]);
    assert_eq!(live[0].machine, builder_machine());
}

#[test]
fn a_live_run_resumed_then_given_feedback_names_every_workspace_oldest_first_and_the_newest_machine()
 {
    let mut rig = Rig::new();
    rig.hub.issue(5, &[]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            vec![format!("workspace-created {}", workspace_of(5.into(), 1))],
            resumed(5),
            vec![
                format!("feedback-machine 1 {}", other_mover()),
                format!("feedback-workspace 1 {}", round_workspace(5, 2)),
            ],
        ]
        .concat(),
    );
    rig.pass();
    let live = rig.status().runs;
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(
        live[0].workspaces,
        vec![
            workspace_of(5.into(), 1),
            round_workspace(5, 1),
            round_workspace(5, 2)
        ]
    );
    assert_eq!(live[0].machine, other_mover());
}

#[test]
fn a_held_up_run_that_was_resumed_names_its_resume_workspace() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            vec![format!("workspace-created {}", workspace_of(5.into(), 1))],
            resumed(5),
        ]
        .concat(),
    );
    let cause = Cause::new(CauseStep::Start, "test");
    rig.ledger
        .write(
            &run,
            &Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            },
            &cause,
        )
        .unwrap();
    rig.pass();
    let held = rig.status().held_up;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(
        held[0].workspaces,
        vec![workspace_of(5.into(), 1), round_workspace(5, 1)]
    );
}

#[test]
fn a_finished_held_up_run_that_was_resumed_names_its_resume_workspace() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = rig.run_in(5, 1, State::Building);
    steps(
        &rig,
        &run,
        &[
            vec![format!("workspace-created {}", workspace_of(5.into(), 1))],
            resumed(5),
        ]
        .concat(),
    );
    let cause = Cause::new(CauseStep::Start, "test");
    for event in [
        Event::Stuck {
            reason: "no".into(),
            branch: None,
            commits_ahead: None,
        },
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
        Event::Finished {
            outcome: Outcome::Stuck,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    rig.pass();
    let held = rig.status().held_up;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(
        held[0].workspaces,
        vec![workspace_of(5.into(), 1), round_workspace(5, 1)]
    );
}

mod the_workspace_a_run_resumed_in_place_kept {
    use super::*;
    use crate::factory::ledger::events::ResumedFrom;

    fn write(rig: &Rig, run: &RunId, events: &[Event]) {
        let cause = Cause::new(CauseStep::Start, "test");
        for event in events {
            rig.ledger.write(run, event, &cause).unwrap();
        }
    }

    fn launched(workspace: WorkspaceId, from_attempt: u32) -> Event {
        Event::SessionLaunched {
            thread_id: thread_of(5).to_string(),
            worktree: Some(workspace.to_string()),
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: Some(ResumedFrom {
                run: RunId::new(REPO, 5, from_attempt).unwrap().to_string(),
                branch: "fac/5-1".into(),
            }),
            base: None,
            title: None,
        }
    }

    fn resumed_in_place(rig: &Rig) -> RunId {
        let run = rig.run_in(5, 2, State::Building);
        write(rig, &run, &[launched(workspace_of(5.into(), 1), 1)]);
        run
    }

    fn stuck(rig: &Rig, run: &RunId) {
        write(
            rig,
            run,
            &[
                Event::Stuck {
                    reason: "no".into(),
                    branch: None,
                    commits_ahead: None,
                },
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
            ],
        );
    }

    fn live_of(rig: &mut Rig) -> LiveRun {
        rig.worker.inner.on_turn(Ok(TurnText {
            message: "Still at it.".into(),
            question: None,
            api_error: None,
        }));
        rig.worker.inner.on_send(Ok(2));
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let mut live = rig.status().runs;
        assert_eq!(live.len(), 1, "{live:?}");
        live.remove(0)
    }

    fn only_held(rig: &mut Rig) -> HeldUp {
        rig.pass();
        let mut held = rig.status().held_up;
        assert_eq!(held.len(), 1, "{held:?}");
        held.remove(0)
    }

    #[test]
    fn is_listed_while_the_run_is_building() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = resumed_in_place(&rig);
        let live = live_of(&mut rig);
        assert_eq!(live.run, run);
        assert_eq!(live.workspaces, vec![workspace_of(5.into(), 1)]);
        assert_eq!(live.machine, builder_machine());
    }

    #[test]
    fn is_listed_while_the_run_is_stuck_and_unfinished() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = resumed_in_place(&rig);
        stuck(&rig, &run);
        let held = only_held(&mut rig);
        assert_eq!(held.run, run);
        assert_eq!(held.workspaces, vec![workspace_of(5.into(), 1)]);
    }

    #[test]
    fn is_listed_once_the_run_is_stuck_and_finished() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:stuck"]);
        let run = resumed_in_place(&rig);
        stuck(&rig, &run);
        write(
            &rig,
            &run,
            &[Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            }],
        );
        let held = only_held(&mut rig);
        assert_eq!(held.run, run);
        assert_eq!(held.workspaces, vec![workspace_of(5.into(), 1)]);
    }

    #[test]
    fn comes_before_the_round_workspace_that_launched_a_session_after_it() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = resumed_in_place(&rig);
        steps(&rig, &run, &resumed(5));
        write(&rig, &run, &[launched(round_workspace(5, 1), 2)]);
        let live = live_of(&mut rig);
        assert_eq!(
            live.workspaces,
            vec![workspace_of(5.into(), 1), round_workspace(5, 1)]
        );
        assert_eq!(live.machine, mover());
    }

    #[test]
    fn comes_before_the_runs_gate_workspace() {
        const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = resumed_in_place(&rig);
        let gate = round_workspace(5, 9);
        steps(
            &rig,
            &run,
            &[
                format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
                format!("gate-created 1 {gate}"),
            ],
        );
        let live = live_of(&mut rig);
        assert_eq!(live.workspaces, vec![workspace_of(5.into(), 1), gate]);
    }

    #[test]
    fn is_listed_once_when_a_round_names_it_too_and_the_rounds_machine_stays() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = resumed_in_place(&rig);
        steps(
            &rig,
            &run,
            &[
                format!("resume-machine 1 {}", mover()),
                format!("resume-workspace 1 {}", workspace_of(5.into(), 1)),
            ],
        );
        let live = live_of(&mut rig);
        assert_eq!(live.workspaces, vec![workspace_of(5.into(), 1)]);
        assert_eq!(live.machine, mover());
    }

    #[test]
    fn is_not_listed_when_the_first_session_resumed_the_run_itself() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = rig.run_in(5, 2, State::Building);
        write(&rig, &run, &[launched(workspace_of(5.into(), 1), 2)]);
        assert_eq!(live_of(&mut rig).workspaces, vec![]);
    }

    #[test]
    fn is_not_listed_for_a_run_resumed_from_its_branch() {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:building"]);
        let run = rig.run_in(5, 2, State::Building);
        steps(
            &rig,
            &run,
            &[
                "workspace-requested fac/5-2".into(),
                format!("workspace-created {}", workspace_of(5.into(), 2)),
            ],
        );
        write(&rig, &run, &[launched(workspace_of(5.into(), 2), 1)]);
        assert_eq!(
            live_of(&mut rig).workspaces,
            vec![workspace_of(5.into(), 2)]
        );
    }
}

#[test]
fn a_held_up_run_is_let_go_once_its_issue_leaves_the_label() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    held_up_run(&rig, 5, 1, State::Stuck, "no");
    rig.pass();
    assert_eq!(rig.status().held_up.len(), 1);
    rig.hub.edit(5, |issue| issue.labels.clear());
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.pass();
    assert!(rig.status().held_up.is_empty());
}

#[test]
fn only_the_newest_run_of_the_issue_is_held_up_and_only_for_its_own_label() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    held_up_run(&rig, 5, 1, State::Stuck, "the first time");
    let newest = held_up_run(&rig, 5, 2, State::Stuck, "the second time");
    rig.hub.issue(6, &["factory:stuck"]);
    held_up_run(&rig, 6, 1, State::NeedsInfo, "Which login?");
    rig.pass();
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![newest]);
}

#[test]
fn a_newer_unfinished_run_of_the_issue_is_held_up_alone() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    held_up_run(&rig, 5, 1, State::Stuck, "the first time");
    let newer = rig.run_in(5, 2, State::Stuck);
    rig.pass();
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![newer]);
}

#[test]
fn with_no_held_up_run_nothing_past_the_snapshot_is_read() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    rig.hub.issue(6, &["factory:needs-info"]);
    let report = rig.pass();
    assert!(report.failed.is_none(), "{report:?}");
    assert!(rig.status().held_up.is_empty());
    let read: Vec<Vec<String>> = rig
        .hub
        .calls()
        .into_iter()
        .filter(|args| args.iter().any(|a| a == "list") || args.join(" ").contains("resource(url:"))
        .collect();
    assert!(read.is_empty(), "{read:?}");
}

#[test]
fn a_failed_read_of_the_label_fails_the_pass_and_keeps_the_last_held_up_runs() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = held_up_run(&rig, 5, 1, State::Stuck, "no");
    rig.pass();
    rig.clock.advance(SNAPSHOT_EVERY);
    rig.hub.fail("factory:stuck", 1);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![run]);
}

fn fill_the_listing(rig: &Rig, label: &str) {
    for n in 1..=200 {
        rig.hub.issue(n, &[label]);
    }
}

fn batched_reads(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| args.join(" ").contains("resource(url:"))
        .count()
}

#[test]
fn a_run_on_an_issue_past_the_cut_is_held_up_while_its_issue_keeps_the_label() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    rig.hub.issue(300, &["factory:stuck"]);
    let run = held_up_run(&rig, 300, 1, State::Stuck, "the gate failed 3 times");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        rig.status().held_up,
        vec![HeldUp {
            draft: None,
            code: None,
            run: run.clone(),
            kind: HeldUpKind::Stuck,
            reason: "the gate failed 3 times".into(),
            workspaces: vec![workspace_of(300.into(), 1)],
            pr_url: None,
            session: None,
            retryable: false,
            approved_at: Some(LABELED_AT.into()),
            machine: None,
            held_since: said_at(&rig, &run, "stuck"),
            title: Some("Issue 300".into()),
            resume: None,
            decision: None,
        }]
    );
}

#[test]
fn a_run_on_an_issue_past_the_cut_is_held_up_while_its_issue_needs_info() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:needs-info");
    rig.hub.issue(300, &["factory:needs-info"]);
    let run = held_up_run(&rig, 300, 1, State::NeedsInfo, "Which login?");
    rig.pass();
    let held: Vec<(RunId, HeldUpKind)> = rig
        .status()
        .held_up
        .into_iter()
        .map(|h| (h.run, h.kind))
        .collect();
    assert_eq!(held, vec![(run, HeldUpKind::NeedsInfo)]);
}

#[test]
fn past_the_cut_a_run_whose_issue_left_the_label_or_was_closed_is_not_held_up() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    rig.hub.issue(201, &["factory:stuck"]);
    rig.hub.issue(300, &[]);
    rig.hub.issue(301, &["factory:stuck"]);
    rig.hub.edit(301, |issue| issue.closed = true);
    rig.hub.issue(302, &["factory:needs-info"]);
    held_up_run(&rig, 300, 1, State::Stuck, "left the label");
    held_up_run(&rig, 301, 1, State::Stuck, "closed");
    held_up_run(&rig, 302, 1, State::Stuck, "asked a question since");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        rig.status().held_up.is_empty(),
        "{:?}",
        rig.status().held_up
    );
    assert_eq!(batched_reads(&rig), 1);
}

#[test]
fn past_the_cut_an_issue_with_the_label_and_another_factory_label_is_held_up() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    rig.hub.issue(300, &["factory:stuck", "factory:ready"]);
    let run = held_up_run(&rig, 300, 1, State::Stuck, "no");
    rig.pass();
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![run]);
}

#[test]
fn the_issues_a_cut_listing_left_out_are_read_in_one_call_per_pass() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    let runs: Vec<RunId> = (300..303)
        .map(|n| {
            rig.hub.issue(n, &["factory:stuck"]);
            held_up_run(&rig, n, 1, State::Stuck, "no")
        })
        .collect();
    rig.pass();
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, runs);
    assert_eq!(batched_reads(&rig), 1);
    rig.pass();
    assert_eq!(batched_reads(&rig), 2, "each pass reads them again, once");
}

#[test]
fn a_cut_listing_holds_up_its_own_issues_runs_and_reads_only_the_rest() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    let listed = held_up_run(&rig, 5, 1, State::Stuck, "listed");
    rig.hub.issue(300, &["factory:stuck"]);
    let past = held_up_run(&rig, 300, 1, State::Stuck, "past the cut");
    rig.pass();
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![listed, past]);
    let reads: Vec<Vec<String>> = rig
        .hub
        .calls()
        .into_iter()
        .filter(|args| args.join(" ").contains("resource(url:"))
        .collect();
    assert_eq!(reads.len(), 1, "{reads:?}");
    let asks = |n: u64| {
        let url = format!("/issues/{n}");
        reads[0].iter().any(|arg| arg.ends_with(&url))
    };
    assert!(asks(300), "{:?}", reads[0]);
    assert!(!asks(5), "{:?}", reads[0]);
}

#[test]
fn more_than_100_issues_past_the_cut_are_read_100_to_a_call_and_any_failed_call_fails_the_pass() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    let runs: Vec<RunId> = (300..=400)
        .map(|n| {
            rig.hub.issue(n, &["factory:stuck"]);
            held_up_run(&rig, n, 1, State::Stuck, "no")
        })
        .collect();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, runs);
    assert_eq!(batched_reads(&rig), 2);
    rig.hub.fail("/issues/400", 1);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    assert_eq!(batched_reads(&rig), 4);
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, runs);
}

#[test]
fn an_uncut_listing_makes_no_batched_read() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    rig.hub.issue(6, &[]);
    let run = held_up_run(&rig, 5, 1, State::Stuck, "no");
    held_up_run(&rig, 6, 1, State::Stuck, "left the label");
    rig.pass();
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![run]);
    assert_eq!(batched_reads(&rig), 0);
}

#[test]
fn a_failed_batched_read_fails_the_pass_and_keeps_the_last_held_up_runs() {
    let mut rig = Rig::new();
    fill_the_listing(&rig, "factory:stuck");
    rig.hub.issue(300, &["factory:stuck"]);
    let run = held_up_run(&rig, 300, 1, State::Stuck, "no");
    rig.pass();
    rig.hub.fail("resource(url:", 1);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
    assert_eq!(held, vec![run]);
}
