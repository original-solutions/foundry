use super::*;

#[test]
fn a_turn_number_already_recorded_is_not_acted_on_again_after_a_done() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(turn_reads(&rig), 1);
    let events = rig.events(&run).len();
    for _ in 0..3 {
        assert_eq!(
            pass(&rig, &run),
            BuildStep::ReadyForGate {
                pr: 12,
                url: URL12.into()
            }
        );
    }
    assert_eq!(turn_reads(&rig), 1);
    assert_eq!(rig.events(&run).len(), events);
    assert!(sends(&rig).is_empty());
    assert!(rig.sim.writes().is_empty());
}

#[test]
fn a_turn_number_already_recorded_is_not_acted_on_again_after_a_reminder() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    let events = rig.events(&run).len();
    for _ in 0..3 {
        assert_eq!(pass(&rig, &run), BuildStep::Running);
    }
    assert_eq!(turn_reads(&rig), 1);
    assert_eq!(sends(&rig), vec![reminder_sent(1)]);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn a_turn_read_is_recorded_last_so_a_pass_cut_short_acts_on_it_again_without_repeating_a_write() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    let before = rig.events(&run).len();
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"]);
    assert_eq!(names_after(&rig, &run, before), ["step_changed"]);
    assert_eq!(rig.ctx().seen(&run).unwrap().opened, [12]);
}

#[test]
fn a_build_session_idle_through_a_whole_gate_is_sent_nothing() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    let step = |rig: &Rig| {
        for _ in 0..4 {
            assert_eq!(
                pass(rig, &run),
                BuildStep::ReadyForGate {
                    pr: 12,
                    url: URL12.into()
                }
            );
        }
    };
    rig.write(
        &run,
        Event::GateCheckout {
            attempt: 1,
            dir: "/d".into(),
            sha: SHA.into(),
            base_sha: String::new(),
        },
    );
    step(&rig);
    rig.write(
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 5,
        },
    );
    step(&rig);
    let events = rig.events(&run).len();
    rig.step(&run, &format!("gate-passed {SHA} 1"));
    step(&rig);
    assert_eq!(rig.events(&run).len(), events + 1);
    assert!(sends(&rig).is_empty());
    assert_eq!(turn_reads(&rig), 1);
    no_writes(&rig);
}

#[test]
fn a_session_that_hangs_on_a_gate_failure_sent_back_is_ended_by_limits_minutes() {
    let (mut rig, run, cell) = timed_built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    stamp(&cell, 10 * MINUTE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    stamp(&cell, 12 * MINUTE);
    rig.write(
        &run,
        Event::GateCheckout {
            attempt: 1,
            dir: "/d".into(),
            sha: SHA.into(),
            base_sha: String::new(),
        },
    );
    stamp(&cell, 25 * MINUTE);
    rig.write(
        &run,
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    );
    show(&mut rig, SessionState::Working, 1, 2);
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(!seen.pr_reported);
    assert_eq!(seen.worked_ms, 12 * MINUTE);
    assert_eq!(seen.working_since, Some(T0 + 25 * MINUTE));
    clock_to(&cell, 25 * MINUTE + 78 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    clock_to(&cell, 25 * MINUTE + 78 * MINUTE + 1);
    assert_eq!(
        limit(&rig, &run, &cell),
        stopped("the run passed its time limit (90 min worked; the session was still working)")
    );
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(calls(&rig).contains(&ended_workspace()));
}

#[test]
fn a_session_p1_marks_stuck_is_left_alone_and_is_ended_by_limits_minutes() {
    let (mut rig, run, cell) = timed_built();
    show(&mut rig, SessionState::Stuck, 1, 1);
    say(&rig, DONE_MESSAGE);
    clock_to(&cell, LIMIT_MS);
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    no_writes(&rig);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.events(&run).len(), events);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
}

#[test]
fn a_session_waiting_for_a_person_goes_stuck_at_once_with_its_question() {
    let (mut rig, run) = built();
    show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
    rig.worker.on_turn(Ok(TurnText {
        message: String::new(),
        question: Some("Which database should I use?\n@octocat".into()),
        api_error: None,
    }));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-waiting",
        SESSION_WAITING,
        None,
        Some("Which database should I use?\n@octocat"),
    );
    let comment = rig
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .unwrap();
    assert!(comment.contains("Which database should I use?\n@\u{200b}octocat"));
}

#[test]
fn a_session_waiting_on_a_permission_prompt_goes_stuck_at_once_naming_the_tool_and_command() {
    let question = "Claude needs your permission\n\nTool: Bash\n\
                            Command: rm -rf \"$(cat .factory/warp-dir)\"";
    let (mut rig, run) = built();
    show_with(&mut rig, SessionState::WaitingForYou, 1, 1, true);
    rig.worker.on_turn(Ok(TurnText {
        message: String::new(),
        question: Some(question.into()),
        api_error: None,
    }));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-waiting",
        SESSION_WAITING,
        None,
        Some(question),
    );
    let BuildStep::Stuck { reason } = &step else {
        unreachable!()
    };
    assert!(
        reason.contains("Tool: Bash\nCommand: rm -rf \"$(cat .factory/warp-dir)\""),
        "{reason}"
    );
    let comment = rig
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .unwrap();
    assert!(
        comment.contains("Command: rm -rf \"$(cat .factory/warp-dir)\""),
        "{comment}"
    );
}

use crate::factory::runs::RunContext;
use crate::factory::worker::FleetView;
use foundry_proto::ids::{ProjectId, TerminalId, WorkspaceId};
use foundry_proto::record::Session;
use std::time::Duration;

struct Refusing<'a> {
    inner: &'a StoreView,
    reason: &'a str,
}

impl FleetView for Refusing<'_> {
    fn workspace(
        &self,
        id: WorkspaceId,
    ) -> Option<&foundry_proto::record::Record<foundry_proto::record::Workspace>> {
        self.inner.workspace(id)
    }
    fn workspaces_named(
        &self,
        project: ProjectId,
        name: &str,
    ) -> Vec<&foundry_proto::record::Record<foundry_proto::record::Workspace>> {
        self.inner.workspaces_named(project, name)
    }
    fn live_workspaces(
        &self,
        project: ProjectId,
    ) -> Vec<&foundry_proto::record::Record<foundry_proto::record::Workspace>> {
        self.inner.live_workspaces(project)
    }
    fn archived(&self, workspace: WorkspaceId) -> bool {
        self.inner.archived(workspace)
    }
    fn session_of(&self, workspace: WorkspaceId) -> Option<foundry_proto::record::Record<Session>> {
        self.inner.session_of(workspace)
    }
    fn session_state(&self, session: SessionId) -> Option<SessionState> {
        self.inner.session_state(session)
    }
    fn session_since(&self, session: SessionId) -> Option<u64> {
        self.inner.session_since(session)
    }
    fn terminal(
        &self,
        terminal: TerminalId,
    ) -> Option<(foundry_proto::state::TerminalState, Option<i32>)> {
        self.inner.terminal(terminal)
    }
    fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
        self.inner.session_turn(session)
    }
    fn online(&self, target: crate::factory::worker::Target) -> bool {
        self.inner.online(target)
    }
    fn unreachable_for(&self, target: crate::factory::worker::Target) -> Duration {
        self.inner.unreachable_for(target)
    }
    fn samples(&self) -> &[foundry_proto::record::Record<foundry_proto::record::MachineSample>] {
        self.inner.samples()
    }
    fn held(
        &self,
        target: crate::factory::worker::Target,
    ) -> Option<&foundry_proto::factory::MachineHeld> {
        self.inner.held(target)
    }

    fn protocol(&self, target: crate::factory::worker::Target) -> Option<u16> {
        self.inner.protocol(target)
    }
    fn session_refused(&self, _: SessionId) -> Option<String> {
        Some(self.reason.to_owned())
    }
}

#[test]
fn a_launch_the_host_refused_goes_stuck_at_once_with_its_reason_and_spends_no_resume() {
    let (mut rig, run) = built();
    show_with(&mut rig, SessionState::Working, 0, 1, false);
    let output = "@someone: turn 1 was not launched: no space left on device\nmkdir: cannot create";
    let refusing = Refusing {
        inner: &rig.view,
        reason: output,
    };
    let ctx = RunContext {
        view: &refusing,
        ..rig.ctx()
    };
    let step = advance(&ctx, &run).unwrap();
    let BuildStep::Stuck { reason } = &step else {
        panic!("{step:?}");
    };
    let first = messages::output_reason(messages::TURN_REFUSED, output);
    assert!(reason.starts_with(&first), "{reason}");
    let comment = rig
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .expect("a stuck comment");
    assert!(comment.contains(&format!("Reason: {first}")), "{comment}");
    assert!(!comment.contains("@someone"), "{comment}");
    assert!(comment.contains("mkdir: cannot create"), "{comment}");
    let events = rig.events(&run);
    let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
    assert!(
        stuck.data["reason"]
            .as_str()
            .unwrap()
            .contains("no space left")
    );
    let last = events.last().unwrap();
    assert_eq!(last.event, "finished");
    assert_eq!(last.cause.as_ref().unwrap()["reason"], "turn-refused");
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(
        events
            .iter()
            .all(|event| event.event != "session_interrupted")
    );
    assert_eq!(turn_reads(&rig), 0);
}

#[test]
fn a_turn_the_host_refused_after_a_gate_sent_the_run_back_goes_stuck_at_once() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.write(
        &run,
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    );
    show_with(&mut rig, SessionState::Working, 1, 2, false);
    let refusing = Refusing {
        inner: &rig.view,
        reason: "turn 2 was not launched: turn 1 still has a process",
    };
    let ctx = RunContext {
        view: &refusing,
        ..rig.ctx()
    };
    let step = advance(&ctx, &run).unwrap();
    let BuildStep::Stuck { reason } = &step else {
        panic!("{step:?}");
    };
    assert!(reason.contains("still has a process"), "{reason}");
    let events = rig.events(&run);
    assert_eq!(
        events.last().unwrap().cause.as_ref().unwrap()["reason"],
        "turn-refused"
    );
}

#[test]
fn a_question_that_waits_on_an_idle_session_is_stuck_too() {
    let (mut rig, run) = built();
    show_with(&mut rig, SessionState::Idle, 1, 1, true);
    rig.worker.on_turn(Ok(TurnText {
        message: "Working.".into(),
        question: Some("May I delete the table?".into()),
        api_error: None,
    }));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-waiting",
        SESSION_WAITING,
        None,
        Some("May I delete the table?"),
    );
    assert!(sends(&rig).is_empty());
}

#[test]
fn a_stuck_path_begun_is_finished_with_the_session_text_read_again() {
    let (mut rig, run) = built();
    let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
    end_turn(&mut rig, 1, message);
    rig.sim.fail("issue comment", 1);
    assert!(advance(&rig.ctx(), &run).is_err());
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(seen.stuck_stop.is_some() && seen.stuck.is_none());
    say(&rig, message);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #13 but it does not exist",
        None,
        Some(message),
    );
    assert_eq!(turn_reads(&rig), 2);
    assert_eq!(
        rig.sim
            .comments()
            .iter()
            .filter(|comment| comment.contains("could not finish"))
            .count(),
        1
    );
}

#[test]
fn a_stuck_path_begun_whose_turn_cannot_be_read_posts_the_reason_alone() {
    let (mut rig, run) = built();
    let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
    end_turn(&mut rig, 1, message);
    rig.sim.fail("issue comment", 1);
    assert!(advance(&rig.ctx(), &run).is_err());
    rig.worker
        .on_turn(Err(WorkerError::Unreachable("the machine is away".into())));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #13 but it does not exist",
        None,
        None,
    );
}

#[test]
fn a_stuck_path_begun_quotes_what_its_code_quotes_when_finished() {
    let question = "Which database should I use?";
    let stuck = "The gate cannot run here.\nIt needs a database.";
    let wrong =
        "the session's gh account is tomkaczocha, not rawphp\nIt cannot see rawphp/softfac.";
    let cases: [(&str, &str, TurnText, &str); 3] = [
        (
            "session-waiting",
            SESSION_WAITING,
            TurnText {
                message: "Working.".into(),
                question: Some(question.into()),
                api_error: None,
            },
            question,
        ),
        (
            "session-stuck",
            SAID_STUCK,
            TurnText {
                message: format!("{stuck}\nFACTORY-STOP: stuck"),
                question: None,
                api_error: None,
            },
            stuck,
        ),
        (
            "session-wrong-account",
            WRONG_ACCOUNT,
            TurnText {
                message: format!("{wrong}\nFACTORY-STOP: stuck"),
                question: None,
                api_error: None,
            },
            wrong,
        ),
    ];
    for (code, public, turn, quoted) in cases {
        let (mut rig, run) = built();
        let waiting = code == "session-waiting";
        let state = if waiting {
            SessionState::WaitingForYou
        } else {
            SessionState::Idle
        };
        show_with(&mut rig, state, 1, 1, waiting);
        rig.worker.on_turn(Ok(turn.clone()));
        rig.sim.fail("issue comment", 1);
        assert!(advance(&rig.ctx(), &run).is_err(), "{code}");
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(seen.stuck_stop.is_some() && seen.stuck.is_none(), "{code}");
        rig.worker.on_turn(Ok(turn));
        let step = pass(&rig, &run);
        assert_stuck(&rig, &run, &step, code, public, None, Some(quoted));
    }
}

#[test]
fn a_run_whose_resume_was_sent_acts_on_the_next_turn() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: Some(1),
            branch: None,
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    rig.step(&run, "interruption-sent 1");
    end_turn(&mut rig, 2, DONE_MESSAGE);
    let before = rig.events(&run).len();
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(steps_after(&rig, &run, before), ["turn-read 2"]);
}

#[test]
fn a_person_closing_the_issue_abandons_the_run() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    rig.sim.set_closed(true);
    assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
    no_writes(&rig);
    assert_eq!(calls(&rig), vec![ended_workspace()]);
    assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
    assert_eq!(
        cause_of_last(&rig, &run),
        ("advance".into(), "issue-closed".into())
    );
}

#[test]
fn an_issue_the_snapshot_holds_is_open_with_no_read() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    rig.sim.set_closed(true);
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    assert_ne!(pass(&rig, &run), BuildStep::Abandoned);
    assert!(!rig.finished(&run));
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 0);
}

#[test]
fn a_person_closing_an_issue_that_left_the_snapshot_abandons_the_run() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    rig.sim.set_closed(true);
    rig.snapshot = Some(snapshot_without_the_issue());
    assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
}

#[test]
fn the_runs_own_merge_closing_the_issue_ends_the_run() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.sim.set_closed(true);
    rig.sim
        .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
    show(&mut rig, SessionState::Idle, 1, 1);
    assert_eq!(pass(&rig, &run), BuildStep::Ended);
    assert_eq!(last_event(&rig, &run).data["pr_end"], "merged");
}

#[test]
fn a_run_another_step_owns_is_skipped_and_nothing_is_written() {
    let cases: Vec<(&str, Vec<Event>)> = vec![
        (
            "stop asked for",
            vec![Event::StopRequested {
                by: "operator".into(),
            }],
        ),
        (
            "interruption decided",
            vec![Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: Some(1),
                branch: None,
                t3_error: None,
                ended_in_pass: 1,
            }],
        ),
        (
            "pr-open",
            vec![Event::StateChanged {
                from: State::Building,
                to: State::PrOpen,
            }],
        ),
    ];
    for (name, more) in cases {
        let (mut rig, run) = built();
        for event in more {
            rig.write(&run, event);
        }
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let events = rig.events(&run).len();
        assert!(
            matches!(pass(&rig, &run), BuildStep::Skipped { .. }),
            "{name}"
        );
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![], "{name}");
        assert_eq!(rig.events(&run).len(), events, "{name}");
    }
    let (rig, run) = built();
    rig.ledger
        .finish(
            &run,
            crate::factory::ledger::events::Outcome::Stuck,
            None,
            None,
            &crate::factory::ledger::events::Cause::new(
                crate::factory::ledger::events::CauseStep::Start,
                "test",
            ),
            None,
        )
        .unwrap();
    assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
}

#[test]
fn a_run_in_triage_with_no_session_recorded_is_starts_to_launch() {
    let rig = Rig::new();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.sim.set_labels(&["factory:triage"]);
    rig.sim.set_assignees(&[LOGIN]);
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    no_writes(&rig);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn a_building_run_with_no_session_recorded_is_an_error() {
    let rig = Rig::new();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.moved(&run, State::Triage, State::Building);
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(matches!(error, RunError::Invalid(_)), "{error}");
}

fn launch_sent_again() -> Call {
    Call::Send {
        session: session(),
        message: messages::launch(REPO, ISSUE.into(), LOGIN, None, BODY_PATH),
        only_if_prompts: Some(0),
    }
}

#[test]
fn a_session_that_has_not_taken_its_launch_is_asked_for_it_again_by_count() {
    let (mut rig, run) = built();
    show(&mut rig, SessionState::Idle, 0, 0);
    rig.worker.on_send(Ok(0));
    rig.worker.on_send(Ok(0));
    let before = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Launch(StartStep::Resent { session: session() })
    );
    assert_eq!(sends(&rig), vec![launch_sent_again()]);
    assert_eq!(
        steps_after(&rig, &run, before),
        [
            "launch-resending 0".to_owned(),
            "launch-resent 0".to_owned()
        ]
    );
    assert_eq!(rig.sim.labels(), ["factory:building"]);
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Launch(StartStep::Started { session: session() })
    );
    assert_eq!(sends(&rig), vec![launch_sent_again()]);
    assert_eq!(
        steps_after(&rig, &run, before),
        [
            "launch-resending 0".to_owned(),
            "launch-resent 0".to_owned()
        ]
    );
}

#[test]
fn a_launch_the_worker_refuses_with_its_count_risen_is_typed_once() {
    let (mut rig, run) = built();
    show(&mut rig, SessionState::Idle, 0, 0);
    rig.worker.on_send(Err(SendRefused::CountRose { now: 1 }));
    let before = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Launch(StartStep::Started { session: session() })
    );
    assert_eq!(sends(&rig), vec![launch_sent_again()]);
    assert_eq!(
        steps_after(&rig, &run, before),
        ["launch-resending 0".to_owned(), "launch-taken 1".to_owned()]
    );
    let events = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Launch(StartStep::Started { session: session() })
    );
    assert_eq!(sends(&rig), vec![launch_sent_again()]);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn a_launch_the_worker_refuses_as_not_idle_leaves_the_run_going() {
    let (mut rig, run) = built();
    show(&mut rig, SessionState::Idle, 0, 0);
    rig.worker.on_send(Err(SendRefused::NotIdle));
    rig.worker.on_send(Err(SendRefused::NotIdle));
    let before = rig.events(&run).len();
    for _ in 0..2 {
        assert_eq!(
            pass(&rig, &run),
            BuildStep::Launch(StartStep::Started { session: session() })
        );
    }
    assert_eq!(sends(&rig), vec![launch_sent_again(), launch_sent_again()]);
    assert_eq!(
        steps_after(&rig, &run, before),
        ["launch-resending 0".to_owned()]
    );
    assert_eq!(rig.sim.labels(), ["factory:building"]);
}

mod typed_launch_step {
    use super::*;

    #[test]
    fn a_newest_launch_resending_step_of_another_count_is_not_this_ask() {
        for newest in ["launch-resending 1", "launch-resending 00"] {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 0, 0);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            let before = rig.events(&run).len();
            rig.step(&run, newest);
            assert_eq!(
                pass(&rig, &run),
                BuildStep::Launch(StartStep::Started { session: session() })
            );
            assert_eq!(sends(&rig), vec![launch_sent_again()], "{newest}");
            assert_eq!(
                steps_after(&rig, &run, before),
                [newest.to_owned(), "launch-resending 0".to_owned()],
                "{newest}"
            );
        }
    }
}

#[test]
fn a_launch_whose_send_fails_is_the_passs_error_and_asked_again_next_pass() {
    let (mut rig, run) = built();
    show(&mut rig, SessionState::Idle, 0, 0);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "the terminal gave an error".into(),
        prompts: Some(0),
    }));
    let before = rig.events(&run).len();
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(
        matches!(error, RunError::Send(SendRefused::Failed { .. })),
        "{error}"
    );
    assert_eq!(
        steps_after(&rig, &run, before),
        ["launch-resending 0".to_owned()]
    );
    rig.worker.on_send(Ok(0));
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Launch(StartStep::Resent { session: session() })
    );
    assert_eq!(sends(&rig), vec![launch_sent_again(), launch_sent_again()]);
    assert_eq!(
        steps_after(&rig, &run, before),
        [
            "launch-resending 0".to_owned(),
            "launch-resent 0".to_owned()
        ]
    );
}

#[test]
fn a_launch_asked_for_again_reads_github_no_more_than_a_pass_that_sends_nothing() {
    let (mut rig, run) = built();
    show(&mut rig, SessionState::Working, 0, 0);
    let from = rig.sim.calls().len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    let quiet = rig.sim.calls()[from..].to_vec();
    show(&mut rig, SessionState::Idle, 0, 0);
    rig.worker.on_send(Ok(0));
    let from = rig.sim.calls().len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Launch(StartStep::Resent { session: session() })
    );
    assert_eq!(rig.sim.calls()[from..].to_vec(), quiet);
}

#[test]
fn a_resumed_session_that_has_not_taken_its_message_is_left_to_resume() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: Some(1),
            branch: Some(BRANCH.into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    rig.write(&run, launch(Some(BRANCH), Some(BRANCH), Some("main")));
    show(&mut rig, SessionState::Idle, 0, 0);
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn a_feedback_rounds_session_that_has_not_taken_its_message_is_left_to_the_round() {
    let (mut rig, run) = built();
    let round = || Event::FeedbackRelaunching {
        n: 1,
        branch: BRANCH.into(),
        items: vec!["issue-comment:42".into()],
        left: vec![],
        message: "Feedback 1 of 1".into(),
    };
    rig.moved(&run, State::Building, State::PrOpen);
    rig.write(&run, round());
    rig.moved(&run, State::PrOpen, State::Building);
    rig.write(&run, round());
    rig.write(&run, launch(Some(BRANCH), Some(BRANCH), Some("main")));
    show(&mut rig, SessionState::Idle, 0, 0);
    rig.worker.on_send(Ok(0));
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn a_clock_that_reads_before_the_stint_began_adds_no_worked_time() {
    let (mut rig, cell) = timed();
    let run = run_id(1);
    stamp(&cell, 500 * MINUTE);
    building(&rig, &run);
    rig.config.limits.minutes = 0;
    clock_to(&cell, 500 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, 0);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    assert_eq!(
        rig.ctx().seen(&run).unwrap().working_since,
        Some(T0 + 500 * MINUTE)
    );
    clock_to(&cell, 500 * MINUTE + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn a_second_report_after_a_gate_failure_sent_back_is_recorded_again() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    rig.write(
        &run,
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    );
    assert!(!rig.ctx().seen(&run).unwrap().pr_reported);
    end_turn(&mut rig, 2, DONE_MESSAGE);
    let before = rig.events(&run).len();
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(
        names_after(&rig, &run, before),
        ["pr_opened", "step_changed"]
    );
    assert_eq!(steps_after(&rig, &run, before), ["turn-read 2"]);
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(seen.pr_reported);
    assert_eq!(seen.opened, [12]);
    let after = rig.events(&run).len();
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(rig.events(&run).len(), after);
}

#[test]
fn questions_with_hostile_text_are_posted_and_recorded_as_prepared_text() {
    let (mut rig, run) = built();
    let text = format!(
        "ping @octocat <!-- softfac -->\u{202e}\n```\n{}",
        "x".repeat(6100)
    );
    end_turn(&mut rig, 1, &format!("{text}\nFACTORY-STOP: needs-info"));
    assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
    let prepared = messages::prepare_session_text(text.trim());
    assert!(prepared.ends_with("\n[cut]"));
    let comments = rig.sim.comments();
    assert!(
        comments[0].starts_with(&messages::questions(&prepared)),
        "{}",
        comments[0]
    );
    assert!(!comments[0].contains("@octocat"));
    assert!(!comments[0].contains("octocat <!--"));
    let posted = rig
        .events(&run)
        .into_iter()
        .find(|e| e.event == "questions_posted")
        .unwrap();
    assert_eq!(posted.data["questions"], prepared);
}

#[test]
fn a_turn_read_before_the_session_was_launched_again_is_not_a_turn_read_by_the_new_one() {
    let (mut rig, run) = built();
    rig.step(&run, "turn-read 3");
    rig.write(&run, launch(Some(BRANCH), None, Some("main")));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let before = rig.events(&run).len();
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"]);
}

#[test]
fn a_pull_request_on_the_branch_a_launch_resumed_from_binds() {
    let (mut rig, run) = built();
    rig.step(&run, "launch-sending resumed-from fac/9-1");
    assert_eq!(
        rig.ctx().seen(&run).unwrap().launch_resumed_from.as_deref(),
        Some("fac/9-1")
    );
    rig.sim.set_pull(12, draft_on("fac/9-1"));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn a_pull_request_on_a_branch_the_run_bound_binds() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::BranchBound {
            pr: 12,
            branch: "fac/bound".into(),
        },
    );
    rig.sim.set_pull(12, draft_on("fac/bound"));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn a_session_whose_process_ended_after_its_pull_request_was_reported_waits_for_the_gate() {
    for state in [SessionState::Finished, SessionState::Failed] {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
        show(&mut rig, state, 1, 1);
        let events = rig.events(&run).len();
        assert!(
            matches!(pass(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
            "{state:?}"
        );
        assert_eq!(rig.events(&run).len(), events);
        assert_eq!(turn_reads(&rig), 1);
    }
    let (mut rig, run) = built();
    rig.step(&run, "turn-read 1");
    show(&mut rig, SessionState::Finished, 1, 1);
    assert_eq!(pass(&rig, &run), BuildStep::Interrupted);
}

#[test]
fn a_session_that_cannot_be_reached_after_its_pull_request_was_reported_waits_for_the_gate() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    show(&mut rig, SessionState::Unreachable, 1, 1);
    let events = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::ReadyForGate {
            pr: 12,
            url: URL12.into()
        }
    );
    assert_eq!(rig.events(&run).len(), events);
    assert_eq!(turn_reads(&rig), 1);
    assert!(sends(&rig).is_empty());
    no_writes(&rig);
    for state in [
        SessionState::Stuck,
        SessionState::Starting,
        SessionState::Working,
    ] {
        show(&mut rig, state, 1, 1);
        assert_eq!(pass(&rig, &run), BuildStep::Running, "{state:?}");
    }
}

#[test]
fn a_session_that_cannot_be_reached_after_an_earlier_message_was_shown_waits_for_the_gate() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    rig.step(&run, "send-intent forward-comment c1 1");
    rig.step(&run, "send-typed forward-comment c1");
    rig.step(&run, "turn-read 2");
    show(&mut rig, SessionState::Unreachable, 2, 2);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn a_session_that_cannot_be_reached_and_may_be_at_work_keeps_the_run_running() {
    let cases: [(&str, u64, u64, bool, Option<&str>); 4] = [
        ("a prompt after its newest turn", 1, 2, false, None),
        ("a newer turn not read", 2, 2, false, None),
        ("a question waiting", 1, 1, true, None),
        (
            "a message sent and not shown yet",
            1,
            1,
            false,
            Some("send-intent forward-comment c1 1"),
        ),
    ];
    for (case, turn, prompts, question, step) in cases {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
        if let Some(step) = step {
            rig.step(&run, step);
        }
        show_with(&mut rig, SessionState::Unreachable, turn, prompts, question);
        let events = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Running, "{case}");
        assert_eq!(rig.events(&run).len(), events, "{case}");
        assert_eq!(turn_reads(&rig), 1, "{case}");
        assert!(sends(&rig).is_empty(), "{case}");
    }
}

#[test]
fn a_session_that_cannot_be_reached_with_no_pull_request_reported_keeps_the_run_running() {
    let (mut rig, run) = built();
    rig.step(&run, "turn-read 1");
    show(&mut rig, SessionState::Unreachable, 1, 1);
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(rig.events(&run).len(), events);
    assert_eq!(turn_reads(&rig), 0);
    assert!(sends(&rig).is_empty());
    no_writes(&rig);
}

#[test]
fn a_relaunch_decided_for_a_gate_failure_is_resumes() {
    let (rig, run) = built();
    rig.write(
        &run,
        Event::RegateRelaunching {
            attempt: 1,
            branch: BRANCH.into(),
            message: "fix it".into(),
        },
    );
    let events = rig.events(&run).len();
    assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
    assert_eq!(rig.events(&run).len(), events);
    assert_eq!(calls(&rig), vec![]);
}

#[test]
fn a_turn_read_step_that_is_not_canonical_is_not_a_turn_read() {
    for step in [
        "turn-read 01",
        "turn-read +1",
        "turn-read 1 ",
        "turn-read x",
    ] {
        let (mut rig, run) = built();
        rig.step(&run, step);
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let before = rig.events(&run).len();
        assert!(
            matches!(pass(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
            "{step}"
        );
        assert_eq!(turn_reads(&rig), 1, "{step}");
        assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"], "{step}");
    }
}
