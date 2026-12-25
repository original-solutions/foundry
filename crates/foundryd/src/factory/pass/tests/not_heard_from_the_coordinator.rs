use super::a_claim_placed_away_from_its_archived_workspace::steps_of;
use super::a_host_project_s_resume::interrupted_with_its_resume_owed;
use super::book::Queueing;
use super::overflow::targets;
use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::{
    pass_reviewed, reviewed_pr_open,
};
use super::*;
use crate::factory::placing::{GateRoom, GateWait, Need, Refused};
use crate::factory::runs::progress::release_manager_name;
use foundry_proto::messages::{RELEASE_MANAGER_SINCE, SANDBOX_SINCE};

const NOT_HEARD: &str = "builder: has not heard from the coordinator for over 5 minutes";

fn mini() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x4))
}

fn holding(unheard: &[ProjectId]) -> MachineHeld {
    MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        review: true,
        sandbox: Some(true),
        unheard: unheard.to_vec(),
        ..Default::default()
    }
}

fn builder_unheard(unheard: &[ProjectId]) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holding(unheard))
        .speaks(builder_machine(), SANDBOX_SINCE.max(RELEASE_MANAGER_SINCE))
        .build()
}

fn builder_unheard_and_mini(unheard: &[ProjectId]) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(mini())
        .sample(sample(builder_machine(), 0))
        .sample(sample(mini(), 3))
        .held(builder_machine(), holding(unheard))
        .held(mini(), holding(&[]))
        .build()
}

fn add_mini(rig: &mut Rig) {
    rig.shared.machines.push(Machine {
        id: mini(),
        name: "mini".into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(mini(), limits(8));
}

fn said_of(report: &PassReport, run: &RunId) -> String {
    assert_eq!(report.failed, None, "{report:?}");
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn a_claim_waits_while_its_only_machine_has_not_heard() {
    let mut rig = Rig::new();
    rig.view = builder_unheard(&[project_id()]);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty(), "{report:?}");
    assert_eq!(
        waiting_reason(&report, 5),
        Some(format!("no machine can take it now: {NOT_HEARD}"))
    );
}

#[test]
fn a_claim_goes_to_a_machine_that_has_heard() {
    let mut rig = Rig::new();
    add_mini(&mut rig);
    rig.view = builder_unheard_and_mini(&[project_id()]);
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(targets(&rig), vec![Target::Machine(mini())]);
}

#[test]
fn a_machine_that_has_not_heard_of_another_project_takes_the_claim() {
    let mut rig = Rig::new();
    add_mini(&mut rig);
    rig.view = builder_unheard_and_mini(&[other_project()]);
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
}

#[test]
fn a_resume_waits_for_the_machine_to_hear_and_is_then_placed_once() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig);
    rig.view = builder_unheard(&[project_id()]);
    for _ in 0..3 {
        let report = rig.pass();
        assert_eq!(
            said_of(&report, &run),
            format!("the resume waits for a machine: {NOT_HEARD}")
        );
        assert!(targets(&rig).is_empty(), "{report:?}");
    }
    let waits = steps_of(&rig, &run)
        .iter()
        .filter(|step| *step == "machine-waiting")
        .count();
    assert_eq!(waits, 1);
    rig.view = builder_unheard(&[]);
    rig.pass();
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
}

#[test]
fn a_review_round_waits_for_a_machine_that_has_heard() {
    let mut rig = Rig::new();
    let run = reviewed_pr_open(&mut rig, 8);
    rig.view = builder_unheard(&[project_id()]);
    for _ in 0..2 {
        let waits = said_of(&pass_reviewed(&mut rig), &run);
        assert!(waits.starts_with("feedback: Waiting"), "{waits}");
        assert!(waits.contains(NOT_HEARD), "{waits}");
        assert!(targets(&rig).is_empty(), "{waits}");
    }
}

#[test]
fn a_review_round_whose_machine_stops_hearing_starts_no_session_until_it_hears() {
    let mut rig = Rig::new();
    let run = reviewed_pr_open(&mut rig, 8);
    let made = WorkspaceId(uuid::Uuid::from_u128(0xf1));
    let made_on_the_builder = |unheard: &[ProjectId]| {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(builder_machine(), holding(unheard))
            .workspace(workspace_record(builder_machine(), made, "fac/8-1-f1"))
            .build()
    };
    let started = |rig: &Rig| {
        rig.worker
            .inner
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::StartSession { .. }))
            .count()
    };
    rig.view = builder_unheard(&[]);
    rig.worker.inner.on_create(Ok(made));
    while targets(&rig).is_empty() {
        let said = said_of(&pass_reviewed(&mut rig), &run);
        assert!(said.starts_with("feedback: "), "{said}");
    }
    rig.view = made_on_the_builder(&[project_id()]);
    for _ in 0..3 {
        let waits = said_of(&pass_reviewed(&mut rig), &run);
        assert!(waits.starts_with("feedback: Waiting"), "{waits}");
        assert!(waits.contains(NOT_HEARD), "{waits}");
        assert_eq!(started(&rig), 0, "{waits}");
    }
    rig.view = made_on_the_builder(&[]);
    rig.worker.inner.on_create(Ok(made));
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0xf2))));
    for _ in 0..3 {
        pass_reviewed(&mut rig);
    }
    assert_eq!(started(&rig), 1);
}

fn room<'a>(book: &'a Book, project: ProjectId) -> Queueing<'a> {
    let ticket = book.ticket(project);
    assert!(book.begin(ticket, Held::default()));
    Queueing {
        book,
        ticket,
        pass: 1,
    }
}

fn placed(
    room: &Queueing<'_>,
    view: &StoreView,
    settings: &SharedSettings,
    project: ProjectId,
    need: Need,
    run: &RunId,
) -> Result<MachineId, Refused> {
    room.place(
        view,
        settings,
        placing::For::project(LOGIN, settings, project),
        need,
        run,
        "fac/gate",
    )
}

#[test]
fn a_gate_s_session_waits_for_a_machine_that_has_heard_and_its_suite_does_not() {
    let settings = Rig::new().shared;
    let view = builder_unheard(&[project_id()]);
    let book = Book::default();
    let room = room(&book, project_id());
    let run = RunId::new(REPO, 5, 1).unwrap();
    for need in [
        Need::GateSession,
        Need::Arbiter,
        Need::Shadow,
        Need::Director,
    ] {
        let refused = placed(&room, &view, &settings, project_id(), need, &run).unwrap_err();
        assert!(refused.unheard, "{need:?}: {refused:?}");
        assert_eq!(refused.reasons, vec![NOT_HEARD.to_owned()], "{need:?}");
    }
    assert_eq!(
        placed(&room, &view, &settings, project_id(), Need::Gate, &run),
        Ok(builder_machine())
    );
}

#[test]
fn a_release_manager_waits_for_a_machine_that_has_heard() {
    let settings = Rig::new().shared;
    let book = Book::default();
    let room = room(&book, project_id());
    let place = |unheard: &[ProjectId]| {
        room.place_alone(
            &builder_unheard(unheard),
            &settings,
            LOGIN,
            Need::ReleaseManager,
            &release_manager_name(),
        )
    };
    let refused = place(&[project_id()]).unwrap_err();
    assert!(refused.unheard, "{refused:?}");
    assert_eq!(place(&[]), Ok(builder_machine()));
}

#[test]
fn a_waiting_gate_session_keeps_no_machine_that_has_not_heard_of_its_project() {
    let mut rig = Rig::new();
    add_mini(&mut rig);
    let mut settings = rig.shared;
    settings.limits.get_mut(&mini()).unwrap().max_load_per_core = 0.0;
    let view = builder_unheard_and_mini(&[project_id()]);
    let book = Book::default();
    let first = room(&book, project_id());
    let run = RunId::new(REPO, 5, 1).unwrap();
    let need = Need::GateSession;
    assert!(placed(&first, &view, &settings, project_id(), need, &run).is_err());
    first.wait(GateWait {
        run: &run,
        attempt: 1,
        need,
        room: true,
        login: LOGIN,
        since: None,
        now: 5,
    });
    let second = room(&book, other_project());
    let run = RunId::new(REPO, 7, 1).unwrap();
    assert_eq!(
        placed(&second, &view, &settings, other_project(), need, &run),
        Ok(builder_machine())
    );
}
