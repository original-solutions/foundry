use foundry_proto::state::SessionState;

use super::*;

fn ws() -> WorkspaceId {
    workspace_id(WORKSPACE).unwrap()
}

fn orphaned_in_triage() -> (Rig, RunId) {
    claimed_at(&machine().to_string())
}

fn claimed_at(claim: &str) -> (Rig, RunId) {
    let mut rig = Rig::new();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: claim.into(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.step(&run, &format!("workspace-created {WORKSPACE}"));
    rig.step(&run, "launch-sending");
    rig.sim.set_assignees(&[LOGIN]);
    rig.view = StoreView::builder()
        .online(machine())
        .workspace(workspace_record(machine(), ws(), "fac/8-1"))
        .session(session_record(
            machine(),
            session_id(SESSION).unwrap(),
            ws(),
            SessionState::Idle,
        ))
        .build();
    rig.sim.set_labels(&[]);
    (rig, run)
}

fn wind_up(rig: &Rig, run: &RunId) -> Result<(), RunError> {
    let seen = rig.ctx().seen(run).unwrap();
    let detail = rig
        .ctx()
        .tracker()
        .unwrap()
        .issue(rig.ctx().repo(), ISSUE.into())
        .unwrap();
    wind_up_orphaned(
        &rig.ctx(),
        run,
        &seen,
        CauseStep::Pass,
        &StuckCode::LabelRemoved,
        &detail,
    )
}

fn ended() -> Call {
    Call::EndSessions { workspace: ws() }
}

fn session_launched() -> Event {
    Event::SessionLaunched {
        thread_id: SESSION.into(),
        worktree: Some(WORKSPACE.into()),
        branch: Some("fac/8-1".into()),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: None::<ResumedFrom>,
        base: Some("main".into()),
        title: Some("Make it faster".into()),
    }
}

fn archived() -> Call {
    Call::Archive { workspace: ws() }
}

#[test]
fn records_the_steps_the_stop_records() {
    let (rig, run) = orphaned_in_triage();
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended(), archived()]);
    let steps = rig.steps(&run);
    for step in [
        "reconcile-session-ended".to_string(),
        format!("reconcile-archiving {WORKSPACE}"),
        format!("reconcile-archived {WORKSPACE}"),
    ] {
        assert!(steps.contains(&step), "{step}: {steps:?}");
    }
    assert!(rig.finished(&run));
}

#[test]
fn cut_short_after_ending_the_session_does_not_end_it_again_on_the_next_pass() {
    let (rig, run) = orphaned_in_triage();
    rig.worker
        .on_archive(Err(WorkerError::Failed("the disk is full".into())));
    assert!(wind_up(&rig, &run).is_err());
    assert!(!rig.finished(&run));
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended(), archived(), archived()]);
    assert!(rig.finished(&run));
}

#[test]
fn cut_short_after_archiving_asks_nothing_again_on_the_next_pass() {
    let (rig, run) = orphaned_in_triage();
    rig.sim.fail("--remove-assignee", 1);
    assert!(wind_up(&rig, &run).is_err());
    assert!(!rig.finished(&run));
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended(), archived()]);
    assert!(rig.sim.assignees().is_empty());
    assert!(rig.finished(&run));
}

#[test]
fn a_machine_that_does_not_answer_is_asked_again_next_pass_with_nothing_finished() {
    let (rig, run) = orphaned_in_triage();
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
    assert!(matches!(
        wind_up(&rig, &run),
        Err(RunError::Worker(WorkerError::Unreachable(_)))
    ));
    assert!(!rig.finished(&run));
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended(), ended(), archived()]);
    assert!(rig.finished(&run));
}

fn unlisted(rig: &mut Rig) {
    rig.view = StoreView::builder()
        .online(machine())
        .session(session_record(
            machine(),
            session_id(SESSION).unwrap(),
            ws(),
            SessionState::Idle,
        ))
        .build();
}

fn left_with_no_call(rig: &Rig, run: &RunId) {
    assert_eq!(rig.worker.calls(), vec![]);
    assert!(
        rig.steps(run)
            .contains(&"reconcile-session-ended".to_string())
    );
    assert!(rig.finished(run));
}

fn unlisted_with_no_record() -> (Rig, RunId, std::sync::Arc<std::sync::atomic::AtomicU64>) {
    let (mut rig, run) = orphaned_in_triage();
    rig.view = StoreView::builder().online(machine()).build();
    let latest = rig
        .ledger
        .read(&run)
        .unwrap()
        .iter()
        .map(|e| e.ms)
        .max()
        .unwrap();
    let now = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(latest));
    let read = now.clone();
    rig.ledger = rig.ledger.clone().with_wall(std::sync::Arc::new(move || {
        read.load(std::sync::atomic::Ordering::SeqCst)
    }));
    (rig, run, now)
}

fn at(now: &std::sync::atomic::AtomicU64, ms: u64) {
    now.store(ms, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn an_unlisted_workspace_with_no_record_is_asked_until_refused_for_unreachable_for_then_counted_ended()
 {
    let (rig, run, now) = unlisted_with_no_record();
    refuse_the_end(&rig);
    assert!(wind_up(&rig, &run).is_err());
    let first = refusals(&rig, &run)[0];
    at(&now, first + refused_for() - 1);
    refuse_the_end(&rig);
    assert!(wind_up(&rig, &run).is_err());
    assert!(!rig.finished(&run));
    at(&now, first + refused_for());
    refuse_the_end(&rig);
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended(), ended(), ended()]);
    assert_eq!(refusals(&rig, &run), vec![first]);
    assert!(
        rig.steps(&run)
            .contains(&"reconcile-session-ended".to_string())
    );
    assert!(rig.finished(&run));
}

#[test]
fn a_launch_after_a_refusal_starts_the_wait_again() {
    for launched in ["launch-sending", "session launched"] {
        let (rig, run, now) = unlisted_with_no_record();
        refuse_the_end(&rig);
        assert!(wind_up(&rig, &run).is_err());
        let first = refusals(&rig, &run)[0];
        if launched == "session launched" {
            rig.write(&run, session_launched());
        } else {
            rig.step(&run, launched);
        }
        at(&now, first + refused_for());
        refuse_the_end(&rig);
        assert!(wind_up(&rig, &run).is_err(), "{launched}");
        assert_eq!(refusals(&rig, &run).len(), 2, "{launched}");
        assert!(!rig.finished(&run), "{launched}");
    }
}

#[test]
fn an_unlisted_workspace_with_no_record_whose_machine_does_not_answer_waits_with_nothing_recorded()
{
    let (mut rig, run) = orphaned_in_triage();
    rig.view = StoreView::builder().online(machine()).build();
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
    assert!(matches!(
        wind_up(&rig, &run),
        Err(RunError::Worker(WorkerError::Unreachable(_)))
    ));
    assert_eq!(rig.worker.calls(), vec![ended()]);
    assert!(refusals(&rig, &run).is_empty());
    assert!(
        !rig.steps(&run)
            .contains(&"reconcile-session-ended".to_string())
    );
    assert!(!rig.finished(&run));
}

#[test]
fn an_unlisted_workspace_whose_live_session_is_on_a_machine_gone_long_is_left_with_no_call() {
    let (mut rig, run) = orphaned_in_triage();
    rig.view = StoreView::builder()
        .unreachable(machine(), super::progress::UNREACHABLE_FOR)
        .session(session_record(
            machine(),
            session_id(SESSION).unwrap(),
            ws(),
            SessionState::Idle,
        ))
        .build();
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("refused".into())));
    wind_up(&rig, &run).unwrap();
    left_with_no_call(&rig, &run);
}

#[test]
fn an_unlisted_workspace_with_no_record_on_a_machine_gone_long_is_left_with_no_call() {
    let (mut rig, run) = orphaned_in_triage();
    rig.view = StoreView::builder()
        .unreachable(machine(), super::progress::UNREACHABLE_FOR)
        .build();
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
    wind_up(&rig, &run).unwrap();
    left_with_no_call(&rig, &run);
}

#[test]
fn a_session_launched_after_a_cut_short_wind_up_is_ended_by_the_next_one() {
    for launched in [
        "launch-sending",
        "launch-sending resumed-from fac/8-1",
        "session launched",
    ] {
        let (rig, run) = orphaned_in_triage();
        rig.worker
            .on_archive(Err(WorkerError::Failed("the disk is full".into())));
        assert!(wind_up(&rig, &run).is_err());
        if launched == "session launched" {
            rig.write(&run, session_launched());
        } else {
            rig.step(&run, launched);
        }
        wind_up(&rig, &run).unwrap();
        assert_eq!(
            rig.worker.calls(),
            vec![ended(), archived(), ended(), archived()],
            "{launched}"
        );
        assert!(rig.finished(&run));
    }
}

#[test]
fn an_unlisted_workspace_of_a_run_claimed_at_a_host_that_let_it_go_is_left_with_no_call() {
    let (mut rig, run) = claimed_at("vims");
    rig.view = StoreView::builder().online(machine()).build();
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("refused".into())));
    wind_up(&rig, &run).unwrap();
    left_with_no_call(&rig, &run);
}

#[test]
fn an_unlisted_workspace_whose_session_has_ended_is_left_with_no_call() {
    for state in [SessionState::Finished, SessionState::Failed] {
        let (mut rig, run) = claimed_at("vims");
        rig.view = StoreView::builder()
            .online(machine())
            .session(session_record(
                machine(),
                session_id(SESSION).unwrap(),
                ws(),
                state,
            ))
            .build();
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("refused".into())));
        wind_up(&rig, &run).unwrap();
        left_with_no_call(&rig, &run);
    }
}

#[test]
fn a_workspace_the_fleet_shows_archived_is_not_asked_to_end_its_sessions() {
    let (mut rig, run) = orphaned_in_triage();
    let mut gone = workspace_record(machine(), ws(), "fac/8-1");
    gone.deleted = true;
    rig.view = StoreView::builder()
        .online(machine())
        .workspace(gone)
        .build();
    wind_up(&rig, &run).unwrap();
    left_with_no_call(&rig, &run);
}

#[test]
fn a_session_whose_workspace_the_fleet_does_not_list_yet_is_ended_by_the_recorded_workspace() {
    let (mut rig, run) = orphaned_in_triage();
    unlisted(&mut rig);
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended()]);
    assert!(
        rig.steps(&run)
            .contains(&"reconcile-session-ended".to_string())
    );
    assert!(rig.finished(&run));
}

#[test]
fn an_unlisted_workspace_whose_machine_does_not_answer_is_asked_again_with_nothing_finished() {
    let (mut rig, run) = orphaned_in_triage();
    unlisted(&mut rig);
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("did not answer".into())));
    assert!(matches!(
        wind_up(&rig, &run),
        Err(RunError::Worker(WorkerError::Unreachable(_)))
    ));
    assert!(!rig.finished(&run));
    assert!(
        !rig.steps(&run)
            .contains(&"reconcile-session-ended".to_string())
    );
    wind_up(&rig, &run).unwrap();
    assert_eq!(rig.worker.calls(), vec![ended(), ended()]);
    assert!(rig.finished(&run));
}
