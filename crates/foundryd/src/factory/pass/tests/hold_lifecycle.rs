use super::*;

fn run() -> RunId {
    RunId::new(REPO, 5, 1).unwrap()
}

fn second_machine() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn build_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xb1))
}

fn resume_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xb2))
}

fn session(n: u128) -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e00 + n))
}

fn placing(
    launches: usize,
    session: Option<(WorkspaceId, SessionId)>,
    placements: usize,
    placed: Option<MachineId>,
) -> Held {
    Held {
        placing: vec![Placing {
            run: run(),
            launches,
            session,
            record: None,
            state: Some(State::Building),
            placements,
            given_up: false,
            placed,
            left: None,
            gate: None,
        }],
        ..Held::default()
    }
}

fn launched_once() -> (Book, Ticket) {
    let book = Book::default();
    let ticket = book.ticket(project_id());
    assert!(book.begin(ticket, placing(0, None, 1, Some(builder_machine()))));
    book.update(
        ticket,
        placing(1, Some((build_workspace(), session(1))), 1, None),
    );
    assert_eq!(
        book.lock().counted(&fleet()).get(&builder_machine()),
        Some(&1),
        "a launched session the fleet has not shown is held"
    );
    (book, ticket)
}

#[test]
fn a_launch_archived_before_its_session_shows_releases_its_machine() {
    let (book, _) = launched_once();
    let archived = StoreView::builder()
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .workspace(workspace_record(builder_machine(), build_workspace(), "run").gone())
        .build();
    assert!(book.lock().counted(&archived).is_empty());
    assert!(
        book.lock()
            .holds
            .get(&project_id())
            .is_none_or(Vec::is_empty),
        "a hold that no longer counts is dropped"
    );
}

#[test]
fn a_launch_superseded_by_a_newer_one_drops_its_hold() {
    let (book, ticket) = launched_once();
    book.update(
        ticket,
        placing(2, Some((resume_workspace(), session(2))), 1, None),
    );
    assert!(
        !book
            .lock()
            .counted(&fleet())
            .contains_key(&builder_machine())
    );
}

#[test]
fn a_placement_after_a_launch_is_held_on_its_new_machine() {
    let (book, ticket) = launched_once();
    book.update(
        ticket,
        placing(
            1,
            Some((build_workspace(), session(1))),
            2,
            Some(second_machine()),
        ),
    );
    let on = book.lock().counted(&fleet());
    assert_eq!(on.get(&second_machine()), Some(&1), "{on:?}");
    assert_eq!(
        on.get(&builder_machine()),
        Some(&1),
        "the launched session is still held"
    );
}
