use std::time::Duration;

use foundry_proto::factory::{RunEvent, SessionTurn};
use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{Record, Terminal};
use foundry_proto::state::{SessionState, TerminalState};
use serde_json::Value;

use super::super::testing::*;
use super::*;
use crate::factory::github::fake::Op;
use crate::factory::github::read::{Actor, ApprovalIssue, LabelChange, LabelName, TimelineNode};
use crate::factory::github::{FakePull, PullRequest};
use crate::factory::ledger::events::{Event, ResumedFrom};
use crate::factory::lifecycle::State;
use crate::factory::messages::{self, LAUNCH_FAILED, ResumeFrom, SESSION_GONE};
use crate::factory::worker::{
    Call, CreateWorkspace, FleetView, FleetViewBuilder, HostCall, Lost, StoreView, Target,
    WorkerError,
};
use crate::sessions::factory::{BODY_PATH, SendRefused};
use crate::sessions::turns::TurnText;
use crate::workspaces::{Checkout, FactoryTag, Setup};

const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
const OLD: &str = "00000000-0000-0000-0000-000000000a11";
const BRANCH: &str = "fac/8-1";
const PR_BRANCH: &str = "feat/pr-12";
const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
const DONE_MESSAGE: &str = "Opened it.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/12";

fn session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e5))
}

fn resumed_session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e7))
}

fn old() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa11))
}

fn fresh() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xb22))
}

fn m1() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x2))
}

fn m2() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn setup_terminal() -> TerminalId {
    TerminalId(uuid::Uuid::from_u128(0x7e1))
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn launch(branch: Option<&str>, base: Option<&str>) -> Event {
    Event::SessionLaunched {
        thread_id: SESSION.into(),
        worktree: Some(OLD.into()),
        branch: branch.map(str::to_owned),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: None::<ResumedFrom>,
        base: base.map(str::to_owned),
        title: Some("Make it faster".into()),
    }
}

fn building_with(rig: &Rig, run: &RunId, launch: Event) {
    rig.step(run, &format!("approved {LABELED_AT}"));
    rig.write(
        run,
        Event::Claimed {
            machine: m1().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(run, State::Ready, State::Triage);
    rig.step(run, "launch-model opus");
    rig.step(run, &format!("workspace-requested {BRANCH}"));
    rig.step(run, &format!("workspace-created {OLD}"));
    rig.step(run, "approval-rechecked");
    rig.write(run, launch);
    rig.moved(run, State::Triage, State::Building);
    rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
    rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
}

fn building(rig: &Rig, run: &RunId) {
    building_with(rig, run, launch(Some(BRANCH), Some("main")));
}

fn turn_of(session: SessionId, workspace: WorkspaceId, turn: u64, prompts: u64) -> SessionTurn {
    SessionTurn {
        session,
        workspace,
        project: project_id(),
        turn,
        prompts,
        question: false,
    }
}

fn fleet(state: Option<SessionState>) -> FleetViewBuilder {
    let builder = StoreView::builder()
        .online(m1())
        .online(m2())
        .workspace(workspace_record(m1(), old(), BRANCH));
    match state {
        Some(state) => builder.session(session_record(m1(), session(), old(), state)),
        None => builder,
    }
}

fn failed() -> StoreView {
    fleet(Some(SessionState::Failed))
        .turn(turn_of(session(), old(), 0, 1))
        .build()
}

fn gone() -> StoreView {
    StoreView::builder().online(m1()).online(m2()).build()
}

fn cut_off(span: Duration) -> StoreView {
    StoreView::builder()
        .online(m2())
        .workspace(workspace_record(m1(), old(), BRANCH))
        .session(session_record(
            m1(),
            session(),
            old(),
            SessionState::Working,
        ))
        .unreachable(m1(), span)
        .build()
}

fn archived() -> StoreView {
    StoreView::builder().online(m1()).online(m2()).build()
}

fn with_resume_workspace(name: &str, setup: Option<TerminalId>) -> FleetViewBuilder {
    StoreView::builder()
        .online(m1())
        .online(m2())
        .workspace(workspace_record(m2(), fresh(), name).with(|w| w.setup = setup))
}

fn terminal_record(state: TerminalState, exit_code: Option<i32>) -> Record<Terminal> {
    Record {
        owner: m2(),
        version: 1,
        deleted: false,
        body: Terminal {
            id: setup_terminal(),
            workspace: fresh(),
            state,
            exit_code,
        },
    }
}

fn pass(rig: &Rig, run: &RunId) -> ResumeStep {
    advance(&rig.ctx(), run).unwrap()
}

fn placed_on(rig: &Rig, run: &RunId, machine: MachineId) -> ResumeStep {
    placed(&rig.ctx(), run, Target::Machine(machine)).unwrap()
}

fn is_skipped(step: &ResumeStep) -> bool {
    matches!(step, ResumeStep::Skipped { .. })
}

fn interruptions(rig: &Rig, run: &RunId) -> Vec<Value> {
    rig.events(run)
        .into_iter()
        .filter(|e| e.event == "session_interrupted")
        .map(|e| e.data)
        .collect()
}

fn create_calls(rig: &Rig) -> Vec<Call> {
    rig.worker
        .calls()
        .into_iter()
        .filter(|call| matches!(call, Call::Create { .. }))
        .collect()
}

fn archive_calls(rig: &Rig) -> Vec<Call> {
    rig.worker
        .calls()
        .into_iter()
        .filter(|call| matches!(call, Call::Archive { .. }))
        .collect()
}

fn start_calls(rig: &Rig) -> Vec<Call> {
    rig.worker
        .calls()
        .into_iter()
        .filter(|call| matches!(call, Call::StartSession { .. }))
        .collect()
}

fn sends(rig: &Rig) -> Vec<Call> {
    rig.worker
        .calls()
        .into_iter()
        .filter(|call| matches!(call, Call::Send { .. }))
        .collect()
}

fn resume_steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.steps(run)
        .into_iter()
        .filter(|step| step.starts_with("resume-") || step.starts_with("claim-moved"))
        .collect()
}

fn event_count(rig: &Rig, run: &RunId) -> usize {
    rig.events(run).len()
}

fn archived_call() -> Call {
    Call::Archive { workspace: old() }
}

fn probe(n: u64) -> Call {
    Call::Turn {
        session: session(),
        n,
    }
}

fn interrupted() -> (Rig, RunId) {
    let (rig, run) = failed_with_turns_unasked();
    never_written(&rig);
    (rig, run)
}

fn failed_with_turns_unasked() -> (Rig, RunId) {
    let mut rig = Rig::on_fake();
    let run = run_id(1);
    building(&rig, &run);
    rig.view = failed();
    (rig, run)
}

fn never_written(rig: &Rig) {
    rig.worker.on_turn(Err(WorkerError::NotWritten(
        "the turn will not be written".into(),
    )));
}

fn pass_one(rig: &Rig, run: &RunId) {
    assert_eq!(
        pass(rig, run),
        ResumeStep::Archiving {
            resumes: 1,
            workspace: Some(old()),
        }
    );
}

fn archived_and_waiting_for_a_machine() -> (Rig, RunId) {
    let (mut rig, run) = interrupted();
    pass_one(&rig, &run);
    rig.view = archived();
    assert_eq!(
        pass(&rig, &run),
        ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
    );
    (rig, run)
}

fn resume_workspace_made(rig: &mut Rig, run: &RunId) {
    rig.worker.on_create(Ok(fresh()));
    assert_eq!(
        placed_on(rig, run, m2()),
        ResumeStep::Waiting(Wait::Workspace)
    );
    rig.view = with_resume_workspace("fac/8-1-r1", None).build();
}

fn resumed(rig: &mut Rig, run: &RunId) -> ResumeStep {
    rig.worker.on_start_session(Ok(resumed_session()));
    pass(rig, run)
}

fn pr_on(head: &str, cross: bool) -> PullRequest {
    PullRequest {
        cross_repository: cross,
        ..FakePull::new(12, head, SHA).pull
    }
}

fn pr_opened(rig: &Rig, run: &RunId) {
    rig.write(
        run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
}

fn say(rig: &Rig, message: &str) {
    rig.worker.on_turn(Ok(TurnText {
        message: message.into(),
        question: None,
        api_error: None,
    }));
}

fn resumed_message(run: &RunId, branch: &str) -> messages::Message {
    messages::resumed(
        REPO,
        ISSUE,
        LOGIN,
        &ResumeFrom::Interrupted {
            run: run.clone(),
            branch: branch.into(),
        },
        None,
        BODY_PATH,
    )
}

fn plain_message() -> messages::Message {
    messages::launch(REPO, ISSUE, LOGIN, None, BODY_PATH)
}

fn create_request(rig: &Rig, call: &Call) -> CreateWorkspace {
    let _ = rig;
    match call {
        Call::Create { request, .. } => request.clone(),
        other => panic!("expected a create, got {other:?}"),
    }
}

fn the_stuck_comment(rig: &Rig) -> String {
    rig.fake
        .comments(REPO, ISSUE)
        .into_iter()
        .find(|body| body.contains("could not finish this issue"))
        .expect("a stuck comment")
}

mod interrupted_a_resume {
    use super::*;

    #[test]
    fn resumes_a_session_that_failed_right_after_a_t3_timeout_in_its_thread_and_keeps_it_building()
    {
        let (rig, run) = interrupted();
        let before = event_count(&rig, &run);
        pass_one(&rig, &run);
        let lines = interruptions(&rig, &run);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["resumes"], 1);
        assert_eq!(lines[0]["relaunch"], false);
        assert_eq!(
            resume_steps(&rig, &run),
            vec![
                format!("resume-archiving 1 {OLD}"),
                "resume-archive-asked 1".to_string()
            ]
        );
        assert_eq!(rig.worker.calls(), vec![probe(1), archived_call()]);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
        assert!(rig.fake.comments(REPO, ISSUE).is_empty());
        assert!(!rig.finished(&run));
        let causes: Vec<String> = rig
            .events(&run)
            .into_iter()
            .skip(before)
            .map(|e| e.cause.unwrap()["reason"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            causes,
            vec![
                "session-interrupted",
                "resume-archiving",
                "resume-archive-asked"
            ]
        );
    }

    #[test]
    fn resumes_a_cancelled_session_after_a_t3_timeout_too() {
        let (mut rig, run) = interrupted();
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 0, 1))
            .build();
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
    }

    #[test]
    fn records_the_old_reason_code_for_a_stuck_decision_of_an_ended_badly_run() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        let cause = stuck.cause.unwrap();
        assert_eq!(cause["step"], "advance");
        assert_eq!(cause["reason"], "session-ended-badly");
    }

    #[test]
    fn leaves_a_thread_that_moved_on_since_advance_looked_alone() {
        let (mut rig, run) = interrupted();
        rig.view = fleet(Some(SessionState::Working)).build();
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        rig.view = fleet(Some(SessionState::Idle))
            .turn(turn_of(session(), old(), 1, 1))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn makes_a_resumed_run_wait_for_a_newer_run_and_then_read_it_as_any_other() {
        let (mut rig, run) = interrupted();
        pass_one(&rig, &run);
        rig.view = cut_off(secs(60));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Archive));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Archive));
        assert_eq!(interruptions(&rig, &run).len(), 1);
        rig.view = archived();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        resume_workspace_made(&mut rig, &run);
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .turn(turn_of(resumed_session(), fresh(), 1, 1))
            .build();
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }
}

mod a_session_its_worker_cut_off {
    use super::interrupted_the_cap::{fail_the_session, resume_the_ended_session};
    use super::*;

    const NOT_HEARD: &str = "the worker had not heard from the coordinator";

    fn cut_off_view(thread: SessionId, workspace: WorkspaceId) -> StoreView {
        StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m2(), workspace, "w"))
            .session(
                session_record(m1(), thread, workspace, SessionState::Failed)
                    .with(|body| body.cut_off = true),
            )
            .turn(turn_of(thread, workspace, 0, 1))
            .build()
    }

    fn cut_off_the_session(rig: &mut Rig, thread: SessionId, workspace: WorkspaceId) {
        rig.view = cut_off_view(thread, workspace);
        never_written(rig);
    }

    fn made(k: u32) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xc00 + u128::from(k)))
    }

    fn causes_of_interruptions(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.events(run)
            .into_iter()
            .filter(|event| event.event == "session_interrupted")
            .map(|event| event.cause.unwrap()["reason"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn uses_none_of_the_interruption_resumes_and_a_failed_one_still_uses_one() {
        let (mut rig, run) = failed_with_turns_unasked();
        let mut thread = session();
        let mut workspace = old();
        for k in 1..=4 {
            cut_off_the_session(&mut rig, thread, workspace);
            thread = resume_the_ended_session(&mut rig, &run, k);
            workspace = made(k);
        }
        for k in 5..=6 {
            fail_the_session(&mut rig, thread, workspace);
            thread = resume_the_ended_session(&mut rig, &run, k);
            workspace = made(k);
        }
        assert_eq!(
            causes_of_interruptions(&rig, &run),
            [
                "session-cut-off",
                "session-cut-off",
                "session-cut-off",
                "session-cut-off",
                "session-interrupted",
                "session-interrupted"
            ]
        );
        cut_off_the_session(&mut rig, thread, workspace);
        thread = resume_the_ended_session(&mut rig, &run, 7);
        fail_the_session(&mut rig, thread, made(7));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: "the session run ended as failed".into()
            }
        );
    }

    #[test]
    fn is_resumed_under_a_cap_of_zero() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 0;
        cut_off_the_session(&mut rig, session(), old());
        resume_the_ended_session(&mut rig, &run, 1);
        assert!(!rig.finished(&run));
    }

    #[test]
    fn before_it_took_its_launch_is_resumed_and_is_not_a_failed_launch() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), "w"))
            .session(
                session_record(m1(), session(), old(), SessionState::Failed)
                    .with(|body| body.cut_off = true),
            )
            .turn(turn_of(session(), old(), 0, 0))
            .build();
        never_written(&rig);
        pass_one(&rig, &run);
        assert_eq!(causes_of_interruptions(&rig, &run), ["session-cut-off"]);
    }

    #[test]
    fn on_a_machine_unreachable_since_is_resumed_and_uses_none() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 0;
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), UNREACHABLE_FOR)
            .workspace(workspace_record(m1(), old(), "w"))
            .session(
                session_record(m1(), session(), old(), SessionState::Failed)
                    .with(|body| body.cut_off = true),
            )
            .build();
        let step = pass(&rig, &run);
        assert!(!matches!(step, ResumeStep::Stuck { .. }), "{step:?}");
        assert_eq!(causes_of_interruptions(&rig, &run), ["session-cut-off"]);
    }

    #[test]
    fn with_a_gate_failure_owed_to_it_is_resumed_under_a_cap_of_zero() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 0;
        cut_off_the_session(&mut rig, session(), old());
        let step = gate_failure_owed(&rig.ctx(), &run, 1, "failed").unwrap();
        assert!(
            matches!(step, ResumeStep::Archiving { resumes: 1, .. }),
            "{step:?}"
        );
        assert_eq!(causes_of_interruptions(&rig, &run), ["session-cut-off"]);
    }

    #[test]
    fn with_no_recorded_approval_goes_stuck_saying_the_worker_had_not_heard() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        cut_off_the_session(&mut rig, session(), old());
        let step = pass(&rig, &run);
        assert!(
            matches!(&step, ResumeStep::Stuck { reason }
                if reason.contains(NOT_HEARD) && reason.contains(messages::CANNOT_CONFIRM)),
            "{step:?}"
        );
        let comment = the_stuck_comment(&rig);
        assert!(comment.contains(NOT_HEARD), "{comment}");
        assert!(!comment.contains("ended as failed"), "{comment}");
        assert!(interruptions(&rig, &run).is_empty());
    }
}

mod a_machine_that_stops_hearing_the_coordinator_before_its_resume_session {
    use super::*;
    use foundry_proto::factory::MachineHeld;
    use foundry_proto::ids::ProjectId;

    fn placed_and_made(unheard: &[ProjectId]) -> StoreView {
        with_resume_workspace("fac/8-1-r1", None)
            .held(
                m2(),
                MachineHeld {
                    unheard: unheard.to_vec(),
                    ..Default::default()
                },
            )
            .build()
    }

    fn at_the_start(unheard: &[ProjectId]) -> (Rig, RunId) {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.view = placed_and_made(unheard);
        (rig, run)
    }

    #[test]
    fn starts_none_and_starts_one_in_the_same_workspace_once_it_hears() {
        let (mut rig, run) = at_the_start(&[project_id()]);
        for _ in 0..3 {
            assert_eq!(
                pass(&rig, &run),
                ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
            );
        }
        assert!(start_calls(&rig).is_empty());
        rig.view = placed_and_made(&[]);
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Waiting(Wait::Workspace)
        );
        assert_eq!(
            resumed(&mut rig, &run),
            ResumeStep::Started {
                resumes: 1,
                session: resumed_session()
            }
        );
        assert_eq!(start_calls(&rig).len(), 1);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn leaves_a_copy_that_is_an_orphan_while_another_is_asked_for() {
        let (rig, run) = at_the_start(&[project_id()]);
        let orphaned = || orphans(&rig.view, project_id(), &run, &rig.events(&run));
        assert_eq!(orphaned(), vec![]);
        pass(&rig, &run);
        assert_eq!(orphaned(), vec![fresh()]);
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        placed(&rig.ctx(), &run, Target::Machine(m1())).unwrap_err();
        assert!(read_round(&rig.events(&run)).unwrap().requested);
        assert_eq!(orphaned(), vec![fresh()]);
    }

    #[test]
    fn keeps_its_copy_there_when_it_is_placed_on_that_machine_again() {
        let (rig, run) = at_the_start(&[project_id()]);
        let orphaned = || orphans(&rig.view, project_id(), &run, &rig.events(&run));
        pass(&rig, &run);
        assert_eq!(orphaned(), vec![fresh()]);
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        placed(&rig.ctx(), &run, Target::Machine(m2())).unwrap_err();
        let asked = read_round(&rig.events(&run)).unwrap();
        assert!(asked.requested && asked.workspace.is_none());
        assert_eq!(orphaned(), vec![], "asked for and not recorded");
        rig.worker.on_create(Ok(fresh()));
        pass(&rig, &run);
        let made = read_round(&rig.events(&run)).unwrap();
        assert_eq!(made.workspace, Some(fresh()));
        assert_eq!(orphaned(), vec![], "recorded");
    }

    #[test]
    fn keeps_a_feedback_round_s_copy_there_when_it_is_placed_on_that_machine_again() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec![],
                message: String::new(),
            },
        );
        let view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-f1"))
            .build();
        let orphaned = || orphans(&view, project_id(), &run, &rig.events(&run));
        let asked = "feedback-requested 1 fac/8-1-f1".to_owned();
        let made = format!("feedback-workspace 1 {}", fresh());
        for (text, left) in [
            (format!("feedback-machine 1 {}", m2()), vec![]),
            (asked.clone(), vec![]),
            (made.clone(), vec![]),
            (
                format!("feedback-machine-given-up 1 {}", m2()),
                vec![fresh()],
            ),
            (format!("feedback-machine 1 {}", m2()), vec![]),
            (asked, vec![]),
            (made, vec![]),
        ] {
            rig.step(&run, &text);
            assert_eq!(orphaned(), left, "after {text}");
        }
    }

    #[test]
    fn of_another_project_starts_it() {
        let other = ProjectId(uuid::Uuid::from_u128(0x99));
        let (mut rig, run) = at_the_start(&[other]);
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { .. }
        ));
    }

    #[test]
    fn after_the_launch_was_sent_is_asked_again_in_the_same_workspace() {
        let (mut rig, run) = at_the_start(&[]);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("timed out".into())));
        advance(&rig.ctx(), &run).unwrap_err();
        rig.view = placed_and_made(&[project_id()]);
        assert_eq!(
            resumed(&mut rig, &run),
            ResumeStep::Started {
                resumes: 1,
                session: resumed_session()
            }
        );
        assert_eq!(start_calls(&rig).len(), 2);
    }

    #[test]
    fn is_still_recorded_as_started_when_its_session_already_runs() {
        let (mut rig, run) = at_the_start(&[]);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("timed out".into())));
        advance(&rig.ctx(), &run).unwrap_err();
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .held(
                m2(),
                MachineHeld {
                    unheard: vec![project_id()],
                    ..Default::default()
                },
            )
            .session(session_record(
                m2(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .turn(turn_of(resumed_session(), fresh(), 0, 1))
            .build();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Started {
                resumes: 1,
                session: resumed_session()
            }
        );
    }
}

mod interrupted_the_cap {
    use super::*;

    pub(super) fn fail_the_session(rig: &mut Rig, thread: SessionId, workspace: WorkspaceId) {
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m2(), workspace, "w"))
            .session(session_record(
                m1(),
                thread,
                workspace,
                SessionState::Failed,
            ))
            .turn(turn_of(thread, workspace, 0, 1))
            .build();
        never_written(rig);
    }

    pub(super) fn resume_once(
        rig: &mut Rig,
        run: &RunId,
        k: u32,
        thread: SessionId,
        ws: WorkspaceId,
    ) -> SessionId {
        fail_the_session(rig, thread, ws);
        resume_the_ended_session(rig, run, k)
    }

    pub(super) fn resume_the_ended_session(rig: &mut Rig, run: &RunId, k: u32) -> SessionId {
        let step = pass(rig, run);
        assert!(
            matches!(step, ResumeStep::Archiving { resumes, .. } if resumes == k),
            "resume {k}: {step:?}"
        );
        rig.view = archived();
        assert_eq!(
            pass(rig, run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: k })
        );
        let made = WorkspaceId(uuid::Uuid::from_u128(0xc00 + u128::from(k)));
        let next = SessionId(uuid::Uuid::from_u128(0xd00 + u128::from(k)));
        rig.worker.on_create(Ok(made));
        placed_on(rig, run, m2());
        let name = format!("fac/8-1-r{k}");
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m2(), made, &name))
            .build();
        rig.worker.on_start_session(Ok(next));
        assert!(matches!(pass(rig, run), ResumeStep::Started { .. }));
        next
    }

    #[test]
    fn is_two_resumes_and_the_third_ended_badly_goes_stuck() {
        let (mut rig, run) = failed_with_turns_unasked();
        let first = resume_once(&mut rig, &run, 1, session(), old());
        let second = resume_once(
            &mut rig,
            &run,
            2,
            first,
            WorkspaceId(uuid::Uuid::from_u128(0xc01)),
        );
        fail_the_session(&mut rig, second, WorkspaceId(uuid::Uuid::from_u128(0xc02)));
        let step = pass(&rig, &run);
        assert_eq!(
            step,
            ResumeStep::Stuck {
                reason: "the session run ended as failed".into()
            }
        );
        let resumes: Vec<u64> = interruptions(&rig, &run)
            .iter()
            .map(|line| line["resumes"].as_u64().unwrap())
            .collect();
        assert_eq!(resumes, vec![1, 2]);
        assert!(rig.finished(&run));
        assert!(the_stuck_comment(&rig).contains("the session run ended as failed"));
    }

    #[test]
    fn is_read_from_the_project_limits() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 3;
        let mut thread = session();
        let mut ws = old();
        for k in 1..=3 {
            thread = resume_once(&mut rig, &run, k, thread, ws);
            ws = WorkspaceId(uuid::Uuid::from_u128(0xc00 + u128::from(k)));
        }
        fail_the_session(&mut rig, thread, ws);
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert_eq!(interruptions(&rig, &run).len(), 3);
    }

    #[test]
    fn of_zero_sends_an_interrupted_session_to_stuck_at_once() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert!(interruptions(&rig, &run).is_empty());
        assert!(archive_calls(&rig).is_empty());
        assert!(create_calls(&rig).is_empty());
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_resume_cap_of_zero_on_an_issue_a_person_closed_abandons_the_run() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn used_up_sends_a_thread_that_is_gone_to_stuck_as_thread_gone() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        rig.view = gone();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: SESSION_GONE.into()
            }
        );
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(stuck.cause.unwrap()["reason"], "thread-gone");
    }

    pub(super) fn round_workspace(n: u32) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xe00 + u128::from(n)))
    }

    fn round_session(n: u32) -> SessionId {
        SessionId(uuid::Uuid::from_u128(0xf00 + u128::from(n)))
    }

    pub(super) fn a_feedback_round(rig: &mut Rig, run: &RunId, n: u32) -> SessionId {
        let relaunching = || Event::FeedbackRelaunching {
            n,
            branch: BRANCH.into(),
            items: vec![format!("comment-{n}")],
            message: "Address the review.".into(),
        };
        rig.write(run, relaunching());
        rig.step(run, &format!("feedback-machine {n} {}", m2()));
        rig.moved(run, State::PrOpen, State::Building);
        rig.write(run, relaunching());
        rig.step(run, &format!("feedback-requested {n} fac/8-1-f{n}"));
        rig.step(
            run,
            &format!("feedback-workspace {n} {}", round_workspace(n)),
        );
        rig.step(run, &format!("feedback-sending {n}"));
        rig.write(
            run,
            Event::SessionLaunched {
                thread_id: round_session(n).to_string(),
                worktree: Some(round_workspace(n).to_string()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: Some(ResumedFrom {
                    run: run.to_string(),
                    branch: BRANCH.into(),
                }),
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            },
        );
        round_session(n)
    }

    #[test]
    fn a_feedback_round_starts_the_resumes_again() {
        let (mut rig, run) = failed_with_turns_unasked();
        let first = resume_once(&mut rig, &run, 1, session(), old());
        resume_once(
            &mut rig,
            &run,
            2,
            first,
            WorkspaceId(uuid::Uuid::from_u128(0xc01)),
        );
        rig.moved(&run, State::Building, State::PrOpen);
        let thread = a_feedback_round(&mut rig, &run, 1);
        let next = resume_once(&mut rig, &run, 3, thread, round_workspace(1));
        let names: Vec<String> = create_calls(&rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { request, .. } => Some(request.name),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["fac/8-1-r1", "fac/8-1-r2", "fac/8-1-r3"]);
        assert!(!rig.finished(&run));
        let next = resume_once(
            &mut rig,
            &run,
            4,
            next,
            WorkspaceId(uuid::Uuid::from_u128(0xc03)),
        );
        fail_the_session(&mut rig, next, WorkspaceId(uuid::Uuid::from_u128(0xc04)));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: "the session run ended as failed".into()
            }
        );
        let resumes: Vec<u64> = interruptions(&rig, &run)
            .iter()
            .map(|line| line["resumes"].as_u64().unwrap())
            .collect();
        assert_eq!(resumes, vec![1, 2, 3, 4]);
    }

    #[test]
    fn only_the_interruptions_after_the_newest_round_count() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 1;
        resume_once(&mut rig, &run, 1, session(), old());
        rig.moved(&run, State::Building, State::PrOpen);
        let thread = a_feedback_round(&mut rig, &run, 1);
        resume_once(&mut rig, &run, 2, thread, round_workspace(1));
        rig.moved(&run, State::Building, State::PrOpen);
        let thread = a_feedback_round(&mut rig, &run, 2);
        resume_once(&mut rig, &run, 3, thread, round_workspace(2));
        assert!(!rig.finished(&run));

        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 0;
        rig.moved(&run, State::Building, State::PrOpen);
        let thread = a_feedback_round(&mut rig, &run, 1);
        fail_the_session(&mut rig, thread, round_workspace(1));
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert!(interruptions(&rig, &run).is_empty());
    }

    #[test]
    fn a_relaunch_interruption_does_not_count_against_the_cap() {
        let (rig, run) = failed_with_turns_unasked();
        let line = |resumes, relaunch| Event::SessionInterrupted {
            resumes,
            relaunch,
            run_ordinal: None,
            branch: None,
            t3_error: None,
            ended_in_pass: 0,
        };
        rig.write(&run, line(0, true));
        rig.write(&run, line(1, false));
        assert_eq!(resumes_this_round(&rig.events(&run)), 1);
    }
}

mod interrupted_a_send_cut_short {
    use super::*;

    #[test]
    fn a_decision_cut_short_before_its_archive_asks_it_on_the_next_pass_without_deciding_again() {
        let (rig, run) = interrupted();
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(rig.worker.calls(), vec![archived_call()]);
        assert_eq!(
            resume_steps(&rig, &run),
            vec![
                format!("resume-archiving 1 {OLD}"),
                "resume-archive-asked 1".to_string()
            ]
        );
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 1,
                workspace: Some(old())
            }
        );
        assert_eq!(rig.worker.calls(), vec![archived_call(), archived_call()]);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn that_reached_the_thread_only_gets_its_step() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.step(&run, "resume-sending 1");
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .turn(turn_of(resumed_session(), fresh(), 0, 1))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Started { resumes: 1, session } if session == resumed_session()
        ));
        assert!(start_calls(&rig).is_empty());
        let launched: Vec<RunEvent> = rig
            .events(&run)
            .into_iter()
            .filter(|e| e.event == "session_launched")
            .collect();
        assert_eq!(launched.len(), 2);
        assert_eq!(launched[1].data["thread_id"], resumed_session().to_string());
        assert_eq!(launched[1].data["worktree"], fresh().to_string());
    }

    #[test]
    fn that_fails_leaves_the_decision_in_the_ledger_and_the_next_advance_sends_again() {
        let (rig, run) = interrupted();
        rig.worker
            .on_archive(Err(WorkerError::Failed("disk full".into())));
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Worker(WorkerError::Failed(_))));
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert!(!resume_steps(&rig, &run).contains(&"resume-archive-asked 1".to_string()));
        pass_one(&rig, &run);
        assert_eq!(archive_calls(&rig).len(), 2);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(
            resume_steps(&rig, &run),
            vec![
                format!("resume-archiving 1 {OLD}"),
                "resume-archive-asked 1".to_string()
            ]
        );
    }

    #[test]
    fn into_a_thread_that_is_gone_is_the_thread_gone_case() {
        let (mut rig, run) = interrupted();
        pass_one(&rig, &run);
        rig.view = gone();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn before_its_send_is_not_charged_twice_when_the_thread_is_gone() {
        for limit in [2, 1] {
            let (mut rig, run) = interrupted();
            rig.config.limits.interruption_resumes = limit;
            rig.write(
                &run,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: None,
                    branch: None,
                    t3_error: None,
                    ended_in_pass: 0,
                },
            );
            rig.view = gone();
            pass_one(&rig, &run);
            assert_eq!(interruptions(&rig, &run).len(), 1, "limit {limit}");
            assert!(!rig.finished(&run), "limit {limit}");
        }
    }
}

mod turn_mode {
    use super::*;
    use foundry_proto::factory::TurnMode;

    fn resumed_mode(relay: bool) -> TurnMode {
        let (mut rig, run) = interrupted();
        if relay {
            rig.step(&run, "turn-mode relay");
        }
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        pass_one(&rig, &run);
        rig.view = archived();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        resume_workspace_made(&mut rig, &run);
        create_request(&rig, &create_calls(&rig)[0]).turn_mode
    }

    #[test]
    fn a_relay_run_is_resumed_on_the_relay() {
        assert_eq!(resumed_mode(true), TurnMode::Relay);
    }

    #[test]
    fn a_headless_run_is_resumed_headless() {
        assert_eq!(resumed_mode(false), TurnMode::Headless);
    }
}

mod one_carry_on {
    use super::*;

    fn cause_of(rig: &Rig, run: &RunId, wanted: impl Fn(&RunEvent) -> bool) -> Value {
        rig.events(run)
            .into_iter()
            .rfind(|event| wanted(event))
            .and_then(|event| event.cause)
            .unwrap()
    }

    fn launched(rig: &mut Rig, run: &RunId) {
        pass_one(rig, run);
        rig.view = archived();
        assert!(matches!(pass(rig, run), ResumeStep::NeedsMachine(_)));
        resume_workspace_made(rig, run);
        assert!(matches!(resumed(rig, run), ResumeStep::Started { .. }));
    }

    fn launch_cause(rig: &Rig, run: &RunId) -> Value {
        cause_of(rig, run, |event| event.event == "session_launched")
    }

    #[test]
    fn a_resume_from_base_is_launched_under_the_advance_step_as_session_launched() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        launched(&mut rig, &run);
        let cause = launch_cause(&rig, &run);
        assert_eq!(cause["step"], "advance");
        assert_eq!(cause["reason"], "session-launched");
    }

    #[test]
    fn a_resume_from_its_branch_is_launched_under_the_advance_step_as_resumed_from_branch() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        launched(&mut rig, &run);
        let cause = launch_cause(&rig, &run);
        assert_eq!(cause["step"], "advance");
        assert_eq!(cause["reason"], "resumed-from-branch");
    }

    fn ready_to_launch_with_no_approval() -> (Rig, RunId) {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        let written = rig.events(&run);
        let Rig { _dir, ledger, .. } = Rig::on_fake();
        rig.ledger = ledger;
        rig._dir = _dir;
        for event in written {
            if event.event == "step_changed"
                && event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with("approved "))
            {
                continue;
            }
            let replayed: Event = serde_json::from_value(serde_json::json!({
                "event": event.event,
                "data": event.data,
            }))
            .unwrap();
            rig.write(&run, replayed);
        }
        (rig, run)
    }

    #[test]
    fn a_resume_reaching_its_launch_with_no_recorded_approval_is_invalid_and_starts_nothing() {
        let (rig, run) = ready_to_launch_with_no_approval();
        rig.worker.on_start_session(Ok(resumed_session()));
        let before = rig.events(&run).len();
        let calls = rig.worker.calls().len();
        let outcome = advance(&rig.ctx(), &run);
        assert!(
            matches!(&outcome, Err(RunError::Invalid(why)) if why.contains("records no approval")),
            "{outcome:?}"
        );
        assert_eq!(rig.events(&run).len(), before);
        assert_eq!(rig.worker.calls().len(), calls);
    }

    #[test]
    fn a_resume_sent_its_first_message_again_is_caused_resume_resend() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        launched(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Idle,
            ))
            .build();
        rig.worker.on_send(Ok(0));
        assert!(matches!(pass(&rig, &run), ResumeStep::Resent { .. }));
        let cause = cause_of(&rig, &run, |event| {
            event.event == "step_changed" && event.data["step"] == "resume-resending 1 0"
        });
        assert_eq!(cause["step"], "advance");
        assert_eq!(cause["reason"], "resume-resend");
    }
}

mod interrupted_a_thread_that_is_gone {
    use super::*;

    fn first_message(rig: &Rig) -> messages::Message {
        match start_calls(rig).pop() {
            Some(Call::StartSession { first, .. }) => first,
            other => panic!("expected a start, got {other:?}"),
        }
    }

    fn resume_to_the_end(rig: &mut Rig, run: &RunId) {
        pass_one(rig, run);
        rig.view = archived();
        assert!(matches!(pass(rig, run), ResumeStep::NeedsMachine(_)));
        resume_workspace_made(rig, run);
        assert!(matches!(resumed(rig, run), ResumeStep::Started { .. }));
    }

    const REVIEW_LINE: &str = "The factory's gate session checks the acceptance criteria. The suite and the factory review run outside your session. Do not run `factory.gate`. Do not run the persona panel. Never settle a finding, and never edit `.review.md` or `.dw/config.yml`. Merge the base branch only when your branch conflicts with it, when a required check failed because of a change on it, or when you need code that landed there, not each time it moves. Check for a conflict once, just before you report. After a merge, compile and run only the tests that cover the files the merge conflicted in and the files you changed. This replaces any rule in the skill to merge whenever the base moves.";

    #[test]
    fn a_resume_carries_the_review_line_only_with_review_gate_on() {
        for on in [true, false] {
            let (mut rig, run) = interrupted();
            rig.config.review_gate = on;
            rig.view = gone();
            rig.fake.set_tip(REPO, BRANCH, SHA);
            resume_to_the_end(&mut rig, &run);
            let sent = first_message(&rig);
            assert_eq!(sent, messages::reviewed(resumed_message(&run, BRANCH), on));
            let body = sent.body.unwrap_or_default();
            assert_eq!(body.matches(REVIEW_LINE).count(), usize::from(on), "{body}");
        }
    }

    #[test]
    fn after_a_t3_outage_is_relaunched_from_its_branch_and_not_stuck() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        resume_to_the_end(&mut rig, &run);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:building"]);
        assert!(!the_comments_have_a_stuck_one(&rig));
        let request = create_request(&rig, &create_calls(&rig)[0]);
        assert_eq!(
            request.checkout,
            Checkout::Branch {
                name: BRANCH.into()
            }
        );
        assert_eq!(first_message(&rig), resumed_message(&run, BRANCH));
        let launched = rig
            .events(&run)
            .into_iter()
            .rfind(|e| e.event == "session_launched")
            .unwrap();
        assert_eq!(launched.data["resumed_from"]["branch"], BRANCH);
        assert_eq!(launched.data["resumed_from"]["run"], run.to_string());
        assert_eq!(launched.cause.unwrap()["reason"], "resumed-from-branch");
    }

    fn the_comments_have_a_stuck_one(rig: &Rig) -> bool {
        rig.fake
            .comments(REPO, ISSUE)
            .iter()
            .any(|body| body.contains("could not finish this issue"))
    }

    #[test]
    fn has_the_interrupted_paragraph_in_the_factorys_fixed_words() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        resume_to_the_end(&mut rig, &run);
        let message = first_message(&rig);
        let paragraph =
            "A previous attempt of this issue (rawphp__softfac__8__1) was interrupted when";
        assert!(
            message
                .body
                .as_deref()
                .unwrap_or_default()
                .contains(paragraph),
            "{message:?}"
        );
        assert!(!format!("{message:?}").contains("time limit"));
    }

    #[test]
    fn relaunched_without_a_recorded_branch_starts_the_next_attempt_from_base() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building_with(&rig, &run, launch(None, Some("main")));
        rig.view = gone();
        resume_to_the_end(&mut rig, &run);
        let request = create_request(&rig, &create_calls(&rig)[0]);
        assert_eq!(
            request.checkout,
            Checkout::NewBranch {
                base: "main".into(),
                branch: Some("fac/8-1-r1".into()),
            }
        );
        assert_eq!(first_message(&rig), plain_message());
        assert_eq!(interruptions(&rig, &run)[0]["branch"], Value::Null);
    }

    #[test]
    fn relaunched_without_a_branch_starts_the_next_attempt_from_the_runs_own_base() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building_with(&rig, &run, launch(None, Some("feature/x")));
        rig.view = gone();
        resume_to_the_end(&mut rig, &run);
        let request = create_request(&rig, &create_calls(&rig)[0]);
        assert_eq!(
            request.checkout,
            Checkout::NewBranch {
                base: "feature/x".into(),
                branch: Some("fac/8-1-r1".into()),
            }
        );
        assert_eq!(
            first_message(&rig),
            messages::launch(REPO, ISSUE, LOGIN, Some("feature/x"), BODY_PATH)
        );
        let launched = rig
            .events(&run)
            .into_iter()
            .rfind(|e| e.event == "session_launched")
            .unwrap();
        assert_eq!(launched.data["base"], "feature/x");
    }

    #[test]
    fn relaunched_starts_from_base_when_the_branch_is_not_on_origin() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        resume_to_the_end(&mut rig, &run);
        assert_eq!(interruptions(&rig, &run)[0]["branch"], Value::Null);
        assert_eq!(first_message(&rig), plain_message());
    }

    #[test]
    fn relaunched_keeps_the_interrupted_paragraph_when_its_launch_is_sent_again() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        resume_to_the_end(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Idle,
            ))
            .build();
        rig.worker.on_send(Ok(0));
        assert!(matches!(pass(&rig, &run), ResumeStep::Resent { .. }));
        assert_eq!(
            sends(&rig),
            vec![Call::Send {
                session: resumed_session(),
                message: resumed_message(&run, BRANCH),
                only_if_prompts: Some(0),
            }]
        );
        assert!(
            rig.steps(&run)
                .contains(&"resume-resending 1 0".to_string())
        );
    }

    #[test]
    fn carries_the_counter_over_a_relaunch_so_the_new_attempt_has_the_rest_of_the_cap() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        rig.write(&run, launch(Some("fac/8-1-r1"), Some("main")));
        rig.view = failed();
        never_written(&rig);
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 2, .. }
        ));
        assert_eq!(
            interruptions(&rig, &run)
                .iter()
                .map(|line| line["resumes"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    #[test]
    fn cut_short_is_finished_by_advance_without_a_new_decision() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        pass_one(&rig, &run);
        rig.view = archived();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(advance(&rig.ctx(), &run).is_ok());
        let error = placed(&rig.ctx(), &run, Target::Machine(m2())).unwrap_err();
        assert!(matches!(
            error,
            RunError::Worker(WorkerError::Unreachable(_))
        ));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(create_calls(&rig).len(), 2);
    }

    #[test]
    fn refuses_a_finished_run_and_a_run_of_another_repo() {
        let (rig, run) = interrupted();
        let foreign = RunId::new("rawphp/other", 8, 1).unwrap();
        assert!(is_skipped(&pass(&rig, &foreign)));
        assert!(rig.events(&foreign).is_empty());
        rig.ledger
            .finish(
                &run,
                crate::factory::ledger::events::Outcome::Stuck,
                None,
                None,
                &crate::factory::ledger::events::Cause::new(
                    crate::factory::ledger::events::CauseStep::Advance,
                    "test",
                ),
                None,
            )
            .unwrap();
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
    }
}

mod a_relaunch_finds_the_branch {
    use super::*;

    fn decided_branch(rig: &Rig, run: &RunId) -> Value {
        interruptions(rig, run)[0]["branch"].clone()
    }

    #[test]
    fn takes_the_pull_requests_branch_of_a_re_gate_session_over_t3s_own() {
        let (rig, run) = interrupted();
        pr_opened(&rig, &run);
        rig.fake.set_pull(REPO, pr_on(PR_BRANCH, false));
        rig.fake.set_tip(REPO, BRANCH, SHA);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        pass_one(&rig, &run);
        assert_eq!(decided_branch(&rig, &run), PR_BRANCH);
    }

    #[test]
    fn takes_t3s_own_branch_for_a_session_that_resumed_from_an_earlier_attempts() {
        let (rig, run) = interrupted();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        pass_one(&rig, &run);
        assert_eq!(decided_branch(&rig, &run), BRANCH);
    }

    #[test]
    fn falls_back_to_the_branch_it_resumed_from_when_origin_lacks_t3s_own() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building_with(
            &rig,
            &run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(OLD.into()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: Some(ResumedFrom {
                    run: "rawphp__softfac__8__0".into(),
                    branch: "t3code/old".into(),
                }),
                base: Some("main".into()),
                title: None,
            },
        );
        rig.view = failed();
        never_written(&rig);
        rig.fake.set_tip(REPO, "t3code/old", SHA);
        pass_one(&rig, &run);
        assert_eq!(decided_branch(&rig, &run), "t3code/old");
    }

    #[test]
    fn takes_the_head_of_the_runs_pull_request_when_nothing_else_names_one() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building_with(&rig, &run, launch(None, Some("main")));
        rig.view = failed();
        never_written(&rig);
        pr_opened(&rig, &run);
        rig.fake.set_pull(REPO, pr_on("t3code/pr-head", false));
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        pass_one(&rig, &run);
        assert_eq!(decided_branch(&rig, &run), "t3code/pr-head");
    }

    #[test]
    fn does_not_resume_from_a_pull_request_from_a_fork_or_with_an_odd_head() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building_with(&rig, &run, launch(None, Some("main")));
        rig.view = failed();
        never_written(&rig);
        pr_opened(&rig, &run);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        rig.fake.set_pull(REPO, pr_on("t3code/pr-head", true));
        pass_one(&rig, &run);
        assert_eq!(decided_branch(&rig, &run), Value::Null);
        for head in ["--upload-pack=x", "a..b"] {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            building_with(&rig, &run, launch(None, Some("main")));
            rig.view = failed();
            never_written(&rig);
            pr_opened(&rig, &run);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            rig.fake.set_pull(REPO, pr_on(head, false));
            let step = pass(&rig, &run);
            assert!(matches!(step, ResumeStep::Stuck { .. }), "{head} {step:?}");
            assert!(
                rig.worker
                    .calls()
                    .iter()
                    .all(|call| matches!(call, Call::EndSessions { .. } | Call::Turn { .. })),
                "{head}"
            );
        }
    }

    #[test]
    fn starts_the_next_attempt_from_base_with_no_branch_anywhere() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building_with(&rig, &run, launch(None, Some("main")));
        rig.view = failed();
        never_written(&rig);
        pass_one(&rig, &run);
        assert_eq!(decided_branch(&rig, &run), Value::Null);
    }

    #[test]
    fn that_cannot_be_read_is_an_error_before_anything_is_written() {
        let (rig, run) = interrupted();
        pr_opened(&rig, &run);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        rig.fake.set_pull(REPO, pr_on(PR_BRANCH, false));
        rig.fake.fail(Op::PullRequest, 1);
        let before = event_count(&rig, &run);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert_eq!(event_count(&rig, &run), before);
        assert_eq!(rig.worker.calls(), vec![probe(1)]);
        never_written(&rig);
        pass_one(&rig, &run);
    }
}

mod interrupted_a_stop_by_hand {
    use super::*;

    fn stop(rig: &Rig, run: &RunId) {
        rig.write(
            run,
            Event::StopRequested {
                by: "operator".into(),
            },
        );
    }

    #[test]
    fn is_not_relaunched_when_the_thread_is_gone_whatever_else_ended_badly() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        stop(&rig, &run);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn whose_session_ended_badly_is_stuck_by_hand_and_not_an_interruption() {
        let (rig, run) = interrupted();
        stop(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(interruptions(&rig, &run).is_empty());
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn that_lands_before_the_resume_is_sent_is_not_a_relaunch() {
        let (mut rig, run) = interrupted();
        pass_one(&rig, &run);
        rig.view = archived();
        stop(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(create_calls(&rig).is_empty());
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }
}

mod foundry {
    use super::*;

    #[test]
    fn the_archive_and_the_new_workspace_are_never_asked_for_in_one_pass() {
        let (mut rig, run) = interrupted();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        pass_one(&rig, &run);
        assert_eq!(rig.worker.calls(), vec![probe(1), archived_call()]);
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 1, .. }
        ));
        assert!(create_calls(&rig).is_empty());
        rig.view = archived();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        assert!(create_calls(&rig).is_empty());
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        assert_eq!(create_calls(&rig).len(), 1);
        assert_eq!(archive_calls(&rig).len(), 2);
    }

    #[test]
    fn a_pull_request_branch_named_dash_x_is_refused_before_any_workspace_is_asked_for() {
        for head in [
            "-x",
            "has space",
            "ünï",
            "a..b",
            "--upload-pack=x",
            "a;b",
            "",
        ] {
            let (rig, run) = interrupted();
            pr_opened(&rig, &run);
            rig.write(
                &run,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            );
            rig.fake.set_pull(REPO, pr_on(head, false));
            let step = pass(&rig, &run);
            assert_eq!(
                step,
                ResumeStep::Stuck {
                    reason: LAUNCH_FAILED.into()
                },
                "{head:?}"
            );
            assert!(
                rig.worker
                    .calls()
                    .iter()
                    .all(|call| matches!(call, Call::EndSessions { .. } | Call::Turn { .. })),
                "{head:?}"
            );
            assert!(interruptions(&rig, &run).is_empty(), "{head:?}");
            assert!(rig.finished(&run), "{head:?}");
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            assert_eq!(stuck.cause.unwrap()["reason"], "resume-launch-failed");
            assert!(
                rig.steps(&run)
                    .iter()
                    .any(|step| step.contains(BRANCH_REFUSED)),
                "{head:?}"
            );
        }
    }

    #[test]
    fn a_resume_on_the_machine_that_built_the_run_moves_the_local_branch_to_origins() {
        let (mut rig, run) = interrupted();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        pass_one(&rig, &run);
        rig.view = archived();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m1()),
            ResumeStep::Waiting(Wait::Workspace)
        );
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 1);
        let Call::Create { target, request } = &calls[0] else {
            panic!("a create");
        };
        assert_eq!(*target, Target::Machine(m1()));
        assert_eq!(
            request.checkout,
            Checkout::Branch {
                name: BRANCH.into()
            }
        );
        assert_eq!(request.name, "fac/8-1-r1");
        assert_eq!(request.setup, Setup::Own);
        assert_eq!(
            request.tag,
            FactoryTag {
                project: project_id(),
                run: run.to_string()
            }
        );
    }

    #[test]
    fn the_cap_ends_the_run_stuck() {
        for cap in [0u64, 1] {
            let (mut rig, run) = interrupted();
            rig.config.limits.interruption_resumes = cap;
            if cap == 1 {
                rig.write(
                    &run,
                    Event::SessionInterrupted {
                        resumes: 1,
                        relaunch: false,
                        run_ordinal: None,
                        branch: None,
                        t3_error: None,
                        ended_in_pass: 0,
                    },
                );
                rig.step(&run, "resume-sending 1");
                rig.write(&run, launch(Some("fac/8-1-r1"), Some("main")));
            }
            let step = pass(&rig, &run);
            assert_eq!(
                step,
                ResumeStep::Stuck {
                    reason: "the session run ended as failed".into()
                },
                "cap {cap}"
            );
            assert!(rig.finished(&run));
            assert!(archive_calls(&rig).is_empty());
            assert!(create_calls(&rig).is_empty());
            assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
            assert!(the_stuck_comment(&rig).contains("the session run ended as failed"));
        }
    }

    #[test]
    fn the_cap_keeps_the_workspace_and_ends_its_sessions() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        pass(&rig, &run);
        assert_eq!(
            rig.worker.calls(),
            vec![probe(1), Call::EndSessions { workspace: old() }]
        );
    }

    #[test]
    fn a_session_whose_machine_is_unreachable_for_15_minutes_is_interrupted() {
        let (mut rig, run) = interrupted();
        rig.view = cut_off(secs(14 * 60 + 59));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
        rig.view = cut_off(secs(15 * 60));
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn the_cap_on_an_unreachable_machine_ends_the_run_with_its_words() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        rig.view = cut_off(secs(15 * 60));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: MACHINE_UNREACHABLE.into()
            }
        );
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn the_archive_wait_ends_at_15_minutes_of_unreachable() {
        let (mut rig, run) = interrupted();
        rig.view = cut_off(secs(15 * 60));
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("gone".into())));
        pass_one(&rig, &run);
        assert_eq!(archive_calls(&rig).len(), 1);
        rig.view = cut_off(secs(15 * 60 - 1));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Archive));
        rig.view = cut_off(secs(15 * 60));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        assert_eq!(archive_calls(&rig).len(), 1);
    }

    #[test]
    fn an_archive_asked_of_an_unreachable_machine_is_no_error() {
        let (rig, run) = interrupted();
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("gone".into())));
        pass_one(&rig, &run);
        assert!(resume_steps(&rig, &run).contains(&"resume-archive-asked 1".to_string()));
    }

    #[test]
    fn placed_records_the_machine_before_it_creates_the_workspace() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("x".into())));
        let _ = placed(&rig.ctx(), &run, Target::Machine(m2()));
        let steps = resume_steps(&rig, &run);
        assert!(
            steps.contains(&format!("resume-machine 1 {}", m2())),
            "{steps:?}"
        );
        assert!(steps.contains(&"resume-requested 1 fac/8-1-r1".to_string()));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(
            |call| matches!(call, Call::Create { target, .. } if *target == Target::Machine(m2()))
        ));
    }

    #[test]
    fn a_create_whose_answer_is_recorded_is_never_asked_twice() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        rig.view = archived();
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        assert_eq!(create_calls(&rig).len(), 1);
        assert!(resume_steps(&rig, &run).contains(&format!("resume-workspace 1 {}", fresh())));
    }

    #[test]
    fn a_create_cut_short_before_its_answer_was_recorded_takes_the_record_the_fleet_shows() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, &format!("resume-machine 1 {}", m2()));
        rig.step(&run, "resume-requested 1 fac/8-1-r1");
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Running, None))
            .build();
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        assert!(create_calls(&rig).is_empty());
        assert!(resume_steps(&rig, &run).contains(&format!("resume-workspace 1 {}", fresh())));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Setup));
    }

    #[test]
    fn a_create_cut_short_with_no_record_is_asked_again() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, &format!("resume-machine 1 {}", m2()));
        rig.step(&run, "resume-requested 1 fac/8-1-r1");
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        assert_eq!(create_calls(&rig).len(), 1);
        assert_eq!(
            resume_steps(&rig, &run)
                .iter()
                .filter(|step| step.starts_with("resume-requested"))
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_setup_is_stuck_with_the_tail() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Exited, Some(1)))
            .build();
        rig.worker.on_tail(Ok("npm ERR! missing script".into()));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: crate::factory::runs::start::SETUP_FAILED.into()
            }
        );
        assert!(the_stuck_comment(&rig).contains("npm ERR! missing script"));
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_setup_that_is_running_is_waited_for() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Running, None))
            .build();
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Setup));
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_setup_that_is_running_is_advanced_and_one_that_exited_is_not() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Running, None))
            .build();
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Setup));
        let advanced: Vec<_> = rig
            .worker
            .host_calls()
            .into_iter()
            .map(|(_, c)| c)
            .collect();
        assert_eq!(advanced, [HostCall::Advance { workspace: fresh() }]);
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .build();
        assert!(matches!(pass(&rig, &run), ResumeStep::Started { .. }));
        assert_eq!(rig.worker.host_calls().len(), 1);
    }

    #[test]
    fn the_resumed_session_is_started_recorded_and_named_in_the_status() {
        let mut rig = Rig::on_fake();
        rig.settings.machines = vec![named_machine(m2(), "foundry-w2")];
        let run = run_id(1);
        building(&rig, &run);
        rig.view = failed();
        never_written(&rig);
        pr_opened(&rig, &run);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        rig.fake.set_pull(REPO, pr_on(PR_BRANCH, false));
        pass_one(&rig, &run);
        rig.view = archived();
        pass(&rig, &run);
        resume_workspace_made(&mut rig, &run);
        let started = resumed(&mut rig, &run);
        assert_eq!(
            started,
            ResumeStep::Started {
                resumes: 1,
                session: resumed_session()
            }
        );
        assert_eq!(
            start_calls(&rig),
            vec![Call::StartSession {
                workspace: fresh(),
                project: project_id(),
                login: LOGIN.into(),
                model: "opus".into(),
                effort: rig.settings.fleet.effort.clone(),
                first: resumed_message(&run, PR_BRANCH),
            }]
        );
        let events = rig.names(&run);
        let sending_at = events.iter().rposition(|n| n == "step_changed").unwrap();
        assert!(
            sending_at
                < events
                    .iter()
                    .rposition(|n| n == "session_launched")
                    .unwrap()
        );
        let launched = rig
            .events(&run)
            .into_iter()
            .rfind(|e| e.event == "session_launched")
            .unwrap();
        assert_eq!(launched.data["thread_id"], resumed_session().to_string());
        assert_eq!(launched.data["worktree"], fresh().to_string());
        assert_eq!(launched.data["branch"], PR_BRANCH);
        assert_eq!(launched.data["base"], "main");
        assert_eq!(launched.data["resumed_from"]["branch"], PR_BRANCH);
        let status = rig.fake.comments(REPO, ISSUE).pop().unwrap();
        assert!(status.contains("**Factory status:** building"), "{status}");
        assert!(status.contains("- Machine: foundry-w2\n"), "{status}");
        assert!(!status.contains("Session: none"), "{status}");
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .turn(turn_of(resumed_session(), fresh(), 0, 1))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
    }

    #[test]
    fn a_start_cut_short_with_no_session_in_the_fleet_ends_the_workspaces_sessions_first() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.step(&run, "resume-sending 1");
        rig.worker.on_start_session(Ok(resumed_session()));
        assert!(matches!(pass(&rig, &run), ResumeStep::Started { .. }));
        let calls = rig.worker.calls();
        let ended = calls
            .iter()
            .position(|c| matches!(c, Call::EndSessions { workspace } if *workspace == fresh()))
            .unwrap();
        let started = calls
            .iter()
            .position(|c| matches!(c, Call::StartSession { .. }))
            .unwrap();
        assert!(ended < started);
        assert!(resume_steps(&rig, &run).contains(&"resume-ending-sessions 1".to_string()));
    }

    #[test]
    fn a_start_the_machine_refuses_for_the_sandbox_waits_and_resumes_when_it_can() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        for _ in 0..3 {
            rig.worker.on_start_session(Err(WorkerError::Held(
                crate::sandbox::SANDBOX_REASON.into(),
            )));
            let error = advance(&rig.ctx(), &run).unwrap_err().to_string();
            assert!(error.contains(crate::sandbox::SANDBOX_REASON), "{error}");
        }
        assert!(!rig.finished(&run));
        rig.worker.on_start_session(Ok(resumed_session()));
        assert!(matches!(pass(&rig, &run), ResumeStep::Started { .. }));
        assert_eq!(start_calls(&rig).len(), 4);
    }

    mod sandbox_wait {
        use std::sync::atomic::Ordering;

        use super::*;
        use crate::sandbox::SANDBOX_REASON;

        #[test]
        fn a_resume_refused_for_the_sandbox_for_fifteen_minutes_is_stuck_with_that_reason() {
            let (mut rig, run) = archived_and_waiting_for_a_machine();
            resume_workspace_made(&mut rig, &run);
            let cell = clocked(&mut rig);
            let refuse = |rig: &Rig| {
                rig.worker
                    .on_start_session(Err(WorkerError::Held(SANDBOX_REFUSAL.into())));
            };
            for after in [0, SANDBOX_LAST_WAIT - 1] {
                cell.fetch_add(after, Ordering::SeqCst);
                refuse(&rig);
                assert!(advance(&rig.ctx(), &run).is_err());
            }
            cell.fetch_add(1, Ordering::SeqCst);
            refuse(&rig);
            assert_eq!(
                pass(&rig, &run),
                ResumeStep::Stuck {
                    reason: SANDBOX_REASON.into()
                }
            );
            let events = rig.events(&run);
            let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
            assert_eq!(stuck.data["reason"], SANDBOX_REFUSAL);
        }
    }

    #[test]
    fn a_start_the_worker_refused_is_stuck() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.worker
            .on_start_session(Err(WorkerError::Failed("no model".into())));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: LAUNCH_FAILED.into()
            }
        );
    }

    #[test]
    fn the_first_message_is_resent_only_to_an_idle_session_that_has_not_taken_it() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        resumed(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Idle,
            ))
            .turn(turn_of(resumed_session(), fresh(), 1, 1))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(sends(&rig).is_empty());
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Idle,
            ))
            .build();
        rig.worker.on_send(Ok(0));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Resent {
                session: resumed_session()
            }
        );
        assert_eq!(sends(&rig).len(), 1);
    }

    #[test]
    fn a_claim_whose_machine_is_unreachable_is_launched_on_another_and_spends_no_resume() {
        let mut rig = Rig::on_fake();
        rig.settings.machines = vec![named_machine(m2(), "foundry-w2")];
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::MovedClaim { avoid: Vec::new() })
        );
        assert_eq!(event_count(&rig, &run), 5);
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Moved {
                machine: m2(),
                workspace: fresh()
            }
        );
        assert!(interruptions(&rig, &run).is_empty());
        let steps = resume_steps(&rig, &run);
        assert_eq!(steps, vec![format!("claim-moved {}", m2())]);
        assert!(
            rig.steps(&run)
                .contains(&format!("workspace-created {}", fresh()))
        );
        let rigged = rig.steps(&run);
        let moved_at = rigged
            .iter()
            .position(|s| s.starts_with("claim-moved"))
            .unwrap();
        let created_at = rigged
            .iter()
            .position(|s| s.starts_with("workspace-created"))
            .unwrap();
        assert!(moved_at < created_at);
        let calls = create_calls(&rig);
        let Call::Create { target, request } = &calls[0] else {
            panic!("a create");
        };
        assert_eq!(*target, Target::Machine(m2()));
        assert_eq!(request.name, "fac/8-1");
        assert_eq!(
            request.checkout,
            Checkout::NewBranch {
                base: "main".into(),
                branch: Some("fac/8-1".into())
            }
        );
        let status = rig.fake.comments(REPO, ISSUE).pop().unwrap();
        assert!(status.contains("**Factory status:** triage"), "{status}");
        assert!(status.contains("- Machine: foundry-w2\n"), "{status}");
        assert!(is_skipped(&pass(&rig, &run)));
    }

    #[test]
    fn a_moved_claim_is_carried_on_by_start_from_the_workspace_by_id() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker.on_create(Ok(fresh()));
        pass(&rig, &run);
        placed_on(&rig, &run, m2());
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .workspace(workspace_record(m2(), fresh(), "fac/8-1"))
            .build();
        rig.worker.on_start_session(Ok(resumed_session()));
        let step = crate::factory::runs::start::advance(
            &rig.ctx(),
            &run,
            &foundry_proto::settings::SharedSettings::default(),
        )
        .unwrap();
        assert!(
            matches!(step, crate::factory::runs::start::StartStep::Started { .. }),
            "{step:?}"
        );
        assert_eq!(start_calls(&rig).len(), 1);
        assert_eq!(create_calls(&rig).len(), 1);
    }

    #[test]
    fn a_claim_is_moved_only_when_nothing_of_it_shows_and_its_machine_is_long_gone() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60 - 1))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .workspace(workspace_record(m1(), fresh(), "fac/8-1"))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::MovedClaim { avoid }) if avoid.is_empty()
        ));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m1())).is_err());
        assert!(create_calls(&rig).is_empty());
        rig.view = StoreView::builder().online(m1()).online(m2()).build();
        assert!(is_skipped(&pass(&rig, &run)));
    }

    #[test]
    fn a_claim_whose_build_launch_was_sent_is_not_moved() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, &format!("workspace-created {OLD}"));
        rig.step(&run, "launch-sending");
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(60 * 60))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
    }

    #[test]
    fn a_claim_start_has_not_decided_is_start_s() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(60 * 60))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
    }

    pub(super) fn claimed_not_built(rig: &Rig, run: &RunId) {
        rig.step(run, &format!("approved {LABELED_AT}"));
        rig.write(
            run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(run, State::Ready, State::Triage);
        rig.step(run, "launch-model opus");
        rig.step(run, &format!("workspace-requested {BRANCH}"));
        rig.fake.set_labels(REPO, ISSUE, &["factory:triage"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
    }

    #[test]
    fn a_turn_read_already_is_not_read_again() {
        let (mut rig, run) = interrupted();
        rig.step(&run, "turn-read 1");
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 1))
            .build();
        pass_one(&rig, &run);
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::Turn { n: 1, .. }))
        );
        assert!(rig.worker.calls().contains(&probe(2)));
    }

    #[test]
    fn a_run_waiting_for_the_gate_is_not_resumes() {
        let (rig, run) = interrupted();
        pr_opened(&rig, &run);
        rig.fake.set_pull(REPO, pr_on(PR_BRANCH, false));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_run_in_another_state_or_with_a_runners_relaunch_is_not_resumes() {
        let (rig, run) = interrupted();
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: true,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        assert!(is_skipped(&pass(&rig, &run)));
        let (rig, run) = interrupted();
        rig.write(
            &run,
            Event::SessionRateLimited {
                run_ordinal: 1,
                branch: None,
                resumes: 0,
                model: None,
            },
        );
        assert!(is_skipped(&pass(&rig, &run)));
        let (rig, run) = interrupted();
        rig.moved(&run, State::Building, State::PrOpen);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_closed_issue_ends_an_interrupted_run() {
        let (rig, run) = interrupted();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(interruptions(&rig, &run).is_empty());
        assert!(archive_calls(&rig).is_empty());
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn an_issue_the_snapshot_holds_is_open_with_no_read() {
        let (mut rig, run) = interrupted();
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_ne!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(!rig.finished(&run));
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 0);
        assert_eq!(counted(&rig.fake, Op::IssueLabels, ISSUE), 0);
    }

    #[test]
    fn a_closed_issue_that_left_the_snapshot_ends_an_interrupted_run() {
        let (mut rig, run) = interrupted();
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_without_the_issue());
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(rig.finished(&run));
        assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
        assert_eq!(counted(&rig.fake, Op::IssueLabels, ISSUE), 0);
    }

    #[test]
    fn a_lost_lease_writes_nothing() {
        let (mut rig, run) = interrupted();
        rig.guard = Box::new(Lost);
        let before = event_count(&rig, &run);
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::LeaseLost(_)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
        let (mut rig, run) = interrupted();
        rig.guard = Box::new(HeldFor::new(6));
        assert!(advance(&rig.ctx(), &run).is_err());
        assert_eq!(rig.worker.calls(), vec![probe(1)]);
        let mid = event_count(&rig, &run);
        rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert!(event_count(&rig, &run) > mid);
    }

    mod guarding_a_resumed_run {
        use super::*;
        use crate::factory::ledger::events::{Cause, CauseStep, Outcome};

        fn resumed_in_place(rig: &Rig) -> RunId {
            let run = run_id(2);
            rig.write(
                &run,
                Event::SessionLaunched {
                    thread_id: SESSION.into(),
                    worktree: Some(OLD.into()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: Some(ResumedFrom {
                        run: run_id(1).to_string(),
                        branch: BRANCH.into(),
                    }),
                    base: None,
                    title: None,
                },
            );
            run
        }

        fn view() -> StoreView {
            StoreView::builder()
                .online(m1())
                .workspace(workspace_record(m1(), old(), BRANCH))
                .build()
        }

        #[test]
        fn orphans_keep_n_workspace_for_n_plus_one() {
            let rig = Rig::on_fake();
            let run = resumed_in_place(&rig);
            assert_eq!(
                orphans(&view(), project_id(), &run, &rig.events(&run)),
                vec![]
            );
        }

        #[test]
        fn a_session_not_shown_yet_in_a_workspace_named_for_another_attempt_is_not_gone() {
            for name in ["fac/7-1-r1", "fac/7-5"] {
                let mut rig = Rig::on_fake();
                let run = resumed_in_place(&rig);
                rig.view = StoreView::builder()
                    .online(m1())
                    .workspace(workspace_record(m1(), old(), name))
                    .build();
                let events = rig.events(&run);
                let seen = read_progress(&events);
                assert_eq!(
                    ended(&rig.ctx(), &run, &events, &seen).unwrap(),
                    None,
                    "{name}"
                );
            }
        }

        #[test]
        fn orphans_list_n_workspace_once_n_plus_one_has_ended() {
            let rig = Rig::on_fake();
            let run = resumed_in_place(&rig);
            rig.ledger
                .finish(
                    &run,
                    Outcome::PrOpen,
                    None,
                    None,
                    &Cause::new(CauseStep::Advance, "test"),
                    None,
                )
                .unwrap();
            assert_eq!(
                orphans(&view(), project_id(), &run, &rig.events(&run)),
                vec![old()]
            );
        }
    }

    mod orphans_of_a_run {
        use super::*;

        fn resumed_run() -> (Rig, RunId) {
            let (mut rig, run) = archived_and_waiting_for_a_machine();
            resume_workspace_made(&mut rig, &run);
            resumed(&mut rig, &run);
            (rig, run)
        }

        fn orphan_list(rig: &Rig, run: &RunId, view: &dyn FleetView) -> Vec<WorkspaceId> {
            orphans(view, project_id(), run, &rig.events(run))
        }

        #[test]
        fn lists_the_earlier_workspace_of_a_machine_that_is_heard_from_again() {
            let (rig, run) = resumed_run();
            let view = with_resume_workspace("fac/8-1-r1", None)
                .workspace(workspace_record(m1(), old(), BRANCH))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![old()]);
        }

        #[test]
        fn never_lists_the_active_workspace() {
            let (rig, run) = resumed_run();
            let view = with_resume_workspace("fac/8-1-r1", None).build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![]);
        }

        #[test]
        fn does_not_list_a_workspace_of_a_machine_that_is_offline() {
            let (rig, run) = resumed_run();
            let view = StoreView::builder()
                .online(m2())
                .unreachable(m1(), secs(60 * 60))
                .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
                .workspace(workspace_record(m1(), old(), BRANCH))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![]);
        }

        #[test]
        fn does_not_list_an_archived_workspace_or_another_runs() {
            let (rig, run) = resumed_run();
            let mut archived_record = workspace_record(m1(), old(), BRANCH);
            archived_record.deleted = true;
            let other = WorkspaceId(uuid::Uuid::from_u128(0xe01));
            let view = with_resume_workspace("fac/8-1-r1", None)
                .workspace(archived_record)
                .workspace(workspace_record(m1(), other, "fac/9-1"))
                .workspace(workspace_record(m1(), other, "fac/8-2"))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![]);
        }

        #[test]
        fn does_not_list_a_gate_workspace() {
            let (rig, run) = resumed_run();
            let gate = WorkspaceId(uuid::Uuid::from_u128(0xe02));
            let view = with_resume_workspace("fac/8-1-r1", None)
                .workspace(workspace_record(m1(), gate, "fac/8-1-g1"))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![]);
        }

        #[test]
        fn lists_every_workspace_of_a_run_that_ended() {
            let (rig, run) = resumed_run();
            rig.ledger
                .finish(
                    &run,
                    crate::factory::ledger::events::Outcome::PrOpen,
                    None,
                    None,
                    &crate::factory::ledger::events::Cause::new(
                        crate::factory::ledger::events::CauseStep::Advance,
                        "test",
                    ),
                    None,
                )
                .unwrap();
            let view = with_resume_workspace("fac/8-1-r1", None)
                .workspace(workspace_record(m1(), old(), BRANCH))
                .build();
            let mut listed = orphan_list(&rig, &run, &view);
            listed.sort();
            let mut wanted = vec![old(), fresh()];
            wanted.sort();
            assert_eq!(listed, wanted);
        }

        #[test]
        fn keeps_the_workspace_a_stuck_run_is_kept_for() {
            let (rig, run) = resumed_run();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "gone stuck".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.moved(&run, State::Building, State::Stuck);
            rig.ledger
                .finish(
                    &run,
                    crate::factory::ledger::events::Outcome::Stuck,
                    None,
                    None,
                    &crate::factory::ledger::events::Cause::new(
                        crate::factory::ledger::events::CauseStep::Advance,
                        "test",
                    ),
                    None,
                )
                .unwrap();
            let view = with_resume_workspace("fac/8-1-r1", None).build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![]);
        }

        #[test]
        fn does_not_list_a_resume_workspace_whose_answer_is_not_recorded_yet() {
            let (mut rig, run) = interrupted();
            pass_one(&rig, &run);
            rig.view = archived();
            pass(&rig, &run);
            rig.step(&run, &format!("resume-machine 1 {}", m2()));
            rig.step(&run, "resume-requested 1 fac/8-1-r1");
            let view = with_resume_workspace("fac/8-1-r1", None)
                .workspace(workspace_record(m1(), old(), BRANCH))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![]);
        }

        #[test]
        fn lists_the_workspace_the_first_machine_made_of_a_moved_claim() {
            let rig = Rig::on_fake();
            let run = run_id(1);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.write(
                &run,
                Event::Claimed {
                    machine: m1().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&run, State::Ready, State::Triage);
            rig.step(&run, &format!("workspace-requested {BRANCH}"));
            rig.step(&run, &format!("claim-moved {}", m2()));
            rig.step(&run, &format!("workspace-created {}", fresh()));
            let view = StoreView::builder()
                .online(m1())
                .online(m2())
                .workspace(workspace_record(m2(), fresh(), BRANCH))
                .workspace(workspace_record(m1(), old(), BRANCH))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![old()]);
        }

        #[test]
        fn lists_an_older_feedback_workspace_and_keeps_the_newest() {
            let (rig, run) = resumed_run();
            let f1 = WorkspaceId(uuid::Uuid::from_u128(0xe11));
            let f2 = WorkspaceId(uuid::Uuid::from_u128(0xe12));
            for n in [1, 2] {
                rig.write(
                    &run,
                    Event::FeedbackRelaunching {
                        n,
                        branch: PR_BRANCH.into(),
                        items: vec![],
                        message: String::new(),
                    },
                );
            }
            let view = with_resume_workspace("fac/8-1-r1", None)
                .workspace(workspace_record(m1(), f1, "fac/8-1-f1"))
                .workspace(workspace_record(m1(), f2, "fac/8-1-f2"))
                .build();
            assert_eq!(orphan_list(&rig, &run, &view), vec![f1]);
        }

        #[test]
        fn lists_nothing_for_a_run_with_no_events() {
            let rig = Rig::on_fake();
            let view = fleet(None).build();
            assert_eq!(orphans(&view, project_id(), &run_id(1), &[]), vec![]);
            let _ = rig;
        }
    }
}

mod advance_a_session_that_ended_badly {
    use super::*;

    fn writes_only_the_decision(rig: &Rig, run: &RunId) {
        assert_eq!(rig.fake.writes(), Vec::<(Op, String)>::new());
        let names = rig.names(run);
        assert!(!names.contains(&"stuck".to_string()), "{names:?}");
        assert_eq!(interruptions(rig, run).len(), 1);
        let asked: Vec<Call> = rig
            .worker
            .calls()
            .into_iter()
            .filter(|call| *call != probe(1))
            .collect();
        assert_eq!(asked, vec![archived_call()]);
    }

    #[test]
    fn writes_nothing_for_a_failed_or_cancelled_run_and_says_it_ended_badly() {
        for state in [SessionState::Failed, SessionState::Finished] {
            let (mut rig, run) = interrupted();
            rig.view = fleet(Some(state))
                .turn(turn_of(session(), old(), 0, 1))
                .build();
            pass_one(&rig, &run);
            writes_only_the_decision(&rig, &run);
        }
    }

    #[test]
    fn says_a_thread_that_no_longer_exists_ended_badly_and_writes_nothing() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        pass_one(&rig, &run);
        writes_only_the_decision(&rig, &run);
    }

    #[test]
    fn reads_a_failed_interrupted_or_cancelled_run_that_ended_with_a_done_line_as_done() {
        for state in [SessionState::Failed, SessionState::Finished] {
            let (mut rig, run) = failed_with_turns_unasked();
            rig.view = fleet(Some(state))
                .turn(turn_of(session(), old(), 1, 1))
                .build();
            say(&rig, DONE_MESSAGE);
            let before = event_count(&rig, &run);
            assert!(is_skipped(&pass(&rig, &run)));
            assert_eq!(event_count(&rig, &run), before);
            assert!(interruptions(&rig, &run).is_empty());
        }
    }

    #[test]
    fn of_a_thread_that_is_gone_and_never_named_a_worktree_still_finishes() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "approval-rechecked");
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: None,
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = gone();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 1,
                workspace: None
            }
        );
        assert_eq!(
            resume_steps(&rig, &run),
            vec![
                "resume-archiving 1 none".to_string(),
                "resume-archive-asked 1".to_string()
            ]
        );
        assert!(archive_calls(&rig).is_empty());
    }
}

mod review_cycle_1 {
    use super::foundry::claimed_not_built;
    use super::*;

    fn m3() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x4))
    }

    fn fresh3() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xb33))
    }

    fn at_the_start() -> (Rig, RunId) {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        (rig, run)
    }

    fn approval_edited_by_a_stranger() -> ApprovalIssue {
        approval_history(
            "2026-10-04T12:00:00Z",
            "tom",
            &[("2026-10-04T10:30:00Z", "mallory")],
        )
    }

    #[test]
    fn an_archive_answered_unreachable_is_asked_again_once_the_machine_is_heard_from() {
        let (mut rig, run) = interrupted();
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("timed out".into())));
        pass_one(&rig, &run);
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 1,
                workspace: Some(old())
            }
        );
        assert_eq!(archive_calls(&rig).len(), 2);
        assert!(create_calls(&rig).is_empty());
        rig.view = archived();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        assert_eq!(archive_calls(&rig).len(), 2);
    }

    #[test]
    fn a_later_archive_that_fails_is_an_error_for_that_pass_and_asked_again() {
        let (rig, run) = interrupted();
        pass_one(&rig, &run);
        rig.worker
            .on_archive(Err(WorkerError::Failed("busy".into())));
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Worker(WorkerError::Failed(_))));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 1,
                workspace: Some(old())
            }
        );
        assert_eq!(archive_calls(&rig).len(), 3);
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_machine_that_is_offline_for_a_while_is_waited_for_with_no_archive_asked() {
        let (mut rig, run) = interrupted();
        pass_one(&rig, &run);
        rig.view = cut_off(secs(60));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Archive));
        assert_eq!(archive_calls(&rig).len(), 1);
    }

    #[test]
    fn a_begun_stuck_path_buildings_is_not_an_interruption() {
        let (rig, run) = interrupted();
        rig.step(
            &run,
            "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said stuck\"}}",
        );
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_begun_stuck_path_the_time_limits_is_not_an_interruption() {
        let (rig, run) = interrupted();
        rig.step(
                &run,
                "stuck-stop {\"code\":\"time-limit\",\"stop\":{\"reason\":\"the run ran past limits.minutes\"}}",
            );
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_stuck_comment_that_landed_before_its_line_is_not_an_interruption() {
        let (rig, run) = interrupted();
        rig.write(
            &run,
            Event::Stuck {
                reason: "said stuck".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_questions_post_or_a_withdraw_begun_is_not_an_interruption() {
        for step in ["questions-commenting 0", "approval-withdrawn"] {
            let (rig, run) = interrupted();
            rig.step(&run, step);
            assert!(is_skipped(&pass(&rig, &run)), "{step}");
            assert!(rig.worker.calls().is_empty(), "{step}");
        }
        let (rig, run) = interrupted();
        rig.write(
            &run,
            Event::QuestionsPosted {
                questions: "1. Which?".into(),
            },
        );
        assert!(is_skipped(&pass(&rig, &run)));
    }

    #[test]
    fn a_body_edited_since_the_approval_is_stuck_and_starts_no_session() {
        let (rig, run) = at_the_start();
        rig.fake
            .set_history(REPO, ISSUE, approval_edited_by_a_stranger());
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: messages::CHANGED_DURING_BUILD.into()
            }
        );
        assert!(start_calls(&rig).is_empty());
        assert!(!resume_steps(&rig, &run).contains(&"resume-sending 1".to_string()));
        assert!(rig.finished(&run));
    }

    #[test]
    fn relaunched_starts_from_base_when_the_issue_text_was_edited_since_the_approval() {
        let (mut rig, run) = interrupted();
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        rig.fake.set_history(
            REPO,
            ISSUE,
            approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "tom")]),
        );
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run)[0]["branch"], Value::Null);
    }

    #[test]
    fn a_machine_unreachable_for_15_minutes_before_the_session_started_is_given_up() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        rig.view = StoreView::builder()
            .online(m1())
            .online(m3())
            .unreachable(m2(), secs(15 * 60 - 1))
            .build();
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        rig.view = StoreView::builder()
            .online(m1())
            .online(m3())
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        assert!(resume_steps(&rig, &run).contains(&format!("resume-machine-given-up 1 {}", m2())));
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(
            placed_on(&rig, &run, m3()),
            ResumeStep::Waiting(Wait::Workspace)
        );
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 2);
        assert!(matches!(&calls[1], Call::Create { target, request }
                if *target == Target::Machine(m3()) && request.name == "fac/8-1-r1"));
        let view = StoreView::builder()
            .online(m1())
            .online(m2())
            .online(m3())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .workspace(workspace_record(m3(), fresh3(), "fac/8-1-r1"))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![fresh()]
        );
    }

    #[test]
    fn a_moved_claim_placed_at_a_host_is_refused_naming_the_kind_and_records_nothing() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::MovedClaim { avoid }) if avoid.is_empty()
        ));
        let before = resume_steps(&rig, &run);
        let host = Target::Host(foundry_proto::factory::HostKind::Vims);
        let Err(RunError::Worker(WorkerError::Failed(said))) = placed(&rig.ctx(), &run, host)
        else {
            panic!("a host is refused");
        };
        assert!(said.contains("vims"), "{said}");
        assert_eq!(resume_steps(&rig, &run), before);
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_claims_target_unreachable_for_15_minutes_before_its_create_is_given_up() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        assert!(resume_steps(&rig, &run).contains(&format!("claim-moved {}", m2())));
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::MovedClaim { avoid }) if avoid.is_empty()
        ));
        assert!(resume_steps(&rig, &run).contains(&format!("claim-moved-given-up {}", m2())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(
            placed_on(&rig, &run, m3()),
            ResumeStep::Moved {
                machine: m3(),
                workspace: fresh3()
            }
        );
        assert!(interruptions(&rig, &run).is_empty());
        let view = StoreView::builder()
            .online(m2())
            .online(m3())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1"))
            .workspace(workspace_record(m3(), fresh3(), "fac/8-1"))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![fresh()]
        );
    }

    #[test]
    fn a_closed_issue_ends_an_owed_resume_whose_machine_is_gone_without_asking_it() {
        let (mut rig, run) = interrupted();
        rig.view = cut_off(secs(15 * 60));
        pass_one(&rig, &run);
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::EndSessions { .. }))
        );
        assert!(rig.finished(&run));
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn an_own_merge_ends_an_owed_resume_whose_machine_is_gone_without_asking_it() {
        let (mut rig, run) = interrupted();
        rig.view = cut_off(secs(15 * 60));
        pass_one(&rig, &run);
        pr_opened(&rig, &run);
        rig.fake.set_pull(
            REPO,
            PullRequest {
                open: false,
                merged: true,
                ..pr_on(PR_BRANCH, false)
            },
        );
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        assert_eq!(pass(&rig, &run), ResumeStep::Ended);
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::EndSessions { .. }))
        );
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_closed_issue_after_the_first_pass_makes_no_workspace_and_starts_no_session() {
        let (mut rig, run) = interrupted();
        pass_one(&rig, &run);
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.view = archived();
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(create_calls(&rig).is_empty());
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_closed_issue_stops_a_resume_whose_machine_is_placed() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(placed_on(&rig, &run, m2()), ResumeStep::Abandoned);
        assert!(create_calls(&rig).is_empty());
        rig.view = archived();
    }

    #[test]
    fn an_own_merge_after_the_first_pass_ends_the_run() {
        let (mut rig, run) = interrupted();
        pass_one(&rig, &run);
        pr_opened(&rig, &run);
        rig.fake.set_pull(
            REPO,
            PullRequest {
                open: false,
                merged: true,
                ..pr_on(PR_BRANCH, false)
            },
        );
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.view = archived();
        assert_eq!(pass(&rig, &run), ResumeStep::Ended);
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_closed_issue_stops_a_moved_claim() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(placed_on(&rig, &run, m2()), ResumeStep::Abandoned);
        assert!(create_calls(&rig).is_empty());
        assert!(
            !resume_steps(&rig, &run)
                .iter()
                .any(|step| step.starts_with("claim-moved"))
        );
    }

    #[test]
    fn the_pass_right_after_a_start_with_the_session_not_shown_yet_writes_and_asks_nothing() {
        let (mut rig, run) = at_the_start();
        resumed(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", None).build();
        let before = event_count(&rig, &run);
        let calls = rig.worker.calls().len();
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert_eq!(rig.worker.calls().len(), calls);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn a_session_not_shown_on_a_machine_gone_for_15_minutes_is_an_interruption() {
        let (mut rig, run) = at_the_start();
        resumed(&mut rig, &run);
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(15 * 60 - 1))
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(15 * 60))
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 2, .. }
        ));
    }

    #[test]
    fn a_resumed_session_on_a_machine_gone_for_15_minutes_is_an_interruption() {
        let (mut rig, run) = at_the_start();
        resumed(&mut rig, &run);
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(15 * 60))
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .session(session_record(
                m2(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .build();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 2,
                workspace: Some(fresh())
            }
        );
    }

    #[test]
    fn a_start_whose_answer_is_lost_is_recorded_and_ended_before_the_second_start() {
        let (rig, run) = at_the_start();
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("timed out".into())));
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(resume_steps(&rig, &run).contains(&"resume-sending 1".to_string()));
        assert_eq!(start_calls(&rig).len(), 1);
        rig.worker.on_start_session(Ok(resumed_session()));
        assert!(matches!(pass(&rig, &run), ResumeStep::Started { .. }));
        let calls = rig.worker.calls();
        let ended = calls
            .iter()
            .rposition(|c| matches!(c, Call::EndSessions { workspace } if *workspace == fresh()))
            .unwrap();
        let second = calls
            .iter()
            .rposition(|c| matches!(c, Call::StartSession { .. }))
            .unwrap();
        assert!(ended < second);
    }

    #[test]
    fn a_moved_claims_machine_is_recorded_before_its_create_is_asked() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        assert_eq!(
            resume_steps(&rig, &run),
            vec![format!("claim-moved {}", m2())]
        );
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Moved {
                machine: m2(),
                workspace: fresh()
            }
        );
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(
            |call| matches!(call, Call::Create { target, .. } if *target == Target::Machine(m2()))
        ));
        assert_eq!(
            resume_steps(&rig, &run),
            vec![format!("claim-moved {}", m2())]
        );
    }

    #[test]
    fn a_moved_claim_keeps_the_branch_and_the_base_start_decided() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, "launch-resuming feat/x");
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        let calls = create_calls(&rig);
        let Call::Create { request, .. } = &calls[0] else {
            panic!("a create");
        };
        assert_eq!(
            request.checkout,
            Checkout::Branch {
                name: "feat/x".into()
            }
        );

        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, "launch-base feature/x");
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        let calls = create_calls(&rig);
        let Call::Create { request, .. } = &calls[0] else {
            panic!("a create");
        };
        assert_eq!(
            request.checkout,
            Checkout::NewBranch {
                base: "feature/x".into(),
                branch: Some("fac/8-1".into())
            }
        );
    }

    #[test]
    fn a_setup_that_exited_zero_goes_on_to_the_session() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .build();
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        assert_eq!(start_calls(&rig).len(), 1);
    }

    #[test]
    fn orphans_keep_a_resume_workspace_during_its_setup() {
        let (rig, run) = at_the_start();
        let view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .workspace(workspace_record(m1(), old(), BRANCH))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![]
        );
    }

    #[test]
    fn orphans_keep_a_build_workspace_whose_answer_is_not_recorded_yet() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        let view = StoreView::builder()
            .online(m1())
            .workspace(workspace_record(m1(), fresh(), BRANCH))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![]
        );
    }

    #[test]
    fn orphans_see_a_resume_workspace_past_the_64th_name() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 66,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: resumed_session().to_string(),
                worktree: Some(fresh().to_string()),
                branch: Some("fac/8-1-r66".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: None,
                title: None,
            },
        );
        let view = StoreView::builder()
            .online(m2())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r66"))
            .workspace(workspace_record(m2(), old(), "fac/8-1-r65"))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![old()]
        );
    }

    #[test]
    fn orphans_see_a_resume_workspace_one_past_the_highest_resume_named() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: resumed_session().to_string(),
                worktree: Some(fresh().to_string()),
                branch: Some("fac/8-1-r1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: None,
                title: None,
            },
        );
        let view = StoreView::builder()
            .online(m2())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .workspace(workspace_record(m2(), old(), "fac/8-1-r2"))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![old()]
        );
    }

    #[test]
    fn a_record_on_another_machine_is_not_taken_for_the_creates_answer() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, &format!("resume-machine 1 {}", m2()));
        rig.step(&run, "resume-requested 1 fac/8-1-r1");
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(
                workspace_record(m1(), fresh3(), "fac/8-1-r1")
                    .with(|w| w.setup = Some(setup_terminal())),
            )
            .build();
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        assert_eq!(create_calls(&rig).len(), 1);
        assert!(resume_steps(&rig, &run).contains(&format!("resume-workspace 1 {}", fresh())));
    }

    #[test]
    fn a_session_with_no_turn_record_in_the_workspace_is_not_adopted() {
        let (mut rig, run) = at_the_start();
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .build();
        rig.worker
            .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0x5e8))));
        assert!(matches!(pass(&rig, &run), ResumeStep::Started { .. }));
        assert_eq!(start_calls(&rig).len(), 1);
    }

    #[test]
    fn placed_when_nothing_needs_a_machine_is_skipped_and_writes_nothing() {
        let (rig, run) = interrupted();
        let before = event_count(&rig, &run);
        assert!(is_skipped(&placed_on(&rig, &run, m2())));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
        pass_one(&rig, &run);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&placed_on(&rig, &run, m2())));
        assert_eq!(event_count(&rig, &run), before);
        assert_eq!(archive_calls(&rig).len(), 1);
    }

    #[test]
    fn a_finished_session_whose_newest_turn_has_no_result_line_is_an_interruption() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 1, 1))
            .build();
        say(&rig, "I am still working on it.");
        pass_one(&rig, &run);
    }

    #[test]
    fn a_gone_session_with_no_recorded_approval_is_stuck_unconfirmed_naming_its_end() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = gone();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: messages::CANNOT_CONFIRM.into()
            }
        );
        assert!(
            rig.steps(&run)
                .iter()
                .any(|step| step.starts_with("stuck-detail") && step.contains(SESSION_GONE)),
            "{:?}",
            rig.steps(&run)
        );
        assert!(interruptions(&rig, &run).is_empty());
    }
}

mod review_cycle_2 {
    use super::foundry::claimed_not_built;
    use super::*;

    fn m3() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x4))
    }

    fn fresh3() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xb33))
    }

    fn at_the_start() -> (Rig, RunId) {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        (rig, run)
    }

    fn a_building_issues_timeline() -> ApprovalIssue {
        let mut history = approval_history(LABELED_AT, "tom", &[]);
        history
            .timeline_items
            .nodes
            .push(TimelineNode::UnlabeledEvent(LabelChange {
                created_at: "2026-10-04T10:00:05Z".into(),
                actor: Some(Actor {
                    typename: Some("User".into()),
                    login: LOGIN.into(),
                }),
                label: LabelName {
                    name: "factory:ready".into(),
                },
            }));
        history.timeline_items.total_count = 2;
        history
    }

    fn a_history_that_cannot_be_judged() -> ApprovalIssue {
        let times: Vec<String> = (0..100)
            .map(|i| format!("2026-10-04T10:{:02}:{:02}Z", 1 + i / 60, i % 60))
            .collect();
        let edits: Vec<(&str, &str)> = times.iter().map(|t| (t.as_str(), "tom")).collect();
        approval_history(LABELED_AT, "tom", &edits)
    }

    fn a_stranger_edited_the_text() -> ApprovalIssue {
        approval_history(
            "2026-10-04T12:00:00Z",
            "tom",
            &[("2026-10-04T10:30:00Z", "mallory")],
        )
    }

    #[test]
    fn a_building_issues_timeline_does_not_stop_the_resume() {
        let (rig, run) = at_the_start();
        rig.fake
            .set_history(REPO, ISSUE, a_building_issues_timeline());
        assert!(matches!(
            resumed_in(&rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        assert_eq!(start_calls(&rig).len(), 1);
    }

    fn resumed_in(rig: &Rig, run: &RunId) -> ResumeStep {
        rig.worker.on_start_session(Ok(resumed_session()));
        pass(rig, run)
    }

    #[test]
    fn a_text_the_projects_app_bot_edited_does_not_stop_the_resume() {
        let edited_by_the_bot = || {
            let mut history = approval_history(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T10:30:00Z", APP_SLUG)],
            );
            let bot = || {
                Some(Actor {
                    typename: Some("Bot".into()),
                    login: APP_SLUG.into(),
                })
            };
            history.editor = bot();
            for edit in &mut history.user_content_edits.nodes {
                edit.editor = bot();
            }
            history
        };
        let (mut rig, run) = at_the_start();
        rig.project.bot = Some(APP_BOT.into());
        rig.fake.set_history(REPO, ISSUE, edited_by_the_bot());
        assert!(matches!(
            resumed_in(&rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        assert_eq!(start_calls(&rig).len(), 1);

        let (rig, run) = at_the_start();
        rig.fake.set_history(REPO, ISSUE, edited_by_the_bot());
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: messages::CHANGED_DURING_BUILD.into()
            }
        );
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_history_that_cannot_be_judged_is_stuck_and_starts_no_session() {
        let (rig, run) = at_the_start();
        rig.fake
            .set_history(REPO, ISSUE, a_history_that_cannot_be_judged());
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: messages::CANNOT_VERIFY_DURING_BUILD.into()
            }
        );
        assert!(start_calls(&rig).is_empty());
        assert!(!resume_steps(&rig, &run).contains(&"resume-sending 1".to_string()));
        assert!(rig.finished(&run));
    }

    fn ended_only_the_resume_workspace(rig: &Rig) {
        let ended: Vec<WorkspaceId> = rig
            .worker
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::EndSessions { workspace } => Some(workspace),
                _ => None,
            })
            .collect();
        assert_eq!(ended.len(), 2, "{ended:?}");
        assert!(
            ended.iter().all(|workspace| *workspace == fresh()),
            "{ended:?}"
        );
    }

    fn stuck_reason(rig: &Rig, run: &RunId) -> String {
        rig.events(run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .and_then(|e| e.data["reason"].as_str().map(str::to_owned))
            .unwrap()
    }

    fn cut_short_then_finished(rig: &Rig, run: &RunId, reason: &str) {
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), run).is_err());
        assert!(
            rig.steps(run)
                .iter()
                .any(|step| step.starts_with("stuck-stop")),
            "{:?}",
            rig.steps(run)
        );
        assert!(!rig.finished(run));
        assert_eq!(
            pass(rig, run),
            ResumeStep::Stuck {
                reason: reason.into()
            }
        );
        assert!(rig.finished(run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
    }

    #[test]
    fn a_stuck_path_cut_short_after_a_setup_that_failed_is_finished() {
        let (mut rig, run) = at_the_start();
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Exited, Some(1)))
            .build();
        rig.worker.on_tail(Ok("npm ERR! missing script".into()));
        rig.worker.on_tail(Ok("npm ERR! missing script".into()));
        cut_short_then_finished(&rig, &run, crate::factory::runs::start::SETUP_FAILED);
        assert!(the_stuck_comment(&rig).contains("npm ERR! missing script"));
        ended_only_the_resume_workspace(&rig);
    }

    mod a_stuck_decision_replayed {
        use super::*;

        #[test]
        fn a_long_setup_tail_read_again_is_kept_longer_in_the_event_than_in_the_comment() {
            let (mut rig, run) = at_the_start();
            rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
                .terminal(terminal_record(TerminalState::Exited, Some(1)))
                .build();
            let tail = format!("{}THE-END", "x".repeat(70_000));
            rig.worker.on_tail(Ok(tail.clone()));
            rig.worker.on_tail(Ok(tail));
            cut_short_then_finished(&rig, &run, crate::factory::runs::start::SETUP_FAILED);
            let comment = the_stuck_comment(&rig);
            assert!(comment.contains("THE-END"));
            assert!(comment.chars().count() < 21_000);
            let recorded = stuck_reason(&rig, &run);
            assert!(recorded.ends_with("THE-END"), "{}", &recorded[..80]);
            assert!(recorded.len() > 30_000, "{}", recorded.len());
            assert!(recorded.len() <= 64 * 1024, "{}", recorded.len());
        }
    }

    #[test]
    fn a_stuck_path_cut_short_after_a_text_that_changed_is_finished() {
        let (rig, run) = at_the_start();
        rig.fake
            .set_history(REPO, ISSUE, a_stranger_edited_the_text());
        cut_short_then_finished(&rig, &run, messages::CHANGED_DURING_BUILD);
        ended_only_the_resume_workspace(&rig);
    }

    #[test]
    fn a_stuck_path_cut_short_after_a_text_that_could_not_be_judged_is_finished() {
        let (rig, run) = at_the_start();
        rig.fake
            .set_history(REPO, ISSUE, a_history_that_cannot_be_judged());
        cut_short_then_finished(&rig, &run, messages::CANNOT_VERIFY_DURING_BUILD);
        ended_only_the_resume_workspace(&rig);
    }

    #[test]
    fn a_stuck_path_cut_short_after_a_start_the_worker_refused_is_finished() {
        let (rig, run) = at_the_start();
        rig.worker
            .on_start_session(Err(WorkerError::Failed("no model".into())));
        cut_short_then_finished(&rig, &run, LAUNCH_FAILED);
        ended_only_the_resume_workspace(&rig);
        assert!(stuck_reason(&rig, &run).contains("no model"));
    }

    #[test]
    fn a_stuck_path_cut_short_at_the_cap_is_finished() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.config.limits.interruption_resumes = 0;
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 1))
            .build();
        say(&rig, "it crashed at the linker");
        say(&rig, "it crashed at the linker");
        cut_short_then_finished(&rig, &run, "the session run ended as failed");
        assert!(the_stuck_comment(&rig).contains("it crashed at the linker"));
    }

    #[test]
    fn a_stuck_path_cut_short_for_a_branch_that_was_refused_is_finished() {
        let (rig, run) = interrupted();
        pr_opened(&rig, &run);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        rig.fake.set_pull(REPO, pr_on("-x", false));
        cut_short_then_finished(&rig, &run, LAUNCH_FAILED);
        assert!(stuck_reason(&rig, &run).contains(BRANCH_REFUSED));
    }

    #[test]
    fn a_stuck_path_cut_short_for_a_machine_that_was_gone_is_finished_without_asking_it() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        rig.view = cut_off(secs(15 * 60));
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        cut_short_then_finished(&rig, &run, MACHINE_UNREACHABLE);
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::EndSessions { .. }))
        );
    }

    #[test]
    fn a_machine_given_up_is_accepted_again_once_it_is_online() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.worker.on_create(Ok(fresh()));
        placed_on(&rig, &run, m2());
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Running, None))
            .build();
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Waiting(Wait::Workspace)
        );
        let machine_steps = resume_steps(&rig, &run)
            .into_iter()
            .filter(|step| *step == format!("resume-machine 1 {}", m2()))
            .count();
        assert_eq!(machine_steps, 2);
        assert_eq!(create_calls(&rig).len(), 1);
    }

    #[test]
    fn a_claim_whose_machine_is_back_is_left_to_start_and_a_given_up_target_is_accepted_when_online()
     {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::MovedClaim { avoid }) if avoid.is_empty()
        ));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = StoreView::builder()
            .online(m2())
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Moved {
                machine: m2(),
                workspace: fresh()
            }
        );
    }

    #[test]
    fn a_given_up_claim_whose_own_machine_is_back_is_left_to_start() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        rig.view = StoreView::builder()
            .online(m1())
            .online(m3())
            .unreachable(m2(), secs(15 * 60))
            .build();
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn a_cut_short_path_of_another_code_on_a_gone_machine_is_finished_without_asking_it() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = cut_off(secs(15 * 60));
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        cut_short_then_finished(&rig, &run, messages::CANNOT_CONFIRM);
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::EndSessions { .. }))
        );
    }

    #[test]
    fn a_lone_stuck_detail_is_no_decision_and_the_resume_goes_on() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, "stuck-detail no model");
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Waiting(Wait::Workspace)
        );
        rig.view = with_resume_workspace("fac/8-1-r1", None).build();
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { .. }
        ));
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Failed,
            ))
            .turn(turn_of(resumed_session(), fresh(), 0, 1))
            .build();
        never_written(&rig);
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 2, .. }
        ));
    }

    #[test]
    fn a_lone_stuck_detail_with_no_resume_owed_is_decided_again() {
        let (rig, run) = interrupted();
        rig.step(&run, "stuck-detail no model");
        pass_one(&rig, &run);
    }

    #[test]
    fn a_stuck_path_cut_short_after_its_state_change_is_finished_while_a_resume_is_owed() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.step(
                &run,
                "stuck-stop {\"code\":\"resume-setup-failed\",\"stop\":{\"reason\":\"the build workspace's setup failed\"}}",
            );
        rig.write(
            &run,
            Event::Stuck {
                reason: "the build workspace's setup failed".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        rig.moved(&run, State::Building, State::Stuck);
        assert!(!rig.finished(&run));
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert!(rig.finished(&run));
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_stuck_path_cut_short_after_its_state_change_is_finished_when_none_is_owed() {
        let (rig, run) = interrupted();
        rig.step(
                &run,
                "stuck-stop {\"code\":\"session-ended-badly\",\"stop\":{\"reason\":\"the session run ended as failed\"}}",
            );
        rig.write(
            &run,
            Event::Stuck {
                reason: "the session run ended as failed".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        rig.moved(&run, State::Building, State::Stuck);
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_foreign_stuck_decision_of_a_run_whose_issue_a_person_closed_abandons_the_run() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.step(
                &run,
                "stuck-stop {\"code\":\"time-limit\",\"stop\":{\"reason\":\"the run ran past limits.minutes\"}}",
            );
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
    }

    #[test]
    fn a_foreign_stuck_decision_is_finished_while_a_resume_is_owed() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.step(
                &run,
                "stuck-stop {\"code\":\"time-limit\",\"stop\":{\"reason\":\"the run ran past limits.minutes\"}}",
            );
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert!(rig.finished(&run));
        assert!(create_calls(&rig).is_empty());
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_stuck_path_start_began_in_triage_is_left_to_start() {
        for code in ["approval-unconfirmed", "launch-failed", "setup-failed"] {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            claimed_not_built(&rig, &run);
            rig.view = StoreView::builder().online(m1()).build();
            rig.step(
                &run,
                &format!("stuck-stop {{\"code\":\"{code}\",\"stop\":{{\"reason\":\"x\"}}}}"),
            );
            let before = event_count(&rig, &run);
            assert!(is_skipped(&pass(&rig, &run)), "{code}");
            assert_eq!(event_count(&rig, &run), before, "{code}");
        }
        let (rig, run) = interrupted();
        rig.step(
            &run,
            "stuck-stop {\"code\":\"launch-failed\",\"stop\":{\"reason\":\"x\"}}",
        );
        assert!(is_skipped(&pass(&rig, &run)));
    }

    #[test]
    fn a_claim_whose_machine_blips_after_a_target_was_given_up_is_not_moved() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(30))
            .workspace(workspace_record(m1(), fresh3(), "fac/8-1"))
            .build();
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(30))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn a_stuck_line_with_no_decision_is_finished_while_a_resume_is_owed() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.write(
            &run,
            Event::Stuck {
                reason: "said stuck".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: "said stuck".into()
            }
        );
        assert!(rig.finished(&run));
        assert!(create_calls(&rig).is_empty());
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_stuck_line_with_no_decision_on_an_issue_a_person_closed_abandons_the_run() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.write(
            &run,
            Event::Stuck {
                reason: "said stuck".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(rig.fake.writes().is_empty());
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_run_in_state_stuck_never_reaches_a_workspace_or_a_start() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.write(
            &run,
            Event::Stuck {
                reason: "said stuck".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        rig.moved(&run, State::Building, State::Stuck);
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert!(create_calls(&rig).is_empty());
        assert!(start_calls(&rig).is_empty());
    }

    #[test]
    fn a_stale_detail_of_an_earlier_decision_is_not_the_details_of_a_later_one() {
        let (mut rig, run) = interrupted();
        rig.config.limits.interruption_resumes = 0;
        rig.step(&run, "stuck-detail stale words of an earlier decision");
        cut_short_then_finished(&rig, &run, "the session run ended as failed");
        assert!(!stuck_reason(&rig, &run).contains("stale"));
    }

    #[test]
    fn a_cut_short_path_whose_resume_workspace_machine_is_gone_does_not_ask_it() {
        let (mut rig, run) = at_the_start();
        rig.view = with_resume_workspace("fac/8-1-r1", Some(setup_terminal()))
            .terminal(terminal_record(TerminalState::Exited, Some(1)))
            .build();
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        let ended = |rig: &Rig| {
            rig.worker
                .calls()
                .iter()
                .filter(|call| matches!(call, Call::EndSessions { .. }))
                .count()
        };
        let asked = ended(&rig);
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(15 * 60))
            .workspace(
                workspace_record(m2(), fresh(), "fac/8-1-r1")
                    .with(|w| w.setup = Some(setup_terminal())),
            )
            .terminal(terminal_record(TerminalState::Exited, Some(1)))
            .build();
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        assert!(matches!(pass(&rig, &run), ResumeStep::Stuck { .. }));
        assert_eq!(ended(&rig), asked);
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_workspace_a_given_up_target_made_does_not_keep_the_claim_from_moving() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .build();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .unreachable(m2(), secs(15 * 60))
            .build();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(15 * 60))
            .unreachable(m2(), secs(15 * 60))
            .workspace(workspace_record(m2(), fresh(), "fac/8-1"))
            .build();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::MovedClaim { avoid }) if avoid.is_empty()
        ));
    }

    #[test]
    fn a_huge_configured_cap_does_not_make_the_pass_probe_that_many_names() {
        let mut rig = Rig::on_fake();
        rig.config.limits.interruption_resumes = 20_000_000;
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 65,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: resumed_session().to_string(),
                worktree: Some(fresh().to_string()),
                branch: Some("fac/8-1-r65".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r65"))
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Failed,
            ))
            .turn(turn_of(resumed_session(), fresh(), 0, 1))
            .build();
        never_written(&rig);
        let started = std::time::Instant::now();
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 66, .. }
        ));
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 66, .. }
        ));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_record_with_no_setup_on_the_recorded_machine_is_not_the_creates_answer() {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, &format!("resume-machine 1 {}", m2()));
        rig.step(&run, "resume-requested 1 fac/8-1-r1");
        rig.view = with_resume_workspace("fac/8-1-r1", None).build();
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Workspace));
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 1);
        assert!(
            matches!(&calls[0], Call::Create { target, .. } if *target == Target::Machine(m2()))
        );
        assert!(resume_steps(&rig, &run).contains(&format!("resume-workspace 1 {}", fresh3())));
    }

    #[test]
    fn a_session_whose_machine_is_away_a_minute_is_not_interrupted_by_the_claim_machine() {
        let (mut rig, run) = at_the_start();
        resumed(&mut rig, &run);
        rig.view = StoreView::builder()
            .unreachable(m2(), secs(60))
            .unreachable(m1(), secs(60 * 60))
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .session(session_record(
                m2(),
                resumed_session(),
                fresh(),
                SessionState::Working,
            ))
            .build();
        let before = interruptions(&rig, &run).len();
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(interruptions(&rig, &run).len(), before);
    }
}

mod review_round_1 {
    use super::*;

    fn at_the_start() -> (Rig, RunId) {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        (rig, run)
    }

    fn ended_workspaces(rig: &Rig) -> Vec<WorkspaceId> {
        rig.worker
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::EndSessions { workspace } => Some(workspace),
                _ => None,
            })
            .collect()
    }

    fn a_start_answer_lost() -> (Rig, RunId) {
        let (rig, run) = at_the_start();
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("timed out".into())));
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(resume_steps(&rig, &run).contains(&"resume-sending 1".to_string()));
        (rig, run)
    }

    #[test]
    fn a_closed_issue_after_a_lost_resume_start_ends_the_resume_workspaces_sessions() {
        let (rig, run) = a_start_answer_lost();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert_eq!(ended_workspaces(&rig), vec![fresh()]);
        assert!(rig.finished(&run));
    }

    #[test]
    fn an_own_merge_after_a_lost_resume_start_ends_the_resume_workspaces_sessions() {
        let (rig, run) = a_start_answer_lost();
        pr_opened(&rig, &run);
        rig.fake.set_pull(
            REPO,
            PullRequest {
                open: false,
                merged: true,
                ..pr_on(PR_BRANCH, false)
            },
        );
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ResumeStep::Ended);
        assert_eq!(ended_workspaces(&rig), vec![fresh()]);
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_closed_issue_after_a_lost_resume_start_on_a_machine_gone_asks_it_nothing() {
        let (mut rig, run) = a_start_answer_lost();
        rig.view = StoreView::builder()
            .online(m1())
            .workspace(workspace_record(m2(), fresh(), "fac/8-1-r1"))
            .unreachable(m2(), secs(15 * 60))
            .build();
        rig.fake.set_closed(REPO, ISSUE, true);
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        assert_eq!(ended_workspaces(&rig), Vec::<WorkspaceId>::new());
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_run_with_a_recorded_gate_pass_is_left_to_the_gate() {
        let (rig, run) = interrupted();
        pr_opened(&rig, &run);
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("gate-passed {} 1", "a".repeat(40)),
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
        let seen = read_progress(&rig.events(&run));
        assert!(seen.pass.is_some() && !seen.pr_reported);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert_eq!(rig.worker.calls(), vec![]);
    }

    #[test]
    fn an_interrupted_run_still_in_triage_is_moved_to_building_first() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "launch-model opus");
        rig.step(&run, &format!("workspace-requested {BRANCH}"));
        rig.step(&run, &format!("workspace-created {OLD}"));
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.fake.set_labels(REPO, ISSUE, &["factory:triage"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = failed();
        never_written(&rig);
        pass_one(&rig, &run);
        assert!(rig.events(&run).iter().any(|e| {
            e.event == "state_changed" && e.data["from"] == "triage" && e.data["to"] == "building"
        }));
        assert_eq!(
            rig.fake.labels(REPO, ISSUE),
            vec!["factory:building".to_string()]
        );
    }

    #[test]
    fn a_branch_github_fails_to_read_decides_nothing_and_the_next_pass_takes_it() {
        let (rig, run) = interrupted();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        rig.fake.fail(Op::BranchTip, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(interruptions(&rig, &run).is_empty());
        assert_eq!(rig.worker.calls(), vec![probe(1)]);
        never_written(&rig);
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run)[0]["branch"], BRANCH);
    }

    #[test]
    fn a_finished_session_whose_turn_record_is_behind_is_not_decided_until_the_turn_is_refused() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.step(&run, "turn-read 2");
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 2, 2))
            .build();
        say(&rig, DONE_MESSAGE);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before + 1);
        let waiting = format!("resume-turn-waiting {SESSION} 3 1 0");
        assert!(rig.steps(&run).contains(&waiting), "{:?}", rig.steps(&run));
        assert!(interruptions(&rig, &run).is_empty());
        assert_eq!(
            rig.worker.calls(),
            vec![Call::Turn {
                session: session(),
                n: 3
            }]
        );
        rig.worker.on_turn(Err(WorkerError::NotWritten(
            "turn 3 will not be written".into(),
        )));
        pass_one(&rig, &run);
    }

    #[test]
    fn a_failed_session_whose_shown_turn_is_lost_is_decided_in_one_pass() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 32))
            .build();
        rig.worker.on_turn(Err(WorkerError::NotWritten(
            "session is gone with its workspace".into(),
        )));
        pass_one(&rig, &run);
        assert_eq!(rig.worker.calls()[0], probe(1));
    }

    #[test]
    fn a_turn_the_worker_cannot_be_reached_for_is_an_error_and_decides_nothing() {
        let (rig, run) = failed_with_turns_unasked();
        rig.worker
            .on_turn(Err(WorkerError::Unreachable("timed out".into())));
        let before = event_count(&rig, &run);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert_eq!(event_count(&rig, &run), before);
        assert!(archive_calls(&rig).is_empty());
    }

    #[test]
    fn a_turn_call_that_failed_decides_nothing_and_a_later_not_written_decides() {
        let (rig, run) = failed_with_turns_unasked();
        rig.worker.on_turn(Err(WorkerError::Failed(
            "the store could not be read".into(),
        )));
        let before = event_count(&rig, &run);
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(
            matches!(error, RunError::Worker(WorkerError::Failed(_))),
            "{error}"
        );
        assert_eq!(rig.worker.calls(), vec![probe(1)]);
        assert_eq!(event_count(&rig, &run), before + 1);
        assert!(interruptions(&rig, &run).is_empty());
        assert!(archive_calls(&rig).is_empty());
        never_written(&rig);
        pass_one(&rig, &run);
        assert!(!interruptions(&rig, &run).is_empty());
    }

    #[test]
    fn a_resend_the_worker_refuses_is_skipped() {
        for refused in [SendRefused::CountRose { now: 1 }, SendRefused::NotIdle] {
            let (mut rig, run) = at_the_start();
            resumed(&mut rig, &run);
            rig.view = with_resume_workspace("fac/8-1-r1", None)
                .session(session_record(
                    m1(),
                    resumed_session(),
                    fresh(),
                    SessionState::Idle,
                ))
                .build();
            rig.worker.on_send(Err(refused));
            assert!(is_skipped(&pass(&rig, &run)));
            assert_eq!(sends(&rig).len(), 1);
        }
    }

    #[test]
    fn a_refused_second_start_says_a_session_may_exist() {
        let (rig, run) = a_start_answer_lost();
        rig.worker
            .on_start_session(Err(WorkerError::Failed("no model".into())));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: LAUNCH_FAILED.into()
            }
        );
        let detail = rig
            .steps(&run)
            .into_iter()
            .find(|step| step.starts_with("stuck-detail "))
            .unwrap();
        assert!(
            detail.contains(&messages::session_may_exist_note(
                "no model",
                &format!("foundry:{run}:resume-1")
            )),
            "{detail}"
        );
    }
}

mod a_session_that_fails_at_launch {
    use super::*;

    fn ended_at_launch(state: SessionState, turn: Option<SessionTurn>) -> (Rig, RunId) {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        let view = fleet(Some(state));
        rig.view = match turn {
            Some(turn) => view.turn(turn),
            None => view,
        }
        .build();
        (rig, run)
    }

    fn no_first_turn() -> [WorkerError; 3] {
        [
            WorkerError::NotWritten("turn 1 will not be written".into()),
            WorkerError::Failed("the owner runs an older Foundry".into()),
            WorkerError::Unreachable("timed out".into()),
        ]
    }

    fn probes(rig: &Rig) -> Vec<Call> {
        rig.worker
            .calls()
            .into_iter()
            .filter(|call| matches!(call, Call::Turn { .. }))
            .collect()
    }

    fn stuck_line(rig: &Rig, run: &RunId) -> (Value, String) {
        let stuck = rig
            .events(run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        let recorded = stuck.data["reason"].as_str().unwrap().to_owned();
        (stuck.cause.unwrap()["reason"].clone(), recorded)
    }

    #[test]
    fn goes_stuck_in_one_pass_naming_the_session_whatever_the_probe_of_turn_1_answers() {
        for state in [SessionState::Failed, SessionState::Finished] {
            let what = if state == SessionState::Failed {
                "failed"
            } else {
                "finished"
            };
            for turn in [None, Some(turn_of(session(), old(), 0, 0))] {
                for answer in no_first_turn() {
                    let case = format!("{state:?} {turn:?} {answer:?}");
                    let (rig, run) = ended_at_launch(state, turn.clone());
                    rig.worker.on_turn(Err(answer));
                    rig.worker.on_end_sessions(Err(WorkerError::Failed(
                        "the owner runs an older Foundry".into(),
                    )));
                    let reason = messages::session_failed_at_launch(&session());
                    assert_eq!(
                        pass(&rig, &run),
                        ResumeStep::Stuck {
                            reason: reason.clone()
                        },
                        "{case}"
                    );
                    assert_eq!(probes(&rig), vec![probe(1)], "{case}");
                    assert!(interruptions(&rig, &run).is_empty(), "{case}");
                    assert!(rig.finished(&run), "{case}");
                    assert_eq!(
                        rig.fake.labels(REPO, ISSUE),
                        vec!["factory:stuck"],
                        "{case}"
                    );
                    let (code, recorded) = stuck_line(&rig, &run);
                    assert_eq!(code, StuckCode::SessionFailedAtLaunch.as_str(), "{case}");
                    assert!(recorded.contains(SESSION), "{recorded}");
                    assert!(recorded.contains("failed when it launched"), "{recorded}");
                    assert!(recorded.contains(&format!("ended as {what}")), "{recorded}");
                    assert!(!recorded.contains(messages::TIME_LIMIT), "{recorded}");
                    let comment = the_stuck_comment(&rig);
                    assert!(comment.contains(&reason), "{comment}");
                    assert_eq!(rig.worker.calls(), vec![probe(1)], "{case}");
                }
            }
        }
    }

    #[test]
    fn a_first_turn_the_worker_has_written_is_waited_for() {
        let turns = [None, Some(turn_of(session(), old(), 0, 0))];
        for (turn, said) in turns.into_iter().flat_map(|turn| {
            [DONE_MESSAGE, "Still working on the tests."].map(|said| (turn.clone(), said))
        }) {
            let (rig, run) = ended_at_launch(SessionState::Failed, turn);
            say(&rig, said);
            let before = event_count(&rig, &run);
            assert!(is_skipped(&pass(&rig, &run)));
            assert_eq!(event_count(&rig, &run), before + 1);
            assert_eq!(
                rig.steps(&run).last().map(String::as_str),
                Some(format!("resume-turn-waiting {SESSION} 1 1 0").as_str())
            );
            assert_eq!(probes(&rig), vec![probe(1)]);
            assert!(!rig.finished(&run));
        }
    }

    #[test]
    fn a_stuck_path_cut_short_after_its_decision_is_finished() {
        let (rig, run) = ended_at_launch(SessionState::Failed, None);
        never_written(&rig);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(
            rig.steps(&run)
                .iter()
                .any(|step| step.starts_with("stuck-stop")),
            "{:?}",
            rig.steps(&run)
        );
        assert!(!rig.finished(&run));
        let reason = messages::session_failed_at_launch(&session());
        assert_eq!(pass(&rig, &run), ResumeStep::Stuck { reason });
        assert!(rig.finished(&run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        let (code, recorded) = stuck_line(&rig, &run);
        assert_eq!(code, StuckCode::SessionFailedAtLaunch.as_str());
        assert!(recorded.contains(SESSION), "{recorded}");
        assert!(
            !rig.worker
                .calls()
                .iter()
                .any(|call| matches!(call, Call::EndSessions { .. })),
            "{:?}",
            rig.worker.calls()
        );
    }

    #[test]
    fn a_session_that_took_its_launch_and_then_failed_is_still_an_interruption() {
        let (rig, run) =
            ended_at_launch(SessionState::Failed, Some(turn_of(session(), old(), 0, 1)));
        never_written(&rig);
        pass_one(&rig, &run);
        assert_eq!(rig.worker.calls()[0], probe(1));
    }

    #[test]
    fn a_session_whose_turn_the_ledger_read_is_still_an_interruption() {
        for turn in [None, Some(turn_of(session(), old(), 0, 0))] {
            let (rig, run) = ended_at_launch(SessionState::Failed, turn.clone());
            rig.step(&run, "turn-read 1");
            never_written(&rig);
            pass_one(&rig, &run);
            assert_eq!(probes(&rig), vec![probe(2)], "{turn:?}");
            assert_eq!(interruptions(&rig, &run).len(), 1, "{turn:?}");
            assert!(!rig.finished(&run), "{turn:?}");
        }
    }

    #[test]
    fn a_session_still_starting_is_left_alone() {
        let (rig, run) = ended_at_launch(SessionState::Starting, None);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(!rig.finished(&run));
    }
}

mod a_first_turn_that_never_shows {
    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::worker::AlwaysHeld;

    fn answered_and_not_shown() -> (Rig, RunId) {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.view = fleet(Some(SessionState::Failed)).build();
        (rig, run)
    }

    fn minutes(rig: &Rig, n: u64) {
        rig.clock.advance(secs(n * 60));
    }

    fn waits(rig: &Rig, run: &RunId) {
        say(rig, "Still working on the tests.");
        assert!(is_skipped(&pass(rig, run)));
        assert!(interruptions(rig, run).is_empty());
        assert!(!rig.finished(run));
    }

    fn goes_stuck(rig: &Rig, run: &RunId) {
        say(rig, "Still working on the tests.");
        assert_eq!(
            pass(rig, run),
            ResumeStep::Stuck {
                reason: first_turn_unshown(&session())
            }
        );
        assert!(interruptions(rig, run).is_empty());
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| matches!(call, Call::Turn { .. })),
            "{:?}",
            rig.worker.calls()
        );
        assert!(rig.finished(run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        let stuck = rig
            .events(run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(
            stuck.cause.unwrap()["reason"],
            StuckCode::SessionFailedAtLaunch.as_str()
        );
    }

    fn records(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| {
                step.starts_with("resume-turn-waiting ") || step.starts_with("resume-turn-shown ")
            })
            .collect()
    }

    fn waiting(generation: u64, ms: u64) -> String {
        format!("resume-turn-waiting {SESSION} 1 {generation} {ms}")
    }

    fn shown() -> String {
        format!("resume-turn-shown {SESSION} 1")
    }

    #[test]
    fn the_first_answer_is_recorded_on_the_clock_and_a_second_keeps_its_time() {
        let (rig, run) = answered_and_not_shown();
        minutes(&rig, 3);
        waits(&rig, &run);
        assert_eq!(records(&rig, &run), [waiting(1, 180_000)]);
        minutes(&rig, 1);
        waits(&rig, &run);
        assert_eq!(records(&rig, &run), [waiting(1, 180_000)]);
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1)]);
    }

    #[test]
    fn a_turn_that_does_not_show_within_the_limit_goes_stuck_as_failed_at_launch() {
        let (rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 14);
        waits(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1), probe(1)]);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(rig.worker.calls().len(), 3);
    }

    #[test]
    fn a_turn_that_shows_clears_the_wait_and_is_read_as_before() {
        let (mut rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 20);
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 1))
            .build();
        never_written(&rig);
        pass_one(&rig, &run);
        assert_eq!(records(&rig, &run), [waiting(1, 0), shown()]);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(rig.worker.calls()[..2], [probe(1), probe(1)]);
    }

    #[test]
    fn every_shape_that_never_got_going_waits_at_14_minutes_and_goes_stuck_at_15() {
        for state in [SessionState::Failed, SessionState::Finished] {
            let what = if state == SessionState::Failed {
                "failed"
            } else {
                "finished"
            };
            for turn in [None, Some(turn_of(session(), old(), 0, 0))] {
                let case = format!("{state:?} {turn:?}");
                let mut rig = Rig::on_fake();
                let run = run_id(1);
                building(&rig, &run);
                let view = fleet(Some(state));
                rig.view = match turn {
                    Some(turn) => view.turn(turn),
                    None => view,
                }
                .build();
                waits(&rig, &run);
                minutes(&rig, 14);
                waits(&rig, &run);
                assert_eq!(records(&rig, &run), [waiting(1, 0)], "{case}");
                minutes(&rig, 1);
                goes_stuck(&rig, &run);
                let stuck = rig
                    .events(&run)
                    .into_iter()
                    .find(|e| e.event == "stuck")
                    .unwrap();
                let recorded = stuck.data["reason"].as_str().unwrap();
                assert!(
                    recorded.contains(&format!("ended as {what}")),
                    "{case}: {recorded}"
                );
                assert!(
                    recorded.contains("its turn record did not show for 15 minutes"),
                    "{case}: {recorded}"
                );
                assert_eq!(
                    rig.worker.calls(),
                    vec![probe(1), probe(1), probe(1)],
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn a_cleared_wait_is_not_counted_again_when_the_turn_record_goes() {
        let (mut rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 20);
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 1))
            .build();
        for _ in 0..2 {
            rig.worker
                .on_turn(Err(WorkerError::Unreachable("timed out".into())));
            assert!(advance(&rig.ctx(), &run).is_err());
        }
        assert_eq!(records(&rig, &run), [waiting(1, 0), shown()]);
        rig.view = fleet(Some(SessionState::Failed)).build();
        waits(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [waiting(1, 0), shown(), waiting(1, 1_200_000)]
        );
    }

    #[test]
    fn a_waited_out_turn_keeps_what_its_machine_answered() {
        let (rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 15);
        say(&rig, DONE_MESSAGE);
        let reason = first_turn_unshown(&session());
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: reason.clone()
            }
        );
        assert_eq!(
            reason,
            "the build session 00000000 wrote its first turn, and its turn record did not \
                 show for 15 minutes"
        );
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(
            stuck.cause.unwrap()["reason"],
            StuckCode::SessionFailedAtLaunch.as_str()
        );
        let recorded = stuck.data["reason"].as_str().unwrap();
        assert!(recorded.contains(SESSION), "{recorded}");
        assert!(recorded.contains("ended as failed"), "{recorded}");
        assert!(
            recorded.contains("its turn record did not show for 15 minutes"),
            "{recorded}"
        );
        assert!(
            !recorded.contains("before it took its launch"),
            "{recorded}"
        );
        assert!(recorded.contains("pull/12"), "{recorded}");
        let comment = the_stuck_comment(&rig);
        assert!(comment.contains(&reason), "{comment}");
        assert!(!comment.contains("failed when it launched"), "{comment}");
        assert!(comment.contains("pull/12"), "{comment}");
    }

    #[test]
    fn a_waited_out_turn_cut_short_after_its_decision_keeps_what_was_answered() {
        let (rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 15);
        say(&rig, DONE_MESSAGE);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(!rig.finished(&run));
        say(&rig, DONE_MESSAGE);
        let reason = first_turn_unshown(&session());
        assert_eq!(pass(&rig, &run), ResumeStep::Stuck { reason });
        assert!(rig.finished(&run));
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(
            stuck.cause.unwrap()["reason"],
            StuckCode::SessionFailedAtLaunch.as_str()
        );
        let recorded = stuck.data["reason"].as_str().unwrap();
        assert!(recorded.contains("pull/12"), "{recorded}");
        assert!(
            recorded.contains("its turn record did not show for 15 minutes"),
            "{recorded}"
        );
        let comment = the_stuck_comment(&rig);
        assert!(comment.contains("pull/12"), "{comment}");
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1), probe(1)]);
    }

    #[test]
    fn a_waited_out_turn_cut_short_is_finished_when_its_read_again_fails() {
        let (rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 15);
        say(&rig, DONE_MESSAGE);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(!rig.finished(&run));
        rig.worker
            .on_turn(Err(WorkerError::Unreachable("timed out".into())));
        let reason = first_turn_unshown(&session());
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: reason.clone()
            }
        );
        assert!(rig.finished(&run));
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(
            stuck.cause.unwrap()["reason"],
            StuckCode::SessionFailedAtLaunch.as_str()
        );
        let recorded = stuck.data["reason"].as_str().unwrap();
        assert!(!recorded.contains("pull/12"), "{recorded}");
        let comment = the_stuck_comment(&rig);
        assert!(comment.contains(&reason), "{comment}");
        assert!(!comment.contains("pull/12"), "{comment}");
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1), probe(1)]);
    }

    #[test]
    fn a_stuck_path_at_launch_cut_short_after_a_wait_asks_nothing_more() {
        let (rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        never_written(&rig);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: messages::session_failed_at_launch(&session())
            }
        );
        assert!(rig.finished(&run));
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1)]);
    }

    #[test]
    fn a_shown_turn_with_no_wait_recorded_writes_nothing_more() {
        let (mut rig, run) = answered_and_not_shown();
        rig.view = failed();
        never_written(&rig);
        pass_one(&rig, &run);
        assert!(records(&rig, &run).is_empty());
    }

    #[test]
    fn a_takeover_starts_the_count_again_and_never_ends_it_early() {
        let (mut rig, run) = answered_and_not_shown();
        waits(&rig, &run);
        minutes(&rig, 10);
        rig.guard = Box::new(AlwaysHeld(2));
        minutes(&rig, 10);
        waits(&rig, &run);
        assert_eq!(records(&rig, &run), [waiting(1, 0), waiting(2, 1_200_000)]);
        minutes(&rig, 14);
        waits(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_clock_reading_below_the_record_starts_the_count_again() {
        let (mut rig, run) = answered_and_not_shown();
        minutes(&rig, 30);
        waits(&rig, &run);
        rig.clock = FakeClock::new();
        minutes(&rig, 5);
        waits(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [waiting(1, 1_800_000), waiting(1, 300_000)]
        );
        minutes(&rig, 15);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_wait_recorded_for_another_session_does_not_count() {
        let (rig, run) = answered_and_not_shown();
        let other = format!("resume-turn-waiting {} 1 1 0", resumed_session());
        rig.step(&run, &other);
        minutes(&rig, 20);
        waits(&rig, &run);
        assert_eq!(records(&rig, &run), [other, waiting(1, 1_200_000)]);
    }

    #[test]
    fn a_failure_recorded_for_the_turn_does_not_count_as_a_wait() {
        let (rig, run) = answered_and_not_shown();
        rig.step(&run, &format!("resume-turn-failing {SESSION} 1 1 0"));
        minutes(&rig, 20);
        waits(&rig, &run);
        assert_eq!(records(&rig, &run), [waiting(1, 1_200_000)]);
    }
}

mod a_turn_probe_that_keeps_failing {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::ledger::testing::{T0, ticking};
    use crate::factory::worker::AlwaysHeld;
    use crate::store::Store;

    fn call_failed(rig: &Rig) {
        rig.worker.on_turn(Err(WorkerError::Failed(
            "the owner runs an older Foundry".into(),
        )));
    }

    fn fails(rig: &Rig, run: &RunId) {
        call_failed(rig);
        let error = advance(&rig.ctx(), run).unwrap_err();
        assert!(
            matches!(error, RunError::Worker(WorkerError::Failed(_))),
            "{error}"
        );
        assert!(interruptions(rig, run).is_empty());
        assert!(archive_calls(rig).is_empty());
    }

    fn goes_stuck(rig: &Rig, run: &RunId) {
        call_failed(rig);
        assert_eq!(
            pass(rig, run),
            ResumeStep::Stuck {
                reason: TURN_UNREADABLE.into()
            }
        );
        assert!(interruptions(rig, run).is_empty());
        assert!(
            rig.worker
                .calls()
                .iter()
                .all(|call| matches!(call, Call::Turn { .. })),
            "{:?}",
            rig.worker.calls()
        );
        assert!(rig.finished(run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        let stuck = rig
            .events(run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(
            stuck.cause.unwrap()["reason"],
            StuckCode::TurnUnreadable.as_str()
        );
        assert!(stuck.data.to_string().contains("older Foundry"));
        let comment = the_stuck_comment(rig);
        assert!(comment.contains(TURN_UNREADABLE), "{comment}");
        assert!(!comment.contains("older Foundry"), "{comment}");
    }

    fn minutes(rig: &Rig, n: u64) {
        rig.clock.advance(secs(n * 60));
    }

    fn records(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| {
                step.starts_with("resume-turn-failing ")
                    || step.starts_with("resume-turn-answered ")
            })
            .collect()
    }

    fn failing(turn: u64, generation: u64, ms: u64) -> String {
        format!("resume-turn-failing {SESSION} {turn} {generation} {ms}")
    }

    fn answered(turn: u64) -> String {
        format!("resume-turn-answered {SESSION} {turn}")
    }

    #[test]
    fn the_limit_is_the_unreachable_limit() {
        assert_eq!(TURN_FAILING_FOR, UNREACHABLE_FOR);
    }

    #[test]
    fn the_first_failure_is_recorded_on_the_clock_before_the_error_is_returned() {
        let (rig, run) = failed_with_turns_unasked();
        minutes(&rig, 3);
        fails(&rig, &run);
        assert_eq!(records(&rig, &run), [failing(1, 1, 180_000)]);
        minutes(&rig, 1);
        fails(&rig, &run);
        assert_eq!(records(&rig, &run), [failing(1, 1, 180_000)]);
    }

    #[test]
    fn a_probe_that_keeps_failing_past_the_limit_goes_stuck_for_a_person() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 14);
        fails(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1), probe(1)]);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(rig.worker.calls().len(), 3);
    }

    #[test]
    fn in_a_session_its_worker_cut_off_goes_stuck_for_a_person_past_the_limit() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), "w"))
            .session(
                session_record(m1(), session(), old(), SessionState::Failed)
                    .with(|body| body.cut_off = true),
            )
            .turn(turn_of(session(), old(), 1, 32))
            .build();
        fails(&rig, &run);
        minutes(&rig, 15);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_shown_turn_whose_read_keeps_failing_past_the_limit_goes_stuck_for_a_person() {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 32))
            .build();
        fails(&rig, &run);
        minutes(&rig, 14);
        fails(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1), probe(1)]);
    }

    #[test]
    fn a_probe_short_of_the_limit_is_still_an_error() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 14);
        fails(&rig, &run);
        assert!(!rig.finished(&run));
        assert!(rig.fake.comments(REPO, ISSUE).is_empty());
    }

    #[test]
    fn a_never_written_answer_clears_the_record() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 10);
        never_written(&rig);
        pass_one(&rig, &run);
        assert_eq!(records(&rig, &run), [failing(1, 1, 0), answered(1)]);
    }

    #[test]
    fn the_fleet_showing_the_session_unreachable_breaks_the_failures() {
        let (mut rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 10);
        rig.view = fleet(Some(SessionState::Unreachable))
            .unreachable(m1(), secs(60))
            .build();
        let _ = advance(&rig.ctx(), &run);
        assert_eq!(rig.worker.calls(), vec![probe(1)]);
        assert_eq!(records(&rig, &run), [failing(1, 1, 0), answered(1)]);
        rig.view = failed();
        minutes(&rig, 10);
        fails(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [failing(1, 1, 0), answered(1), failing(1, 1, 1_200_000)]
        );
    }

    #[test]
    fn a_failure_recorded_for_another_session_does_not_count() {
        let (rig, run) = failed_with_turns_unasked();
        let other = format!("resume-turn-failing {} 1 1 0", resumed_session());
        rig.step(&run, &other);
        minutes(&rig, 20);
        fails(&rig, &run);
        assert_eq!(records(&rig, &run), [other, failing(1, 1, 1_200_000)]);
        assert!(!rig.finished(&run));
    }

    #[test]
    fn a_stuck_path_cut_short_is_finished_asking_the_owner_nothing() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 15);
        call_failed(&rig);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(!rig.finished(&run));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: TURN_UNREADABLE.into()
            }
        );
        assert!(rig.finished(&run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(1)]);
    }

    #[test]
    fn a_probe_that_recovers_before_the_limit_decides_nothing_and_clears_the_record() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 10);
        say(&rig, DONE_MESSAGE);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(interruptions(&rig, &run).is_empty());
        assert_eq!(records(&rig, &run), [failing(1, 1, 0), answered(1)]);
        minutes(&rig, 10);
        fails(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [failing(1, 1, 0), answered(1), failing(1, 1, 1_200_000)]
        );
        minutes(&rig, 14);
        fails(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_read_with_no_failure_recorded_writes_nothing() {
        let (rig, run) = failed_with_turns_unasked();
        say(&rig, DONE_MESSAGE);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(records(&rig, &run).is_empty(), "{:?}", rig.steps(&run));
        assert_eq!(event_count(&rig, &run), before + 1);
        let waiting = format!("resume-turn-waiting {SESSION} 1 1 0");
        assert!(rig.steps(&run).contains(&waiting), "{:?}", rig.steps(&run));
    }

    #[test]
    fn an_unreachable_answer_breaks_the_failures() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 10);
        rig.worker
            .on_turn(Err(WorkerError::Unreachable("timed out".into())));
        assert!(advance(&rig.ctx(), &run).is_err());
        assert_eq!(records(&rig, &run), [failing(1, 1, 0), answered(1)]);
        minutes(&rig, 10);
        fails(&rig, &run);
        assert_eq!(records(&rig, &run).len(), 3);
    }

    #[test]
    fn a_restart_of_the_daemon_keeps_the_first_failure_time() {
        let (mut rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 10);
        let store = Store::open(rig._dir.path().join("foundry.db")).unwrap();
        rig.ledger = crate::factory::ledger::testing::ledger(
            &Arc::new(Mutex::new(store)),
            MachineId(uuid::Uuid::from_u128(0x1)),
            1,
            ticking(T0 + 3_600_000, 1000),
        );
        assert_eq!(records(&rig, &run), [failing(1, 1, 0)]);
        minutes(&rig, 4);
        fails(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_takeover_starts_the_count_again_and_never_ends_it_early() {
        let (mut rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        minutes(&rig, 10);
        rig.guard = Box::new(AlwaysHeld(2));
        minutes(&rig, 10);
        fails(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [failing(1, 1, 0), failing(1, 2, 1_200_000)]
        );
        minutes(&rig, 14);
        fails(&rig, &run);
        minutes(&rig, 1);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_clock_reading_below_the_record_starts_the_count_again() {
        let (mut rig, run) = failed_with_turns_unasked();
        minutes(&rig, 30);
        fails(&rig, &run);
        rig.clock = FakeClock::new();
        minutes(&rig, 5);
        fails(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [failing(1, 1, 1_800_000), failing(1, 1, 300_000)]
        );
        minutes(&rig, 15);
        goes_stuck(&rig, &run);
    }

    #[test]
    fn a_failure_of_another_turn_does_not_count() {
        let (rig, run) = failed_with_turns_unasked();
        fails(&rig, &run);
        rig.step(&run, "turn-read 1");
        minutes(&rig, 20);
        fails(&rig, &run);
        assert_eq!(
            records(&rig, &run),
            [failing(1, 1, 0), failing(2, 1, 1_200_000)]
        );
        assert_eq!(rig.worker.calls(), vec![probe(1), probe(2)]);
    }
}

mod a_reported_pull_request_cut_off_at_work {
    use super::*;
    use crate::factory::gate::{self, MACHINE_GONE_AFTER};
    use crate::factory::runs::gating::{ARCHIVE_TRIES, GATE_CUT_OFF, UNSEEN_PASSES, gate_running};

    const HEAD: &str = "1111111111111111111111111111111111111111";
    const BASE_TIP: &str = "2222222222222222222222222222222222222222";

    fn gate_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0x6a7))
    }

    fn reported() -> (Rig, RunId) {
        let rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        pr_opened(&rig, &run);
        rig.step(&run, "turn-read 1");
        rig.fake.set_pull(REPO, pr_on(PR_BRANCH, false));
        (rig, run)
    }

    fn away(span: Duration, prompts: u64) -> StoreView {
        StoreView::builder()
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .session(session_record(
                m1(),
                session(),
                old(),
                SessionState::Unreachable,
            ))
            .turn(turn_of(session(), old(), 1, prompts))
            .unreachable(m1(), span)
            .build()
    }

    fn at_work(span: Duration) -> StoreView {
        away(span, 2)
    }

    fn gate_in_flight(rig: &Rig, run: &RunId) {
        rig.step(
            run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", m1()),
        );
        rig.step(run, &format!("gate-created 1 {}", gate_workspace()));
        assert!(gate_running(&rig.events(run)));
    }

    #[test]
    fn is_interrupted_at_15_minutes_and_resumed_on_the_pull_requests_branch() {
        let (mut rig, run) = reported();
        rig.view = at_work(UNREACHABLE_FOR);
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 1,
                workspace: Some(old()),
            }
        );
        let lines = interruptions(&rig, &run);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["branch"], PR_BRANCH);
        assert_eq!(
            resume_steps(&rig, &run),
            [
                format!("resume-archiving 1 {}", old()),
                "resume-archive-asked 1".to_string(),
            ]
        );
        rig.view = archived();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        resume_workspace_made(&mut rig, &run);
        assert_eq!(
            resumed(&mut rig, &run),
            ResumeStep::Started {
                resumes: 1,
                session: resumed_session(),
            }
        );
        let Some(Call::Create { request, .. }) = create_calls(&rig).pop() else {
            panic!("no create");
        };
        assert_eq!(request.name, "fac/8-1-r1");
        assert_eq!(
            request.checkout,
            Checkout::Branch {
                name: PR_BRANCH.into()
            }
        );
    }

    #[test]
    fn records_nothing_and_stays_building_short_of_15_minutes() {
        let (mut rig, run) = reported();
        rig.view = at_work(UNREACHABLE_FOR - Duration::from_secs(1));
        assert!(!takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
        assert_eq!(rig.ctx().seen(&run).unwrap().state, Some(State::Building));
    }

    #[test]
    fn a_session_at_rest_when_last_seen_is_left_to_the_gate() {
        let (mut rig, run) = reported();
        rig.view = away(UNREACHABLE_FOR * 2, 1);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(interruptions(&rig, &run).is_empty());
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_run_with_a_recorded_pass_is_left_to_the_gate() {
        let (mut rig, run) = reported();
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("gate-passed {HEAD} 1"),
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
        rig.view = at_work(UNREACHABLE_FOR);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn a_gate_in_flight_is_marked_could_not_run_before_the_interruption() {
        let (mut rig, run) = reported();
        gate_in_flight(&rig, &run);
        rig.view = at_work(UNREACHABLE_FOR);
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Archiving {
                resumes: 1,
                workspace: Some(old()),
            }
        );
        let events = rig.events(&run);
        assert!(!gate_running(&events));
        let reason = gate::could_not_run(None, MACHINE_GONE_AFTER, None).unwrap();
        let expected = format!("gate-could-not-run 1 1 1 1 {reason}");
        let could_not_run = events
            .iter()
            .position(|e| step_text(e).as_deref() == Some(expected.as_str()))
            .expect("the gate could not run");
        let interrupted = events
            .iter()
            .position(|e| e.event == "session_interrupted")
            .expect("the interruption");
        assert!(could_not_run < interrupted);
        assert_eq!(rig.worker.calls(), vec![archived_call()]);
    }

    #[test]
    fn a_gate_in_flight_on_a_machine_that_is_not_gone_is_stopped_and_could_not_run() {
        let (mut rig, run) = reported();
        rig.step(
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", m2()),
        );
        rig.step(&run, &format!("gate-created 1 {}", gate_workspace()));
        rig.view = at_work(UNREACHABLE_FOR);
        pass_one(&rig, &run);
        let events = rig.events(&run);
        assert!(!gate_running(&events));
        let expected = format!("gate-could-not-run 1 1 1 1 {GATE_CUT_OFF}");
        let could_not_run = events
            .iter()
            .position(|e| step_text(e).as_deref() == Some(expected.as_str()))
            .expect("the gate could not run");
        let interrupted = events
            .iter()
            .position(|e| e.event == "session_interrupted")
            .expect("the interruption");
        assert!(could_not_run < interrupted);
        assert_eq!(
            rig.worker.calls(),
            vec![
                Call::Archive {
                    workspace: gate_workspace()
                },
                archived_call()
            ]
        );
    }

    #[test]
    fn the_gates_failures_to_run_are_counted_for_its_attempt() {
        let (mut rig, run) = reported();
        let gone = gate::could_not_run(None, MACHINE_GONE_AFTER, None).unwrap();
        for (attempt, k) in [(1, 1), (2, 2)] {
            rig.step(
                &run,
                &format!("gate-requested {attempt} {k} {HEAD} {BASE_TIP} {}", m1()),
            );
            rig.step(
                &run,
                &format!("gate-could-not-run {attempt} {k} 1 1 {gone}"),
            );
        }
        rig.step(
            &run,
            &format!("gate-requested 2 3 {HEAD} {BASE_TIP} {}", m1()),
        );
        assert!(gate_running(&rig.events(&run)));
        rig.view = at_work(UNREACHABLE_FOR);
        pass_one(&rig, &run);
        let wait = gate::backoff(2).unwrap();
        assert!(
            rig.steps(&run)
                .contains(&format!("gate-could-not-run 2 3 2 {wait} {gone}")),
            "{:?}",
            rig.steps(&run)
        );
    }

    fn resumed_after_cut_off() -> (Rig, RunId) {
        let (mut rig, run) = reported();
        rig.view = at_work(UNREACHABLE_FOR);
        pass_one(&rig, &run);
        rig.view = archived();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        resume_workspace_made(&mut rig, &run);
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        (rig, run)
    }

    fn resumed_in(state: SessionState) -> StoreView {
        let view = with_resume_workspace("fac/8-1-r1", None).session(session_record(
            m1(),
            resumed_session(),
            fresh(),
            state,
        ));
        match state {
            SessionState::Failed | SessionState::Finished => {
                view.turn(turn_of(resumed_session(), fresh(), 0, 1))
            }
            _ => view,
        }
        .build()
    }

    #[test]
    fn a_resumed_session_stays_the_resume_steps_until_it_reports_again() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.view = resumed_in(SessionState::Idle);
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        rig.worker.on_send(Ok(0));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Resent {
                session: resumed_session()
            }
        );
        rig.view = resumed_in(SessionState::Failed);
        never_written(&rig);
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 2, .. }
        ));
        assert_eq!(interruptions(&rig, &run).len(), 2);
    }

    #[test]
    fn a_resumed_session_that_fails_at_launch_goes_stuck_naming_it() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .session(session_record(
                m1(),
                resumed_session(),
                fresh(),
                SessionState::Failed,
            ))
            .build();
        rig.worker.on_turn(Err(WorkerError::Failed(
            "the owner runs an older Foundry".into(),
        )));
        let calls = rig.worker.calls().len();
        let reason = messages::session_failed_at_launch(&resumed_session());
        assert_eq!(pass(&rig, &run), ResumeStep::Stuck { reason });
        assert_eq!(
            rig.worker.calls()[calls..],
            [Call::Turn {
                session: resumed_session(),
                n: 1
            }]
        );
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert!(rig.finished(&run));
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(
            stuck.cause.unwrap()["reason"],
            StuckCode::SessionFailedAtLaunch.as_str()
        );
        let recorded = stuck.data["reason"].as_str().unwrap();
        assert!(
            recorded.contains(&resumed_session().to_string()),
            "{recorded}"
        );
    }

    #[test]
    fn a_resumed_session_whose_turn_is_read_is_the_gates() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.step(&run, "turn-read 1");
        rig.view = resumed_in(SessionState::Failed);
        assert!(!takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn a_resumed_session_read_for_its_reminder_stays_the_resume_steps() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.step(&run, "result-line-reminding 1");
        rig.step(&run, "turn-read 1");
        rig.step(&run, "result-line-reminded");
        rig.view = resumed_in(SessionState::Failed);
        never_written(&rig);
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 2, .. }
        ));
    }

    #[test]
    fn a_resumed_session_read_after_its_reminder_is_the_gates() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.step(&run, "result-line-reminding 1");
        rig.step(&run, "turn-read 1");
        rig.step(&run, "result-line-reminded");
        rig.step(&run, "turn-read 2");
        rig.view = resumed_in(SessionState::Failed);
        assert!(!takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn a_reminder_before_the_interruption_does_not_hide_the_resumed_report() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.step(&run, "result-line-reminding 1");
        rig.step(&run, "turn-read 1");
        rig.step(&run, "result-line-reminded");
        pr_opened(&rig, &run);
        rig.step(&run, "turn-read 2");
        rig.fake.set_pull(REPO, pr_on(PR_BRANCH, false));
        let mut rig = rig;
        rig.view = StoreView::builder()
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .session(session_record(
                m1(),
                session(),
                old(),
                SessionState::Unreachable,
            ))
            .turn(turn_of(session(), old(), 2, 3))
            .unreachable(m1(), UNREACHABLE_FOR)
            .build();
        pass_one(&rig, &run);
        rig.view = archived();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        resume_workspace_made(&mut rig, &run);
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        rig.step(&run, "turn-read 1");
        assert!(!takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
    }

    #[test]
    fn a_gate_in_flight_when_a_resumed_session_is_interrupted_could_not_run() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.step(&run, "result-line-reminding 1");
        rig.step(&run, "turn-read 1");
        rig.step(&run, "result-line-reminded");
        rig.step(
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", m2()),
        );
        rig.step(&run, &format!("gate-created 1 {}", gate_workspace()));
        assert!(gate_running(&rig.events(&run)));
        rig.view = resumed_in(SessionState::Failed);
        never_written(&rig);
        assert!(matches!(
            pass(&rig, &run),
            ResumeStep::Archiving { resumes: 2, .. }
        ));
        let events = rig.events(&run);
        assert!(!gate_running(&events));
        let expected = format!("gate-could-not-run 1 1 1 1 {GATE_CUT_OFF}");
        let could_not_run = events
            .iter()
            .position(|e| step_text(e).as_deref() == Some(expected.as_str()))
            .expect("the gate could not run");
        let interrupted = events
            .iter()
            .rposition(|e| e.event == "session_interrupted")
            .expect("the interruption");
        assert!(could_not_run < interrupted);
    }

    #[test]
    fn a_gate_with_no_recorded_workspace_is_found_by_its_name() {
        let (mut rig, run) = reported();
        let earlier = WorkspaceId(uuid::Uuid::from_u128(0x6a6));
        rig.step(
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", m2()),
        );
        rig.step(&run, &format!("gate-created 1 {earlier}"));
        rig.step(&run, "gate-archived 1");
        rig.step(
            &run,
            &format!("gate-requested 2 2 {HEAD} {BASE_TIP} {}", m2()),
        );
        assert!(gate_running(&rig.events(&run)));
        rig.view = StoreView::builder()
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), gate_workspace(), "fac/8-1-g2"))
            .session(session_record(
                m1(),
                session(),
                old(),
                SessionState::Unreachable,
            ))
            .turn(turn_of(session(), old(), 1, 2))
            .unreachable(m1(), UNREACHABLE_FOR)
            .build();
        pass_one(&rig, &run);
        assert!(
            rig.steps(&run)
                .contains(&format!("gate-could-not-run 2 2 1 1 {GATE_CUT_OFF}"))
        );
        assert_eq!(
            rig.worker.calls(),
            vec![
                Call::Archive {
                    workspace: gate_workspace()
                },
                archived_call()
            ]
        );
    }

    fn gate_on_m2(rig: &Rig, run: &RunId) {
        rig.step(
            run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", m2()),
        );
        rig.step(run, &format!("gate-created 1 {}", gate_workspace()));
        assert!(gate_running(&rig.events(run)));
    }

    fn could_not_runs(rig: &Rig, run: &RunId) -> usize {
        rig.steps(run)
            .iter()
            .filter(|step| step.starts_with("gate-could-not-run "))
            .count()
    }

    fn gate_archives(rig: &Rig) -> usize {
        rig.worker
            .calls()
            .iter()
            .filter(|call| {
                **call
                    == Call::Archive {
                        workspace: gate_workspace(),
                    }
            })
            .count()
    }

    #[test]
    fn a_refused_gate_archive_keeps_its_slot_until_the_gate_is_left() {
        let (mut rig, run) = reported();
        gate_on_m2(&rig, &run);
        rig.view = at_work(UNREACHABLE_FOR);
        for _ in 1..ARCHIVE_TRIES {
            rig.worker
                .on_archive(Err(WorkerError::Failed("refused".into())));
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(interruptions(&rig, &run).is_empty());
            assert_eq!(could_not_runs(&rig, &run), 0);
            assert!(gate_running(&rig.events(&run)));
        }
        rig.worker
            .on_archive(Err(WorkerError::Failed("refused".into())));
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(could_not_runs(&rig, &run), 1);
        assert!(!gate_running(&rig.events(&run)));
        assert!(
            rig.steps(&run)
                .iter()
                .any(|step| step.starts_with("gate-left 1 ")),
            "{:?}",
            rig.steps(&run)
        );
    }

    #[test]
    fn an_unreachable_gate_archive_is_waited_out_with_its_slot_held() {
        let (mut rig, run) = reported();
        gate_on_m2(&rig, &run);
        rig.view = at_work(UNREACHABLE_FOR);
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("down".into())));
        assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Gate));
        assert!(interruptions(&rig, &run).is_empty());
        assert_eq!(could_not_runs(&rig, &run), 0);
        assert!(gate_running(&rig.events(&run)));
        rig.clock.advance(MACHINE_GONE_AFTER);
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("down".into())));
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(could_not_runs(&rig, &run), 1);
        assert!(!gate_running(&rig.events(&run)));
    }

    #[test]
    fn a_pass_cut_short_anywhere_in_the_cut_off_is_finished_once() {
        for held in 0.. {
            let (mut rig, run) = reported();
            gate_on_m2(&rig, &run);
            rig.view = at_work(UNREACHABLE_FOR);
            rig.guard = Box::new(HeldFor::new(held));
            let before = event_count(&rig, &run);
            if advance(&rig.ctx(), &run).is_ok() {
                assert!(held > 0, "the lease was never lost");
                break;
            }
            if held == 0 {
                assert_eq!(
                    event_count(&rig, &run),
                    before,
                    "a lost lease writes nothing"
                );
            }
            let freed = !gate_running(&rig.events(&run));
            let archived = gate_archives(&rig);
            assert!(
                !freed || archived == 1,
                "cut at {held}: the gate's slot was freed before its workspace was archived"
            );
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            advance(&rig.ctx(), &run).unwrap();
            assert_eq!(could_not_runs(&rig, &run), 1, "cut at {held}");
            assert_eq!(interruptions(&rig, &run).len(), 1, "cut at {held}");
            assert!(!gate_running(&rig.events(&run)), "cut at {held}");
            if freed {
                assert_eq!(gate_archives(&rig), 1, "cut at {held}");
            } else {
                assert!(gate_archives(&rig) >= 1, "cut at {held}");
            }
        }
    }

    #[test]
    fn a_gate_archived_by_a_pass_cut_short_could_not_run_in_the_next() {
        let (mut rig, run) = reported();
        gate_on_m2(&rig, &run);
        rig.step(&run, "gate-archiving 1");
        rig.step(&run, "gate-archived 1");
        assert!(!gate_running(&rig.events(&run)));
        rig.view = at_work(UNREACHABLE_FOR);
        pass_one(&rig, &run);
        assert!(
            rig.steps(&run)
                .contains(&format!("gate-could-not-run 1 1 1 1 {GATE_CUT_OFF}")),
            "{:?}",
            rig.steps(&run)
        );
        assert_eq!(gate_archives(&rig), 0);
    }

    #[test]
    fn a_gate_with_its_verdict_recorded_is_left_to_the_gate() {
        let (mut rig, run) = reported();
        gate_on_m2(&rig, &run);
        rig.step(&run, "gate-ended 1 0");
        rig.view = at_work(UNREACHABLE_FOR);
        pass_one(&rig, &run);
        assert_eq!(could_not_runs(&rig, &run), 0);
        assert_eq!(gate_archives(&rig), 0);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn a_fifth_failure_to_run_is_the_gates_stuck_and_spends_no_resume() {
        let (mut rig, run) = reported();
        fifth_in_flight(&rig, &run);
        rig.view = at_work(UNREACHABLE_FOR);
        let step = pass(&rig, &run);
        assert!(matches!(step, ResumeStep::Stuck { .. }), "{step:?}");
        assert!(
            rig.steps(&run)
                .contains(&format!("gate-could-not-run 1 5 5 - {GATE_CUT_OFF}")),
            "{:?}",
            rig.steps(&run)
        );
        assert!(interruptions(&rig, &run).is_empty());
        assert_eq!(rig.ctx().seen(&run).unwrap().state, Some(State::Stuck));
        assert!(create_calls(&rig).is_empty());
    }

    fn fifth_in_flight(rig: &Rig, run: &RunId) {
        let gone = gate::could_not_run(None, MACHINE_GONE_AFTER, None).unwrap();
        for k in 1..=4 {
            rig.step(
                run,
                &format!("gate-requested 1 {k} {HEAD} {BASE_TIP} {}", m1()),
            );
            let wait = gate::backoff(k).unwrap();
            rig.step(run, &format!("gate-could-not-run 1 {k} {k} {wait} {gone}"));
        }
        rig.step(
            run,
            &format!("gate-requested 1 5 {HEAD} {BASE_TIP} {}", m2()),
        );
        rig.step(run, &format!("gate-created 5 {}", gate_workspace()));
        assert!(gate_running(&rig.events(run)));
    }

    #[test]
    fn a_pass_cut_short_after_a_fifth_failure_to_run_still_ends_stuck() {
        for held in 0.. {
            let (mut rig, run) = reported();
            fifth_in_flight(&rig, &run);
            rig.view = at_work(UNREACHABLE_FOR);
            rig.guard = Box::new(HeldFor::new(held));
            if advance(&rig.ctx(), &run).is_ok() {
                assert!(held > 0, "the lease was never lost");
                break;
            }
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            if takes_from_the_gate(&rig.ctx(), &rig.events(&run)) {
                let step = advance(&rig.ctx(), &run).unwrap();
                assert!(
                    matches!(step, ResumeStep::Stuck { .. }),
                    "cut at {held}: {step:?}"
                );
                assert_eq!(
                    rig.ctx().seen(&run).unwrap().state,
                    Some(State::Stuck),
                    "cut at {held}"
                );
            } else {
                let seen = rig.ctx().seen(&run).unwrap();
                assert!(
                    seen.stuck_stop.is_some() || seen.state == Some(State::Stuck),
                    "cut at {held}: the gate has a run with no stuck path begun"
                );
            }
            assert!(interruptions(&rig, &run).is_empty(), "cut at {held}");
            assert!(create_calls(&rig).is_empty(), "cut at {held}");
        }
    }

    #[test]
    fn a_fifth_failure_to_run_with_no_stuck_path_begun_is_the_gates_stuck() {
        let (mut rig, run) = reported();
        fifth_in_flight(&rig, &run);
        rig.step(&run, "gate-archiving 5");
        rig.step(&run, "gate-archived 5");
        rig.step(&run, &format!("gate-could-not-run 1 5 5 - {GATE_CUT_OFF}"));
        assert!(!gate_running(&rig.events(&run)));
        rig.view = at_work(UNREACHABLE_FOR);
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        let step = pass(&rig, &run);
        assert!(matches!(step, ResumeStep::Stuck { .. }), "{step:?}");
        assert_eq!(could_not_runs(&rig, &run), 5);
        assert!(interruptions(&rig, &run).is_empty());
        assert_eq!(rig.ctx().seen(&run).unwrap().state, Some(State::Stuck));
        assert!(create_calls(&rig).is_empty());
    }

    fn closed_behind_the_snapshot(rig: &mut Rig) {
        rig.view = at_work(UNREACHABLE_FOR);
        rig.fake.set_closed(REPO, ISSUE, true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    }

    fn finished_and_nothing_spent(rig: &Rig, run: &RunId) {
        assert!(rig.finished(run));
        assert!(interruptions(rig, run).is_empty());
        assert!(create_calls(rig).is_empty());
        assert!(rig.fake.writes().is_empty(), "{:?}", rig.fake.writes());
    }

    #[test]
    fn a_fifth_failure_to_run_on_an_issue_a_person_closed_abandons_the_run() {
        let (mut rig, run) = reported();
        fifth_in_flight(&rig, &run);
        closed_behind_the_snapshot(&mut rig);
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        finished_and_nothing_spent(&rig, &run);
    }

    #[test]
    fn a_fifth_failure_to_run_on_an_issue_the_runs_own_merge_closed_ends_the_run() {
        let (mut rig, run) = reported();
        fifth_in_flight(&rig, &run);
        closed_behind_the_snapshot(&mut rig);
        rig.fake.set_pull(
            REPO,
            PullRequest {
                open: false,
                merged: true,
                ..pr_on(PR_BRANCH, false)
            },
        );
        assert_eq!(pass(&rig, &run), ResumeStep::Ended);
        finished_and_nothing_spent(&rig, &run);
    }

    #[test]
    fn a_fifth_failure_to_run_with_no_stuck_path_begun_on_a_closed_issue_abandons_the_run() {
        let (mut rig, run) = reported();
        fifth_in_flight(&rig, &run);
        rig.step(&run, "gate-archiving 5");
        rig.step(&run, "gate-archived 5");
        rig.step(&run, &format!("gate-could-not-run 1 5 5 - {GATE_CUT_OFF}"));
        closed_behind_the_snapshot(&mut rig);
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        assert_eq!(pass(&rig, &run), ResumeStep::Abandoned);
        finished_and_nothing_spent(&rig, &run);
    }

    #[test]
    fn a_gate_not_shown_yet_keeps_its_slot_until_the_gate_is_left() {
        let (mut rig, run) = reported();
        rig.step(
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", m2()),
        );
        rig.view = at_work(UNREACHABLE_FOR);
        for _ in 1..UNSEEN_PASSES {
            assert_eq!(pass(&rig, &run), ResumeStep::Waiting(Wait::Gate));
            assert!(interruptions(&rig, &run).is_empty());
            assert_eq!(could_not_runs(&rig, &run), 0);
            assert!(gate_running(&rig.events(&run)));
        }
        pass_one(&rig, &run);
        assert_eq!(could_not_runs(&rig, &run), 1);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert!(!gate_running(&rig.events(&run)));
        assert_eq!(gate_archives(&rig), 0);
    }

    #[test]
    fn a_stuck_path_begun_for_a_cut_off_run_stays_the_resume_steps() {
        let (mut rig, run) = reported();
        rig.config.limits.interruption_resumes = 0;
        rig.view = at_work(UNREACHABLE_FOR);
        rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(interruptions(&rig, &run).is_empty());
        rig.view = archived();
        assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::Stuck {
                reason: MACHINE_UNREACHABLE.into()
            }
        );
    }

    #[test]
    fn a_resumed_session_that_reports_again_is_the_gates() {
        let (mut rig, run) = resumed_after_cut_off();
        rig.view = resumed_in(SessionState::Idle);
        pr_opened(&rig, &run);
        assert!(!takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
        rig.view = resumed_in(SessionState::Failed);
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn a_gate_in_flight_short_of_15_minutes_is_left_running() {
        let (mut rig, run) = reported();
        gate_in_flight(&rig, &run);
        rig.view = at_work(UNREACHABLE_FOR - Duration::from_secs(1));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(gate_running(&rig.events(&run)));
    }

    mod typed_send_step {
        use super::*;
        use crate::factory::ledger::steps::send_forms::{ACCEPTED, LENIENT, REJECTED};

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

        #[test]
        fn an_accepted_turn_read_step_after_the_resume_is_the_gates() {
            for text in accepted("TurnRead") {
                let (rig, run) = resumed_after_cut_off();
                assert!(takes_from_the_gate(&rig.ctx(), &rig.events(&run)));
                rig.step(&run, text);
                assert!(
                    !takes_from_the_gate(&rig.ctx(), &rig.events(&run)),
                    "{text:?}"
                );
            }
        }

        #[test]
        fn a_turn_read_step_for_an_accepted_reminder_of_it_stays_the_resume_steps() {
            for text in accepted("ResultLineReminding") {
                let (rig, run) = resumed_after_cut_off();
                let turn = text.split_once(' ').unwrap().1;
                rig.step(&run, text);
                rig.step(&run, &format!("turn-read {turn}"));
                assert!(
                    takes_from_the_gate(&rig.ctx(), &rig.events(&run)),
                    "{text:?}"
                );
            }
        }

        #[test]
        fn a_turn_read_step_for_a_rejected_reminder_of_it_is_the_gates() {
            let rows: Vec<&str> = REJECTED
                .iter()
                .filter(|(tag, _)| *tag == "ResultLineReminding")
                .map(|(_, text)| *text)
                .collect();
            assert!(!rows.is_empty());
            for text in rows {
                let (rig, run) = resumed_after_cut_off();
                let digits: String = text.chars().filter(char::is_ascii_digit).collect();
                let turn = digits.parse::<u64>().unwrap_or(1);
                rig.step(&run, text);
                rig.step(&run, &format!("turn-read {turn}"));
                assert!(
                    !takes_from_the_gate(&rig.ctx(), &rig.events(&run)),
                    "{text:?}"
                );
            }
        }

        #[test]
        fn a_rejected_turn_read_step_after_the_resume_leaves_it_the_resume_steps() {
            for (_, text) in REJECTED.iter().filter(|(tag, _)| *tag == "TurnRead") {
                let (rig, run) = resumed_after_cut_off();
                rig.step(&run, text);
                assert!(
                    takes_from_the_gate(&rig.ctx(), &rig.events(&run)),
                    "{text:?}"
                );
            }
        }
    }
}
#[test]
fn the_resume_round_reader_ignores_the_machine_steps_of_a_feedback_round() {
    let (a, b, w) = (0xa, 0xb, 0xc);
    let id = |n: u128| uuid::Uuid::from_u128(n);
    let rig = Rig::on_fake();
    let run = run_id(1);
    building(&rig, &run);
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: None,
            branch: None,
            t3_error: None,
            ended_in_pass: 0,
        },
    );
    rig.step(&run, &format!("resume-machine 1 {}", id(a)));
    rig.step(&run, &format!("resume-workspace 1 {}", id(w)));
    rig.step(&run, &format!("feedback-machine 1 {}", id(b)));
    rig.step(&run, &format!("feedback-machine-given-up 1 {}", id(b)));
    let round = read_round(&rig.events(&run)).unwrap();
    assert_eq!(round.target, Some(Target::Machine(MachineId(id(a)))));
    assert_eq!(round.workspace, Some(WorkspaceId(id(w))));
    assert!(round.gave_up.is_empty());
}

mod typed_round_step {
    use serde_json::json;

    use super::*;
    use crate::factory::ledger::steps::round_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    type Since = fn(&[RunEvent], SessionId, u64) -> Option<(u64, u64)>;

    const M0: &str = "00000000-0000-0000-0000-0000000000a0";
    const W0: &str = "00000000-0000-0000-0000-0000000000b0";
    const KS: &[u32] = &[0, 1, 2, 5, u32::MAX];
    const READ_BY_THE_ROUND: &[&str] = &[
        "RoundArchiving",
        "RoundArchiveAsked",
        "RoundMachine",
        "RoundMachineGivenUp",
        "RoundRequested",
        "RoundWorkspace",
        "RoundEndingSessions",
        "RoundSending",
    ];

    fn event(name: &str, data: Value) -> RunEvent {
        RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn event_of(text: &str) -> RunEvent {
        let event = event("step_changed", json!({ "step": text }));
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn accepted() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
        ACCEPTED.iter().chain(LENIENT)
    }

    fn count_of(text: &str) -> u32 {
        text.split(' ').nth(1).unwrap().parse().unwrap()
    }

    fn primed(k: u32) -> Vec<RunEvent> {
        vec![
            event(
                names::SESSION_INTERRUPTED,
                json!({ "resumes": k, "relaunch": false, "ended_in_pass": 0 }),
            ),
            event_of(&format!("resume-machine {k} {M0}")),
            event_of(&format!("resume-workspace {k} {W0}")),
        ]
    }

    fn round_after(k: u32, text: &str) -> String {
        let mut events = primed(k);
        events.push(event_of(text));
        format!("{:?}", read_round(&events).unwrap())
    }

    fn round_of(k: u32) -> String {
        format!("{:?}", read_round(&primed(k)).unwrap())
    }

    fn session_and_turn(text: &str) -> (SessionId, u64) {
        let parts: Vec<&str> = text.split(' ').collect();
        (
            SessionId(uuid::Uuid::parse_str(parts[1]).unwrap()),
            parts[2].parse().unwrap(),
        )
    }

    #[test]
    fn an_accepted_round_step_of_a_resume_is_read_by_its_round() {
        let mut read = 0;
        for (variant, text) in accepted() {
            if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("resume-") {
                continue;
            }
            let k = count_of(text);
            assert_ne!(round_after(k, text), round_of(k), "{text:?}");
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn an_accepted_round_step_of_another_count_is_not_read_by_a_resume() {
        let mut passed = 0;
        for (variant, text) in accepted() {
            if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("resume-") {
                continue;
            }
            let other = count_of(text).wrapping_add(1);
            assert_eq!(round_after(other, text), round_of(other), "{text:?}");
            passed += 1;
        }
        assert!(passed > 0);
    }

    #[test]
    fn a_round_step_of_a_feedback_round_is_not_read_by_a_resume() {
        let mut passed = 0;
        for (variant, text) in accepted() {
            if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("feedback-") {
                continue;
            }
            let k = count_of(text);
            assert_eq!(round_after(k, text), round_of(k), "{text:?}");
            passed += 1;
        }
        assert!(passed > 0);
    }

    #[test]
    fn a_rejected_step_is_not_read_by_a_resume_of_any_count() {
        assert!(!REJECTED.is_empty());
        for (_, text) in REJECTED {
            for &k in KS {
                assert_eq!(round_after(k, text), round_of(k), "{text:?} {k}");
            }
        }
    }

    #[test]
    fn an_accepted_claim_step_moves_the_claim_or_gives_its_machine_up() {
        let mut read = 0;
        for (variant, text) in accepted() {
            let machine = text.split_once(' ').map(|(_, rest)| rest);
            match *variant {
                "ClaimMoved" => {
                    let (moved, gave_up) = moved_to(&[event_of(text)]);
                    assert_eq!(moved, machine.and_then(parse_machine), "{text:?}");
                    assert!(gave_up.is_empty(), "{text:?}");
                }
                "ClaimMovedGivenUp" => {
                    let (moved, gave_up) = moved_to(&[event_of(text)]);
                    assert_eq!(moved, None, "{text:?}");
                    let expected: Vec<MachineId> =
                        machine.and_then(parse_machine).into_iter().collect();
                    assert_eq!(gave_up, expected, "{text:?}");
                }
                _ => continue,
            }
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn a_rejected_step_does_not_move_the_claim() {
        let claimed = event_of(&format!("claim-moved {M0}"));
        let before = moved_to(std::slice::from_ref(&claimed));
        assert!(before.0.is_some());
        for (_, text) in REJECTED {
            assert_eq!(
                moved_to(&[claimed.clone(), event_of(text)]),
                before,
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_accepted_turn_failing_or_waiting_step_is_its_turns_first_answer() {
        let mut read = 0;
        for (variant, text) in accepted() {
            let since: Since = match *variant {
                "ResumeTurnFailing" => failing_since,
                "ResumeTurnWaiting" => waiting_since,
                _ => continue,
            };
            let parts: Vec<&str> = text.split(' ').collect();
            let (session, turn) = session_and_turn(text);
            let expected = (parts[3].parse().unwrap(), parts[4].parse().unwrap());
            assert_eq!(
                since(&[event_of(text)], session, turn),
                Some(expected),
                "{text:?}"
            );
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn an_accepted_turn_answered_or_shown_step_clears_its_turns_first_answer() {
        let mut read = 0;
        for (variant, text) in accepted() {
            let (since, first): (Since, &str) = match *variant {
                "ResumeTurnAnswered" => (failing_since, "resume-turn-failing"),
                "ResumeTurnShown" => (waiting_since, "resume-turn-waiting"),
                _ => continue,
            };
            let (session, turn) = session_and_turn(text);
            let earlier = event_of(&format!("{first} {session} {turn} 1 1"));
            assert_eq!(
                since(std::slice::from_ref(&earlier), session, turn),
                Some((1, 1))
            );
            assert_eq!(
                since(&[earlier, event_of(text)], session, turn),
                None,
                "{text:?}"
            );
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn a_rejected_step_is_no_answer_to_any_turn_and_clears_none() {
        let session = SessionId(
            uuid::Uuid::parse_str(crate::factory::ledger::steps::round_forms::SESSION).unwrap(),
        );
        for (_, text) in REJECTED {
            for turn in 0..=5 {
                for (since, first) in [
                    (failing_since as Since, "resume-turn-failing"),
                    (waiting_since, "resume-turn-waiting"),
                ] {
                    assert_eq!(since(&[event_of(text)], session, turn), None, "{text:?}");
                    let earlier = event_of(&format!("{first} {session} {turn} 1 1"));
                    assert_eq!(
                        since(&[earlier, event_of(text)], session, turn),
                        Some((1, 1)),
                        "{text:?} {turn}"
                    );
                }
            }
        }
    }
}

mod typed_launch_step {
    use serde_json::json;

    use super::*;
    use crate::factory::ledger::steps::launch_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    const M0: &str = "00000000-0000-0000-0000-0000000000a0";

    fn event_of(text: &str) -> RunEvent {
        RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        }
    }

    fn moved_after(text: &str) -> (Option<MachineId>, Vec<MachineId>) {
        moved_to(&[
            event_of(&format!("claim-moved {M0}")),
            event_of(&format!("claim-moved-given-up {M0}")),
            event_of(&format!("claim-moved {M0}")),
            event_of(text),
        ])
    }

    #[test]
    fn only_an_accepted_workspace_requested_step_forgets_where_the_claim_moved() {
        let kept = moved_after("not-a-step");
        assert!(kept.0.is_some() && !kept.1.is_empty());
        for (name, text) in ACCEPTED.iter().chain(LENIENT) {
            let expected = if *name == "WorkspaceRequested" {
                (None, Vec::new())
            } else {
                kept.clone()
            };
            assert_eq!(moved_after(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_step_keeps_where_the_claim_moved() {
        let kept = moved_after("not-a-step");
        assert!(!REJECTED.is_empty());
        for (_, text) in REJECTED {
            assert_eq!(moved_after(text), kept, "{text:?}");
        }
    }
}

mod resume_recovery_gaps {
    use foundry_proto::factory::HostKind;

    use crate::factory::worker::{HostSource, HostedView};

    use super::foundry::claimed_not_built;
    use super::*;

    fn m3() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x4))
    }

    fn fresh3() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xc33))
    }

    fn mixed_case(rig: &mut Rig) {
        rig.project.repo = "RawPHP/SoftFac".into();
    }

    fn created_on_m1() -> (Rig, RunId) {
        let mut rig = Rig::on_fake();
        rig.settings.machines = vec![
            named_machine(m2(), "foundry-w2"),
            named_machine(m3(), "foundry-w3"),
        ];
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, &format!("workspace-created {OLD}"));
        (rig, run)
    }

    fn m1_away_for(span: Duration) -> StoreView {
        StoreView::builder()
            .online(m2())
            .online(m3())
            .unreachable(m1(), span)
            .workspace(workspace_record(m1(), old(), BRANCH))
            .build()
    }

    fn needs_a_machine() -> ResumeStep {
        ResumeStep::NeedsMachine(Placing::MovedClaim { avoid: Vec::new() })
    }

    fn needs_a_machine_avoiding(avoid: Vec<MachineId>) -> ResumeStep {
        ResumeStep::NeedsMachine(Placing::MovedClaim { avoid })
    }

    fn moved_to(machine: MachineId, workspace: WorkspaceId) -> ResumeStep {
        ResumeStep::Moved { machine, workspace }
    }

    #[test]
    fn a_mixed_case_repo_resumes_an_interrupted_session() {
        let (mut rig, run) = interrupted();
        mixed_case(&mut rig);
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn a_mixed_case_repo_moves_a_claim_whose_machine_is_long_unreachable() {
        let mut rig = Rig::on_fake();
        mixed_case(&mut rig);
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine());
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
    }

    #[test]
    fn a_created_workspace_on_a_machine_unreachable_for_15_minutes_is_moved() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60 - 1));
        assert!(is_skipped(&pass(&rig, &run)));
        rig.view = m1_away_for(secs(15 * 60));
        assert_eq!(pass(&rig, &run), needs_a_machine());
        assert!(placed(&rig.ctx(), &run, Target::Machine(m1())).is_err());
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        assert_eq!(
            resume_steps(&rig, &run),
            vec![format!("claim-moved {}", m2())]
        );
        let steps = rig.steps(&run);
        let created = format!("workspace-created {}", fresh());
        assert!(steps.contains(&created), "{steps:?}");
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 1);
        let Call::Create { target, request } = &calls[0] else {
            panic!("a create");
        };
        assert_eq!(*target, Target::Machine(m2()));
        assert_eq!(request.name, BRANCH);
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(create_calls(&rig).len(), 1);
    }

    #[test]
    fn a_moved_workspace_whose_machine_then_stays_away_is_moved_again() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        rig.view = StoreView::builder()
            .online(m3())
            .unreachable(m1(), secs(30 * 60))
            .unreachable(m2(), secs(15 * 60))
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine());
        assert!(
            resume_steps(&rig, &run).contains(&format!("claim-moved-given-up {}", m2())),
            "{:?}",
            resume_steps(&rig, &run)
        );
        assert_eq!(pass(&rig, &run), needs_a_machine());
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(placed_on(&rig, &run, m3()), moved_to(m3(), fresh3()));
        assert_eq!(create_calls(&rig).len(), 2);
    }

    #[test]
    fn a_created_workspace_archived_by_hand_is_moved_while_its_machine_is_online() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine_avoiding(vec![m1()]));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        assert_eq!(create_calls(&rig).len(), 1);
    }

    #[test]
    fn a_created_workspace_on_a_machine_that_is_online_is_not_moved() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(is_skipped(&placed_on(&rig, &run, m2())));
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_created_workspace_whose_launch_was_sent_is_not_moved() {
        for gone in [false, true] {
            let (mut rig, run) = created_on_m1();
            rig.step(&run, "launch-sending");
            let record = workspace_record(m1(), old(), BRANCH);
            rig.view = if gone {
                StoreView::builder()
                    .online(m1())
                    .online(m2())
                    .workspace(record.gone())
                    .build()
            } else {
                m1_away_for(secs(60 * 60))
            };
            assert!(is_skipped(&pass(&rig, &run)), "gone {gone}");
            assert!(is_skipped(&placed_on(&rig, &run, m2())), "gone {gone}");
            assert!(create_calls(&rig).is_empty(), "gone {gone}");
        }
    }

    #[test]
    fn an_ended_session_whose_next_turn_never_shows_is_interrupted_after_15_minutes() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.step(&run, "turn-read 1");
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 1, 2))
            .build();
        say(&rig, "Still working on the tests.");
        assert!(is_skipped(&pass(&rig, &run)));
        let waiting = format!("resume-turn-waiting {SESSION} 2 1 0");
        assert!(rig.steps(&run).contains(&waiting), "{:?}", rig.steps(&run));
        rig.clock.advance(secs(14 * 60));
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(interruptions(&rig, &run).is_empty());
        rig.clock.advance(secs(60));
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
        assert_eq!(
            rig.worker.calls(),
            vec![probe(2), probe(2), probe(2), archived_call()]
        );
    }

    #[test]
    fn an_ended_session_whose_next_turn_says_done_and_never_shows_is_interrupted_after_15_minutes()
    {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.step(&run, "turn-read 1");
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 1, 2))
            .build();
        say(&rig, DONE_MESSAGE);
        assert!(is_skipped(&pass(&rig, &run)));
        let waiting = format!("resume-turn-waiting {SESSION} 2 1 0");
        assert!(rig.steps(&run).contains(&waiting), "{:?}", rig.steps(&run));
        rig.clock.advance(secs(14 * 60));
        say(&rig, DONE_MESSAGE);
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(interruptions(&rig, &run).is_empty());
        rig.clock.advance(secs(60));
        say(&rig, DONE_MESSAGE);
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }

    #[test]
    fn an_ended_session_whose_next_turn_shows_clears_its_wait() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.step(&run, "turn-read 1");
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 1, 2))
            .build();
        say(&rig, "Still working on the tests.");
        assert!(is_skipped(&pass(&rig, &run)));
        rig.clock.advance(secs(20 * 60));
        rig.view = fleet(Some(SessionState::Finished))
            .turn(turn_of(session(), old(), 2, 2))
            .build();
        never_written(&rig);
        pass_one(&rig, &run);
        let shown = format!("resume-turn-shown {SESSION} 2");
        assert!(rig.steps(&run).contains(&shown), "{:?}", rig.steps(&run));
    }

    fn m1_back() -> StoreView {
        StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .build()
    }

    fn turn_records(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| {
                step.starts_with("resume-turn-waiting ") || step.starts_with("resume-turn-shown ")
            })
            .collect()
    }

    #[test]
    fn a_workspace_created_after_its_move_was_given_up_is_the_claims_own() {
        for shown in [false, true] {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            claimed_not_built(&rig, &run);
            rig.step(&run, &format!("claim-moved {}", m2()));
            rig.step(&run, &format!("claim-moved-given-up {}", m2()));
            rig.step(&run, &format!("workspace-created {OLD}"));
            let view = StoreView::builder()
                .online(m1())
                .unreachable(m2(), secs(30 * 60));
            rig.view = if shown {
                view.workspace(workspace_record(m1(), old(), BRANCH))
            } else {
                view
            }
            .build();
            assert!(is_skipped(&pass(&rig, &run)), "shown {shown}");
            assert!(create_calls(&rig).is_empty(), "shown {shown}");
        }
    }

    #[test]
    fn a_workspace_asked_for_again_is_made_on_the_claimed_machine() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, &format!("claim-moved {}", m2()));
        rig.step(&run, &format!("workspace-created {}", fresh()));
        rig.step(&run, &format!("workspace-requested {BRANCH}"));
        rig.step(&run, &format!("workspace-created {OLD}"));
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(30 * 60))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_move_whose_create_failed_is_asked_again_after_the_old_machine_returns() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60));
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        assert_eq!(
            resume_steps(&rig, &run),
            vec![format!("claim-moved {}", m2())]
        );
        rig.view = m1_back();
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(pass(&rig, &run), moved_to(m2(), fresh()));
        let calls = create_calls(&rig);
        assert_eq!(calls.len(), 2);
        for call in calls {
            let Call::Create { target, .. } = call else {
                panic!("a create");
            };
            assert_eq!(target, Target::Machine(m2()));
        }
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(create_calls(&rig).len(), 2);
    }

    fn waits_for_another_than(run: &RunId, machine: MachineId) -> ResumeStep {
        ResumeStep::Skipped {
            reason: format!(
                "run {run} waits for a machine other than {machine}, which keeps its archived \
                 workspace's branch"
            ),
        }
    }

    #[test]
    fn a_workspace_the_fleet_shows_on_its_claimed_machine_is_not_moved_whatever_the_ledger_says() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, &format!("claim-moved {}", m2()));
        rig.step(&run, &format!("workspace-created {OLD}"));
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(30 * 60))
            .workspace(workspace_record(m1(), old(), BRANCH))
            .build();
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(create_calls(&rig).is_empty());
        assert!(
            !resume_steps(&rig, &run)
                .iter()
                .any(|step| step.starts_with("claim-moved-given-up")),
            "{:?}",
            resume_steps(&rig, &run)
        );
    }

    #[test]
    fn a_workspace_the_fleet_shows_on_a_long_unreachable_machine_is_moved_whatever_the_ledger_says()
    {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), secs(30 * 60))
            .workspace(workspace_record(m2(), old(), BRANCH))
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine());
    }

    #[test]
    fn an_archived_workspace_is_not_made_again_on_the_machine_that_made_it() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine_avoiding(vec![m1()]));
        for _ in 0..2 {
            assert_eq!(
                placed_on(&rig, &run, m1()),
                waits_for_another_than(&run, m1())
            );
        }
        assert!(create_calls(&rig).is_empty());
        assert!(resume_steps(&rig, &run).is_empty());
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        assert_eq!(create_calls(&rig).len(), 1);
    }

    #[test]
    fn a_moved_workspace_archived_by_hand_is_placed_again_elsewhere() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        rig.view = StoreView::builder()
            .online(m2())
            .online(m3())
            .unreachable(m1(), secs(30 * 60))
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), fresh(), BRANCH).gone())
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine_avoiding(vec![m2()]));
        assert_eq!(create_calls(&rig).len(), 1);
        assert_eq!(
            placed_on(&rig, &run, m2()),
            waits_for_another_than(&run, m2())
        );
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(placed_on(&rig, &run, m3()), moved_to(m3(), fresh3()));
        assert_eq!(create_calls(&rig).len(), 2);
    }

    #[test]
    fn a_moved_claim_is_not_placed_back_on_a_machine_that_keeps_an_archived_workspace_of_it() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        rig.view = StoreView::builder()
            .online(m1())
            .online(m3())
            .unreachable(m2(), secs(15 * 60))
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert_eq!(pass(&rig, &run), needs_a_machine_avoiding(vec![m1()]));
        assert!(
            resume_steps(&rig, &run).contains(&format!("claim-moved-given-up {}", m2())),
            "{:?}",
            resume_steps(&rig, &run)
        );
        for _ in 0..2 {
            assert_eq!(
                placed_on(&rig, &run, m1()),
                waits_for_another_than(&run, m1())
            );
        }
        assert!(
            !resume_steps(&rig, &run).contains(&format!("claim-moved {}", m1())),
            "{:?}",
            resume_steps(&rig, &run)
        );
        assert_eq!(create_calls(&rig).len(), 1);
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(placed_on(&rig, &run, m3()), moved_to(m3(), fresh3()));
        assert_eq!(create_calls(&rig).len(), 2);
    }

    #[test]
    fn a_moved_claims_first_workspace_is_an_orphan_once_its_machine_is_back() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        let view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![old()]
        );
    }

    #[test]
    fn a_claim_moved_off_an_archived_workspace_has_no_orphan() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .build();
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(placed_on(&rig, &run, m2()), moved_to(m2(), fresh()));
        let view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert_eq!(
            orphans(&view, project_id(), &run, &rig.events(&run)),
            vec![]
        );
    }

    #[test]
    fn a_moves_workspace_whose_answer_was_lost_is_no_orphan_until_it_is_recorded() {
        let (mut rig, run) = created_on_m1();
        rig.view = m1_away_for(secs(15 * 60));
        rig.worker
            .on_create(Err(WorkerError::Unreachable("timed out".into())));
        assert!(placed(&rig.ctx(), &run, Target::Machine(m2())).is_err());
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .workspace(workspace_record(m2(), fresh(), BRANCH))
            .build();
        assert_eq!(
            orphans(&rig.view, project_id(), &run, &rig.events(&run)),
            vec![]
        );
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(pass(&rig, &run), moved_to(m2(), fresh()));
        assert_eq!(
            orphans(&rig.view, project_id(), &run, &rig.events(&run)),
            vec![old()]
        );
    }

    #[test]
    fn a_created_workspace_whose_session_launched_is_not_moved() {
        let (mut rig, run) = created_on_m1();
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.view = m1_away_for(secs(60 * 60));
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(is_skipped(&placed_on(&rig, &run, m2())));
        assert!(create_calls(&rig).is_empty());
    }

    #[test]
    fn a_first_turn_wait_ends_when_a_later_turn_is_read() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.view = fleet(Some(SessionState::Failed)).build();
        say(&rig, "Still working on the tests.");
        assert!(is_skipped(&pass(&rig, &run)));
        let waiting = format!("resume-turn-waiting {SESSION} 1 1 0");
        assert_eq!(turn_records(&rig, &run), std::slice::from_ref(&waiting));
        rig.step(&run, "turn-read 1");
        rig.view = fleet(Some(SessionState::Failed))
            .turn(turn_of(session(), old(), 1, 2))
            .build();
        say(&rig, "Still working on the tests.");
        assert!(is_skipped(&pass(&rig, &run)));
        assert!(is_skipped(&pass(&rig, &run)));
        let records = turn_records(&rig, &run);
        assert_eq!(records[0], waiting);
        assert_eq!(
            records
                .iter()
                .filter(|step| **step == format!("resume-turn-shown {SESSION} 1"))
                .count(),
            1,
            "{records:?}"
        );
    }

    #[test]
    fn a_failed_session_waited_on_for_its_first_turn_is_interrupted_after_15_minutes() {
        for written in [true, false] {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            building(&rig, &run);
            rig.view = fleet(Some(SessionState::Failed)).build();
            say(&rig, "Still working on the tests.");
            assert!(is_skipped(&pass(&rig, &run)), "written {written}");
            let waiting = format!("resume-turn-waiting {SESSION} 1 1 0");
            rig.view = failed();
            if written {
                rig.clock.advance(secs(14 * 60));
                say(&rig, "Still working on the tests.");
                assert!(is_skipped(&pass(&rig, &run)));
                assert_eq!(turn_records(&rig, &run), std::slice::from_ref(&waiting));
                assert!(interruptions(&rig, &run).is_empty());
                rig.clock.advance(secs(60));
                say(&rig, "Still working on the tests.");
            } else {
                never_written(&rig);
            }
            pass_one(&rig, &run);
            assert_eq!(turn_records(&rig, &run), [waiting], "written {written}");
            assert_eq!(interruptions(&rig, &run).len(), 1, "written {written}");
        }
    }

    fn host_creates(rig: &Rig) -> Vec<CreateWorkspace> {
        create_calls(rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Create {
                    target: Target::Host(HostKind::Vims),
                    request,
                } => Some(request),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_resume_placed_at_a_host_is_asked_of_the_host() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        let _ = placed(&rig.ctx(), &run, Target::Host(HostKind::Vims));
        assert!(
            resume_steps(&rig, &run).contains(&"resume-machine 1 vims".to_owned()),
            "{:?}",
            resume_steps(&rig, &run)
        );
        let creates = host_creates(&rig);
        assert_eq!(creates.len(), 1, "{:?}", create_calls(&rig));
        assert_eq!(creates[0].name, "fac/8-1-r1");
    }

    struct AwayHost;

    impl HostSource for AwayHost {
        fn workspaces_named(&self, _: ProjectId, _: &str) -> Vec<&Record<Workspace>> {
            Vec::new()
        }
        fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            None
        }
        fn online(&self) -> bool {
            false
        }
        fn unreachable_for(&self) -> Duration {
            secs(60 * 60)
        }
    }

    #[test]
    fn a_resume_at_a_host_unreachable_for_long_waits_and_gives_nothing_up() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, "resume-machine 1 vims");
        let spent = interruptions(&rig, &run).len();
        let view = HostedView {
            fleet: &rig.view,
            host: Some((HostKind::Vims, &AwayHost)),
        };
        for _ in 0..2 {
            let ctx = RunContext {
                view: &view,
                ..rig.ctx()
            };
            let _ = advance(&ctx, &run);
            rig.clock.advance(secs(20 * 60));
        }
        assert!(
            !rig.steps(&run)
                .iter()
                .any(|step| step.starts_with("resume-machine-given-up")),
            "{:?}",
            rig.steps(&run)
        );
        assert_eq!(interruptions(&rig, &run).len(), spent);
        assert_eq!(host_creates(&rig).len(), 2, "{:?}", create_calls(&rig));
    }

    #[test]
    fn a_resume_recorded_at_a_host_is_carried_on_there() {
        let (rig, run) = archived_and_waiting_for_a_machine();
        rig.step(&run, "resume-machine 1 vims");
        let _ = advance(&rig.ctx(), &run);
        assert_eq!(host_creates(&rig).len(), 1, "{:?}", create_calls(&rig));
    }
}

mod each_run_as_its_own_hosts_login {
    use foundry_proto::factory::HostKind;
    use foundry_proto::ids::ProjectId;
    use foundry_proto::record::Workspace;

    use crate::factory::worker::{HostSource, HostedView};

    use super::*;

    const HOST_LOGIN: &str = "vims-login";

    fn seen_on(machine: &str) -> Seen {
        Seen {
            claimed: true,
            machine: Some(machine.into()),
            ..Seen::default()
        }
    }

    fn body(rig: &Rig, run: &RunId, seen: &Seen, branch: Option<&str>) -> String {
        launch_message(&rig.ctx(), run, &[], seen, branch)
            .unwrap()
            .body
            .unwrap()
    }

    struct SetUp(Vec<Record<Workspace>>);

    impl HostSource for SetUp {
        fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
            self.0
                .iter()
                .filter(|record| record.body.project == project && record.body.name == name)
                .collect()
        }
        fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            Some((TerminalState::Exited, Some(0)))
        }
        fn online(&self) -> bool {
            true
        }
        fn unreachable_for(&self) -> Duration {
            Duration::ZERO
        }
    }

    fn resumed_as(claimed_on: &str, edit: impl FnOnce(&mut Rig)) -> String {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.project.host = Some(HostKind::Vims);
        rig.project.host_login = Some(HOST_LOGIN.into());
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: claimed_on.into(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "launch-model opus");
        rig.step(&run, &format!("workspace-requested {BRANCH}"));
        rig.step(&run, &format!("workspace-created {OLD}"));
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.moved(&run, State::Triage, State::Building);
        rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
        rig.view = failed();
        never_written(&rig);
        pass_one(&rig, &run);
        rig.view = archived();
        rig.step(&run, "resume-machine 1 vims");
        edit(&mut rig);
        rig.worker.takes_hosts();
        rig.worker.on_start_session(Ok(resumed_session()));
        let host = SetUp(vec![workspace_record(m1(), fresh(), "fac/8-1-r1").with(
            |w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            },
        )]);
        let view = HostedView {
            fleet: &rig.view,
            host: Some((HostKind::Vims, &host)),
        };
        for _ in 0..4 {
            let ctx = RunContext {
                view: &view,
                ..rig.ctx()
            };
            if matches!(advance(&ctx, &run), Ok(ResumeStep::Started { .. })) {
                break;
            }
        }
        match &start_calls(&rig)[..] {
            [Call::StartSession { login, .. }] => login.clone(),
            other => panic!("{other:?} {:?}", rig.steps(&run)),
        }
    }

    #[test]
    fn a_vims_runs_resume_round_starts_its_session_as_the_hosts_login() {
        assert_eq!(resumed_as("vims", |_| ()), HOST_LOGIN);
    }

    #[test]
    fn a_vims_runs_resume_round_starts_its_session_as_the_hosts_login_after_a_logins_edit_with_the_host_off()
     {
        let edit = |rig: &mut Rig| {
            rig.project.host = None;
            rig.project.fleet_login = "edited".into();
            rig.project.logins = vec!["edited".into()];
        };
        assert_eq!(resumed_as("vims", edit), HOST_LOGIN);
    }

    #[test]
    fn a_fleet_runs_resume_round_on_the_host_starts_its_session_as_the_fleets_login() {
        assert_eq!(resumed_as(&m1().to_string(), |_| ()), LOGIN);
    }

    #[test]
    fn a_vims_runs_resume_acts_as_the_hosts_login_after_a_logins_edit() {
        let mut rig = Rig::on_fake();
        rig.project.fleet_login = "edited".into();
        rig.project.logins = vec!["edited".into()];
        rig.project.host_login = Some(HOST_LOGIN.into());
        let run = run_id(1);
        let seen = seen_on("vims");
        for branch in [Some(BRANCH), None] {
            let text = body(&rig, &run, &seen, branch);
            assert!(
                text.contains(&messages::token_sentence(HOST_LOGIN)),
                "{text}"
            );
            assert!(!text.contains(&messages::token_sentence("edited")));
        }
    }

    #[test]
    fn a_fleet_runs_resume_keeps_the_fleets_login() {
        let mut rig = Rig::on_fake();
        rig.project.host_login = Some(HOST_LOGIN.into());
        let run = run_id(1);
        let text = body(&rig, &run, &seen_on(&m1().to_string()), Some(BRANCH));
        assert!(text.contains(&messages::token_sentence(LOGIN)), "{text}");
        assert!(!text.contains(&messages::token_sentence(HOST_LOGIN)));
    }
}

mod a_claim_placed_away_from_its_archived_workspace {
    use super::foundry::claimed_not_built;
    use super::*;

    fn m3() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x4))
    }

    fn fresh3() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xc33))
    }

    fn avoiding(avoid: Vec<MachineId>) -> ResumeStep {
        ResumeStep::NeedsMachine(Placing::MovedClaim { avoid })
    }

    fn created_on_m1() -> (Rig, RunId) {
        let rig = Rig::on_fake();
        let run = run_id(1);
        claimed_not_built(&rig, &run);
        rig.step(&run, &format!("workspace-created {OLD}"));
        (rig, run)
    }

    #[test]
    fn the_machine_that_archived_the_workspace_is_named_to_avoid() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .build();
        assert_eq!(pass(&rig, &run), avoiding(vec![m1()]));
    }

    #[test]
    fn a_placer_that_ignores_the_machine_to_avoid_still_creates_nothing() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .build();
        let ResumeStep::Skipped { reason } = placed_on(&rig, &run, m1()) else {
            panic!("a skip");
        };
        assert!(
            reason.contains(&format!("waits for a machine other than {}", m1())),
            "{reason}"
        );
        assert!(create_calls(&rig).is_empty());
        assert!(resume_steps(&rig, &run).is_empty());
    }

    #[test]
    fn a_claim_whose_workspace_is_lost_but_not_archived_avoids_no_machine() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m2())
            .unreachable(m1(), secs(15 * 60))
            .workspace(workspace_record(m1(), old(), BRANCH))
            .build();
        assert_eq!(pass(&rig, &run), avoiding(Vec::new()));
    }

    #[test]
    fn every_machine_that_keeps_an_archived_workspace_of_the_claim_is_named() {
        let (mut rig, run) = created_on_m1();
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .online(m3())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .build();
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Moved {
                machine: m2(),
                workspace: fresh()
            }
        );
        rig.view = StoreView::builder()
            .online(m1())
            .online(m2())
            .online(m3())
            .workspace(workspace_record(m1(), old(), BRANCH).gone())
            .workspace(workspace_record(m2(), fresh(), BRANCH).gone())
            .build();
        assert_eq!(pass(&rig, &run), avoiding(vec![m1(), m2()]));
        rig.worker.on_create(Ok(fresh3()));
        assert_eq!(
            placed_on(&rig, &run, m3()),
            ResumeStep::Moved {
                machine: m3(),
                workspace: fresh3()
            }
        );
    }
}

mod director {
    use foundry_proto::factory::{
        DirectorDecision, DirectorDraft, DirectorState, DirectorStateName, DirectorStop,
    };
    use foundry_proto::settings::NeedsInfoMode;

    use super::*;
    use crate::factory::director::Sent;
    use crate::factory::director_records::{Move, New};

    const ANSWER: &str = "Use the second option.";

    fn answered(rig: &Rig, stopped: &RunId, attempt: u32) {
        let director = rig.ctx().director;
        director
            .write(New {
                run: stopped.clone(),
                stop: DirectorStop::NeedsInfo {
                    mode: NeedsInfoMode::Draft,
                },
                title: "Make it faster",
                body: "Do the thing.",
                approved_at: LABELED_AT,
                approved_by: "tom",
                apps: &[],
                state: DirectorState::Waiting,
                reason: None,
            })
            .unwrap();
        director
            .move_to(
                stopped,
                DirectorStateName::Waiting,
                Move {
                    draft: Some(DirectorDraft::Answer {
                        text: ANSWER.into(),
                        citations: vec![],
                        learnings: vec![],
                    }),
                    ..Move::to(DirectorState::Drafted)
                },
            )
            .unwrap();
        director
            .move_to(
                stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Sent { machine: m1() }),
                    ..Move::to(DirectorState::Readied { attempt })
                },
            )
            .unwrap();
    }

    fn first_message(rig: &Rig) -> messages::Message {
        match start_calls(rig).pop() {
            Some(Call::StartSession { first, .. }) => first,
            other => panic!("expected a start, got {other:?}"),
        }
    }

    fn resumed_to_the_end(director_accepted: Option<&str>) -> (Rig, RunId, RunId) {
        let accepted =
            director_accepted.map(|reason| (format!("director-accepted {}", run_id(1)), reason));
        resumed_with(accepted.as_slice())
    }

    fn resumed_with(steps: &[(String, &str)]) -> (Rig, RunId, RunId) {
        let mut rig = Rig::on_fake();
        rig.settings.machines = vec![named_machine(m1(), "foundry-w2")];
        let stopped = run_id(1);
        let run = run_id(2);
        answered(&rig, &stopped, 2);
        building(&rig, &run);
        for (step, reason) in steps {
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged { step: step.clone() },
                    &Cause::new(CauseStep::Start, *reason),
                )
                .unwrap();
        }
        never_written(&rig);
        rig.view = gone();
        rig.fake.set_tip(REPO, BRANCH, SHA);
        pass_one(&rig, &run);
        rig.view = archived();
        assert!(matches!(pass(&rig, &run), ResumeStep::NeedsMachine(_)));
        rig.worker.on_create(Ok(fresh()));
        assert_eq!(
            placed_on(&rig, &run, m2()),
            ResumeStep::Waiting(Wait::Workspace)
        );
        rig.view = with_resume_workspace("fac/8-2-r1", None).build();
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { .. }
        ));
        (rig, run, stopped)
    }

    #[test]
    fn an_in_attempt_resume_carries_the_director_s_answer_again() {
        let (rig, run, stopped) = resumed_to_the_end(Some("director-accepted"));
        let paragraph = messages::director_paragraph(
            REPO,
            ISSUE,
            &stopped,
            &Sent::Person {
                machine: "foundry-w2",
            },
            ANSWER,
        );
        assert_eq!(
            first_message(&rig),
            messages::directed_launch(
                REPO,
                ISSUE,
                LOGIN,
                Some(&ResumeFrom::Interrupted {
                    run: run.clone(),
                    branch: BRANCH.into(),
                }),
                Some(&paragraph),
                None,
                BODY_PATH,
            )
        );
    }

    #[test]
    fn an_in_attempt_resume_carries_the_answer_to_the_director_s_question_again() {
        use crate::factory::decision::{Answer, Asked, ChoiceKind};
        use crate::factory::runs::question::Answered;

        let answered = Answered {
            run: run_id(1),
            asked: Asked {
                k: 1,
                head: SHA.into(),
                pr: 12,
                url: "https://github.com/original-solutions/foundry/pull/12".into(),
                questions: vec![],
                decided: vec![],
                ..Default::default()
            },
            answers: vec![Answer {
                id: "F1".into(),
                kind: ChoiceKind::Fix,
                text: "Drop the retry.".into(),
                by: "tom".into(),
            }],
        };
        let json = serde_json::to_string(&answered).unwrap();
        let (rig, _, _) = resumed_with(&[
            (
                format!("director-accepted {}", run_id(1)),
                "director-accepted",
            ),
            (format!("director-answered {json}"), "director-answered"),
        ]);
        let text = first_message(&rig).body.unwrap();
        assert!(text.contains("F1: Drop the retry."), "{text}");
        assert!(text.contains(ANSWER), "{text}");
    }

    #[test]
    fn a_resume_of_a_run_the_director_did_not_ready_carries_no_answer() {
        let (rig, run, _) = resumed_to_the_end(None);
        assert_eq!(first_message(&rig), resumed_message(&run, BRANCH));
    }

    #[test]
    fn a_run_a_person_resumed_after_the_answered_one_carries_no_answer() {
        let (rig, run, _) = resumed_to_the_end(Some(crate::factory::runs::resumed::COPIED));
        assert_eq!(first_message(&rig), resumed_message(&run, BRANCH));
    }
}

mod ruling_in_flight_and_moved_owner {
    use super::*;

    #[test]
    fn a_session_that_ends_while_a_ruling_is_in_flight_is_left_to_the_ruling() {
        for state in [
            SessionState::Finished,
            SessionState::Failed,
            SessionState::Unreachable,
        ] {
            let mut rig = Rig::on_fake();
            let run = run_id(1);
            building(&rig, &run);
            rig.step(&run, "turn-read 1");
            rig.ctx()
                .write_step(
                    &run,
                    &Step::RulingRequested {
                        k: 1,
                        head: SHA.into(),
                        machine: m2().to_string(),
                        ids: vec!["F1".into()],
                    },
                    &Cause::new(CauseStep::Gate, "ruling-requested").label("turn 2"),
                )
                .unwrap();
            rig.view = fleet(Some(state))
                .turn(turn_of(session(), old(), 2, 2))
                .build();
            rig.worker.on_turn(Ok(TurnText {
                message: "F1 is wrong\nFACTORY-STUCK: disputed".into(),
                question: None,
                api_error: None,
            }));
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(
                matches!(&step, ResumeStep::Skipped { reason } if reason.contains("has a ruling in flight")),
                "{state:?}: {step:?}"
            );
            assert!(interruptions(&rig, &run).is_empty(), "{state:?}");
            assert!(archive_calls(&rig).is_empty(), "{state:?}");
        }
    }

    #[test]
    fn a_resumed_session_whose_owner_record_is_absent_checks_its_round_machine_not_the_claim_machine()
     {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: Some(1),
                branch: Some(BRANCH.into()),
                t3_error: None,
                ended_in_pass: 0,
            },
        );
        rig.step(&run, &format!("resume-machine 1 {}", m2()));
        rig.step(&run, &format!("resume-workspace 1 {}", fresh()));
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: resumed_session().to_string(),
                worktree: Some(fresh().to_string()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: Some(ResumedFrom {
                    run: run.to_string(),
                    branch: BRANCH.into(),
                }),
                base: Some("main".into()),
                title: None,
            },
        );
        rig.fake.set_tip(REPO, BRANCH, SHA);
        rig.view = StoreView::builder()
            .online(m1())
            .unreachable(m2(), UNREACHABLE_FOR)
            .session(session_record(
                m2(),
                resumed_session(),
                old(),
                SessionState::Unreachable,
            ))
            .build();
        let step = advance(&rig.ctx(), &run).unwrap();
        assert!(
            matches!(step, ResumeStep::Archiving { resumes: 2, .. }),
            "{step:?}"
        );
    }
}

mod whole_suite_elsewhere {
    use super::*;
    use foundry_proto::messages::SUITE_ELSEWHERE_SINCE;

    fn told_on(protocol: u16, review: bool) -> Vec<bool> {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        rig.config.review_gate = review;
        resume_workspace_made(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .speaks(m2(), protocol)
            .build();
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        rig.worker.started_suites_elsewhere()
    }

    #[test]
    fn an_interruption_resumes_session_is_told_when_review_is_on() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, true), [true]);
    }

    #[test]
    fn an_interruption_resumes_session_is_not_told_when_review_is_off() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, false), [false]);
    }

    #[test]
    fn an_interruption_resumes_session_on_an_older_machine_is_not_told() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE - 1, true), [false]);
    }
}

mod factory_build_session {
    use super::*;
    use foundry_proto::messages::FACTORY_RUN_SINCE;

    fn resumed_on(protocol: u16) -> (Rig, RunId) {
        let (mut rig, run) = archived_and_waiting_for_a_machine();
        resume_workspace_made(&mut rig, &run);
        rig.view = with_resume_workspace("fac/8-1-r1", None)
            .speaks(m2(), protocol)
            .build();
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        (rig, run)
    }

    #[test]
    fn an_interruption_resumes_session_names_its_run_on_a_machine_that_speaks_factory_run() {
        let (rig, run) = resumed_on(FACTORY_RUN_SINCE);
        assert_eq!(rig.worker.started_runs(), [Some(run)]);
    }

    #[test]
    fn an_interruption_resumes_session_on_an_older_machine_names_no_run() {
        let (rig, _) = resumed_on(FACTORY_RUN_SINCE - 1);
        assert_eq!(rig.worker.started_runs(), [None]);
    }

    fn ended_build_cut_off(run: &RunId, span: Duration) -> StoreView {
        StoreView::builder()
            .online(m2())
            .workspace(workspace_record(m1(), old(), BRANCH))
            .session(
                session_record(m1(), session(), old(), SessionState::Finished).with(|s| {
                    s.conversation = Some("conv-a".into());
                    s.run = Some(run.clone());
                }),
            )
            .unreachable(m1(), span)
            .build()
    }

    #[test]
    fn an_ended_build_session_whose_machine_goes_offline_is_interrupted_only_after_15_minutes() {
        let (mut rig, run) = interrupted();
        rig.view = ended_build_cut_off(&run, secs(14 * 60 + 59));
        let before = event_count(&rig, &run);
        assert!(is_skipped(&pass(&rig, &run)));
        assert_eq!(event_count(&rig, &run), before);
        assert!(rig.worker.calls().is_empty());
        rig.view = ended_build_cut_off(&run, secs(15 * 60));
        pass_one(&rig, &run);
        assert_eq!(interruptions(&rig, &run).len(), 1);
    }
}

mod codex_builds {
    use super::interrupted_the_cap::{a_feedback_round, resume_once, round_workspace};
    use super::*;
    use foundry_proto::factory::Provider;

    fn started_again(codex: bool) -> (Rig, RunId) {
        let (mut rig, run) = interrupted();
        if codex {
            rig.step(&run, ON_CODEX);
        } else {
            rig.settings.fleet.codex = Some(codex_choice());
        }
        pass_one(&rig, &run);
        rig.view = archived();
        assert_eq!(
            pass(&rig, &run),
            ResumeStep::NeedsMachine(Placing::Resume { resumes: 1 })
        );
        resume_workspace_made(&mut rig, &run);
        assert!(matches!(
            resumed(&mut rig, &run),
            ResumeStep::Started { resumes: 1, .. }
        ));
        (rig, run)
    }

    fn model_and_effort(rig: &Rig) -> (String, String) {
        match start_calls(rig).as_slice() {
            [Call::StartSession { model, effort, .. }] => (model.clone(), effort.clone()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_codex_build_is_resumed_on_codex_after_settings_leave_it() {
        let (rig, _) = started_again(true);
        assert_eq!(rig.settings.fleet.codex, None);
        assert_eq!(rig.worker.started_providers(), [Provider::Codex]);
        assert_eq!(
            model_and_effort(&rig),
            ("gpt-5.5-codex".to_owned(), "medium".to_owned())
        );
    }

    #[test]
    fn a_codex_run_resumed_twice_and_again_after_a_feedback_round_starts_on_its_own_model_each_time()
     {
        let (mut rig, run) = failed_with_turns_unasked();
        rig.step(&run, ON_CODEX);
        let first = resume_once(&mut rig, &run, 1, session(), old());
        let made = WorkspaceId(uuid::Uuid::from_u128(0xc01));
        resume_once(&mut rig, &run, 2, first, made);
        rig.moved(&run, State::Building, State::PrOpen);
        let round = a_feedback_round(&mut rig, &run, 1);
        resume_once(&mut rig, &run, 3, round, round_workspace(1));
        assert_eq!(rig.worker.started_providers(), [Provider::Codex; 3]);
        for call in start_calls(&rig) {
            let Call::StartSession { model, effort, .. } = call else {
                unreachable!()
            };
            assert_eq!(
                (model.as_str(), effort.as_str()),
                ("gpt-5.5-codex", "medium")
            );
        }
    }

    #[test]
    fn a_claude_build_is_resumed_on_claude_after_settings_turn_to_codex() {
        let (rig, _) = started_again(false);
        assert_eq!(rig.worker.started_providers(), [Provider::Claude]);
        assert_eq!(
            model_and_effort(&rig),
            ("opus".to_owned(), rig.settings.fleet.effort.clone())
        );
    }
}

mod first_build_activity {
    use foundry_proto::factory::RunActivity;

    use super::*;
    use crate::factory::runs::activity::live_activity;

    #[test]
    fn the_events_a_resume_that_moves_the_state_writes_do_not_read_as_building_once_it_is_interrupted()
     {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: m1().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.step(&run, "launch-model opus");
        rig.step(&run, &format!("workspace-requested {BRANCH}"));
        rig.step(&run, &format!("workspace-created {OLD}"));
        rig.step(&run, "approval-rechecked");
        rig.write(&run, launch(Some(BRANCH), Some("main")));
        rig.fake.set_labels(REPO, ISSUE, &["factory:triage"]);
        rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
        rig.view = failed();
        never_written(&rig);
        pass_one(&rig, &run);
        let events = rig.events(&run);
        let at = |name: &str| events.iter().rposition(|e| e.event == name).unwrap();
        assert!(at("session_launched") < at("state_changed"));
        assert!(at("state_changed") < at("session_interrupted"));
        assert_eq!(events[at("state_changed")].data["to"], "building");
        for upto in at("session_interrupted") + 1..=events.len() {
            assert_eq!(
                live_activity(&events[..upto]).0,
                Some(RunActivity::SettingUp),
                "{}",
                events[upto - 1].event
            );
        }
    }
}
