use foundry_proto::script::ScriptTone;
use serde_json::json;

use super::*;

const ENTRY: Uuid = Uuid::from_u128(1);

fn machine(n: u128) -> MachineId {
    MachineId(Uuid::from_u128(n))
}

fn place(generation: u64, version: u64, by: u128) -> ScriptPlace {
    ScriptPlace {
        generation,
        version,
        machine: machine(by),
        press: 0,
    }
}

fn record() -> ScriptRun {
    blank("ci-watch", &RunId::new("acme/widgets", 7, 1).unwrap())
}

fn answer(body: &serde_json::Value) -> Answer {
    Answer::read(body.to_string().as_bytes()).unwrap()
}

fn badge(text: &str) -> Answer {
    answer(&json!({"badge": {"text": text, "tone": "good"}}))
}

fn tried(mut held: ScriptRun, event: &str, count: u32) -> ScriptRun {
    starts(&mut held, ENTRY, event, count, EpochMs(1));
    held
}

fn answered(held: ScriptRun, event: &str, at: ScriptPlace, given: Answer) -> ScriptRun {
    let mut held = tried(held, event, 1);
    answers(&mut held, event, at, given);
    held
}

fn drop_of(event: &str, at: u64) -> ScriptDrop {
    ScriptDrop {
        id: event.into(),
        event: "gate.failed".into(),
        reason: "it exited with 1".into(),
        at: EpochMs(at),
    }
}

fn shown(records: &[(MachineId, ScriptRun)]) -> Option<&str> {
    Standing(records)
        .badge(ENTRY)
        .map(|badge| badge.text.as_str())
}

fn both(a: &ScriptRun, b: &ScriptRun) -> [Vec<(MachineId, ScriptRun)>; 2] {
    let (a, b) = ((machine(1), a.clone()), (machine(2), b.clone()));
    [vec![a.clone(), b.clone()], vec![b, a]]
}

#[test]
fn a_takeover_goes_on_with_the_count_of_tries() {
    let mut first = tried(record(), "e1", 3);
    failed(&mut first, "e1", EpochMs(40));
    let second = tried(record(), "e1", 4);
    for records in both(&first, &record()) {
        let held = Standing(&records).tries(ENTRY, "e1").unwrap();
        assert_eq!((held.count, held.retry_at), (3, Some(EpochMs(40))));
    }
    for records in both(&first, &second) {
        assert_eq!(Standing(&records).tries(ENTRY, "e1").unwrap().count, 4);
        assert_eq!(Standing(&records).tries(Uuid::nil(), "e1"), None);
        assert_eq!(Standing(&records).tries(ENTRY, "e2"), None);
    }
}

#[test]
fn every_machine_reads_the_badge_of_the_later_event_when_the_older_machine_comes_back() {
    let older = answered(record(), "e1", place(1, 9, 1), badge("old"));
    let newer = answered(record(), "e2", place(2, 1, 1), badge("new"));
    for records in both(&older, &newer) {
        assert_eq!(shown(&records), Some("new"));
        assert!(Standing(&records).settled("e1") && Standing(&records).settled("e2"));
        assert_eq!(Standing(&records).badge(Uuid::nil()), None);
    }
}

#[test]
fn a_badge_that_was_taken_away_stays_away() {
    let older = answered(
        record(),
        "e1",
        place(1, 1, 1),
        answer(&json!({
            "badge": {"text": "old", "tone": "bad"},
            "facts": [{"name": "Tests", "value": "3"}]
        })),
    );
    let taken = answered(
        record(),
        "e2",
        place(1, 2, 1),
        answer(&json!({"badge": null, "facts": []})),
    );
    for records in both(&older, &taken) {
        assert_eq!(shown(&records), None);
        assert!(Standing(&records).facts(ENTRY).is_empty());
    }
}

#[test]
fn an_answer_that_leaves_the_badge_out_keeps_the_one_before() {
    let held = answered(record(), "e1", place(1, 1, 1), badge("old"));
    let held = answered(held, "e2", place(1, 2, 1), answer(&json!({})));
    let records = [(machine(1), held)];
    assert_eq!(shown(&records), Some("old"));
    assert_eq!(
        Standing(&records).badge(ENTRY).unwrap().tone,
        ScriptTone::Good
    );
}

#[test]
fn a_late_answer_to_an_older_event_does_not_replace_a_newer_badge() {
    let held = answered(record(), "e2", place(1, 2, 1), badge("new"));
    let held = answered(held, "e1", place(1, 1, 1), badge("old"));
    assert_eq!(shown(&[(machine(1), held)]), Some("new"));
}

#[test]
fn an_answer_takes_an_event_another_machine_dropped_off_the_dropped_ones() {
    let mut dropped = tried(record(), "e1", 5);
    drops(&mut dropped, drop_of("e1", 30));
    drops(&mut dropped, drop_of("e2", 31));
    let mut twice = record();
    drops(&mut twice, drop_of("e2", 50));
    for records in both(&dropped, &twice) {
        let ids: Vec<_> = Standing(&records)
            .dropped()
            .into_iter()
            .map(|drop| (drop.id.as_str(), drop.at.0))
            .collect();
        assert_eq!(ids, [("e1", 30), ("e2", 31)]);
    }
    let answered = answered(record(), "e1", place(1, 1, 1), badge("ok"));
    for records in both(&dropped, &answered) {
        let ids: Vec<_> = Standing(&records).dropped();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].id, "e2");
        assert!(Standing(&records).settled("e1"));
    }
}

#[test]
fn a_new_entry_starts_its_own_count_and_shows_nothing_of_the_old_one() {
    let mut held = answered(record(), "e1", place(1, 1, 1), badge("old"));
    starts(&mut held, ENTRY, "e2", 4, EpochMs(2));
    let next = Uuid::from_u128(2);
    starts(&mut held, next, "e2", 1, EpochMs(3));
    let records = [(machine(1), held)];
    let standing = Standing(&records);
    assert!(standing.settled("e1"));
    assert_eq!(standing.tries(next, "e2").unwrap().count, 1);
    assert_eq!(standing.badge(next), None);
    assert_eq!(standing.tries(ENTRY, "e2"), None);
}

#[test]
fn a_start_that_was_stopped_is_not_a_try() {
    let mut held = tried(record(), "e1", 3);
    did_not_count(&mut held, "e1");
    assert_eq!(held.entry.as_ref().unwrap().running, None);
    let mut first = tried(record(), "e1", 1);
    did_not_count(&mut first, "e1");
    let records = [(machine(1), held), (machine(2), first)];
    assert_eq!(Standing(&records).tries(ENTRY, "e1").unwrap().count, 2);
    assert_eq!(Standing(&records[1..]).tries(ENTRY, "e1"), None);
}

#[test]
fn a_settled_event_leaves_no_count_and_no_running_start() {
    let held = answered(record(), "e1", place(1, 1, 1), badge("ok"));
    let entry = held.entry.unwrap();
    assert!(entry.tries.is_empty());
    assert_eq!(entry.running, None);
}
