use super::*;

fn second() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

pub(super) fn archived() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x55))
}

fn said_of(report: &PassReport, run: &RunId) -> String {
    report
        .runs
        .iter()
        .find(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"))
}

fn create_targets(rig: &Rig) -> Vec<Target> {
    rig.worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Create { target, .. } => Some(target),
            _ => None,
        })
        .collect()
}

pub(super) fn steps_of(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .into_iter()
        .filter(|e| e.event == "step_changed")
        .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
        .collect()
}

pub(super) fn claimed_with_its_workspace_archived_on_the_builder(rig: &mut Rig) -> RunId {
    let run = RunId::new(REPO, 5, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let step = |step: &str| Event::StepChanged { step: step.into() };
    for event in [
        step(&format!("approved {LABELED_AT}")),
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        step("launch-model opus"),
        step("workspace-requested fac/5-1"),
        step(&format!("workspace-created {}", archived())),
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    run
}

fn builder_only() -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
        .build()
}

#[test]
fn one_pass_moves_the_claim_to_the_other_machine_though_the_builder_ranks_first() {
    let mut rig = Rig::new();
    rig.shared.machines.push(Machine {
        id: second(),
        name: "second".into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(second(), limits(8));
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(second())
        .sample(sample(builder_machine(), 0))
        .sample(sample(second(), 1))
        .held(builder_machine(), builder_held())
        .held(second(), builder_held())
        .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
        .build();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    let moved = format!("claim-moved {}", second());
    let steps = steps_of(&rig, &run);
    assert!(steps.contains(&moved), "{said}: {steps:?}");
    assert_eq!(
        create_targets(&rig),
        vec![Target::Machine(second())],
        "{said}"
    );
}

#[test]
fn with_only_the_builder_the_resume_waits_naming_it_and_reserves_nothing_there() {
    let mut rig = Rig::new();
    rig.shared.limits.insert(builder_machine(), limits(1));
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    rig.view = builder_only();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(
        said.starts_with("the resume waits for a machine: "),
        "{said}"
    );
    assert!(
        said.contains("builder: keeps the claim's archived workspace"),
        "{said}"
    );
    assert!(create_targets(&rig).is_empty(), "{said}");
    assert_eq!(
        rig.book
            .lock()
            .counted(&rig.view)
            .get(&builder_machine())
            .copied(),
        None,
        "{said}"
    );
}

#[test]
fn another_run_in_the_same_pass_is_still_placed_on_the_builder() {
    let mut rig = Rig::new();
    rig.shared.limits.insert(builder_machine(), limits(1));
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    rig.view = builder_only();
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(
        said.starts_with("the resume waits for a machine: "),
        "{said}"
    );
    let claim = RunId::new(REPO, 6, 1).unwrap();
    assert_eq!(report.claimed, vec![claim.clone()], "{said}: {report:?}");
    let machines: Vec<String> = rig
        .ledger
        .read(&claim)
        .unwrap()
        .into_iter()
        .filter(|e| e.event == "claimed")
        .filter_map(|e| e.data["machine"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(machines, vec![builder_machine().to_string()], "{said}");
}

#[test]
fn the_slot_the_claim_held_on_the_builder_before_the_archive_is_let_go() {
    let mut rig = Rig::new();
    rig.shared.limits.insert(builder_machine(), limits(1));
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    rig.view = builder_only();
    seed(&rig.book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
    assert_eq!(
        rig.book
            .lock()
            .counted(&rig.view)
            .get(&builder_machine())
            .copied(),
        Some(1)
    );
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    let claim = RunId::new(REPO, 6, 1).unwrap();
    assert_eq!(report.claimed, vec![claim], "{said}: {report:?}");
}

#[test]
fn a_claim_moved_off_the_builder_keeps_its_slot_on_the_machine_it_moved_to() {
    let mut rig = Rig::new();
    rig.shared.machines.push(Machine {
        id: second(),
        name: "second".into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(builder_machine(), limits(0));
    rig.shared.limits.insert(second(), limits(1));
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    rig.ledger
        .write(
            &run,
            &Event::StepChanged {
                step: format!("claim-moved {}", second()),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(second())
        .sample(sample(builder_machine(), 0))
        .sample(sample(second(), 0))
        .held(builder_machine(), builder_held())
        .held(second(), builder_held())
        .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
        .build();
    seed(&rig.book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
    let on_second = |rig: &Rig| rig.book.lock().counted(&rig.view).get(&second()).copied();
    assert_eq!(on_second(&rig), Some(1));
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert_eq!(report.claimed, Vec::<RunId>::new(), "{said}: {report:?}");
    assert_eq!(on_second(&rig), Some(1), "{said}");
}
