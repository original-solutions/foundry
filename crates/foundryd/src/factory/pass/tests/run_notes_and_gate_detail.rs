use super::*;

fn live(rig: &Rig, run: &RunId) -> foundry_proto::factory::LiveRun {
    rig.status()
        .runs
        .into_iter()
        .find(|live| &live.run == run)
        .expect("the run is live")
}

#[test]
fn a_gated_run_lists_its_gate_workspace_and_the_machine_it_runs_on() {
    let mut rig = Rig::new();
    let run = a_reported_pull_request_cut_off_at_work::gated(&mut rig);
    let live = live(&rig, &run);
    assert!(
        live.workspaces
            .contains(&WorkspaceId(uuid::Uuid::from_u128(0x6a7))),
        "{live:?}"
    );
    assert!(live.gate_machine.is_some(), "{live:?}");
    assert!(!live.stop_requested, "{live:?}");
}

#[test]
fn a_run_this_build_cannot_read_is_listed_as_unreadable() {
    let mut rig = Rig::new();
    let run = RunId::new(REPO, 5, 1).unwrap();
    a_run_this_build_cannot_read::unreadable_row(&rig, &run);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let status = rig.status();
    assert_eq!(status.unreadable, vec![run.clone()]);
    assert!(!status.runs.iter().any(|live| live.run == run));
}

#[test]
fn a_note_is_capped_at_200_characters_on_a_character_boundary() {
    let long = "é".repeat(300);
    let note = capped(&long);
    assert_eq!(note.chars().count(), 200);
    assert_eq!(note, "é".repeat(200));
    assert_eq!(capped("short"), "short");
}

fn pr_open_unarchived(rig: &mut Rig, issue: u64) -> RunId {
    let run = RunId::new(REPO, issue, 1).unwrap();
    let write = |event: Event| {
        rig.ledger
            .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    };
    let note = |text: &str| write(Event::StepChanged { step: text.into() });
    let moved = |from, to| write(Event::StateChanged { from, to });
    note(&format!("approved {LABELED_AT}"));
    write(Event::Claimed {
        machine: builder_machine().to_string(),
        github_user: LOGIN.into(),
    });
    moved(State::Ready, State::Triage);
    note("launch-model opus");
    note(&format!("workspace-requested fac/{issue}-1"));
    let old = uuid::Uuid::from_u128(0xa0);
    note(&format!("workspace-created {old}"));
    note("approval-rechecked");
    write(Event::SessionLaunched {
        thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
        worktree: Some(old.to_string()),
        branch: Some(format!("fac/{issue}-1")),
        model_instance: None,
        model: Some("opus".into()),
        model_options: None,
        resumed_from: None,
        base: Some("main".into()),
        title: Some("Make it faster".into()),
    });
    moved(State::Triage, State::Building);
    write(Event::PrOpened {
        pr: 12,
        url: "https://github.com/rawphp/softfac/pull/12".into(),
    });
    write(Event::GateCommand {
        attempt: 1,
        command: "cargo test".into(),
        exit_code: 0,
        duration_ms: 1000,
    });
    note(&format!("gate-passed {SHA} 1"));
    note("build-session-ended");
    note("gate-results-posted");
    moved(State::Building, State::PrOpen);
    rig.hub.issue(issue, &["factory:pr-open"]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    rig.hub.lock().pulls.insert(12, format!("fac/{issue}-1"));
    run
}

#[test]
fn a_pr_open_run_whose_build_is_not_cleaned_up_has_its_gate_step_run_in_feedback() {
    let mut rig = Rig::new();
    let run = pr_open_unarchived(&mut rig, 8);
    assert!(gating::pr_open_unfinished(&rig.ledger.read(&run).unwrap()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run)
        .map(|(_, s)| s)
        .collect();
    assert!(said.iter().any(|s| s.starts_with("gate: ")), "{said:?}");
    let steps: Vec<String> = rig
        .ledger
        .read(&run)
        .unwrap()
        .iter()
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .collect();
    assert!(
        steps.iter().any(|step| step.starts_with("build-archiving")),
        "{steps:?}"
    );
}
