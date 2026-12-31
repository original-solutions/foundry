use super::following_a_building_run::building_with_report;
use super::*;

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

pub(super) fn interrupted_with_its_resume_owed(rig: &mut Rig) -> RunId {
    let run = building_with_report(rig);
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    rig.view = StoreView::builder()
        .online(me())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(
            session_record(
                builder_machine(),
                session,
                workspace,
                SessionState::Unreachable,
            )
            .at(3),
        )
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 1,
            prompts: 2,
            question: false,
        })
        .unreachable(
            builder_machine(),
            crate::factory::runs::progress::UNREACHABLE_FOR,
        )
        .build();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(create_targets(rig).is_empty(), "{report:?}");
    rig.view = fleet();
    let asked = "resume-archive-asked 1".to_owned();
    if !steps_of(rig, &run).contains(&asked) {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(create_targets(rig).is_empty(), "{report:?}");
    }
    let steps = steps_of(rig, &run);
    assert!(steps.contains(&asked), "{steps:?}");
    run
}

fn interrupted_at_the_host_with_its_resume_owed(rig: &mut Rig) -> RunId {
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    interrupted_with_its_resume_owed(rig)
}

#[test]
fn it_waits_while_the_host_does_not_answer() {
    let mut rig = Rig::new();
    let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
    rig.host_online = Some(false);
    let before = rig.ledger.read(&run).unwrap().len();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.starts_with("the resume waits for host vims"), "{said}");
    assert_eq!(rig.ledger.read(&run).unwrap().len(), before, "{said}");
    assert!(create_targets(&rig).is_empty(), "{said}");
}

fn steps_of(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .into_iter()
        .filter(|e| e.event == "step_changed")
        .filter_map(|e| e.data["step"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn it_asks_no_claim_room_and_waits_in_its_own_create_at_the_host() {
    let mut rig = Rig::new();
    let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
    rig.worker.inner.on_room(Err("no room for a claim".into()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(rig.worker.inner.rooms().is_empty(), "{said}");
    assert_eq!(
        create_targets(&rig),
        vec![Target::Host(HostKind::Vims)],
        "{said}"
    );
    let steps = steps_of(&rig, &run);
    assert!(
        !steps.iter().any(|s| s.starts_with("resume-workspace")),
        "{said}: {steps:?}"
    );

    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(rig.worker.inner.rooms().is_empty(), "{said}");
    assert_eq!(
        create_targets(&rig),
        vec![Target::Host(HostKind::Vims), Target::Host(HostKind::Vims)],
        "{said}"
    );
}

#[test]
fn a_create_the_host_holds_for_room_spends_nothing_and_is_asked_again_until_it_is_made() {
    let mut rig = Rig::new();
    let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
    for _ in 0..2 {
        rig.worker
            .host_create
            .lock()
            .unwrap()
            .push_back(Err(WorkerError::Unreachable("waits for room".into())));
    }
    let made = WorkspaceId(uuid::Uuid::from_u128(0x7e1));
    rig.worker.host_create.lock().unwrap().push_back(Ok(made));
    let at_host = format!("resume-machine 1 {}", Target::Host(HostKind::Vims));
    for passes in 1..=2 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(
            create_targets(&rig),
            vec![Target::Host(HostKind::Vims); passes],
            "{said}"
        );
        let steps = steps_of(&rig, &run);
        assert_eq!(
            steps
                .iter()
                .filter(|s| s.starts_with("resume-machine "))
                .collect::<Vec<_>>(),
            vec![&at_host],
            "{said}: {steps:?}"
        );
        assert!(
            !steps
                .iter()
                .any(|s| s.starts_with("resume-workspace") || s.contains("given-up")),
            "{said}: {steps:?}"
        );
    }
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert_eq!(
        create_targets(&rig),
        vec![Target::Host(HostKind::Vims); 3],
        "{said}"
    );
    let steps = steps_of(&rig, &run);
    assert!(
        steps.contains(&format!("resume-workspace 1 {made}")),
        "{said}: {steps:?}"
    );
    assert!(
        !steps.iter().any(|s| s.contains("given-up")),
        "{said}: {steps:?}"
    );
}

#[test]
fn it_is_placed_at_the_host_when_the_host_answers_with_room() {
    let mut rig = Rig::new();
    let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert_eq!(
        create_targets(&rig),
        vec![Target::Host(HostKind::Vims)],
        "{said}"
    );
    assert!(rig.worker.inner.rooms().is_empty(), "{said}");
    let picked = format!("resume-machine 1 {}", Target::Host(HostKind::Vims));
    let steps = steps_of(&rig, &run);
    assert!(steps.contains(&picked), "{said}: {steps:?}");
}

#[test]
fn a_project_with_no_host_places_it_on_a_fleet_machine() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.starts_with("resume: "), "{said}");
    assert_eq!(
        create_targets(&rig),
        vec![Target::Machine(builder_machine())],
        "{said}"
    );
    assert!(rig.worker.inner.rooms().is_empty(), "{said}");
}

#[test]
fn a_run_claimed_on_a_fleet_machine_before_the_host_was_turned_on_resumes_on_the_fleet() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig);
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.starts_with("resume: "), "{said}");
    assert_eq!(
        create_targets(&rig),
        vec![Target::Machine(builder_machine())],
        "{said}"
    );
    assert!(rig.worker.inner.rooms().is_empty(), "{said}");
    let picked = format!("resume-machine 1 {}", builder_machine());
    let steps = steps_of(&rig, &run);
    assert!(steps.contains(&picked), "{said}: {steps:?}");
}

fn a_claim_moved_off_a_fleet_machine_long_gone(host_online: bool, room: Option<&str>) {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(host_online);
    if let Some(why) = room {
        rig.worker.inner.on_room(Err(why.into()));
    }
    let gone = MachineId(uuid::Uuid::from_u128(0x7a2));
    let run = RunId::new(REPO, 5, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let step = |step: &str| Event::StepChanged { step: step.into() };
    for event in [
        step(&format!("approved {LABELED_AT}")),
        Event::Claimed {
            machine: gone.to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        step("launch-model opus"),
        step("workspace-requested fac/5-1"),
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), builder_held())
        .unreachable(gone, Duration::from_secs(15 * 60))
        .build();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    let moved = format!("claim-moved {}", builder_machine());
    assert!(steps_of(&rig, &run).contains(&moved), "{said}");
    assert!(rig.worker.inner.rooms().is_empty(), "{said}");
}

#[test]
fn a_claim_moved_off_a_fleet_machine_long_gone_is_still_placed_on_the_fleet() {
    a_claim_moved_off_a_fleet_machine_long_gone(true, None);
}

#[test]
fn a_claim_moved_off_a_fleet_machine_long_gone_does_not_wait_on_a_silent_or_full_host() {
    a_claim_moved_off_a_fleet_machine_long_gone(false, Some("no room on the host"));
}

mod project_builder {
    use foundry_proto::factory::HubSkill;
    use foundry_proto::messages::BUILDER_SINCE;

    use super::*;

    const SKILL: &str = "acme-build";

    fn hubs(rig: &mut Rig, coordinator: &str, builder: &str) {
        let holding = |skill: &str| MachineHeld {
            hub: Some(vec![HubSkill {
                name: skill.into(),
                description: String::new(),
                alias: None,
            }]),
            ..builder_held()
        };
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .speaks(builder_machine(), BUILDER_SINCE)
            .sample(sample(builder_machine(), 0))
            .held(me(), holding(coordinator))
            .held(builder_machine(), holding(builder))
            .build();
    }

    fn claimed_with_the_skill(rig: &mut Rig, run: &RunId) {
        let step = Event::StepChanged {
            step: format!("builder {SKILL}"),
        };
        rig.ledger
            .write(run, &step, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
        rig.project_settings(|project| project.builder = "other-build".into());
    }

    #[test]
    fn a_resume_waits_at_the_host_while_the_coordinator_lacks_its_run_s_skill() {
        let mut rig = Rig::new();
        let run = interrupted_at_the_host_with_its_resume_owed(&mut rig);
        claimed_with_the_skill(&mut rig, &run);
        hubs(&mut rig, "other-build", SKILL);
        let before = rig.ledger.read(&run).unwrap().len();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            said_of(&report, &run),
            "the resume waits for host vims: the machine that starts its Vims builds has no acme-build skill"
        );
        assert_eq!(rig.ledger.read(&run).unwrap().len(), before);
        assert!(create_targets(&rig).is_empty());

        hubs(&mut rig, SKILL, "other-build");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(create_targets(&rig), [Target::Host(HostKind::Vims)]);
    }

    #[test]
    fn a_resume_on_the_fleet_waits_for_the_skill_its_run_was_claimed_with() {
        let mut rig = Rig::new();
        let run = interrupted_with_its_resume_owed(&mut rig);
        claimed_with_the_skill(&mut rig, &run);
        hubs(&mut rig, "other-build", "other-build");
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(said.starts_with("the resume waits for a machine"), "{said}");
        assert!(said.contains("no acme-build skill"), "{said}");
        assert!(create_targets(&rig).is_empty());

        hubs(&mut rig, "other-build", SKILL);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(create_targets(&rig), [Target::Machine(builder_machine())]);
    }
}
