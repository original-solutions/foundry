use foundryd::factory::tracker::client::{Address, CallError, Client, Kind, Token, WriteKey};
use foundryd::factory::tracker::contract::{
    Claim, Connection, Release, Report, RunState, Take, Text, Words,
};
use foundryd::factory::tracker::fake::{ADA, Board, FIRST, Refusal, SAM, SCOPE, SECOND};
use uuid::Uuid;

use super::{ask, client};

fn told(client: &Client, take: Take) {
    let connection = Connection {
        scope: SCOPE.to_owned(),
        take,
    };
    client.connect(&connection, &WriteKey::new()).unwrap();
}

fn claimed(board: &Board, client: &Client, key: &str) -> Claim {
    board.press(SAM, key).unwrap();
    let ticket = client.ticket(key).unwrap();
    client.claim(key, &ask(&ticket), &WriteKey::new()).unwrap()
}

fn words(claim: &Claim, assignee: Option<&str>) -> Words {
    Words {
        claim: claim.id.clone(),
        assignee: assignee.map(str::to_owned),
        body: Text::new("a status"),
    }
}

fn state(
    client: &Client,
    claim: &Claim,
    assignee: Option<&str>,
    state: RunState,
) -> Result<(), CallError> {
    let report = Report {
        claim: claim.id.clone(),
        assignee: assignee.map(str::to_owned),
        state,
    };
    client.report(FIRST, &report, &WriteKey::new())
}

fn release(client: &Client, key: &str, claim: &Claim) -> Result<(), CallError> {
    let release = Release {
        claim: claim.id.clone(),
    };
    client.release(key, &release, &WriteKey::new())
}

fn conflict<T: std::fmt::Debug>(result: Result<T, CallError>) {
    assert_eq!(result.unwrap_err().kind, Kind::Conflict);
}

#[test]
fn ready_is_a_persons_who_may_press_it() {
    let board = Board::start().unwrap();
    let client = client(&board);
    assert_eq!(board.press(ADA, FIRST).unwrap_err(), Refusal::NotAllowed);
    board.assign(FIRST, Some(ADA)).unwrap();
    let one = board.press(ADA, FIRST).unwrap();
    let two = board.press(SAM, FIRST).unwrap();
    assert_ne!(one.id, two.id);
    let ticket = client.ticket(FIRST).unwrap();
    assert_eq!(ticket.ready.as_ref(), Some(&two));
    assert_eq!(two.by.name, "Sam");
    assert_eq!(two.revision, ticket.revision);
    assert_eq!(client.ready(SCOPE).unwrap(), vec![ticket]);
}

#[test]
fn an_edit_and_a_new_assigned_person_each_clear_ready() {
    let board = Board::start().unwrap();
    let client = client(&board);
    let first = board.press(SAM, FIRST).unwrap();
    board.edit(FIRST, "New", "Text").unwrap();
    let ticket = client.ticket(FIRST).unwrap();
    assert_eq!(ticket.ready, None);
    assert_ne!(ticket.revision, first.revision);
    board.press(SAM, FIRST).unwrap();
    board.assign(FIRST, Some(ADA)).unwrap();
    assert_eq!(client.ticket(FIRST).unwrap().ready, None);
    claimed(&board, &client, FIRST);
    assert_eq!(board.press(SAM, FIRST).unwrap_err(), Refusal::Claimed);
}

#[test]
fn a_claim_is_taken_only_when_all_is_as_it_was_read() {
    let board = Board::start().unwrap();
    let client = client(&board);
    board.wait_for(FIRST, SECOND).unwrap();
    board.press(SAM, FIRST).unwrap();
    let before = client.ticket(FIRST).unwrap();
    let right = ask(&before);
    conflict(client.claim(FIRST, &right, &WriteKey::new()));
    board.close(SECOND).unwrap();
    let before = client.ticket(FIRST).unwrap();
    for wrong in [
        ask(&client.ticket(SECOND).unwrap()),
        foundryd::factory::tracker::contract::ClaimAsk {
            revision: "r9".to_owned(),
            ..right.clone()
        },
        foundryd::factory::tracker::contract::ClaimAsk {
            assignee: Some(ADA.to_owned()),
            ..right.clone()
        },
    ] {
        conflict(client.claim(FIRST, &wrong, &WriteKey::new()));
        assert_eq!(client.ticket(FIRST).unwrap(), before);
    }
    client.claim(FIRST, &right, &WriteKey::new()).unwrap();
    conflict(super::client(&board).claim(FIRST, &right, &WriteKey::new()));
}

#[test]
fn a_claim_uses_ready_up_and_keeps_its_text() {
    let board = Board::start().unwrap();
    let client = client(&board);
    told(&client, Take::Everyone);
    let first = claimed(&board, &client, FIRST);
    let ticket = client.ticket(FIRST).unwrap();
    assert_eq!((first.attempt, ticket.ready_id()), (1, None));
    assert_eq!(ticket.assignee_id(), Some(SAM));
    board.edit(FIRST, "Another", "Text").unwrap();
    assert_eq!(client.ticket(FIRST).unwrap().claim, Some(first.clone()));
    release(&client, FIRST, &first).unwrap();
    assert_eq!(client.ticket(FIRST).unwrap().assignee, None);
    let second = claimed(&board, &client, FIRST);
    assert_eq!((second.attempt, second.title.as_str()), (2, "Another"));
    state(&client, &second, Some(SAM), RunState::Building).unwrap();
    release(&client, FIRST, &second).unwrap();
    assert_eq!(client.ticket(FIRST).unwrap().assignee_id(), Some(SAM));
}

#[test]
fn a_person_who_was_assigned_after_the_claim_stays_assigned() {
    let board = Board::start().unwrap();
    let client = client(&board);
    told(&client, Take::Everyone);
    let claim = claimed(&board, &client, FIRST);
    board.assign(FIRST, Some(ADA)).unwrap();
    release(&client, FIRST, &claim).unwrap();
    assert_eq!(client.ticket(FIRST).unwrap().assignee_id(), Some(ADA));
}

#[test]
fn a_write_names_its_claim_and_the_assigned_person() {
    let board = Board::start().unwrap();
    let client = client(&board);
    let claim = claimed(&board, &client, FIRST);
    let id = client
        .comment(FIRST, &words(&claim, None), &WriteKey::new())
        .unwrap()
        .id;
    board.assign(FIRST, Some(ADA)).unwrap();
    for (assignee, taken) in [(None, false), (Some(ADA), true)] {
        let said = words(&claim, assignee);
        let results = [
            state(&client, &claim, assignee, RunState::Building),
            client.comment(FIRST, &said, &WriteKey::new()).map(|_| ()),
            client.edit_comment(FIRST, &id, &said, &WriteKey::new()),
        ];
        for result in results {
            assert_eq!(result.is_ok(), taken);
        }
    }
    conflict(state(
        &super::client(&board),
        &claim,
        Some(ADA),
        RunState::Stuck,
    ));
    state(&client, &claim, Some(ADA), RunState::Done).unwrap();
    assert!(client.ticket(FIRST).unwrap().closed);
    assert_eq!(
        board.states(FIRST).unwrap(),
        [RunState::Building, RunState::Done]
    );
    board.release(SAM, FIRST).unwrap();
    conflict(state(&client, &claim, Some(ADA), RunState::Building));
    conflict(release(&client, FIRST, &claim));
}

#[test]
fn only_a_person_who_may_press_ready_instructs() {
    let board = Board::start().unwrap();
    let client = client(&board);
    let claim = claimed(&board, &client, FIRST);
    board.comment(SAM, FIRST, "Do this").unwrap();
    board.comment(ADA, FIRST, "Do that").unwrap();
    client
        .comment(FIRST, &words(&claim, None), &WriteKey::new())
        .unwrap();
    let instructs: Vec<bool> = client
        .ticket(FIRST)
        .unwrap()
        .comments
        .iter()
        .map(|comment| comment.instructs)
        .collect();
    assert_eq!(instructs, [true, false, false]);
}

#[test]
fn a_token_edits_only_a_comment_that_was_made_with_one() {
    let board = Board::start().unwrap();
    let client = client(&board);
    let claim = claimed(&board, &client, FIRST);
    board.comment(SAM, FIRST, "Do this").unwrap();
    board.comment(ADA, FIRST, "Do that").unwrap();
    let posted = client
        .comment(FIRST, &words(&claim, None), &WriteKey::new())
        .unwrap();
    let before = client.ticket(FIRST).unwrap().comments;
    for comment in &before[..2] {
        let refused = client
            .edit_comment(FIRST, &comment.id, &words(&claim, None), &WriteKey::new())
            .unwrap_err();
        assert_eq!(refused.kind, Kind::Refused { status: 403 });
    }
    assert_eq!(client.ticket(FIRST).unwrap().comments, before);
    let edited = Words {
        body: Text::new("a newer status"),
        ..words(&claim, None)
    };
    client
        .edit_comment(FIRST, &posted.id, &edited, &WriteKey::new())
        .unwrap();
    let after = client.ticket(FIRST).unwrap().comments;
    assert_eq!(after[..2], before[..2]);
    assert_eq!(after[2].body, edited.body);
    assert!(!after[2].instructs);
}

#[test]
fn the_same_key_gives_the_same_answer_and_changes_nothing_more() {
    let board = Board::start().unwrap();
    let client = client(&board);
    board.press(SAM, FIRST).unwrap();
    let right = ask(&client.ticket(FIRST).unwrap());
    let key = WriteKey::new();
    let claim = client.claim(FIRST, &right, &key).unwrap();
    assert_eq!(client.claim(FIRST, &right, &key).unwrap(), claim);
    let said = WriteKey::new();
    let one = client.comment(FIRST, &words(&claim, None), &said).unwrap();
    let two = client.comment(FIRST, &words(&claim, None), &said).unwrap();
    assert_eq!(one, two);
    assert_eq!(client.ticket(FIRST).unwrap().comments.len(), 1);
    assert_eq!(client.claimed(SCOPE).unwrap().len(), 1);
    assert!(super::client(&board).claimed(SCOPE).unwrap().is_empty());
    board.release(SAM, FIRST).unwrap();
    assert_eq!(client.claim(FIRST, &right, &key).unwrap(), claim);
    assert_eq!(client.ticket(FIRST).unwrap().claim, None);
}

#[test]
fn a_wrong_token_and_a_connection_that_has_gone() {
    let board = Board::start().unwrap();
    let stranger = Client::new(
        Address::for_test(board.address()).unwrap(),
        Token::parse("another").unwrap(),
        Uuid::new_v4(),
    );
    assert_eq!(stranger.hello().unwrap_err().kind, Kind::Unauthorized);
    let client = client(&board);
    told(&client, Take::Me);
    assert_eq!(board.connections().len(), 1);
    client.disconnect(&WriteKey::new()).unwrap();
    assert!(board.connections().is_empty());
    board.fail_next(1);
    assert_eq!(
        client.hello().unwrap_err().kind,
        Kind::Server { status: 503 }
    );
    assert_eq!(client.hello().unwrap().person.id, SAM);
}
