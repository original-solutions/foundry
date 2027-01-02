use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use foundry_proto::factory::SessionTurn;
use foundry_proto::ids::{SessionId, WorkspaceId};

use foundry_proto::state::SessionState;

use super::super::progress::excused_in;
use super::super::testing::*;
use super::*;
use crate::factory::github::{Hiding, TrackerError};
use crate::factory::ledger::events::{Event, ResumedFrom};
use crate::factory::ledger::testing::T0;
use crate::factory::lifecycle::State;
use crate::factory::messages::{self, SESSION_GONE, TIME_LIMIT, WRONG_ACCOUNT, WorkLeft, reminder};
use crate::factory::worker::{Call, StoreView, WorkerError};
use crate::sessions::factory::{BODY_PATH, FactoryStart, SendRefused};
use crate::sessions::result_line::{
    MALFORMED_URL, NO_MESSAGE, NO_QUESTIONS, NO_RESULT_LINE, NOT_ON_REPO, SAID_STUCK,
};
use crate::sessions::turns::TurnText;

const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
const WORKSPACE: &str = "00000000-0000-0000-0000-000000000a11";
const BRANCH: &str = "fac/8-1";
const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
const DONE_MESSAGE: &str = "Opened it.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/12";
const WORKING_MESSAGE: &str = "I am still working on it.";
const QUESTIONS: &str = "1. Which database?\n2. Which port?";
const MINUTE: u64 = 60_000;
const LIMIT_MS: u64 = 90 * MINUTE;

fn session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e5))
}

fn workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa11))
}

fn machine() -> foundry_proto::ids::MachineId {
    foundry_proto::ids::MachineId(uuid::Uuid::from_u128(0x2))
}

fn launch(branch: Option<&str>, resumed: Option<&str>, base: Option<&str>) -> Event {
    Event::SessionLaunched {
        thread_id: SESSION.into(),
        worktree: Some(WORKSPACE.into()),
        branch: branch.map(str::to_owned),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: resumed.map(|branch| ResumedFrom {
            run: "rawphp__softfac__7__1".into(),
            branch: branch.into(),
        }),
        base: base.map(str::to_owned),
        title: Some("Make it faster".into()),
    }
}

fn claimed_and_launched(rig: &Rig, run: &RunId, launch: Event, rechecked: bool) {
    rig.step(run, &format!("approved {LABELED_AT}"));
    rig.write(
        run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(run, State::Ready, State::Triage);
    rig.step(run, &format!("workspace-created {WORKSPACE}"));
    if rechecked {
        rig.step(run, "approval-rechecked");
    }
    rig.write(run, launch);
    rig.sim.set_labels(&["factory:triage"]);
    rig.sim.set_assignees(&[LOGIN]);
}

fn started_with(rig: &Rig, run: &RunId, launch: Event) {
    claimed_and_launched(rig, run, launch, true);
}

fn building_with(rig: &Rig, run: &RunId, launch: Event) {
    started_with(rig, run, launch);
    rig.moved(run, State::Triage, State::Building);
    rig.sim.set_labels(&["factory:building"]);
}

fn building(rig: &Rig, run: &RunId) {
    building_with(rig, run, launch(Some(BRANCH), None, Some("main")));
}

fn draft_on(head: &str) -> SimPull {
    SimPull {
        state: "OPEN",
        draft: true,
        head: head.into(),
        base: "main".into(),
        cross: false,
    }
}

fn start_the_session(rig: &Rig) {
    rig.worker.on_start_session(Ok(session()));
    rig.ctx()
        .start_session(
            workspace(),
            FactoryStart {
                builder: String::new(),
                project: project_id(),
                login: LOGIN.into(),
                model: "opus".into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            },
            reminder(),
        )
        .unwrap();
}

fn built() -> (Rig, RunId) {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.sim.set_pull(12, draft_on(BRANCH));
    start_the_session(&rig);
    (rig, run)
}

fn show_with(rig: &mut Rig, state: SessionState, turn: u64, prompts: u64, question: bool) {
    let mut view = StoreView::builder()
        .online(rig.machine)
        .session(session_record(machine(), session(), workspace(), state));
    if turn > 0 {
        view = view.turn(SessionTurn {
            session: session(),
            workspace: workspace(),
            project: project_id(),
            turn,
            prompts,
            question,
        });
    }
    rig.view = view.build();
}

fn show(rig: &mut Rig, state: SessionState, turn: u64, prompts: u64) {
    show_with(rig, state, turn, prompts, false);
}

fn say(rig: &Rig, message: &str) {
    rig.worker.on_turn(Ok(TurnText {
        message: message.into(),
        question: None,
        api_error: None,
    }));
}

fn end_turn(rig: &mut Rig, turn: u64, message: &str) {
    show(rig, SessionState::Idle, turn, turn);
    say(rig, message);
}

fn pass(rig: &Rig, run: &RunId) -> BuildStep {
    advance(&rig.ctx(), run).unwrap()
}

fn calls(rig: &Rig) -> Vec<Call> {
    rig.worker
        .calls()
        .into_iter()
        .filter(|call| !matches!(call, Call::StartSession { .. }))
        .collect()
}

fn turn_reads(rig: &Rig) -> usize {
    calls(rig)
        .iter()
        .filter(|call| matches!(call, Call::Turn { .. }))
        .count()
}

fn sends(rig: &Rig) -> Vec<Call> {
    calls(rig)
        .into_iter()
        .filter(|call| matches!(call, Call::Send { .. }))
        .collect()
}

fn reminder_sent(prompts: u64) -> Call {
    Call::Send {
        session: session(),
        message: reminder(),
        only_if_prompts: Some(prompts),
    }
}

fn ended_workspace() -> Call {
    Call::EndSessions {
        workspace: workspace(),
    }
}

fn archived() -> Call {
    Call::Archive {
        workspace: workspace(),
    }
}

fn names_after(rig: &Rig, run: &RunId, from: usize) -> Vec<String> {
    rig.names(run).split_off(from)
}

fn steps_after(rig: &Rig, run: &RunId, from: usize) -> Vec<String> {
    all_steps_after(rig, run, from)
        .into_iter()
        .filter(|step| !step.starts_with("send-"))
        .collect()
}

fn all_steps_after(rig: &Rig, run: &RunId, from: usize) -> Vec<String> {
    rig.events(run)
        .into_iter()
        .skip(from)
        .filter(|e| e.event == "step_changed")
        .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
        .collect()
}

fn cause_of_last(rig: &Rig, run: &RunId) -> (String, String) {
    let events = rig.events(run);
    let cause = events.last().and_then(|e| e.cause.clone()).unwrap();
    (
        cause["step"].as_str().unwrap().to_owned(),
        cause["reason"].as_str().unwrap().to_owned(),
    )
}

fn last_event(rig: &Rig, run: &RunId) -> foundry_proto::factory::RunEvent {
    rig.events(run).pop().unwrap()
}

fn no_writes(rig: &Rig) {
    assert_eq!(rig.sim.writes(), Vec::<String>::new());
}

fn stuck_machine(rig: &Rig, run: &RunId) -> Option<String> {
    let seen = rig.ctx().seen(run).unwrap();
    crate::factory::runs::progress::stuck_machine(&seen)
        .map(|machine| rig.ctx().target_name(machine))
}

#[track_caller]
fn assert_stuck(
    rig: &Rig,
    run: &RunId,
    step: &BuildStep,
    code: &str,
    public: &str,
    detail: Option<&str>,
    text: Option<&str>,
) {
    let prepared = text.map(messages::prepare_session_text);
    let words = detail.unwrap_or(public);
    let recorded = match &prepared {
        Some(text) => format!("{words}\n\n{text}"),
        None => words.to_owned(),
    };
    assert_eq!(
        step,
        &BuildStep::Stuck {
            reason: recorded.clone()
        }
    );
    let comment = rig
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .expect("a stuck comment");
    assert!(
        comment.starts_with(&messages::stuck(
            public,
            prepared.as_deref(),
            None,
            stuck_machine(rig, run).as_deref()
        )),
        "{comment}"
    );
    let events = rig.events(run);
    let stuck = events
        .iter()
        .find(|e| e.event == "stuck")
        .expect("a stuck line");
    assert_eq!(stuck.data["reason"], recorded);
    let last = events.last().unwrap();
    assert_eq!(last.event, "finished");
    assert_eq!(last.data["outcome"], "stuck");
    assert_eq!(last.cause.as_ref().unwrap()["reason"], code);
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.sim.assignees().is_empty());
    assert!(calls(rig).contains(&ended_workspace()));
    assert!(!calls(rig).contains(&archived()));
}

fn reminded_run(message: &str) -> (Rig, RunId) {
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    rig.step(&run, "result-line-reminded");
    rig.step(&run, "turn-read 1");
    end_turn(&mut rig, 2, message);
    (rig, run)
}

fn waiting_in_needs_info() -> (Rig, RunId) {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.write(
        &run,
        Event::QuestionsPosted {
            questions: "Which one?".into(),
        },
    );
    rig.moved(&run, State::Building, State::NeedsInfo);
    rig.sim.set_labels(&["factory:needs-info"]);
    rig.sim.set_assignees(&[]);
    (rig, run)
}

mod advance_while_the_session_works {
    use super::*;

    #[test]
    fn does_nothing_while_the_run_is_active_even_for_a_message_that_looks_final() {
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::Unreachable,
        ] {
            let (mut rig, run) = built();
            show(&mut rig, state, 1, 1);
            say(&rig, DONE_MESSAGE);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Running, "{state:?}");
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![], "{state:?}");
            assert_eq!(rig.events(&run).len(), before, "{state:?}");
        }
    }

    #[test]
    fn leaves_a_run_in_triage_to_start_until_the_text_was_checked_again() {
        let mut rig = Rig::new();
        let run = run_id(1);
        claimed_and_launched(&rig, &run, launch(Some(BRANCH), None, Some("main")), false);
        show(&mut rig, SessionState::Working, 1, 1);
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Running);
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(rig.events(&run).len(), before);
    }

    #[test]
    fn moves_a_rechecked_run_in_triage_to_building_then_reads_the_session() {
        let mut rig = Rig::new();
        let run = run_id(1);
        started_with(&rig, &run, launch(Some(BRANCH), None, Some("main")));
        show(&mut rig, SessionState::Working, 1, 1);
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Running);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert_eq!(names_after(&rig, &run, before), ["state_changed"]);
        assert_eq!(
            cause_of_last(&rig, &run),
            ("advance".into(), "session-started".into())
        );
    }
}

fn pull(state: &'static str, draft: bool, head: &str, base: &str, cross: bool) -> SimPull {
    SimPull {
        state,
        draft,
        head: head.into(),
        base: base.into(),
        cross,
    }
}

fn joined(words: &str, text: &str) -> String {
    format!("{words}\n\n{}", messages::prepare_session_text(text))
}

mod advance_done;

mod advance_while_a_gate_failure_is_owed_to_the_session {
    use super::*;

    fn sent_back_unrecorded() -> (Rig, RunId) {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, DONE_MESSAGE);
        pass(&rig, &run);
        rig.step(&run, "gate-failing 1 command");
        rig.step(&run, "gate-sending 1 1");
        (rig, run)
    }

    fn ready() -> BuildStep {
        BuildStep::ReadyForGate {
            pr: 12,
            url: URL12.into(),
        }
    }

    #[test]
    fn an_idle_sessions_newer_turn_is_left_unread_for_the_gate() {
        let (mut rig, run) = sent_back_unrecorded();
        end_turn(&mut rig, 2, DONE_MESSAGE);
        let before = rig.events(&run).len();
        let reads = turn_reads(&rig);
        assert_eq!(pass(&rig, &run), ready());
        assert_eq!(rig.events(&run).len(), before);
        assert_eq!(turn_reads(&rig), reads);
        no_writes(&rig);
    }

    #[test]
    fn an_ended_sessions_newer_turn_is_left_unread_for_the_gate() {
        for state in [SessionState::Finished, SessionState::Failed] {
            let (mut rig, run) = sent_back_unrecorded();
            show(&mut rig, state, 2, 2);
            say(&rig, DONE_MESSAGE);
            let before = rig.events(&run).len();
            let reads = turn_reads(&rig);
            assert_eq!(pass(&rig, &run), ready(), "{state:?}");
            assert_eq!(rig.events(&run).len(), before, "{state:?}");
            assert_eq!(turn_reads(&rig), reads, "{state:?}");
            no_writes(&rig);
        }
    }

    #[test]
    fn an_ended_sessions_unfinished_turn_goes_to_resume_once_the_send_back_is_recorded() {
        for state in [SessionState::Finished, SessionState::Failed] {
            let (mut rig, run) = sent_back_unrecorded();
            show(&mut rig, state, 2, 2);
            say(&rig, "Still working on the failing test.");
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), ready(), "{state:?}");
            assert_eq!(rig.events(&run).len(), before, "{state:?}");
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Interrupted, "{state:?}");
            assert_eq!(rig.events(&run).len(), before, "{state:?}");
            no_writes(&rig);
        }
    }

    #[test]
    fn an_idle_session_asking_a_question_still_goes_stuck() {
        let (mut rig, run) = sent_back_unrecorded();
        show_with(&mut rig, SessionState::Idle, 2, 2, true);
        rig.worker.on_turn(Ok(TurnText {
            message: String::new(),
            question: Some("Which one?".into()),
            api_error: None,
        }));
        let step = pass(&rig, &run);
        assert!(matches!(step, BuildStep::Stuck { .. }), "{step:?}");
    }

    #[test]
    fn the_turn_is_read_once_the_send_back_is_recorded() {
        let (mut rig, run) = sent_back_unrecorded();
        end_turn(&mut rig, 2, DONE_MESSAGE);
        pass(&rig, &run);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), ready());
        assert_eq!(
            names_after(&rig, &run, before),
            ["pr_opened", "step_changed"]
        );
        assert_eq!(steps_after(&rig, &run, before), ["turn-read 2"]);
    }

    #[test]
    fn a_session_at_work_is_still_running() {
        let (mut rig, run) = sent_back_unrecorded();
        show(&mut rig, SessionState::Working, 2, 2);
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Running);
        assert_eq!(rig.events(&run).len(), before);
    }
}

mod advance_a_resumed_runs_pull_request {
    use super::*;

    fn resumed() -> (Rig, RunId) {
        let rig = Rig::new();
        let run = run_id(1);
        building_with(
            &rig,
            &run,
            launch(Some(BRANCH), Some("fac/7-1"), Some("main")),
        );
        (rig, run)
    }

    #[test]
    fn is_accepted_from_the_branch_the_run_resumed_from() {
        let (mut rig, run) = resumed();
        rig.sim.set_pull(12, draft_on("fac/7-1"));
        let before = rig.events(&run).len();
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
        assert_eq!(
            names_after(&rig, &run, before),
            ["pr_opened", "step_changed"]
        );
    }

    #[test]
    fn is_still_accepted_from_the_runs_own_branch() {
        let (mut rig, run) = resumed();
        rig.sim.set_pull(12, draft_on(BRANCH));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
    }

    #[test]
    fn is_refused_from_a_third_branch() {
        let (mut rig, run) = resumed();
        rig.sim.set_pull(12, draft_on("someone/else"));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let BuildStep::Stuck { reason } = pass(&rig, &run) else {
            panic!("expected a stuck run");
        };
        assert!(
                reason.starts_with(
                    "the session reported PR #12 but its branch someone/else is not this session's branch"
                ),
                "{reason}"
            );
    }
}

fn needs_info_calls() -> Vec<Call> {
    vec![
        Call::Turn {
            session: session(),
            n: 1,
        },
        ended_workspace(),
        archived(),
    ]
}

fn questions_comments(rig: &Rig) -> usize {
    rig.sim
        .comments()
        .iter()
        .filter(|comment| comment.contains("The factory needs answers"))
        .count()
}

mod advance_questions {
    use super::*;

    #[test]
    fn posts_them_releases_the_issue_and_ends_the_run() {
        let (mut rig, run) = built();
        let before = rig.events(&run).len();
        end_turn(
            &mut rig,
            1,
            &format!("{QUESTIONS}\nFACTORY-STOP: needs-info"),
        );
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        let comments = rig.sim.comments();
        assert!(
            comments[0].starts_with(&messages::questions(&messages::prepare_session_text(
                QUESTIONS
            ))),
            "{}",
            comments[0]
        );
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
        assert!(rig.sim.assignees().is_empty());
        assert_eq!(calls(&rig), needs_info_calls());
        assert_eq!(
            names_after(&rig, &run, before),
            [
                "step_changed",
                "questions_posted",
                "state_changed",
                "finished"
            ]
        );
        let finished = last_event(&rig, &run);
        assert_eq!(finished.data["outcome"], "needs-info");
        assert_eq!(
            cause_of_last(&rig, &run),
            ("advance".into(), "questions-asked".into())
        );
    }

    #[test]
    fn with_no_questions_is_stuck() {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, "FACTORY-STOP: needs-info");
        let step = pass(&rig, &run);
        assert_stuck(&rig, &run, &step, "session-stuck", NO_QUESTIONS, None, None);
    }

    #[test]
    fn are_not_asked_by_a_run_that_ended_badly() {
        for state in [SessionState::Failed, SessionState::Finished] {
            let (mut rig, run) = built();
            show(&mut rig, state, 1, 1);
            say(&rig, "Why?\nFACTORY-STOP: needs-info");
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::Interrupted, "{state:?}");
            no_writes(&rig);
            assert_eq!(rig.events(&run).len(), before, "{state:?}");
            assert!(sends(&rig).is_empty());
        }
    }

    #[test]
    fn fail_with_the_comment_as_a_runner_error_that_a_retry_can_finish() {
        let (mut rig, run) = built();
        let message = "Which one?\nFACTORY-STOP: needs-info";
        end_turn(&mut rig, 1, message);
        rig.sim.fail("issue comment", 1);
        let before = rig.events(&run).len();
        assert!(matches!(
            advance(&rig.ctx(), &run).unwrap_err(),
            RunError::Tracker(_)
        ));
        assert_eq!(names_after(&rig, &run, before), ["step_changed"]);
        assert_eq!(questions_comments(&rig), 0);
        say(&rig, message);
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        assert_eq!(questions_comments(&rig), 1);
    }

    #[test]
    fn already_posted_are_not_posted_again_by_the_next_call() {
        let (mut rig, run) = built();
        let message = "Which one?\nFACTORY-STOP: needs-info";
        end_turn(&mut rig, 1, message);
        rig.sim.fail("--add-label", 1);
        assert!(matches!(
            advance(&rig.ctx(), &run).unwrap_err(),
            RunError::Tracker(_)
        ));
        assert_eq!(questions_comments(&rig), 1);
        say(&rig, message);
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        assert_eq!(questions_comments(&rig), 1);
    }

    #[test]
    fn cut_short_after_they_are_posted_are_finished_from_the_ledger_whatever_the_session_shows() {
        type Shape = (&'static str, fn(&mut Rig));
        let shapes: [Shape; 6] = [
            ("finished", |rig| show(rig, SessionState::Finished, 1, 1)),
            ("failed", |rig| show(rig, SessionState::Failed, 1, 1)),
            ("working", |rig| show(rig, SessionState::Working, 2, 2)),
            ("waiting", |rig| {
                show(rig, SessionState::WaitingForYou, 2, 2);
            }),
            ("asking", |rig| {
                show_with(rig, SessionState::Idle, 2, 2, true);
            }),
            ("gone", |rig| {
                rig.view = StoreView::builder().online(rig.machine).build();
            }),
        ];
        for (shape, session_ends) in shapes {
            let (mut rig, run) = built();
            let message = "Which one?\nFACTORY-STOP: needs-info";
            end_turn(&mut rig, 1, message);
            rig.sim.fail("--add-label", 1);
            assert!(
                matches!(advance(&rig.ctx(), &run).unwrap_err(), RunError::Tracker(_)),
                "{shape}"
            );
            assert!(
                rig.names(&run).contains(&"questions_posted".to_string()),
                "{shape}"
            );
            assert_eq!(rig.sim.labels(), ["factory:building"], "{shape}");
            session_ends(&mut rig);
            let before = rig.events(&run).len();
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo, "{shape}");
            assert_eq!(questions_comments(&rig), 1, "{shape}");
            assert_eq!(rig.sim.labels(), ["factory:needs-info"], "{shape}");
            assert!(rig.sim.assignees().is_empty(), "{shape}");
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .any(|comment| comment.contains("**Factory status:** needs-info")),
                "{shape}"
            );
            assert_eq!(calls(&rig), needs_info_calls(), "{shape}");
            assert_eq!(
                names_after(&rig, &run, before),
                ["state_changed", "finished"],
                "{shape}"
            );
            assert_eq!(
                last_event(&rig, &run).data["outcome"],
                "needs-info",
                "{shape}"
            );
            assert_eq!(
                cause_of_last(&rig, &run),
                ("advance".into(), "questions-asked".into()),
                "{shape}"
            );
        }
    }
}

mod the_pull_request_a_stop_leaves;

mod advance_a_run_left_in_needs_info {
    use super::*;

    #[test]
    fn is_ended_without_posting_the_questions_again() {
        let (rig, run) = waiting_in_needs_info();
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        no_writes(&rig);
        assert_eq!(issue_reads(&rig.sim.calls()), 1);
        assert_eq!(calls(&rig), vec![ended_workspace(), archived()]);
        assert_eq!(names_after(&rig, &run, before), ["finished"]);
        assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
        assert_eq!(
            cause_of_last(&rig, &run),
            ("advance".into(), "questions-asked".into())
        );
    }

    #[test]
    fn is_not_carried_out_as_stuck_by_a_decision_an_older_version_recorded() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::QuestionsPosted {
                questions: "Which one?".into(),
            },
        );
        rig.write(
            &run,
            Event::Stuck {
                reason: "the questions went unanswered".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        rig.moved(&run, State::Building, State::NeedsInfo);
        rig.sim.set_labels(&["factory:needs-info"]);
        rig.sim.set_assignees(&[]);
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        no_writes(&rig);
        assert_eq!(issue_reads(&rig.sim.calls()), 1);
        assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
    }

    #[test]
    fn whose_issue_a_person_changed_is_ended_and_the_issue_left_alone() {
        let cases: [(&[&str], &[&str]); 6] = [
            (&["factory:building"], &["someone"]),
            (&["factory:building"], &[LOGIN, "someone"]),
            (&["factory:building"], &[]),
            (&["factory:ready"], &[]),
            (&["factory:stuck"], &[LOGIN]),
            (&[], &[LOGIN]),
        ];
        for (labels, assignees) in cases {
            let (rig, run) = waiting_in_needs_info();
            rig.sim.set_labels(labels);
            rig.sim.set_assignees(assignees);
            assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo, "{labels:?}");
            no_writes(&rig);
            assert_eq!(issue_reads(&rig.sim.calls()), 1, "{labels:?} {assignees:?}");
            assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
        }
    }

    #[test]
    fn an_old_claim_assigned_to_another_login_of_the_project_is_released() {
        let (mut rig, run) = waiting_in_needs_info();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        rig.sim.set_labels(&["factory:building"]);
        rig.sim.set_assignees(&[LOGIN]);
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
        assert!(rig.sim.assignees().is_empty(), "{:?}", rig.sim.assignees());
    }

    #[test]
    fn that_an_older_version_claimed_back_before_its_marker_is_given_the_issue_back() {
        let (rig, run) = waiting_in_needs_info();
        rig.sim.set_labels(&["factory:building"]);
        rig.sim.set_assignees(&["SoftFac-Bot"]);
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
        assert!(
            rig.sim
                .writes()
                .iter()
                .any(|write| write.contains(&format!("--remove-assignee {LOGIN}"))),
            "{:?}",
            rig.sim.writes()
        );
        assert_eq!(calls(&rig), vec![ended_workspace(), archived()]);
        assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
    }

    #[test]
    fn whose_issue_the_snapshot_shows_as_left_by_an_older_version_is_released_only_on_a_live_read()
    {
        let (mut rig, run) = waiting_in_needs_info();
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        no_writes(&rig);
        assert_eq!(issue_reads(&rig.sim.calls()), 1);
        assert_eq!(last_event(&rig, &run).data["outcome"], "needs-info");
    }

    #[test]
    fn whose_issue_the_release_reads_closed_has_nothing_written() {
        let (mut rig, run) = waiting_in_needs_info();
        rig.sim.set_labels(&["factory:building"]);
        rig.sim.set_assignees(&[LOGIN]);
        rig.sim.set_closed(true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        no_writes(&rig);
        assert_eq!(issue_reads(&rig.sim.calls()), 1);
    }

    #[test]
    fn that_is_ended_is_not_ended_again() {
        let (rig, run) = waiting_in_needs_info();
        pass(&rig, &run);
        let events = rig.events(&run).len();
        let worker = calls(&rig).len();
        let github = rig.sim.calls().len();
        assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
        assert_eq!(calls(&rig).len(), worker);
        assert_eq!(rig.sim.calls().len(), github);
        assert_eq!(rig.events(&run).len(), events);
    }

    #[test]
    fn stays_open_for_the_next_call_when_the_archive_fails() {
        let (rig, run) = waiting_in_needs_info();
        rig.worker
            .on_archive(Err(WorkerError::Failed("the machine said no".into())));
        assert!(matches!(
            advance(&rig.ctx(), &run).unwrap_err(),
            RunError::Worker(_)
        ));
        assert!(!rig.finished(&run));
        assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
        assert!(rig.finished(&run));
    }
}

mod advance_stuck;

mod advance_the_result_line_reminder;

mod session_api_error {
    use super::*;
    use crate::factory::ledger::list::holds_slot;

    const FAILED: &str = "API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down (last error: rate_limit_error: ...) (reset after 12h28m52s)";

    fn failed_turn() -> TurnText {
        TurnText {
            message: FAILED.into(),
            question: None,
            api_error: Some("rate_limit".into()),
        }
    }

    fn public() -> String {
        messages::output_reason(messages::MODEL_REQUEST_FAILED, FAILED)
    }

    #[test]
    fn an_idle_session_whose_turn_ended_on_an_api_error_goes_stuck_at_once_with_no_reminder() {
        let (mut rig, run) = built();
        show(&mut rig, SessionState::Idle, 1, 1);
        rig.worker.on_turn(Ok(failed_turn()));
        let holding = |rig: &Rig| {
            rig.ctx()
                .ledger
                .runs(REPO)
                .unwrap()
                .iter()
                .any(|info| info.id == run && holds_slot(info))
        };
        assert!(holding(&rig));
        let step = pass(&rig, &run);
        assert!(
                public().starts_with(&format!(
                    "{}: `API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down",
                    messages::MODEL_REQUEST_FAILED
                )),
                "{}",
                public()
            );
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-api-error",
            &public(),
            None,
            Some(FAILED),
        );
        assert!(sends(&rig).is_empty());
        assert!(
            !rig.steps(&run)
                .iter()
                .any(|step| step.starts_with("result-line-reminding"))
        );
        assert!(!holding(&rig));
    }

    #[test]
    fn a_failed_model_request_wins_over_a_result_line_in_the_same_turn() {
        let (mut rig, run) = built();
        show(&mut rig, SessionState::Idle, 1, 1);
        let message = format!("{FAILED}\nFACTORY-DONE: https://github.com/{REPO}/pull/12");
        rig.worker.on_turn(Ok(TurnText {
            message: message.clone(),
            question: None,
            api_error: Some("rate_limit".into()),
        }));
        let step = pass(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-api-error",
            &messages::output_reason(messages::MODEL_REQUEST_FAILED, &message),
            None,
            Some(&message),
        );
        assert!(sends(&rig).is_empty());
    }

    #[test]
    fn the_answer_to_a_reminder_that_ended_on_an_api_error_says_so() {
        let (mut rig, run) = built();
        rig.step(&run, "result-line-reminding 1");
        rig.step(&run, "result-line-reminded");
        rig.step(&run, "turn-read 1");
        show(&mut rig, SessionState::Idle, 2, 2);
        rig.worker.on_turn(Ok(failed_turn()));
        let step = pass(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-api-error",
            &public(),
            None,
            Some(FAILED),
        );
        assert!(sends(&rig).is_empty());
    }

    #[test]
    fn a_stuck_path_begun_on_an_api_error_quotes_the_turn_again_when_finished() {
        let (mut rig, run) = built();
        show(&mut rig, SessionState::Idle, 1, 1);
        rig.worker.on_turn(Ok(failed_turn()));
        rig.sim.fail("issue comment", 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(seen.stuck_stop.is_some() && seen.stuck.is_none());
        rig.worker.on_turn(Ok(failed_turn()));
        let step = pass(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-api-error",
            &public(),
            None,
            Some(FAILED),
        );
    }
}

mod server_error_retry;

mod codex_builds;

mod director {
    use super::*;
    use crate::factory::runs::recorded_decision;

    const FAILED: &str = "API Error: the model request failed";

    fn failed_turn(kind: &str) -> TurnText {
        TurnText {
            message: FAILED.into(),
            question: None,
            api_error: Some(kind.into()),
        }
    }

    fn recorded(rig: &Rig, run: &RunId, step: &BuildStep) -> (String, Option<String>) {
        assert!(matches!(step, BuildStep::Stuck { .. }), "{step:?}");
        let seen = rig.ctx().seen(run).unwrap();
        let decision = recorded_decision(run, &seen)
            .unwrap()
            .expect("a stuck-stop decision");
        (decision.code.as_str().to_owned(), decision.stop.api_error)
    }

    #[test]
    fn a_model_error_that_is_not_a_server_error_records_its_kind_on_the_stuck_stop() {
        for kind in ["rate_limit", "unknown"] {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 1, 1);
            rig.worker.on_turn(Ok(failed_turn(kind)));
            let step = pass(&rig, &run);
            assert_eq!(
                recorded(&rig, &run, &step),
                ("session-api-error".to_owned(), Some(kind.to_owned()))
            );
        }
    }

    #[test]
    fn a_server_error_after_the_retries_were_used_up_records_its_kind_on_the_stuck_stop() {
        let (mut rig, run) = built();
        rig.step(&run, "server-error-retry 12 of 12 turn 1");
        rig.step(&run, "turn-read 1");
        show(&mut rig, SessionState::Idle, 2, 2);
        rig.worker.on_turn(Ok(failed_turn("server_error")));
        let step = pass(&rig, &run);
        assert_eq!(
            step,
            BuildStep::Stuck {
                reason: format!(
                    "{}\n\n{}",
                    messages::output_reason(
                        &messages::model_request_failed_after_retries(),
                        FAILED
                    ),
                    messages::prepare_session_text(FAILED)
                )
            }
        );
        assert_eq!(
            recorded(&rig, &run, &step),
            (
                "session-api-error".to_owned(),
                Some("server_error".to_owned())
            )
        );
    }

    #[test]
    fn a_server_error_whose_retry_send_was_refused_records_its_kind_on_the_stuck_stop() {
        for refused in [SendRefused::SecretsUnreadable, SendRefused::BodyWithoutPath] {
            let (mut rig, run) = built();
            show(&mut rig, SessionState::Idle, 1, 1);
            rig.worker.on_turn(Ok(failed_turn("server_error")));
            rig.worker.on_turn(Ok(failed_turn("server_error")));
            rig.worker.on_send(Err(refused));
            let step = advance(&rig.ctx(), &run).unwrap();
            assert_eq!(
                recorded(&rig, &run, &step),
                (
                    "session-api-error".to_owned(),
                    Some("server_error".to_owned())
                )
            );
        }
    }

    #[test]
    fn a_stop_that_is_not_a_model_error_records_no_kind() {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, "I could not do it\nFACTORY-STOP: stuck");
        let step = pass(&rig, &run);
        assert_eq!(
            recorded(&rig, &run, &step),
            ("session-stuck".to_owned(), None)
        );
    }
}

fn timed() -> (Rig, Arc<AtomicU64>) {
    let mut rig = Rig::new();
    let (dir, store) = crate::factory::ledger::testing::open_store();
    let cell = Arc::new(AtomicU64::new(T0));
    let wall = cell.clone();
    rig.ledger = crate::factory::ledger::testing::ledger(
        &store,
        foundry_proto::ids::MachineId(uuid::Uuid::from_u128(0x1)),
        1,
        Arc::new(move || wall.load(Ordering::SeqCst)),
    );
    rig._dir = dir;
    (rig, cell)
}

fn stamp(cell: &AtomicU64, ms: u64) {
    cell.store(T0 + ms, Ordering::SeqCst);
}

fn clock_to(cell: &AtomicU64, ms: u64) {
    cell.store(T0 + ms, Ordering::SeqCst);
}

fn try_limit(rig: &Rig, run: &RunId, cell: &AtomicU64) -> Result<LimitStep, RunError> {
    time_limit_at(&rig.ctx(), run, cell.load(Ordering::SeqCst), &[])
}

fn timed_built() -> (Rig, RunId, Arc<AtomicU64>) {
    let (rig, cell) = timed();
    let run = run_id(1);
    building(&rig, &run);
    rig.sim.set_pull(12, draft_on(BRANCH));
    start_the_session(&rig);
    (rig, run, cell)
}

fn limit(rig: &Rig, run: &RunId, cell: &AtomicU64) -> LimitStep {
    try_limit(rig, run, cell).unwrap()
}

fn stopped(reason: &str) -> LimitStep {
    LimitStep::Stopped {
        reason: reason.into(),
    }
}

mod machine_wait {
    use super::*;

    fn waits(steps: &[(u64, &str)], now: u64) -> Vec<(u64, u64)> {
        let (rig, cell) = timed();
        let run = run_id(1);
        building(&rig, &run);
        for (at, step) in steps {
            stamp(&cell, at * MINUTE);
            rig.step(&run, step);
        }
        machine_waits(&rig.events(&run), T0 + now * MINUTE)
            .into_iter()
            .map(|(from, to)| ((from - T0) / MINUTE, (to - T0) / MINUTE))
            .collect()
    }

    #[test]
    fn a_wait_runs_until_the_run_does_something_else() {
        assert_eq!(waits(&[], 9), vec![]);
        assert_eq!(waits(&[(2, "machine-waiting")], 9), vec![(2, 9)]);
        assert_eq!(
            waits(
                &[
                    (2, "machine-waiting"),
                    (5, "resume-requested 1 fac/8-1-r1"),
                    (7, "machine-waiting"),
                ],
                9
            ),
            vec![(2, 5), (7, 9)]
        );
    }

    #[test]
    fn a_wait_that_is_over_excuses_no_more_time_until_the_next_one() {
        assert_eq!(
            waits(
                &[
                    (2, "machine-waiting"),
                    (4, "machine-wait-over"),
                    (6, "machine-waiting"),
                ],
                9
            ),
            vec![(2, 4), (6, 9)]
        );
        assert_eq!(
            waits(&[(2, "machine-waiting"), (4, "machine-wait-over")], 9),
            vec![(2, 4)]
        );
    }

    #[test]
    fn a_wait_for_a_machine_that_has_not_heard_from_the_coordinator_excuses_its_time() {
        let (rig, run, cell) = timed_built();
        let minutes = rig.config.limits.minutes;
        stamp(&cell, MINUTE);
        let refused = placing::Refused {
            unheard: true,
            ..placing::Refused::default()
        };
        for _ in 0..2 {
            note_machine_wait(&rig.ctx(), &run, CauseStep::Advance, &refused).unwrap();
        }
        clock_to(&cell, 50 * 60 * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
        let other = placing::Refused::default();
        note_machine_wait(&rig.ctx(), &run, CauseStep::Advance, &other).unwrap();
        assert_eq!(times_over(&rig, &run), 1);
        clock_to(&cell, (50 * 60 + minutes) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    }

    #[test]
    fn the_minutes_after_a_wait_still_count() {
        let (rig, run, cell) = timed_built();
        let minutes = rig.config.limits.minutes;
        stamp(&cell, MINUTE);
        rig.step(&run, "machine-waiting");
        clock_to(&cell, 50 * 60 * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
        rig.step(&run, "resume-requested 1 fac/8-1-r1");
        clock_to(&cell, (50 * 60 + minutes - 2) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
        clock_to(&cell, (50 * 60 + minutes) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    }

    fn a_gate_waits_for_a_machine() -> (Rig, RunId, Arc<AtomicU64>) {
        let (rig, run, cell) = timed_built();
        rig.step(&run, "turn-read 1");
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            },
        );
        stamp(&cell, MINUTE);
        rig.step(&run, "machine-waiting");
        (rig, run, cell)
    }

    fn times_over(rig: &Rig, run: &RunId) -> usize {
        rig.events(run)
            .iter()
            .filter(|event| event.data["step"] == "machine-wait-over")
            .count()
    }

    fn followed(rig: &Rig, run: &RunId) -> BuildStep {
        advance(&rig.ctx(), run).unwrap()
    }

    #[test]
    fn a_session_back_at_work_while_its_gate_waits_brings_the_time_limit_back() {
        for (state, prompts) in [
            (SessionState::Working, 2),
            (SessionState::Starting, 2),
            (SessionState::Stuck, 2),
            (SessionState::Unreachable, 2),
        ] {
            let (mut rig, run, cell) = a_gate_waits_for_a_machine();
            let minutes = rig.config.limits.minutes;
            clock_to(&cell, 50 * 60 * MINUTE);
            show(&mut rig, state, 1, prompts);
            for _ in 0..2 {
                assert_eq!(followed(&rig, &run), BuildStep::Running, "{state:?}");
                assert_eq!(times_over(&rig, &run), 1, "{state:?}");
            }
            clock_to(&cell, (50 * 60 + minutes - 2) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
            clock_to(&cell, (50 * 60 + minutes) * MINUTE);
            let reason = match state {
                SessionState::Working => {
                    "the run passed its time limit (91 min worked; the session was still working)"
                }
                _ => TIME_LIMIT,
            };
            assert_eq!(limit(&rig, &run, &cell), stopped(reason), "{state:?}");
        }
    }

    #[test]
    fn a_session_at_rest_leaves_its_gate_waiting() {
        for state in [SessionState::Idle, SessionState::Unreachable] {
            let (mut rig, run, cell) = a_gate_waits_for_a_machine();
            clock_to(&cell, 50 * 60 * MINUTE);
            show(&mut rig, state, 1, 1);
            assert!(
                matches!(followed(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
                "{state:?}"
            );
            assert_eq!(times_over(&rig, &run), 0, "{state:?}");
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
        }
    }
}

mod gate_queued_time_limit {
    use super::*;
    use crate::factory::ledger::steps::{QueuedKind, Step};

    const KINDS: [QueuedKind; 3] = [QueuedKind::Gate, QueuedKind::Review, QueuedKind::Council];
    const WORKED: u64 = 10;

    fn queued(kind: QueuedKind) -> (Rig, RunId, Arc<AtomicU64>) {
        let (rig, run, cell) = timed_built();
        rig.step(&run, "turn-read 1");
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            },
        );
        stamp(&cell, WORKED * MINUTE);
        let ms = T0 + WORKED * MINUTE;
        let step = Step::GateQueued {
            attempt: 1,
            kind,
            ms,
        };
        rig.step(&run, &step.to_string());
        (rig, run, cell)
    }

    fn times_over(rig: &Rig, run: &RunId) -> usize {
        rig.events(run)
            .iter()
            .filter(|event| event.data["step"] == "machine-wait-over")
            .count()
    }

    #[test]
    fn a_run_that_waits_for_a_gate_slot_is_not_stuck() {
        for kind in KINDS {
            let (rig, run, cell) = queued(kind);
            let minutes = rig.config.limits.minutes;
            clock_to(&cell, 10 * minutes * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{kind:?}");
            let seen = rig.ctx().seen(&run).unwrap();
            assert_eq!(seen.state, Some(State::Building), "{kind:?}");
            assert!(
                seen.stuck.is_none() && seen.stuck_stop.is_none(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_gate_sent_back_after_the_queue_counts_on_from_the_time_worked_before_it() {
        let (rig, run, cell) = queued(QueuedKind::Gate);
        let minutes = rig.config.limits.minutes;
        let back = 10 * minutes;
        stamp(&cell, back * MINUTE);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        clock_to(&cell, (back + minutes - WORKED - 1) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
        clock_to(&cell, (back + minutes - WORKED + 1) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    }

    #[test]
    fn a_session_back_at_work_in_the_queue_brings_the_time_limit_back() {
        for machine_wait in [false, true] {
            for state in [
                SessionState::Working,
                SessionState::Starting,
                SessionState::Stuck,
                SessionState::Unreachable,
            ] {
                let at = format!("{state:?}, machine wait {machine_wait}");
                let (mut rig, run, cell) = queued(QueuedKind::Gate);
                let minutes = rig.config.limits.minutes;
                if machine_wait {
                    rig.step(&run, "machine-waiting");
                }
                let back = 10 * minutes;
                clock_to(&cell, back * MINUTE);
                show(&mut rig, state, 1, 2);
                for _ in 0..2 {
                    let step = advance(&rig.ctx(), &run).unwrap();
                    assert_eq!(step, BuildStep::Running, "{at}");
                    assert_eq!(times_over(&rig, &run), 1, "{at}");
                }
                clock_to(&cell, (back + minutes - WORKED - 1) * MINUTE);
                assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{at}");
                clock_to(&cell, (back + minutes - WORKED + 1) * MINUTE);
                let reason = match state {
                    SessionState::Working => {
                        "the run passed its time limit (91 min worked; the session was still working)"
                    }
                    _ => TIME_LIMIT,
                };
                assert_eq!(limit(&rig, &run, &cell), stopped(reason), "{at}");
            }
        }
    }

    #[test]
    fn a_session_that_ended_in_the_queue_brings_the_time_limit_back() {
        for state in [
            None,
            Some(SessionState::Failed),
            Some(SessionState::Finished),
        ] {
            let (mut rig, run, cell) = queued(QueuedKind::Gate);
            let minutes = rig.config.limits.minutes;
            let ended = 10 * minutes;
            clock_to(&cell, ended * MINUTE);
            match state {
                None => rig.view = StoreView::builder().online(rig.machine).build(),
                Some(state) => {
                    show(&mut rig, state, 2, 2);
                    say(&rig, "I stopped halfway.");
                    say(&rig, "I stopped halfway.");
                }
            }
            for _ in 0..2 {
                let step = advance(&rig.ctx(), &run).unwrap();
                assert_eq!(step, BuildStep::Interrupted, "{state:?}");
                assert_eq!(times_over(&rig, &run), 1, "{state:?}");
            }
            clock_to(&cell, (ended + minutes - WORKED - 1) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
            clock_to(&cell, (ended + minutes - WORKED + 1) * MINUTE);
            assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT), "{state:?}");
        }
    }

    #[test]
    fn a_session_that_ended_after_it_came_back_ends_a_newer_wait_for_a_machine() {
        let (mut rig, run, cell) = queued(QueuedKind::Gate);
        let minutes = rig.config.limits.minutes;
        let back = 10 * minutes;
        clock_to(&cell, back * MINUTE);
        show(&mut rig, SessionState::Working, 1, 2);
        assert_eq!(advance(&rig.ctx(), &run).unwrap(), BuildStep::Running);
        rig.step(&run, "machine-waiting");
        clock_to(&cell, (back + 2) * MINUTE);
        rig.view = StoreView::builder().online(rig.machine).build();
        for _ in 0..2 {
            let step = advance(&rig.ctx(), &run).unwrap();
            assert_eq!(step, BuildStep::Interrupted);
            assert_eq!(times_over(&rig, &run), 2);
        }
        clock_to(&cell, (back + 2 + minutes - WORKED - 1) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
        clock_to(&cell, (back + 2 + minutes - WORKED + 1) * MINUTE);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    }

    #[test]
    fn a_session_that_ended_with_its_turn_read_leaves_the_time_limit_held() {
        for state in [SessionState::Failed, SessionState::Finished] {
            let (mut rig, run, cell) = queued(QueuedKind::Gate);
            clock_to(&cell, 10 * rig.config.limits.minutes * MINUTE);
            show(&mut rig, state, 1, 1);
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(
                matches!(step, BuildStep::ReadyForGate { pr: 12, .. }),
                "{state:?}"
            );
            assert_eq!(times_over(&rig, &run), 0, "{state:?}");
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
        }
    }

    #[test]
    fn a_session_at_rest_in_the_queue_leaves_the_time_limit_held() {
        for state in [SessionState::Idle, SessionState::Unreachable] {
            let (mut rig, run, cell) = queued(QueuedKind::Gate);
            clock_to(&cell, 10 * rig.config.limits.minutes * MINUTE);
            show(&mut rig, state, 1, 1);
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(
                matches!(step, BuildStep::ReadyForGate { pr: 12, .. }),
                "{state:?}"
            );
            assert_eq!(times_over(&rig, &run), 0, "{state:?}");
            assert_eq!(limit(&rig, &run, &cell), LimitStep::Within, "{state:?}");
        }
    }
}

mod sandbox_wait {
    use super::*;

    const WAIT_MS: u64 = 15 * MINUTE;

    fn waits(steps: &[(u64, &str)], now: u64) -> Vec<(u64, u64)> {
        let (rig, cell) = timed();
        let run = run_id(1);
        building(&rig, &run);
        for (at, step) in steps {
            stamp(&cell, at * MINUTE);
            rig.step(&run, step);
        }
        sandbox_waits(&rig.events(&run), T0 + now * MINUTE)
            .into_iter()
            .map(|(from, to)| ((from - T0) / MINUTE, (to - T0) / MINUTE))
            .collect()
    }

    #[test]
    fn a_wait_runs_from_the_first_refusal_to_now_and_a_new_try_does_not_end_it() {
        assert_eq!(waits(&[], 9), vec![]);
        assert_eq!(waits(&[(2, "sandbox-waiting")], 9), vec![(2, 9)]);
        for again in [
            "launch-ending-sessions",
            "resume-ending-sessions 1",
            "feedback-ending-sessions 1",
            "sandbox-waiting",
        ] {
            assert_eq!(
                waits(&[(2, "sandbox-waiting"), (4, again)], 9),
                vec![(2, 9)],
                "{again}"
            );
        }
    }

    #[test]
    fn a_wait_is_never_longer_than_the_time_a_start_is_tried_for() {
        assert_eq!(waits(&[(2, "sandbox-waiting")], 17), vec![(2, 17)]);
        assert_eq!(waits(&[(2, "sandbox-waiting")], 60), vec![(2, 17)]);
        assert_eq!(
            waits(
                &[
                    (2, "sandbox-waiting"),
                    (40, "resume-requested 1 fac/8-1-r1")
                ],
                60
            ),
            vec![(2, 17)]
        );
    }

    #[test]
    fn a_new_workspace_ends_a_wait_and_a_later_refusal_opens_another() {
        for step in [
            "workspace-requested o-r-8-1",
            "workspace-created 00000000-0000-0000-0000-000000000b11",
            "resume-archiving 2 00000000-0000-0000-0000-000000000b11",
            "resume-requested 2 fac/8-1-r2",
            "resume-workspace 2 00000000-0000-0000-0000-000000000b11",
            "feedback-requested 1 fac/8-1-f1",
        ] {
            assert_eq!(
                waits(
                    &[(2, "sandbox-waiting"), (5, step), (7, "sandbox-waiting")],
                    9
                ),
                vec![(2, 5), (7, 9)],
                "{step}"
            );
        }
    }

    #[test]
    fn a_launched_session_ends_a_wait() {
        let (rig, cell) = timed();
        let run = run_id(1);
        rig.step(&run, "sandbox-waiting");
        stamp(&cell, 3 * MINUTE);
        building(&rig, &run);
        assert_eq!(
            sandbox_waits(&rig.events(&run), T0 + 9 * MINUTE),
            vec![(T0, T0 + 3 * MINUTE)]
        );
    }

    #[test]
    fn the_time_a_start_waited_for_the_sandbox_does_not_count_toward_the_limit() {
        let (rig, run, cell) = timed_built();
        stamp(&cell, MINUTE);
        rig.step(&run, "resume-sending 1");
        rig.step(&run, "sandbox-waiting");
        clock_to(&cell, LIMIT_MS + WAIT_MS);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
        clock_to(&cell, LIMIT_MS + WAIT_MS + 1);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    }
}

mod the_live_location {
    use super::*;

    const RESUME_WS: &str = "00000000-0000-0000-0000-000000000b11";

    fn resume_ws() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xb11))
    }

    fn stopped_while_a_resume_is_set_up(steps: &[String]) -> Rig {
        let (rig, run, cell) = timed_built();
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: Some(BRANCH.into()),
                t3_error: None,
                ended_in_pass: 1,
            },
        );
        for step in steps {
            rig.step(&run, step);
        }
        clock_to(&cell, LIMIT_MS + 1);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        rig
    }

    fn kept(rig: &Rig) -> Vec<crate::factory::worker::HostCall> {
        rig.worker
            .host_calls()
            .into_iter()
            .map(|(_, call)| call)
            .collect()
    }

    fn kept_one(workspace: WorkspaceId) -> Vec<crate::factory::worker::HostCall> {
        vec![crate::factory::worker::HostCall::Keep { workspace }]
    }

    fn stuck_comment(rig: &Rig) -> String {
        rig.sim
            .comments()
            .into_iter()
            .find(|body| body.contains("could not finish this issue"))
            .expect("a stuck comment")
    }

    #[test]
    fn the_time_limit_before_a_resumes_start_ends_nothing_and_keeps_the_resumes_workspace() {
        let rig = stopped_while_a_resume_is_set_up(&[
            "resume-requested 1 fac/8-1-r1".into(),
            format!("resume-workspace 1 {RESUME_WS}"),
        ]);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(kept(&rig), kept_one(resume_ws()));
        let comment = stuck_comment(&rig);
        assert!(comment.contains("Machine:"), "{comment}");
    }

    #[test]
    fn the_time_limit_after_a_resumes_start_was_sent_ends_the_resumes_sessions() {
        let rig = stopped_while_a_resume_is_set_up(&[
            "resume-requested 1 fac/8-1-r1".into(),
            format!("resume-workspace 1 {RESUME_WS}"),
            "resume-sending 1".into(),
        ]);
        assert_eq!(
            calls(&rig),
            vec![Call::EndSessions {
                workspace: resume_ws()
            }]
        );
        assert_eq!(kept(&rig), kept_one(resume_ws()));
    }

    #[test]
    fn the_time_limit_before_a_resume_has_a_workspace_ends_and_keeps_the_builds() {
        let rig = stopped_while_a_resume_is_set_up(&["resume-requested 1 fac/8-1-r1".into()]);
        assert_eq!(calls(&rig), vec![ended_workspace()]);
        assert_eq!(kept(&rig), kept_one(workspace()));
        let comment = stuck_comment(&rig);
        assert!(comment.contains("Machine:"), "{comment}");
    }

    const ROUND_WS: &str = "00000000-0000-0000-0000-000000000f11";

    fn round_ws() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xf11))
    }

    fn stopped_while_a_round_is_set_up(steps: &[String]) -> Rig {
        let (rig, run, cell) = timed_built();
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            },
        );
        rig.moved(&run, State::Building, State::PrOpen);
        let decision = Event::FeedbackRelaunching {
            n: 1,
            branch: BRANCH.into(),
            items: vec!["review:11".into()],
            left: vec![],
            message: "Please rename it.".into(),
        };
        rig.write(&run, decision.clone());
        rig.moved(&run, State::PrOpen, State::Building);
        rig.write(&run, decision);
        for step in steps {
            rig.step(&run, step);
        }
        clock_to(&cell, LIMIT_MS + 1);
        assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
        rig
    }

    #[test]
    fn the_time_limit_before_a_round_has_a_workspace_ends_and_keeps_nothing() {
        let rig = stopped_while_a_round_is_set_up(&["feedback-requested 1 fac/8-1-f1".into()]);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(kept(&rig), vec![]);
    }

    #[test]
    fn the_time_limit_once_a_round_has_a_workspace_ends_and_keeps_the_rounds() {
        let rig = stopped_while_a_round_is_set_up(&[
            "feedback-requested 1 fac/8-1-f1".into(),
            format!("feedback-workspace 1 {ROUND_WS}"),
        ]);
        assert_eq!(
            calls(&rig),
            vec![Call::EndSessions {
                workspace: round_ws()
            }]
        );
        assert_eq!(kept(&rig), kept_one(round_ws()));
    }
}

mod building_recovery_gaps;

mod time_limit;

mod watch_and_time_limit_the_end_of_a_run {
    use super::*;

    #[test]
    fn the_time_limit_leaves_a_stopped_run_to_advance() {
        let (rig, run, cell) = timed_built();
        rig.write(
            &run,
            Event::StopRequested {
                by: "operator".into(),
            },
        );
        clock_to(&cell, LIMIT_MS + 1);
        assert!(matches!(
            limit(&rig, &run, &cell),
            LimitStep::Skipped { .. }
        ));
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
    }

    fn sent_back_after_a_pull_request(rig: &Rig, run: &RunId) {
        rig.write(
            run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        rig.write(
            run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
    }

    #[test]
    fn the_time_limit_skips_a_run_past_its_limit_whose_own_merge_closed_the_issue() {
        let (rig, run, cell) = timed_built();
        sent_back_after_a_pull_request(&rig, &run);
        rig.sim.set_closed(true);
        rig.sim
            .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
        clock_to(&cell, LIMIT_MS + 1);
        assert!(matches!(
            limit(&rig, &run, &cell),
            LimitStep::Skipped { .. }
        ));
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
    }

    #[test]
    fn the_time_limit_skips_a_run_whose_own_merge_closed_the_issue_the_snapshot_still_holds() {
        let (mut rig, run, cell) = timed_built();
        sent_back_after_a_pull_request(&rig, &run);
        rig.sim.set_closed(true);
        rig.sim
            .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        clock_to(&cell, LIMIT_MS + 1);
        assert!(matches!(
            limit(&rig, &run, &cell),
            LimitStep::Skipped { .. }
        ));
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
    }

    #[test]
    fn the_time_limit_goes_on_to_stop_a_run_past_its_limit_whose_issue_a_person_closed() {
        let (rig, run, cell) = timed_built();
        sent_back_after_a_pull_request(&rig, &run);
        rig.sim.set_closed(true);
        rig.sim
            .set_pull(12, pull("CLOSED", false, BRANCH, "main", false));
        clock_to(&cell, LIMIT_MS + 1);
        assert!(matches!(
            limit(&rig, &run, &cell),
            LimitStep::Stopped { .. }
        ));
    }

    #[test]
    fn the_time_limit_abandons_a_run_past_its_limit_whose_issue_a_person_closed() {
        let (mut rig, run, cell) = timed_built();
        sent_back_after_a_pull_request(&rig, &run);
        rig.sim.set_closed(true);
        rig.sim
            .set_pull(12, pull("CLOSED", false, BRANCH, "main", false));
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        clock_to(&cell, LIMIT_MS + 1);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Abandoned);
        no_writes(&rig);
    }

    #[test]
    fn the_time_limit_ends_a_run_past_its_limit_whose_own_merge_closed_the_issue() {
        let (mut rig, run, cell) = timed_built();
        sent_back_after_a_pull_request(&rig, &run);
        rig.sim
            .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        clock_to(&cell, LIMIT_MS + 1);
        let seen = issue_views(&rig.sim.calls(), ISSUE);
        rig.sim.close_after("issue view", seen + 1);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Ended);
        no_writes(&rig);
        assert_eq!(last_event(&rig, &run).data["pr_end"], "merged");
    }

    #[test]
    fn the_time_limit_asks_about_the_issue_only_past_the_limit_and_with_a_pull_request() {
        let (within, run, within_cell) = timed_built();
        sent_back_after_a_pull_request(&within, &run);
        within.sim.set_closed(true);
        clock_to(&within_cell, 1);
        assert_eq!(limit(&within, &run, &within_cell), LimitStep::Within);
        assert_eq!(issue_reads(&within.sim.calls()), 0);

        let (no_pr, run, no_pr_cell) = timed_built();
        no_pr.sim.set_closed(true);
        clock_to(&no_pr_cell, LIMIT_MS + 1);
        assert!(matches!(
            limit(&no_pr, &run, &no_pr_cell),
            LimitStep::Stopped { .. }
        ));
        assert_eq!(issue_reads(&no_pr.sim.calls()), 0);
    }
}

mod advance_a_merged_or_closed_pull_request_ends_the_run {
    use super::*;

    #[test]
    fn done_with_a_merged_pull_request_ends_the_run_as_merged() {
        let (mut rig, run) = built();
        let before = rig.events(&run).len();
        rig.sim
            .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert_eq!(pass(&rig, &run), BuildStep::Ended);
        no_writes(&rig);
        assert_eq!(
            calls(&rig),
            vec![
                Call::Turn {
                    session: session(),
                    n: 1
                },
                ended_workspace()
            ]
        );
        assert_eq!(names_after(&rig, &run, before), ["pr_opened", "finished"]);
        let finished = last_event(&rig, &run);
        assert_eq!(finished.data["outcome"], "pr-open");
        assert_eq!(finished.data["pr_end"], "merged");
        assert_eq!(finished.data["pr_url"], URL12);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert_eq!(
            cause_of_last(&rig, &run),
            ("advance".into(), "pull-request-ended".into())
        );
        let worker = calls(&rig).len();
        assert!(matches!(pass(&rig, &run), BuildStep::Skipped { .. }));
        assert_eq!(calls(&rig).len(), worker);
    }

    #[test]
    fn done_with_a_pull_request_closed_without_a_merge_ends_the_run_as_closed() {
        let (mut rig, run) = built();
        rig.sim
            .set_pull(12, pull("CLOSED", false, BRANCH, "main", false));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert_eq!(pass(&rig, &run), BuildStep::Ended);
        no_writes(&rig);
        let finished = last_event(&rig, &run);
        assert_eq!(finished.data["pr_end"], "closed");
        assert_eq!(
            cause_of_last(&rig, &run),
            ("advance".into(), "pull-request-ended".into())
        );
    }

    #[test]
    fn done_with_a_merged_pull_request_that_a_failed_archive_cannot_stop_writes_nothing() {
        let (mut rig, run) = built();
        let before = rig.events(&run).len();
        rig.sim
            .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("the machine said no".into())));
        assert!(matches!(
            advance(&rig.ctx(), &run).unwrap_err(),
            RunError::Worker(_)
        ));
        assert_eq!(names_after(&rig, &run, before), ["pr_opened"]);
        say(&rig, DONE_MESSAGE);
        assert_eq!(pass(&rig, &run), BuildStep::Ended);
        assert_eq!(last_event(&rig, &run).data["pr_end"], "merged");
        assert_eq!(
            rig.events(&run)
                .iter()
                .filter(|e| e.event == "pr_opened")
                .count(),
            1
        );
    }
}

mod advance_a_closed_issue {
    use super::*;

    fn pass_recorded(rig: &Rig, run: &RunId) {
        rig.write(
            run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        rig.write(
            run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 5,
            },
        );
        rig.step(run, &format!("gate-passed {SHA} 1"));
        assert!(rig.ctx().seen(run).unwrap().pass.is_some());
    }

    #[test]
    fn closed_by_a_merge_after_a_recorded_pass_leaves_the_end_to_the_gate() {
        let (rig, run) = built();
        pass_recorded(&rig, &run);
        rig.sim.set_closed(true);
        rig.sim
            .set_pull(12, pull("MERGED", false, BRANCH, "main", false));
        let before = rig.events(&run).len();
        assert_eq!(
            pass(&rig, &run),
            BuildStep::ReadyForGate {
                pr: 12,
                url: URL12.into()
            }
        );
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(rig.events(&run).len(), before);
        assert!(!rig.finished(&run));
    }

    #[test]
    fn a_recorded_pass_with_an_unread_turn_that_has_no_result_line_is_the_gates() {
        let (mut rig, run) = built();
        pass_recorded(&rig, &run);
        end_turn(&mut rig, 1, WORKING_MESSAGE);
        let before = rig.events(&run).len();
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
        assert!(sends(&rig).is_empty());
        assert_eq!(turn_reads(&rig), 0);
        assert_eq!(rig.events(&run).len(), before);
        no_writes(&rig);
    }
}

mod foundry;
