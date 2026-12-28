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
fn a_codex_run_resumed_twice_and_again_after_a_feedback_round_starts_on_its_own_model_each_time() {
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

#[test]
fn a_codex_build_that_exits_before_its_prompt_is_stuck_and_nothing_is_started_again() {
    let mut rig = Rig::on_fake();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, ON_CODEX);
    let mut ended = session_record(m1(), session(), old(), SessionState::Failed);
    ended.body.provider = Provider::Codex;
    rig.view = fleet(None).session(ended).build();
    rig.worker.on_turn(Err(WorkerError::NotWritten(
        "turn 1 will not be written".into(),
    )));
    rig.worker.on_end_sessions(Err(WorkerError::Failed(
        "the owner runs an older Foundry".into(),
    )));
    let reason = messages::session_failed_at_launch(&session());
    assert_eq!(pass(&rig, &run), ResumeStep::Stuck { reason });
    assert!(rig.finished(&run));
    assert_eq!(rig.fake.labels(REPO, ISSUE), ["factory:stuck"]);
    let stuck = rig
        .events(&run)
        .into_iter()
        .find(|event| event.event == "stuck")
        .unwrap();
    assert_eq!(
        stuck.cause.unwrap()["reason"],
        StuckCode::SessionFailedAtLaunch.as_str()
    );
    assert!(interruptions(&rig, &run).is_empty());
    assert!(start_calls(&rig).is_empty());
    assert!(rig.worker.started_providers().is_empty());
    assert!(
        !rig.worker
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Create { .. }))
    );
}
