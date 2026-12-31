use super::book::Waited;
use super::overflow::{OTHER, VIMS, both_on, held, targets};
use super::*;
use crate::factory::ledger::steps::QueuedKind;

const BEHIND: &str = "waiting behind Y";

fn big_machine() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x319))
}

fn third_project() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x31a))
}

fn stronger_waits(rig: &mut Rig) {
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![OTHER.into()],
            priority: Priority::High,
            ..Default::default()
        },
    );
    rig.book.seed(other_project(), held(0));
    let rival = rig.book.ticket(other_project());
    rig.book.wait(rival, 7, OTHER, "Y");
}

fn machines(rig: &mut Rig, on: &[(MachineId, u32, &[&str])]) {
    machines_unheard(rig, on, &[]);
}

fn machines_unheard(
    rig: &mut Rig,
    on: &[(MachineId, u32, &[&str])],
    unheard: &[(MachineId, ProjectId)],
) {
    let mut view = StoreView::builder().online(me());
    for (machine, sessions, logins) in on {
        rig.shared.limits.insert(*machine, limits(8));
        view = view
            .online(*machine)
            .sample(sample(*machine, *sessions))
            .held(
                *machine,
                MachineHeld {
                    logins: logins.iter().map(|login| (*login).to_owned()).collect(),
                    skill: true,
                    sandbox: Some(true),
                    unheard: unheard
                        .iter()
                        .filter(|(owner, _)| owner == machine)
                        .map(|(_, project)| *project)
                        .collect(),
                    ..Default::default()
                },
            );
    }
    rig.view = view.build();
}

fn kept_builder(sessions: u32) -> Rig {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines(&mut rig, &[(builder_machine(), sessions, &[LOGIN, OTHER])]);
    rig
}

fn claims_on_vims(mut rig: Rig) {
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![VIMS]);
    assert_eq!(rig.worker.inner.rooms(), [false]);
}

#[test]
fn a_kept_machine_with_room_leaves_the_issue_its_slot_free_and_the_project_waiting() {
    let mut rig = kept_builder(0);
    rig.fleet_settings(|f| f.max_runs = 1);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(BEHIND));
    assert_eq!(rig.book.runs_free(1), 1);
    assert!(rig.book.waiting_pass(project_id()).is_some());
    assert!(
        rig.book
            .lock()
            .holds
            .get(&project_id())
            .is_none_or(Vec::is_empty)
    );
}

#[test]
fn a_kept_machine_with_room_beside_a_full_one_holds_the_claim_from_vims() {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines(
        &mut rig,
        &[
            (builder_machine(), 0, &[LOGIN, OTHER]),
            (big_machine(), 8, &[LOGIN]),
        ],
    );
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    let reason = waiting_reason(&report, 5).expect("the issue waits");
    assert!(reason.contains("kept for Y"), "{reason}");
    assert!(!reason.contains("Vims"), "{reason}");
}

#[test]
fn each_later_issue_that_needs_a_new_slot_waits_for_the_same_reason() {
    let mut rig = kept_builder(0);
    for n in [5, 6, 7] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    for n in [5, 6, 7] {
        assert_eq!(waiting_reason(&report, n).as_deref(), Some(BEHIND));
    }
    let read: Vec<IssueKey> = report
        .waiting
        .iter()
        .filter(|waiting| waiting.blockers_read)
        .map(|waiting| waiting.issue)
        .collect();
    assert_eq!(read, vec![5], "{report:?}");
}

#[test]
fn a_machine_kept_with_one_session_left_is_not_reserved_by_the_claim_that_waits_for_it() {
    let mut rig = kept_builder(6);
    rig.hub.ready(4);
    rig.hub.ready(5);
    rig.run_in(5, 1, State::Triage);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 4).as_deref(), Some(BEHIND));
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
}

#[test]
fn the_slot_is_free_again_as_soon_as_the_claim_waits() {
    let mut rig = kept_builder(0);
    rig.hub.ready(4);
    rig.hub.ready(5);
    rig.claimed_at = Some(VIMS);
    rig.run_in(5, 1, State::Triage);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (book, free) = (rig.book.clone(), seen.clone());
    *rig.worker.place_from.lock().unwrap() = Some(Box::new(move |_: &RunId| {
        free.lock().unwrap().push(book.runs_free(2));
        None
    }));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 4).as_deref(), Some(BEHIND));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.last(), Some(&1), "{seen:?}");
}

#[test]
fn with_vims_ruled_out_a_kept_machine_with_room_gives_only_the_project_it_is_kept_for() {
    let mut rig = kept_builder(0);
    rig.host_online = Some(false);
    rig.hub.ready(5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    for n in [5, 6] {
        assert_eq!(waiting_reason(&report, n).as_deref(), Some(BEHIND));
    }
}

#[test]
fn a_claim_that_reuses_its_own_triage_slot_takes_the_kept_machine() {
    let mut rig = kept_builder(0);
    rig.hub.ready(4);
    rig.hub.ready(5);
    rig.run_in(5, 1, State::Triage);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 4).as_deref(), Some(BEHIND));
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
    assert!(rig.worker.inner.rooms().is_empty());
}

#[test]
fn a_kept_machine_at_its_session_limit_does_not_stop_the_overflow() {
    claims_on_vims(kept_builder(8));
}

#[test]
fn with_every_machine_full_each_later_issue_still_goes_to_vims() {
    let mut rig = kept_builder(8);
    rig.hub.ready(5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5, 6], "{report:?}");
    assert_eq!(targets(&rig), vec![VIMS, VIMS]);
}

#[test]
fn a_paused_kept_machine_does_not_stop_the_overflow() {
    let mut rig = kept_builder(0);
    rig.shared.paused.insert(builder_machine());
    claims_on_vims(rig);
}

#[test]
fn a_machine_kept_for_a_waiting_gate_beside_a_full_kept_one_does_not_stop_the_overflow() {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines(
        &mut rig,
        &[
            (builder_machine(), 8, &[LOGIN, OTHER]),
            (big_machine(), 0, &[LOGIN]),
        ],
    );
    rig.book.seed(
        third_project(),
        Held {
            queued: vec![Waited {
                run: RunId::new("acme/third", 3, 1).unwrap(),
                attempt: 1,
                kind: QueuedKind::Gate,
                ms: 1,
                login: LOGIN.into(),
                provider: foundry_proto::factory::Provider::Claude,
            }],
            ..Held::default()
        },
    );
    claims_on_vims(rig);
}

#[test]
fn a_machine_that_has_not_heard_of_the_stronger_project_takes_the_claim() {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines_unheard(
        &mut rig,
        &[(builder_machine(), 0, &[LOGIN, OTHER])],
        &[(builder_machine(), other_project())],
    );
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
    assert!(rig.worker.inner.rooms().is_empty());
}

#[test]
fn a_full_machine_that_has_not_heard_of_the_stronger_project_does_not_stop_the_overflow() {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines_unheard(
        &mut rig,
        &[(builder_machine(), 8, &[LOGIN, OTHER])],
        &[(builder_machine(), other_project())],
    );
    claims_on_vims(rig);
}

#[test]
fn a_machine_that_has_not_heard_of_a_third_project_is_still_kept_for_the_stronger_one() {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines_unheard(
        &mut rig,
        &[(builder_machine(), 0, &[LOGIN, OTHER])],
        &[(builder_machine(), third_project())],
    );
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(BEHIND));
}

#[test]
fn without_overflow_a_machine_that_has_not_heard_of_the_stronger_project_is_still_kept() {
    let mut rig = both_on();
    rig.project.overflow = None;
    stronger_waits(&mut rig);
    machines_unheard(
        &mut rig,
        &[(builder_machine(), 0, &[LOGIN, OTHER])],
        &[(builder_machine(), other_project())],
    );
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(BEHIND));
}

#[test]
fn a_machine_with_room_that_has_not_heard_of_this_project_does_not_stop_the_overflow() {
    let mut rig = both_on();
    stronger_waits(&mut rig);
    machines_unheard(
        &mut rig,
        &[
            (builder_machine(), 8, &[LOGIN, OTHER]),
            (big_machine(), 0, &[LOGIN]),
        ],
        &[(big_machine(), project_id())],
    );
    claims_on_vims(rig);
}

#[test]
fn the_last_free_slot_goes_to_the_stronger_project_and_not_to_the_weaker_one_on_vims() {
    let mut weaker = both_on();
    weaker.fleet_settings(|f| f.max_runs = 1);
    weaker.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            priority: Priority::High,
            ..Default::default()
        },
    );
    let mut stronger = Rig::new();
    stronger.project.id = other_project();
    stronger.shared = weaker.shared.clone();
    stronger.book = weaker.book.clone();
    weaker.hub.ready(5);
    stronger.hub.ready(7);

    weaker.book.seed(third_project(), held(1));
    let report = stronger.pass();
    assert!(stronger.claimed_issues().is_empty(), "{report:?}");
    assert!(stronger.book.waiting_pass(other_project()).is_some());
    weaker.book.seed(third_project(), held(0));
    assert_eq!(weaker.book.runs_free(1), 1);

    let report = weaker.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(weaker.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&weaker).is_empty());

    let report = stronger.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(stronger.claimed_issues(), vec![7], "{report:?}");
    assert_eq!(targets(&stronger), vec![Target::Machine(builder_machine())]);
}
