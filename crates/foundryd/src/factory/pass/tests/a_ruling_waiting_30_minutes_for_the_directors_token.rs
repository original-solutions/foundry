use super::a_dispute_the_arbiter_rules_on::{ARB, arbiter_starts, disputing};
use super::*;
use crate::factory::github::{NoPoster, Poster};
use crate::wall::system_ms;
use std::sync::atomic::{AtomicBool, AtomicU64};

const MINUTE_MS: u64 = 60 * 1000;
const SAID: &str = "Waiting: the Director's token is not set on";

struct Waiting {
    rig: Rig,
    run: RunId,
    wall: Arc<AtomicU64>,
    held: Arc<AtomicBool>,
    t0: u64,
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

fn count(rig: &Rig, run: &RunId, prefix: &str) -> usize {
    steps_of(rig, run)
        .iter()
        .filter(|step| step.starts_with(prefix))
        .count()
}

fn said(rig: &Rig) -> Vec<(String, String)> {
    rig.hub
        .lock()
        .comments
        .iter()
        .filter(|(_, issue, _, body)| *issue == 5 && body.contains(SAID))
        .map(|(_, _, author, body)| (author.clone(), body.clone()))
        .collect()
}

fn waiting() -> Waiting {
    let t0 = system_ms() - 40 * MINUTE_MS;
    let wall = Arc::new(AtomicU64::new(t0));
    let read = wall.clone();
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:building"]);
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
    let run = disputing(&mut rig);
    let held = Arc::new(AtomicBool::new(false));
    let holds = held.clone();
    rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
        .with_arbiter_poster(Arc::new(move || {
            if holds.load(Ordering::SeqCst) {
                Ok(Poster {
                    login: ARB.into(),
                    token: "ghs_arbiter0123456789abcdefghij".into(),
                })
            } else {
                Err(NoPoster::Missing(format!(
                    "the fleet holds no secret github:{ARB} for the Director"
                )))
            }
        }));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        count(&rig, &run, "ruling-secret-waiting 1"),
        1,
        "{report:?}"
    );
    Waiting {
        rig,
        run,
        wall,
        held,
        t0,
    }
}

fn pass_at(w: &mut Waiting, minutes: u64) -> PassReport {
    w.wall.store(w.t0 + minutes * MINUTE_MS, Ordering::SeqCst);
    let report = w.rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    report
}

#[test]
fn a_wait_of_29_minutes_is_not_listed_and_says_nothing() {
    let mut w = waiting();
    let report = pass_at(&mut w, 29);
    assert!(
        w.rig.status().director_token_missing.is_empty(),
        "{report:?}"
    );
    assert!(said(&w.rig).is_empty(), "{:?}", w.rig.hub.lock().comments);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 0);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
}

#[test]
fn a_wait_of_30_minutes_is_listed_and_said_once_on_the_issue_as_the_factory() {
    let mut w = waiting();
    let report = pass_at(&mut w, 30);
    assert_eq!(
        w.rig.status().director_token_missing,
        vec![w.run.clone()],
        "{report:?}"
    );
    let said = said(&w.rig);
    assert_eq!(said.len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(said[0].0, LOGIN);
    assert!(!said[0].1.to_lowercase().contains("ghs_"), "{said:?}");
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted 1"), 1);
    assert_eq!(w.rig.hub.labels(5), ["factory:building"], "{report:?}");
    assert_eq!(count(&w.rig, &w.run, "stuck"), 0, "{report:?}");
    assert_eq!(count(&w.rig, &w.run, "ruling-requested"), 0, "{report:?}");
}

#[test]
fn a_later_pass_and_a_pass_with_a_fresh_memo_say_it_no_second_time() {
    let mut w = waiting();
    pass_at(&mut w, 30);
    pass_at(&mut w, 31);
    w.rig.memo = Memo::default();
    let report = pass_at(&mut w, 32);
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 1);
    assert_eq!(
        w.rig.status().director_token_missing,
        vec![w.run.clone()],
        "{report:?}"
    );
}

#[test]
fn a_post_whose_answer_was_lost_is_found_on_the_issue_and_not_posted_again() {
    let mut posted = waiting();
    pass_at(&mut posted, 30);
    let body = said(&posted.rig)[0].1.clone();
    let mut w = waiting();
    w.rig.hub.fail("issue comment 5 ", 1);
    w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
    w.rig.pass();
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
    w.rig.hub.comment_as(5, LOGIN, &body);
    let report = pass_at(&mut w, 31);
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
    assert_eq!(
        count(&w.rig, &w.run, "ruling-secret-posted 1"),
        1,
        "{report:?}"
    );
}

#[test]
fn a_post_under_a_later_comment_of_the_factory_is_not_posted_again() {
    let mut posted = waiting();
    pass_at(&mut posted, 30);
    let body = said(&posted.rig)[0].1.clone();
    let mut w = waiting();
    w.rig.hub.fail("issue comment 5 ", 1);
    w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
    w.rig.pass();
    w.rig.hub.comment_as(5, LOGIN, &body);
    w.rig
        .hub
        .comment_as(5, LOGIN, "A comment was dropped.\n\n<!-- softfac -->");
    let report = pass_at(&mut w, 31);
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(
        count(&w.rig, &w.run, "ruling-secret-posted 1"),
        1,
        "{report:?}"
    );
}

#[test]
fn a_waiting_comment_from_before_the_lost_post_is_not_taken_as_it() {
    let mut posted = waiting();
    pass_at(&mut posted, 30);
    let body = said(&posted.rig)[0].1.clone();
    let mut w = waiting();
    w.rig.hub.comment_as(5, LOGIN, &body);
    w.rig.hub.fail("issue comment 5 ", 1);
    w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
    w.rig.pass();
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    pass_at(&mut w, 31);
    assert_eq!(said(&w.rig).len(), 2, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted 1"), 1);
}

fn issue_reads(rig: &Rig) -> usize {
    rig.hub
        .calls()
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("issues/5/comments")))
        .count()
}

#[test]
fn a_retry_after_a_lost_post_reads_the_issue_once_to_find_it() {
    let mut w = waiting();
    w.rig.hub.fail("issue comment 5 ", 1);
    w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
    w.rig.pass();
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
    let before = issue_reads(&w.rig);
    pass_at(&mut w, 31);
    let retry = issue_reads(&w.rig) - before;
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted 1"), 1);
    let before = issue_reads(&w.rig);
    pass_at(&mut w, 32);
    let quiet = issue_reads(&w.rig) - before;
    assert_eq!(retry, quiet + 1, "{:?}", w.rig.hub.calls());
}

fn standby() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn moved(w: &mut Waiting) {
    w.rig.shared.machines.push(Machine {
        id: standby(),
        name: "standby".into(),
        address: String::new(),
        key: Hex::default(),
    });
    w.rig.shared.limits.insert(standby(), limits(0));
    let read = w.wall.clone();
    w.rig.ledger = Ledger::new(
        w.rig.store.clone(),
        standby(),
        2,
        crate::factory::ledger::testing::shown(),
    )
    .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
    w.rig.lease = LeaseState::Held { generation: 2 };
    w.rig.guard = Box::new(AlwaysHeld(2));
    w.rig.memo = Memo::default();
}

#[test]
fn a_post_whose_answer_was_lost_before_a_coordinator_move_is_not_posted_again() {
    let mut posted = waiting();
    pass_at(&mut posted, 30);
    let body = said(&posted.rig)[0].1.clone();
    let mut w = waiting();
    w.rig.hub.fail("issue comment 5 ", 1);
    w.wall.store(w.t0 + 30 * MINUTE_MS, Ordering::SeqCst);
    w.rig.pass();
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-commenting"), 1);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 0);
    w.rig.hub.comment_as(5, LOGIN, &body);
    moved(&mut w);
    let report = pass_at(&mut w, 31);
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(
        count(&w.rig, &w.run, "ruling-secret-posted 1"),
        1,
        "{report:?}"
    );
}

#[test]
fn a_coordinator_move_after_the_post_says_it_no_second_time_and_keeps_the_item() {
    let mut w = waiting();
    pass_at(&mut w, 30);
    moved(&mut w);
    let report = pass_at(&mut w, 31);
    assert_eq!(said(&w.rig).len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert_eq!(count(&w.rig, &w.run, "ruling-secret-posted"), 1);
    assert_eq!(
        w.rig.status().director_token_missing,
        vec![w.run.clone()],
        "{report:?}"
    );
}

#[test]
fn a_coordinator_move_at_20_minutes_counts_the_30_from_the_first_wait_step() {
    let mut w = waiting();
    pass_at(&mut w, 20);
    moved(&mut w);
    let report = pass_at(&mut w, 29);
    assert!(
        w.rig.status().director_token_missing.is_empty(),
        "{report:?}"
    );
    assert!(said(&w.rig).is_empty(), "{:?}", w.rig.hub.lock().comments);
    let report = pass_at(&mut w, 30);
    assert_eq!(
        w.rig.status().director_token_missing,
        vec![w.run.clone()],
        "{report:?}"
    );
    let said = said(&w.rig);
    assert_eq!(said.len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert!(said[0].1.contains(&format!("{SAID} standby")), "{said:?}");
}

#[test]
fn the_machine_name_in_the_comment_pings_no_one_and_forges_no_marker() {
    let mut w = waiting();
    for machine in &mut w.rig.shared.machines {
        if machine.id == me() {
            machine.name = "x@octocat<!--y".into();
        }
    }
    pass_at(&mut w, 30);
    let said = said(&w.rig);
    assert_eq!(said.len(), 1, "{:?}", w.rig.hub.lock().comments);
    assert!(
        said[0].1.contains("x@\u{200b}octocat<\u{200b}!--y"),
        "{said:?}"
    );
    assert!(!said[0].1.contains("@octocat"), "{said:?}");
    assert!(!said[0].1.contains("<!--y"), "{said:?}");
}

#[test]
fn the_item_goes_once_the_ruling_is_asked() {
    let mut w = waiting();
    pass_at(&mut w, 30);
    w.held.store(true, Ordering::SeqCst);
    let report = pass_at(&mut w, 33);
    assert_eq!(count(&w.rig, &w.run, "ruling-requested 1"), 1, "{report:?}");
    assert_eq!(arbiter_starts(&w.rig), 1, "{report:?}");
    assert!(
        w.rig.status().director_token_missing.is_empty(),
        "{report:?}"
    );
    assert_eq!(said(&w.rig).len(), 1);
    assert_eq!(w.rig.hub.labels(5), ["factory:building"], "{report:?}");
}
