use super::book::{Queueing, Waited};
use super::*;
use crate::factory::placing::{GateRoom, GateWait, InLine, Need, Refused};

fn reviewer_machine() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn holding(review: bool) -> MachineHeld {
    MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        review,
        sandbox: Some(true),
        ..Default::default()
    }
}

fn one_machine(sessions: u32) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), sessions))
        .held(builder_machine(), holding(true))
        .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
        .build()
}

fn settings(sessions: u32) -> SharedSettings {
    SharedSettings {
        machines: [
            (builder_machine(), "builder"),
            (reviewer_machine(), "reviewer"),
        ]
        .into_iter()
        .map(|(id, name)| Machine {
            id,
            name: name.into(),
            address: String::new(),
            key: Hex::default(),
        })
        .collect(),
        limits: [
            (builder_machine(), limits(sessions)),
            (reviewer_machine(), limits(sessions)),
        ]
        .into_iter()
        .collect(),
        ..SharedSettings::default()
    }
}

fn gate(issue: u64) -> RunId {
    RunId::new(REPO, issue, 1).unwrap()
}

fn begun(book: &Book, project: ProjectId) -> Ticket {
    let ticket = book.ticket(project);
    assert!(book.begin(ticket, Held::default()));
    ticket
}

fn wait(book: &Book, ticket: Ticket, run: &RunId, need: Need, room: bool, now: u64) -> InLine {
    Queueing {
        book,
        ticket,
        pass: 1,
    }
    .wait(GateWait {
        run,
        attempt: 1,
        need,
        room,
        login: LOGIN,
        since: None,
        now,
        provider: foundry_proto::factory::Provider::Claude,
        floor: crate::factory::placing::Floor::Any,
    })
}

fn place(
    book: &Book,
    ticket: Ticket,
    view: &StoreView,
    run: &RunId,
    need: Need,
) -> Result<MachineId, Refused> {
    Queueing {
        book,
        ticket,
        pass: 1,
    }
    .place(view, &settings(1), LOGIN.into(), need, run, "fac/gate")
}

fn place_shadow(
    book: &Book,
    ticket: Ticket,
    view: &StoreView,
    run: &RunId,
) -> Result<MachineId, Refused> {
    place_shadow_of(book, ticket, view, run, 2)
}

fn place_shadow_of(
    book: &Book,
    ticket: Ticket,
    view: &StoreView,
    run: &RunId,
    k: u32,
) -> Result<MachineId, Refused> {
    Queueing {
        book,
        ticket,
        pass: 1,
    }
    .place(
        view,
        &settings(1),
        LOGIN.into(),
        Need::Shadow,
        run,
        &crate::factory::gate::shadow_name(run, k),
    )
}

fn claim(book: &Book, ticket: Ticket, view: &StoreView) -> Result<Target, Refused> {
    let booking = Booking {
        book,
        ticket,
        step: None,
    };
    placing::place_claim(
        view,
        &settings(1),
        LOGIN,
        &mut Reserved::sharing(&booking),
        &[],
        &[],
        Work::Fresh,
    )
}

fn order(book: &Book) -> Vec<RunId> {
    book.queued().into_iter().map(|(run, _, _)| run).collect()
}

#[test]
fn a_new_gate_goes_behind_every_gate_already_waiting() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    let first = wait(&book, a, &gate(5), Need::Gate, true, 100);
    let second = wait(&book, b, &gate(7), Need::Gate, true, 50);
    assert_eq!((first.place, first.of), (1, 1));
    assert_eq!((second.place, second.of), (2, 2));
    assert!(second.since > first.since, "{first:?} {second:?}");
    assert_eq!(order(&book), vec![gate(5), gate(7)]);
}

#[test]
fn a_gate_waiting_again_keeps_its_place() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, true, 100);
    wait(&book, b, &gate(7), Need::Gate, true, 200);
    let again = wait(&book, a, &gate(5), Need::Gate, true, 300);
    assert_eq!((again.since, again.place, again.of), (100, 1, 2));
}

#[test]
fn the_older_gate_takes_the_machine_that_frees() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, true, 100);
    wait(&book, b, &gate(7), Need::Gate, true, 200);
    let view = one_machine(0);
    let younger = place(&book, b, &view, &gate(7), Need::Gate).unwrap_err();
    assert!(
        younger
            .reasons
            .contains(&"builder: kept for a waiting gate".to_owned()),
        "{younger:?}"
    );
    assert_eq!(
        place(&book, a, &view, &gate(5), Need::Gate),
        Ok(builder_machine())
    );
    assert_eq!(order(&book), vec![gate(7)]);
    assert_eq!(
        place(&book, b, &view, &gate(7), Need::Gate),
        Ok(builder_machine())
    );
}

#[test]
fn a_younger_gate_takes_a_machine_the_older_gate_cannot_use() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::GateSession, true, 100);
    wait(&book, b, &gate(7), Need::Gate, true, 200);
    let view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(reviewer_machine())
        .sample(sample(builder_machine(), 0))
        .sample(sample(reviewer_machine(), 0).with(|s| s.load_per_core = 5.0))
        .held(builder_machine(), holding(false))
        .held(reviewer_machine(), holding(true))
        .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
        .speaks(reviewer_machine(), foundry_proto::messages::PROTOCOL)
        .build();
    assert_eq!(
        place(&book, b, &view, &gate(7), Need::Gate),
        Ok(builder_machine())
    );
    assert!(place(&book, a, &view, &gate(5), Need::GateSession).is_err());
}

#[test]
fn a_gate_waiting_for_room_keeps_its_machine_from_a_claim() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, true, 100);
    let refused = claim(&book, b, &one_machine(0)).unwrap_err();
    assert_eq!(
        refused.reasons,
        vec!["builder: kept for a waiting gate".to_owned()]
    );
    assert!(refused.all_gates, "{refused:?}");
    assert_eq!(refused.gates, 1, "{refused:?}");
}

#[test]
fn a_gate_session_waiting_for_room_keeps_its_machine_from_a_claim() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::GateSession, true, 100);
    let refused = claim(&book, b, &one_machine(0)).unwrap_err();
    assert_eq!(
        refused.reasons,
        vec!["builder: kept for a waiting gate".to_owned()]
    );
    assert!(refused.all_gates, "{refused:?}");
}

#[test]
fn a_gate_waiting_only_for_a_slot_keeps_no_machine() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, false, 100);
    assert_eq!(
        claim(&book, b, &one_machine(0)),
        Ok(Target::Machine(builder_machine()))
    );
}

#[test]
fn a_rival_s_gate_left_unrefreshed_for_two_passes_keeps_nothing() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, true, 100);
    book.passed(b);
    assert!(claim(&book, b, &one_machine(0)).is_err());
    book.passed(b);
    assert!(claim(&book, b, &one_machine(0)).is_ok());
}

#[test]
fn a_freed_gate_slot_goes_to_the_oldest_slot_waiter() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, false, 100);
    wait(&book, b, &gate(7), Need::Gate, false, 200);
    assert!(!book.take_gate(b, 1, Some(&gate(7))));
    assert!(book.take_gate(a, 1, Some(&gate(5))));
    assert!(
        !book.take_gate(b, 1, Some(&gate(7))),
        "the one slot is taken"
    );
}

#[test]
fn the_queue_is_seeded_oldest_first_with_ties_broken_by_run() {
    let book = Book::default();
    let waited = |issue, ms| Waited {
        run: gate(issue),
        attempt: 1,
        kind: crate::factory::ledger::steps::QueuedKind::Gate,
        ms,
        login: LOGIN.into(),
        provider: foundry_proto::factory::Provider::Claude,
    };
    book.seed(
        project_id(),
        Held {
            queued: vec![waited(9, 100), waited(7, 100), waited(3, 50)],
            ..Held::default()
        },
    );
    assert_eq!(order(&book), vec![gate(3), gate(7), gate(9)]);
}

#[test]
fn a_gate_and_a_claim_racing_for_the_last_session_book_exactly_one() {
    for _ in 0..20 {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        let view = one_machine(0);
        let barrier = std::sync::Barrier::new(2);
        let (placed, claimed) = std::thread::scope(|scope| {
            let placing = scope.spawn(|| {
                barrier.wait();
                place(&book, a, &view, &gate(5), Need::GateSession)
            });
            let claiming = scope.spawn(|| {
                barrier.wait();
                claim(&book, b, &view)
            });
            (placing.join().unwrap(), claiming.join().unwrap())
        });
        assert_eq!(
            usize::from(placed.is_ok()) + usize::from(claimed.is_ok()),
            1,
            "{placed:?} {claimed:?}"
        );
        assert_eq!(book.lock().counted(&view).get(&builder_machine()), Some(&1));
    }
}

fn recorded(run: &RunId) -> Held {
    Held {
        placing: vec![Placing {
            run: run.clone(),
            launches: 0,
            session: None,
            record: None,
            state: Some(State::Building),
            placements: 0,
            given_up: false,
            placed: None,
            left: None,
            gate: None,
        }],
        ..Held::default()
    }
}

fn on_builder(book: &Book, view: &StoreView) -> Option<u32> {
    book.lock().counted(view).get(&builder_machine()).copied()
}

#[test]
fn a_shadow_that_is_placed_leaves_its_run_s_gate_in_line() {
    let book = Book::default();
    let a = begun(&book, project_id());
    wait(&book, a, &gate(5), Need::Gate, false, 100);
    place_shadow(&book, a, &one_machine(0), &gate(5)).unwrap();
    let line = wait(&book, a, &gate(6), Need::Gate, false, 200);
    assert_eq!((line.place, line.of), (2, 2));
}

#[test]
fn a_shadow_that_is_placed_leaves_its_run_s_gate_session_held() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let view = one_machine(0);
    place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
    place_shadow(&book, a, &view, &gate(5)).unwrap();
    assert_eq!(on_builder(&book, &view), Some(2));
    place_shadow(&book, a, &view, &gate(5)).unwrap();
    assert_eq!(on_builder(&book, &view), Some(2));
}

#[test]
fn a_gate_session_that_is_placed_leaves_its_run_s_shadow_held() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let view = one_machine(0);
    place_shadow(&book, a, &view, &gate(5)).unwrap();
    place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
    assert_eq!(on_builder(&book, &view), Some(2));
}

fn recorded_with_shadows(run: &RunId, ks: &[u32]) -> Held {
    Held {
        shadows: ks
            .iter()
            .map(|k| crate::factory::gate::shadow_name(run, *k))
            .collect(),
        ..recorded(run)
    }
}

#[test]
fn a_shadow_that_is_placed_is_held_after_its_pass_until_it_ends() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let view = one_machine(0);
    place_shadow(&book, a, &view, &gate(5)).unwrap();
    book.finish(a, recorded_with_shadows(&gate(5), &[2]));
    assert_eq!(on_builder(&book, &view), Some(1));
    book.finish(a, recorded_with_shadows(&gate(5), &[3]));
    assert_eq!(on_builder(&book, &view), None);
}

#[test]
fn a_shadow_that_is_placed_is_held_however_its_project_s_next_pass_ends() {
    let ends: [fn(&mut Rig); 5] = [
        |_| {},
        |rig| rig.lease = LeaseState::NoToken,
        |rig| rig.hub.fail("factory:ready", 1),
        |rig| {
            rig.hub.ready(5);
            rig.guard_for(1);
        },
        super::a_pass_that_panics::panicking,
    ];
    for (n, end) in ends.into_iter().enumerate() {
        let mut rig = Rig::new();
        let ticket = begun(&rig.book, project_id());
        let view = one_machine(0);
        place_shadow(&rig.book, ticket, &view, &gate(5)).unwrap();
        rig.memo
            .reads
            .lock()
            .unwrap()
            .shadows
            .making(project_id(), &gate(5), 2);
        end(&mut rig);
        let report = rig.pass();
        let failed = report.failed.as_ref().map(|failed| failed.to_string());
        assert_eq!(failed.is_some(), n == 2 || n == 4, "case {n}: {failed:?}");
        assert_eq!(
            failed.is_some_and(|failed| failed.contains("panicked")),
            n == 4
        );
        assert_eq!(report.lease_lost, n == 3, "case {n}");
        assert_eq!(on_builder(&rig.book, &view), Some(1), "case {n}");
    }
}

#[test]
fn a_shadow_placed_again_does_not_count_against_itself() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let view = [builder_machine(), reviewer_machine()]
        .into_iter()
        .fold(StoreView::builder().online(me()), |view, machine| {
            view.online(machine)
                .sample(sample(machine, 0))
                .held(machine, holding(true))
                .speaks(machine, foundry_proto::messages::PROTOCOL)
        })
        .build();
    let first = place_shadow_of(&book, a, &view, &gate(5), 3).unwrap();
    for _ in 0..3 {
        let again = place_shadow_of(&book, a, &view, &gate(5), 3).unwrap();
        assert_eq!(again, first);
    }
    let beside = place_shadow_of(&book, a, &view, &gate(5), 4).unwrap();
    assert_ne!(beside, first);
    assert_eq!(book.lock().counted(&view), [(first, 1), (beside, 1)].into());
}

#[test]
fn a_shadow_that_appears_is_counted_until_a_newer_sample_of_its_machine() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x91));
    let session = SessionId(uuid::Uuid::from_u128(0x92));
    let name = crate::factory::gate::shadow_name(&gate(5), 2);
    let showing = |sample_at: u64| {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1).at(sample_at))
            .held(builder_machine(), holding(true))
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .workspace(workspace_record(builder_machine(), workspace, &name))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Working).at(3),
            )
            .build()
    };
    place_shadow(&book, a, &one_machine(0), &gate(5)).unwrap();
    book.finish(a, recorded_with_shadows(&gate(5), &[2]));
    assert_eq!(on_builder(&book, &showing(2)), Some(1));
    assert_eq!(on_builder(&book, &showing(4)), None);
}

#[test]
fn two_shadows_of_one_run_are_both_held() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let view = one_machine(0);
    for k in [2, 3, 3] {
        place_shadow_of(&book, a, &view, &gate(5), k).unwrap();
    }
    assert_eq!(on_builder(&book, &view), Some(2));
    place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
    assert_eq!(on_builder(&book, &view), Some(3));
}

#[test]
fn a_shadow_takes_no_machine_kept_for_its_own_run_s_waiting_gate() {
    let book = Book::default();
    let a = begun(&book, project_id());
    wait(&book, a, &gate(5), Need::GateSession, true, 100);
    let refused = place_shadow(&book, a, &one_machine(0), &gate(5)).unwrap_err();
    assert_eq!(
        refused.reasons,
        vec!["builder: kept for a waiting gate".to_owned()]
    );
}

mod release_manager {
    use super::*;
    use crate::factory::runs::progress::release_manager_name;
    use crate::factory::runs::release_managing::Room as _;
    use foundry_proto::messages::{PROTOCOL, RELEASE_MANAGER_SINCE};

    fn place(book: &Book, ticket: Ticket, view: &StoreView) -> Result<MachineId, Refused> {
        place_for(Need::ReleaseManager, book, ticket, view)
    }

    fn place_for(
        need: Need,
        book: &Book,
        ticket: Ticket,
        view: &StoreView,
    ) -> Result<MachineId, Refused> {
        Queueing {
            book,
            ticket,
            pass: 1,
        }
        .place_alone(view, &settings(1), LOGIN, need, &release_manager_name())
    }

    fn asked() -> Held {
        Held {
            shadows: [release_manager_name()].into(),
            ..Held::default()
        }
    }

    #[test]
    fn one_that_is_placed_is_held_until_it_is_asked_no_more() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = one_machine(0);
        assert_eq!(place(&book, a, &view), Ok(builder_machine()));
        assert_eq!(on_builder(&book, &view), Some(1));
        book.finish(a, asked());
        assert_eq!(on_builder(&book, &view), Some(1));
        assert!(book.begin(a, asked()));
        assert_eq!(on_builder(&book, &view), Some(1));
        book.finish(a, Held::default());
        assert_eq!(on_builder(&book, &view), None);
    }

    #[test]
    fn its_hold_is_not_ended_by_a_session_in_a_person_s_workspace_of_that_name() {
        let name = release_manager_name();
        for (branch, held) in [("theirs", Some(1)), ("", None)] {
            let book = Book::default();
            let a = begun(&book, project_id());
            assert_eq!(place(&book, a, &one_machine(0)), Ok(builder_machine()));
            let workspace = WorkspaceId(uuid::Uuid::from_u128(0x91));
            let session = SessionId(uuid::Uuid::from_u128(0x92));
            let mut record = workspace_record(builder_machine(), workspace, &name);
            record.body.branch = branch.into();
            let view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 1).at(4))
                .held(builder_machine(), holding(true))
                .speaks(builder_machine(), PROTOCOL)
                .workspace(record)
                .session(
                    session_record(builder_machine(), session, workspace, SessionState::Working)
                        .at(3),
                )
                .build();
            assert_eq!(on_builder(&book, &view), held, "{branch:?}");
        }
    }

    #[test]
    fn one_that_is_placed_again_is_held_once() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = one_machine(0);
        place(&book, a, &view).unwrap();
        place(&book, a, &view).unwrap();
        assert_eq!(on_builder(&book, &view), Some(1));
    }

    #[test]
    fn it_takes_no_machine_kept_for_a_waiting_gate() {
        let book = Book::default();
        let a = begun(&book, project_id());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        for need in [Need::ReleaseManager, Need::NotedReleaseManager] {
            assert_eq!(
                place_for(need, &book, a, &one_machine(0))
                    .unwrap_err()
                    .reasons,
                ["builder: kept for a waiting gate"]
            );
        }
    }

    fn two_machines(builder: u16, reviewer: u16) -> StoreView {
        [(builder_machine(), builder), (reviewer_machine(), reviewer)]
            .into_iter()
            .fold(
                StoreView::builder().online(me()),
                |view, (machine, speaks)| {
                    view.online(machine)
                        .sample(sample(machine, 0))
                        .held(machine, holding(true))
                        .speaks(machine, speaks)
                },
            )
            .build()
    }

    fn held_on(book: &Book, view: &StoreView, machine: MachineId) -> u32 {
        book.lock()
            .counted(view)
            .get(&machine)
            .copied()
            .unwrap_or(0)
    }

    fn beside_a_claim() -> (Book, Ticket, StoreView, MachineId, MachineId) {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = two_machines(PROTOCOL, PROTOCOL);
        let its = place(&book, a, &view).unwrap();
        let Target::Machine(claims) = claim(&book, a, &view).unwrap() else {
            panic!("the claim is on no machine");
        };
        assert_ne!(its, claims);
        (book, a, view, its, claims)
    }

    #[test]
    fn a_claim_that_is_made_takes_its_own_hold_and_not_this_one() {
        let (book, a, view, its, claims) = beside_a_claim();
        book.claimed(a, &gate(7));
        book.unclaimed(a);
        assert_eq!(held_on(&book, &view, its), 1);
        assert_eq!(held_on(&book, &view, claims), 1);
    }

    #[test]
    fn a_claim_that_is_not_made_drops_its_own_hold_and_not_this_one() {
        let (book, a, view, its, claims) = beside_a_claim();
        book.unclaimed(a);
        assert_eq!(held_on(&book, &view, its), 1);
        assert_eq!(held_on(&book, &view, claims), 0);
    }

    fn room(book: &Book, ticket: Ticket) -> ReleaseRoom<'_> {
        ReleaseRoom {
            book,
            ticket,
            pass: 1,
            max_gates: 1,
        }
    }

    #[test]
    fn its_room_takes_no_slot_another_project_holds_and_gives_back_its_own() {
        let book = Book::default();
        let a = room(&book, begun(&book, project_id()));
        let b = room(&book, begun(&book, other_project()));
        assert!(b.take());
        assert!(!a.take());
        b.give();
        assert!(a.take());
        assert!(!b.take());
        a.give();
        assert!(b.take());
    }

    #[test]
    fn its_room_places_it_on_a_machine_that_knows_it_and_holds_it_there() {
        let book = Book::default();
        let a = room(&book, begun(&book, project_id()));
        let name = release_manager_name();
        let old = RELEASE_MANAGER_SINCE - 1;
        let refused = a
            .place(
                &two_machines(old, old),
                &settings(1),
                LOGIN,
                placing::Need::ReleaseManager,
                &name,
            )
            .unwrap_err();
        assert!(
            refused.reasons.contains(&format!(
                "builder: speaks protocol {old}, below RELEASE_MANAGER_SINCE"
            )),
            "{refused:?}"
        );
        for (builder, reviewer, picked) in [
            (RELEASE_MANAGER_SINCE, old, builder_machine()),
            (old, RELEASE_MANAGER_SINCE, reviewer_machine()),
        ] {
            let view = two_machines(builder, reviewer);
            assert_eq!(
                a.place(
                    &view,
                    &settings(1),
                    LOGIN,
                    placing::Need::ReleaseManager,
                    &name
                ),
                Ok(picked)
            );
            assert_eq!(held_on(&book, &view, picked), 1);
        }
        let view = two_machines(PROTOCOL, PROTOCOL);
        assert_eq!(held_on(&book, &view, builder_machine()), 0);
        assert_eq!(book.lock().holds[&project_id()].len(), 1);
    }
}

#[test]
fn a_gate_session_whose_placement_went_nowhere_is_held_no_more() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let view = one_machine(0);
    place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
    assert_eq!(on_builder(&book, &view), Some(1));
    book.update(a, recorded(&gate(5)));
    assert_eq!(on_builder(&book, &view), None);
    book.update(a, recorded(&gate(5)));
    assert_eq!(on_builder(&book, &view), None);
}

#[test]
fn a_gate_session_that_appears_is_counted_until_a_newer_sample_of_its_machine() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x91));
    let session = SessionId(uuid::Uuid::from_u128(0x92));
    let showing = |sample_at: u64| {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 1).at(sample_at))
            .held(builder_machine(), holding(true))
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .workspace(workspace_record(builder_machine(), workspace, "fac/gate"))
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Working).at(3),
            )
            .build()
    };
    place(&book, a, &one_machine(0), &gate(5), Need::GateSession).unwrap();
    assert_eq!(on_builder(&book, &showing(2)), Some(1));
    assert_eq!(on_builder(&book, &showing(4)), None);
}

#[test]
fn a_gate_session_whose_workspace_is_archived_is_held_no_more() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x91));
    let mut record = workspace_record(builder_machine(), workspace, "fac/gate");
    record.deleted = true;
    let gone = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holding(true))
        .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
        .workspace(record)
        .build();
    let live = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holding(true))
        .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
        .workspace(workspace_record(builder_machine(), workspace, "fac/gate"))
        .build();
    place(&book, a, &one_machine(0), &gate(5), Need::GateSession).unwrap();
    let mut held = recorded(&gate(5));
    held.placing[0].gate = Some("fac/gate".into());
    book.update(a, held);
    assert_eq!(on_builder(&book, &live), Some(1));
    assert_eq!(on_builder(&book, &gone), None);
}

#[test]
fn a_gate_session_waiting_for_a_session_keeps_no_machine_from_a_younger_gate() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::GateSession, true, 100);
    assert_eq!(
        place(&book, b, &one_machine(1), &gate(7), Need::Gate),
        Ok(builder_machine())
    );
}

#[test]
fn a_gate_session_waiting_for_a_session_still_keeps_its_machine_from_a_younger_gate_session() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::GateSession, true, 100);
    let refused = place(&book, b, &one_machine(0), &gate(7), Need::GateSession).unwrap_err();
    assert!(
        refused
            .reasons
            .contains(&"builder: kept for a waiting gate".to_owned()),
        "{refused:?}"
    );
}

#[test]
fn a_gate_session_hold_survives_the_recount_that_names_its_workspace() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    let view = one_machine(0);
    place(&book, a, &view, &gate(5), Need::GateSession).unwrap();
    let mut held = recorded(&gate(5));
    held.placing[0].gate = Some("fac/gate".into());
    book.update(a, held);
    assert_eq!(on_builder(&book, &view), Some(1));
    let refused = claim(&book, b, &view).unwrap_err();
    assert!(refused.busy, "{refused:?}");
}

#[test]
fn a_gate_slot_waiter_keeps_no_machine_from_a_younger_gate() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, false, 100);
    wait(&book, b, &gate(7), Need::Gate, true, 200);
    assert_eq!(
        place(&book, b, &one_machine(0), &gate(7), Need::Gate),
        Ok(builder_machine())
    );
}

#[test]
fn a_claim_that_reuses_its_triage_run_s_slot_passes_over_a_machine_a_gate_waits_for() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    wait(&book, a, &gate(5), Need::Gate, true, 100);
    let booking = Booking {
        book: &book,
        ticket: b,
        step: None,
    };
    let refused = placing::place_claim(
        &one_machine(0),
        &settings(1),
        LOGIN,
        &mut Reserved::sharing(&booking),
        &[],
        &[],
        Work::Fresh,
    )
    .unwrap_err();
    assert!(refused.all_gates, "{refused:?}");
}

#[test]
fn a_gate_session_takes_a_machine_a_claim_took_the_last_session_of() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    let view = one_machine(0);
    assert_eq!(
        claim(&book, b, &view),
        Ok(Target::Machine(builder_machine()))
    );
    assert_eq!(
        place(&book, a, &view, &gate(5), Need::GateSession),
        Ok(builder_machine())
    );
    assert_eq!(on_builder(&book, &view), Some(2));
}

#[test]
fn a_claim_is_refused_a_machine_a_gate_session_took_the_last_session_of() {
    let book = Book::default();
    let a = begun(&book, project_id());
    let b = begun(&book, other_project());
    let view = one_machine(0);
    assert_eq!(
        place(&book, a, &view, &gate(5), Need::GateSession),
        Ok(builder_machine())
    );
    let refused = claim(&book, b, &view).unwrap_err();
    assert!(refused.busy, "{refused:?}");
    assert_eq!(on_builder(&book, &view), Some(1));
}

#[test]
fn a_gate_session_racing_a_claim_for_the_last_session_is_placed_and_the_claim_books_it_only_first()
{
    for _ in 0..20 {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let view = one_machine(0);
        let barrier = std::sync::Barrier::new(2);
        let (placed, claimed) = std::thread::scope(|scope| {
            let placing = scope.spawn(|| {
                barrier.wait();
                place(&book, a, &view, &gate(5), Need::GateSession)
            });
            let claiming = scope.spawn(|| {
                barrier.wait();
                claim(&book, b, &view)
            });
            (placing.join().unwrap(), claiming.join().unwrap())
        });
        assert_eq!(placed, Ok(builder_machine()), "{claimed:?}");
        assert_eq!(
            on_builder(&book, &view),
            Some(1 + u32::from(claimed.is_ok())),
            "{claimed:?}"
        );
    }
}

mod arbiter {
    use super::*;

    #[test]
    fn two_rulings_placed_in_one_pass_are_counted_against_each_other() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = one_machine(0);
        assert_eq!(
            place(&book, a, &view, &gate(5), Need::Arbiter),
            Ok(builder_machine())
        );
        assert_eq!(
            place(&book, a, &view, &gate(7), Need::Arbiter),
            Ok(builder_machine())
        );
        assert_eq!(on_builder(&book, &view), Some(2));
    }

    #[test]
    fn a_ruling_does_not_jump_a_gate_session_queued_before_it() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        let refused = place(&book, b, &one_machine(0), &gate(7), Need::Arbiter).unwrap_err();
        assert!(
            refused
                .reasons
                .contains(&"builder: kept for a waiting gate".to_owned()),
            "{refused:?}"
        );
    }

    #[test]
    fn a_ruling_waiting_for_a_machine_keeps_it_from_a_younger_gate_session() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Arbiter, true, 100);
        let refused = place(&book, b, &one_machine(0), &gate(7), Need::GateSession).unwrap_err();
        assert!(
            refused
                .reasons
                .contains(&"builder: kept for a waiting gate".to_owned()),
            "{refused:?}"
        );
    }

    #[test]
    fn a_ruling_waiting_for_a_machine_keeps_none_from_a_younger_local_gate() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Arbiter, true, 100);
        assert_eq!(
            place(&book, b, &one_machine(1), &gate(7), Need::Gate),
            Ok(builder_machine())
        );
    }

    #[test]
    fn a_ruling_takes_a_gate_slot_and_with_none_free_takes_none() {
        let book = Book::default();
        let a = begun(&book, project_id());
        assert!(book.take_gate(a, 1, Some(&gate(5))));
        assert!(!book.take_gate(a, 1, Some(&gate(7))));
        book.give_gate(a);
        assert!(book.take_gate(a, 1, Some(&gate(7))));
    }

    #[test]
    fn a_refused_ruling_takes_no_machine() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec!["someone-else".into()],
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .build();
        assert!(place(&book, a, &view, &gate(5), Need::Arbiter).is_err());
        assert_eq!(on_builder(&book, &view), None);
    }
}

mod director {
    use super::*;

    #[test]
    fn a_director_does_not_jump_a_gate_session_queued_before_it() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::GateSession, true, 100);
        let refused = place(&book, b, &one_machine(0), &gate(7), Need::Director).unwrap_err();
        assert!(
            refused
                .reasons
                .contains(&"builder: kept for a waiting gate".to_owned()),
            "{refused:?}"
        );
    }

    #[test]
    fn a_director_waiting_for_a_machine_keeps_it_from_a_younger_gate_session() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Director, true, 100);
        let refused = place(&book, b, &one_machine(0), &gate(7), Need::GateSession).unwrap_err();
        assert!(
            refused
                .reasons
                .contains(&"builder: kept for a waiting gate".to_owned()),
            "{refused:?}"
        );
    }

    #[test]
    fn a_director_waiting_for_a_machine_keeps_none_from_a_younger_local_gate() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        wait(&book, a, &gate(5), Need::Director, true, 100);
        assert_eq!(
            place(&book, b, &one_machine(1), &gate(7), Need::Gate),
            Ok(builder_machine())
        );
    }

    #[test]
    fn a_director_and_a_gate_session_queue_in_the_order_they_came() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let first = wait(&book, a, &gate(5), Need::GateSession, true, 100);
        let second = wait(&book, b, &gate(7), Need::Director, true, 50);
        assert_eq!((first.place, first.of), (1, 1));
        assert_eq!((second.place, second.of), (2, 2));
        assert_eq!(order(&book), vec![gate(5), gate(7)]);
    }

    #[test]
    fn a_director_waiting_again_keeps_its_place() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let b = begun(&book, other_project());
        let first = wait(&book, a, &gate(5), Need::Director, true, 100);
        wait(&book, b, &gate(7), Need::GateSession, true, 200);
        let again = wait(&book, a, &gate(5), Need::Director, true, 300);
        assert_eq!(again.since, first.since);
        assert_eq!((again.place, again.of), (1, 2));
        let local = wait(&book, a, &gate(5), Need::Gate, true, 400);
        assert_ne!(local.since, first.since);
    }

    #[test]
    fn a_placed_director_is_held_against_later_placements_on_its_machine() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = one_machine(0);
        assert_eq!(
            place(&book, a, &view, &gate(5), Need::Director),
            Ok(builder_machine())
        );
        assert_eq!(on_builder(&book, &view), Some(1));
        assert_eq!(
            place(&book, a, &view, &gate(7), Need::Arbiter),
            Ok(builder_machine())
        );
        assert_eq!(on_builder(&book, &view), Some(2));
    }

    #[test]
    fn a_refused_director_takes_no_machine() {
        let book = Book::default();
        let a = begun(&book, project_id());
        let view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec!["someone-else".into()],
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
            .speaks(builder_machine(), foundry_proto::messages::PROTOCOL)
            .build();
        assert!(place(&book, a, &view, &gate(5), Need::Director).is_err());
        assert_eq!(on_builder(&book, &view), None);
    }
}
