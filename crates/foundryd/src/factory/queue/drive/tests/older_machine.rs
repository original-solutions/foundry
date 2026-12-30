use foundry_proto::hex::Hex;
use foundry_proto::messages::MERGE_QUEUE_SINCE;
use foundry_proto::settings::Machine;

use super::direct::{github_says, landed, that_wait};
use super::*;
use crate::factory::github::read::Mergeable;

const WAITS: &str = "Waits for trilogy-mac to update.";

fn mac() -> MachineId {
    MachineId(uuid::Uuid::from_u128(10))
}

fn joins(shared: &mut SharedSettings) {
    shared.machines.push(Machine {
        id: mac(),
        name: "trilogy-mac".to_owned(),
        address: "100.64.0.1".to_owned(),
        key: Hex::default(),
    });
}

fn links(queue: &Queue, protocol: u16) {
    let mut ledger = queue.rig.ledger.lock();
    ledger.note_factory_link(mac(), protocol).unwrap();
}

fn line(board: &Board) -> &str {
    let line = board.line.as_ref().and_then(|line| line.line.as_deref());
    line.unwrap_or_default()
}

fn about_to_merge() -> Queue {
    let queue = that_wait(&[12, 13]);
    queue.passes(2);
    for pull in [12, 13] {
        github_says(&queue, pull, Mergeable::Mergeable);
    }
    queue
}

fn stopped_by(protocol: Option<u16>) -> Queue {
    let mut queue = about_to_merge();
    joins(&mut queue.shared);
    if let Some(protocol) = protocol {
        links(&queue, protocol);
    }
    let steps = queue.steps(12);
    let board = queue.passes(3);
    assert_eq!(line(&board), WAITS);
    for pull in [12, 13] {
        let card = queue.card(&board, pull);
        assert_eq!(card.state, RunQueueState::Waiting, "#{pull}");
    }
    assert_eq!(queue.steps(12), steps);
    assert_eq!(landed(&queue), Vec::<u64>::new());
    queue
}

fn goes_on(queue: &Queue) {
    let board = queue.passes(3);
    assert_eq!(line(&board), "");
    assert_eq!(landed(queue), [12, 13], "{:?}", queue.steps(12));
}

#[test]
fn an_older_machine_that_joins_stops_the_queue_until_it_has_updated() {
    for protocol in [None, Some(MERGE_QUEUE_SINCE - 1)] {
        let queue = stopped_by(protocol);
        links(&queue, MERGE_QUEUE_SINCE);
        goes_on(&queue);
    }
}

#[test]
fn an_older_machine_that_leaves_the_fleet_lets_the_queue_go_on() {
    let mut queue = stopped_by(Some(MERGE_QUEUE_SINCE - 1));
    queue.shared.machines.clear();
    goes_on(&queue);
}

#[test]
fn nothing_joins_or_merges_while_an_older_machine_is_in_the_fleet() {
    let mut queue = Queue::with(&[12]);
    joins(&mut queue.shared);
    let board = queue.passes(2);
    assert_eq!(line(&board), WAITS);
    assert_eq!(queue.steps(12), Vec::<String>::new());
    assert_eq!(landed(&queue), Vec::<u64>::new());
}

#[test]
fn an_older_machine_that_joins_just_before_the_send_stops_it() {
    let queue = about_to_merge();
    for _ in 0..3 {
        queue.settings_change.set(Some(joins));
        queue.pass();
    }
    assert_eq!(queue.landed_as(12), None);
    queue.settings_change.set(None);
    goes_on(&queue);
}

#[test]
fn a_queue_is_turned_off_while_an_older_machine_stops_it() {
    let mut queue = stopped_by(None);
    queue.rig.settings.project.merge_queue = MergeQueue::Off;
    let board = queue.pass();
    assert_eq!(line(&board), "");
    let left = format!("queue-left {} the queue was turned off", head(12));
    assert!(queue.steps(12).contains(&left), "{:?}", queue.steps(12));
}
