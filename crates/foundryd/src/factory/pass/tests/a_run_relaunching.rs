use super::*;

fn write(rig: &Rig, run: &RunId, event: &Event) {
    rig.ledger
        .write(run, event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn launched(rig: &Rig, run: &RunId) {
    write(
        rig,
        run,
        &Event::SessionLaunched {
            thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
            worktree: None,
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: None,
        },
    );
}

fn is_relaunching(rig: &Rig, run: &RunId) -> bool {
    let events = rig.ledger.read(run).unwrap();
    relaunching(&read_progress(&events), &events)
}

#[test]
fn is_not_a_run_whose_session_was_lost_at_the_move_to_building() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Triage);
    launched(&rig, &run);
    write(
        &rig,
        &run,
        &Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        },
    );
    assert!(!is_relaunching(&rig, &run));
}

#[test]
fn is_a_run_whose_session_was_interrupted() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    launched(&rig, &run);
    write(
        &rig,
        &run,
        &Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: Some(1),
            branch: Some("fac/5-1".into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    assert!(is_relaunching(&rig, &run));
}

#[test]
fn is_a_run_with_a_feedback_round_and_no_session_launched_for_it() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    launched(&rig, &run);
    write(
        &rig,
        &run,
        &Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["a".into()],
            left: vec![],
            message: "fix it".into(),
        },
    );
    assert!(is_relaunching(&rig, &run));
    launched(&rig, &run);
    assert!(!is_relaunching(&rig, &run));
}

fn interrupted(rig: &Rig, run: &RunId, resumes: u32, relaunch: bool) {
    write(
        rig,
        run,
        &Event::SessionInterrupted {
            resumes,
            relaunch,
            run_ordinal: Some(1),
            branch: Some("fac/5-1".into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
}

fn step(rig: &Rig, run: &RunId, text: &str) {
    write(rig, run, &Event::StepChanged { step: text.into() });
}

#[test]
fn is_not_a_run_whose_interruption_was_resumed() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    launched(&rig, &run);
    interrupted(&rig, &run, 1, false);
    assert!(is_relaunching(&rig, &run));
    step(&rig, &run, "interruption-sent 1");
    assert!(!is_relaunching(&rig, &run));
}

#[test]
fn is_a_run_with_a_relaunch_decided_until_the_session_is_launched() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    launched(&rig, &run);
    interrupted(&rig, &run, 1, true);
    assert!(is_relaunching(&rig, &run));
    launched(&rig, &run);
    assert!(!is_relaunching(&rig, &run));
    interrupted(&rig, &run, 2, false);
    assert!(is_relaunching(&rig, &run));
    launched(&rig, &run);
    assert!(!is_relaunching(&rig, &run));
}

#[test]
fn is_a_run_rate_limited_until_its_resume_is_sent() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    launched(&rig, &run);
    write(
        &rig,
        &run,
        &Event::SessionRateLimited {
            run_ordinal: 1,
            branch: Some("fac/5-1".into()),
            resumes: 1,
            model: None,
        },
    );
    assert!(is_relaunching(&rig, &run));
    step(&rig, &run, "rate-limited-sent 1");
    assert!(!is_relaunching(&rig, &run));
}

#[test]
fn is_a_run_with_a_regate_relaunch_and_no_launch_after_it() {
    let rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    launched(&rig, &run);
    write(
        &rig,
        &run,
        &Event::RegateRelaunching {
            attempt: 1,
            branch: "fac/5-1".into(),
            message: "fix it".into(),
        },
    );
    assert!(is_relaunching(&rig, &run));
    launched(&rig, &run);
    assert!(!is_relaunching(&rig, &run));
}

#[test]
fn is_listed_so_by_a_pass_for_a_run_owed_a_session_only() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 5);
    rig.hub.issue(3, &["factory:building"]);
    let plain = rig.run_in(3, 1, State::Building);
    rig.hub.issue(5, &["factory:building"]);
    let owed = rig.run_in(5, 1, State::Building);
    launched(&rig, &owed);
    write(
        &rig,
        &owed,
        &Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["a".into()],
            left: vec![],
            message: "fix it".into(),
        },
    );
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let runs = rig.status().runs;
    let owed = runs.iter().find(|r| r.run == owed).expect("the owed run");
    assert!(owed.relaunching, "{runs:?}");
    let plain = runs.iter().find(|r| r.run == plain).expect("the plain run");
    assert!(!plain.relaunching, "{runs:?}");
}
