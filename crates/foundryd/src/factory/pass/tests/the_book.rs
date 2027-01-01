use super::*;

fn held(runs: u32) -> Held {
    Held {
        runs,
        gates: 0,
        ..Held::default()
    }
}

#[test]
fn two_projects_never_both_take_the_last_run_slot() {
    let book = Book::default();
    let a = book.ticket(project_id());
    let b = book.ticket(other_project());
    assert!(book.begin(a, held(1)));
    assert!(book.begin(b, held(1)));
    assert!(book.take_run(a, 3));
    assert!(!book.take_run(b, 3), "the fleet holds 3 of 3");
    book.give_run(a);
    assert!(book.take_run(b, 3));
}

#[test]
fn a_pass_of_a_project_forgotten_since_it_began_changes_nothing() {
    let book = Book::default();
    let ticket = book.ticket(project_id());
    assert!(book.begin(ticket, held(1)));
    book.forget(project_id());
    book.finish(ticket, held(3));
    assert!(!book.take_run(ticket, 3));
    let booking = Booking {
        book: &book,
        ticket,
        step: None,
    };
    let fleet = fleet();
    let shared = SharedSettings::default();
    let mut reserved = Reserved::sharing(&booking);
    assert!(
        placing::place_claim(&fleet, &shared, LOGIN, &mut reserved, &[], &[], Work::Fresh).is_ok()
    );
    book.claimed(ticket, &RunId::new(REPO, 5, 1).unwrap());
    assert!(
        book.lock().counted(&fleet).is_empty(),
        "the stale pass held nothing"
    );
    assert_eq!(book.runs_free(3), 3);
}

fn round_picked(book: &Book, ticket: Ticket) -> MachineId {
    let step = Booking {
        book,
        ticket,
        step: Some(Step {
            run: RunId::new(REPO, 5, 1).unwrap(),
            launches: 1,
            placements: 1,
            state: Some(State::PrOpen),
        }),
    };
    let picked = placing::place_run(
        &fleet(),
        &SharedSettings::default(),
        LOGIN,
        &mut Reserved::sharing(&step),
    );
    match picked {
        Ok(Target::Machine(machine)) => machine,
        other => panic!("{other:?}"),
    }
}

fn round_recorded(machine: MachineId, given_up: bool) -> Held {
    Held {
        placing: vec![Placing {
            run: RunId::new(REPO, 5, 1).unwrap(),
            launches: 1,
            session: None,
            record: None,
            state: Some(State::PrOpen),
            placements: 2,
            given_up,
            placed: (!given_up).then_some(machine),
            left: None,
            gate: None,
        }],
        ..Held::default()
    }
}

#[test]
fn a_round_s_machine_given_up_before_its_session_started_is_held_no_more() {
    let book = Book::default();
    let ticket = book.ticket(project_id());
    assert!(book.begin(ticket, Held::default()));
    let machine = round_picked(&book, ticket);
    book.update(ticket, round_recorded(machine, false));
    assert_eq!(
        book.lock().counted(&fleet()).get(&machine),
        Some(&1),
        "the recorded pick is held"
    );
    book.update(ticket, round_recorded(machine, true));
    assert!(book.lock().counted(&fleet()).is_empty());
}

#[test]
fn a_round_s_second_pick_replaces_its_first() {
    let book = Book::default();
    let ticket = book.ticket(project_id());
    assert!(book.begin(ticket, Held::default()));
    round_picked(&book, ticket);
    let machine = round_picked(&book, ticket);
    assert_eq!(book.lock().counted(&fleet()).get(&machine), Some(&1));
}

#[test]
fn a_project_forgotten_between_its_pass_s_ticket_and_its_begin_is_not_written_back() {
    let book = Book::default();
    let ticket = book.ticket(project_id());
    book.forget(project_id());
    assert!(!book.begin(ticket, held(3)));
    assert_eq!(book.runs_free(3), 3);
}

#[test]
fn only_the_passes_that_hold_the_lease_count_toward_idle() {
    let mut rig = Rig::new();
    rig.lease = LeaseState::HeldBy {
        machine: builder_machine(),
        generation: 4,
    };
    rig.guard = Box::new(Lost);
    rig.hub.fail("git/ref/heads/main", 4);
    for _ in 0..3 {
        rig.pass();
    }
    rig.lease = LeaseState::Held { generation: 5 };
    rig.guard = Box::new(AlwaysHeld(5));
    rig.pass();
    let status = rig.status();
    assert!(status.holds);
    assert_eq!(status.idle, None, "one failed pass that held the lease");
}

#[test]
fn an_orphan_whose_archive_failed_is_tried_again_next_pass() {
    let mut rig = Rig::new();
    let run = rig.run_in(4, 1, State::Building);
    rig.ledger
        .write(
            &run,
            &Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let orphan = WorkspaceId(uuid::Uuid::from_u128(0x44));
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .workspace(workspace_record(builder_machine(), orphan, "fac/4-1"))
        .build();
    for _ in 0..2 {
        rig.worker
            .inner
            .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
    }
    let first = rig.pass();
    assert!(first.archived.is_empty());
    let second = rig.pass();
    assert_eq!(second.archived, vec![orphan]);
}

#[test]
fn a_config_that_does_not_load_has_the_known_secrets_hidden_in_its_idle_reason() {
    let mut rig = Rig::new();
    rig.tracker = Hiding::new(
        rig.hub.clone(),
        Arc::new(|text: &str| text.replace("s3cr3t", "***")),
    );
    rig.hub.lock().config = format!("{CONFIG}  autonomy: s3cr3t\n");
    rig.pass();
    let idle = rig.status().idle.unwrap_or_default();
    assert!(!idle.is_empty());
    assert!(!idle.contains("s3cr3t"), "{idle}");
}

fn claim_slot(book: &Book, ticket: Ticket, max: u32) -> bool {
    let taken = book.take_run(ticket, max);
    if taken {
        book.grant(ticket);
    }
    taken
}

fn pid(n: u128) -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(n))
}

fn claimant(n: u128, priority: Priority, runs: u32, granted: Option<u64>) -> Claimant {
    Claimant {
        project: pid(n),
        priority,
        runs,
        granted,
    }
}

#[test]
fn a_project_below_its_share_has_the_stronger_claim() {
    let high = claimant(2, Priority::High, 1, Some(1));
    let normal = claimant(1, Priority::Normal, 1, Some(2));
    assert!(stronger(&high, &normal), "2/4 against 2/2");
    assert!(!stronger(&normal, &high));
    let low = claimant(3, Priority::Low, 0, None);
    assert!(
        stronger(&low, &normal),
        "1/1 against 2/2 ties, fewer runs wins"
    );
    assert!(!stronger(&normal, &low));
}

#[test]
fn a_tie_goes_to_fewer_runs_then_the_least_recently_granted_then_the_lower_id() {
    let high = claimant(1, Priority::High, 1, Some(5));
    let normal = claimant(2, Priority::Normal, 0, Some(9));
    assert!(stronger(&normal, &high));
    assert!(!stronger(&high, &normal));

    let never = claimant(2, Priority::Normal, 1, None);
    let early = claimant(1, Priority::Normal, 1, Some(3));
    let late = claimant(0, Priority::Normal, 1, Some(4));
    assert!(stronger(&never, &early), "never granted is the oldest");
    assert!(stronger(&never, &late));
    assert!(stronger(&early, &late), "the smaller grant is the older");
    assert!(!stronger(&late, &early));

    let low_id = claimant(1, Priority::Normal, 1, Some(3));
    let high_id = claimant(2, Priority::Normal, 1, Some(3));
    assert!(stronger(&low_id, &high_id));
    assert!(!stronger(&high_id, &low_id));
    assert!(!stronger(&low_id, &low_id), "never stronger than itself");
}

#[test]
fn the_score_does_not_overflow_at_the_most_runs() {
    let most = claimant(1, Priority::Low, u32::MAX, None);
    let none = claimant(2, Priority::High, 0, None);
    assert!(stronger(&none, &most));
    assert!(!stronger(&most, &none));
}

fn shared_with(list: &[(u128, Priority)]) -> SharedSettings {
    let mut shared = SharedSettings::default();
    for (n, priority) in list {
        shared.project_factory.insert(
            pid(*n),
            ProjectFactory {
                on: true,
                logins: vec![format!("login-{n}")],
                priority: *priority,
                ..Default::default()
            },
        );
    }
    shared
}

fn shares(slots: u32, list: &[(u128, Priority)]) -> Vec<u32> {
    let shared = shared_with(list);
    let book = Book::default();
    let tickets: Vec<Ticket> = list.iter().map(|(n, _)| book.ticket(pid(*n))).collect();
    for ticket in &tickets {
        assert!(book.begin(*ticket, held(0)));
    }
    for _ in 0..slots {
        let at = strongest(&book, &shared, list);
        assert!(claim_slot(&book, tickets[at], slots));
    }
    let state = book.lock();
    list.iter()
        .map(|(n, _)| state.held.get(&pid(*n)).map_or(0, |h| h.runs))
        .collect()
}

fn strongest(book: &Book, shared: &SharedSettings, list: &[(u128, Priority)]) -> usize {
    let state = book.lock();
    let all: Vec<Claimant> = list
        .iter()
        .map(|(n, _)| state.claimant(pid(*n), shared))
        .collect();
    let mut best = 0;
    for at in 1..all.len() {
        if stronger(&all[at], &all[best]) {
            best = at;
        }
    }
    best
}

#[test]
fn high_normal_and_low_share_slots_four_to_two_to_one() {
    use Priority::{High, Low, Normal};
    let list = [(1, High), (2, Normal), (3, Low)];
    assert_eq!(shares(3, &list), vec![2, 1, 0]);
    assert_eq!(shares(5, &list), vec![3, 1, 1]);
    assert_eq!(shares(6, &list), vec![3, 2, 1]);
    assert_eq!(shares(10, &list), vec![6, 3, 1]);
}

#[test]
fn a_low_project_with_the_lowest_id_does_not_take_the_first_slot_from_high() {
    use Priority::{High, Low, Normal};
    assert_eq!(
        shares(1, &[(1, Low), (2, High), (3, Normal)]),
        vec![0, 1, 0]
    );
}

#[test]
fn high_two_normals_and_low_share_slots() {
    use Priority::{High, Low, Normal};
    let list = [(1, High), (2, Normal), (3, Normal), (4, Low)];
    assert_eq!(shares(6, &list), vec![3, 1, 1, 1]);
    assert_eq!(shares(10, &list), vec![5, 2, 2, 1]);
    let list = [(4, Low), (3, Normal), (2, Normal), (1, High)];
    assert_eq!(shares(6, &list), vec![1, 1, 1, 3]);
    assert_eq!(shares(10, &list), vec![1, 2, 2, 5]);
}

#[test]
fn four_normals_on_six_slots_give_two_of_them_two_runs_and_two_of_them_one() {
    use Priority::Normal;
    let mut runs = shares(6, &[(1, Normal), (2, Normal), (3, Normal), (4, Normal)]);
    runs.sort_unstable();
    assert_eq!(runs, vec![1, 1, 2, 2]);
}

#[test]
fn the_extra_slot_of_two_normals_alternates_between_them() {
    use Priority::Normal;
    let list = [(1, Normal), (2, Normal)];
    let shared = shared_with(&list);
    let book = Book::default();
    let tickets = [book.ticket(pid(1)), book.ticket(pid(2))];
    for ticket in tickets {
        assert!(book.begin(ticket, held(0)));
    }
    let runs = |n: u128| book.lock().held[&pid(n)].runs;
    for _ in 0..3 {
        let at = strongest(&book, &shared, &list);
        assert!(claim_slot(&book, tickets[at], 3));
    }
    assert_eq!((runs(1), runs(2)), (2, 1));
    let mut extra = vec![];
    for _ in 0..6 {
        let two = if runs(1) == 2 { 0 } else { 1 };
        book.give_run(tickets[two]);
        let at = strongest(&book, &shared, &list);
        assert!(claim_slot(&book, tickets[at], 3));
        extra.push(at);
        assert_eq!(runs(1) + runs(2), 3);
    }
    assert_eq!(extra, vec![1, 0, 1, 0, 1, 0], "{extra:?}");
}

#[test]
fn a_grant_stamps_the_project_and_taking_a_slot_does_not() {
    let book = Book::default();
    let a = book.ticket(pid(1));
    assert!(book.begin(a, held(0)));
    assert!(book.take_run(a, 5));
    assert_eq!(book.lock().granted.get(&pid(1)), None);
    book.grant(a);
    assert_eq!(book.lock().granted.get(&pid(1)), Some(&1));
    book.grant(a);
    assert_eq!(book.lock().granted.get(&pid(1)), Some(&2));
    book.forget(pid(1));
    book.grant(a);
    assert_eq!(book.lock().granted.get(&pid(1)), None);
}

fn x_and_a_waiting_y(x_runs: u32) -> (Book, Ticket, Ticket, SharedSettings) {
    let book = Book::default();
    let x = book.ticket(pid(1));
    let y = book.ticket(pid(2));
    assert!(book.begin(x, held(x_runs)));
    assert!(book.begin(y, held(0)));
    book.wait(y, 7, "rawphp", "why");
    let shared = shared_with(&[(1, Priority::Normal), (2, Priority::Normal)]);
    (book, x, y, shared)
}

fn names(book: &Book, ticket: Ticket, shared: &SharedSettings) -> Vec<(String, String)> {
    book.stronger_waiting(ticket, shared)
        .into_iter()
        .map(|kept| (kept.login, kept.name))
        .collect()
}

#[test]
fn a_waiting_project_is_named_to_a_rival_it_is_stronger_than() {
    let (book, x, y, shared) = x_and_a_waiting_y(2);
    assert_eq!(
        names(&book, x, &shared),
        vec![("rawphp".to_owned(), "why".to_owned())]
    );
    assert!(names(&book, y, &shared).is_empty(), "never itself");
    assert_eq!(book.waiting_pass(pid(2)), Some(7));
}

#[test]
fn a_waiting_project_that_is_not_stronger_is_not_named() {
    let (book, x, _, shared) = x_and_a_waiting_y(0);
    assert!(names(&book, x, &shared).is_empty());
}

#[test]
fn a_priority_decides_who_is_named() {
    let (book, x, _, mut shared) = x_and_a_waiting_y(0);
    shared.project_factory.get_mut(&pid(2)).unwrap().priority = Priority::Low;
    assert_eq!(names(&book, x, &shared).len(), 0);
    shared.project_factory.get_mut(&pid(2)).unwrap().priority = Priority::High;
    assert_eq!(names(&book, x, &shared).len(), 1);
}

#[test]
fn a_project_stops_waiting_when_it_says_so_is_forgotten_or_has_a_stale_ticket() {
    let (book, x, y, shared) = x_and_a_waiting_y(2);
    book.stop_waiting(y);
    assert_eq!(book.waiting_pass(pid(2)), None);
    assert!(names(&book, x, &shared).is_empty());

    book.wait(y, 8, "rawphp", "why");
    assert_eq!(book.waiting_pass(pid(2)), Some(8));
    book.forget(pid(2));
    assert_eq!(book.waiting_pass(pid(2)), None);
    book.wait(y, 9, "rawphp", "why");
    assert_eq!(book.waiting_pass(pid(2)), None);
    let fresh = book.ticket(pid(2));
    book.wait(fresh, 10, "rawphp", "why");
    book.stop_waiting(y);
    assert_eq!(
        book.waiting_pass(pid(2)),
        Some(10),
        "a stale stop does nothing"
    );
    assert!(names(&book, y, &shared).is_empty());
}

#[test]
fn forgetting_a_project_drops_its_grant_and_what_others_saw_of_it() {
    let (book, x, y, _) = x_and_a_waiting_y(2);
    assert!(claim_slot(&book, y, 9));
    book.passed(x);
    assert!(book.lock().granted.contains_key(&pid(2)));
    book.forget(pid(2));
    let state = book.lock();
    assert!(!state.granted.contains_key(&pid(2)));
    assert!(state.seen.values().all(|seen| !seen.contains_key(&pid(2))));
    drop(state);
    book.forget(pid(1));
    assert!(book.lock().seen.is_empty());
}

#[test]
fn a_mark_that_stays_the_same_across_two_passes_of_a_rival_stops_counting() {
    let (book, x, y, shared) = x_and_a_waiting_y(2);
    assert_eq!(names(&book, x, &shared).len(), 1);
    book.passed(x);
    assert_eq!(names(&book, x, &shared).len(), 1, "one pass is not enough");
    book.passed(x);
    assert!(
        names(&book, x, &shared).is_empty(),
        "two passes of one mark"
    );
    book.wait(y, 8, "rawphp", "why");
    assert_eq!(names(&book, x, &shared).len(), 1);
    book.passed(x);
    assert_eq!(names(&book, x, &shared).len(), 1);
    book.passed(x);
    assert!(names(&book, x, &shared).is_empty());
}

#[test]
fn an_expired_mark_is_ignored_by_the_rival_that_saw_it_and_not_by_another() {
    let (book, x, _, mut shared) = x_and_a_waiting_y(2);
    let z = book.ticket(pid(3));
    assert!(book.begin(z, held(2)));
    shared
        .project_factory
        .insert(pid(3), shared.project_factory[&pid(1)].clone());
    book.passed(x);
    book.passed(x);
    assert!(names(&book, x, &shared).is_empty());
    assert_eq!(names(&book, z, &shared).len(), 1);
}
