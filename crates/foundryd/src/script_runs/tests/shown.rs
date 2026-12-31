use foundry_proto::factory::{FactoryBody, MachineHeld};

use super::*;
use crate::script_runs::shown::{Seen, Shown, State, shown, starts_here, waiting};

fn machine(rig: &Rig, id: MachineId, name: &str) {
    rig.settings(|settings| {
        settings.machines.push(
            serde_json::from_value(json!({
                "id": id, "name": name, "address": "100.64.0.1", "port": 4747
            }))
            .unwrap(),
        );
    });
}

fn holds(rig: &Rig, id: MachineId, digest: &str, secret: bool) {
    let manifest = crate::scripts::manifest::tests::example();
    let held = MachineHeld {
        scripts: serde_json::from_value(json!([{
            "digest": digest,
            "manifest": manifest,
            "secrets": [{ "name": "PREVIEW_KEY", "set": secret }],
        }]))
        .unwrap(),
        ..MachineHeld::default()
    };
    lock(&rig.store)
        .write_own_factory(id, FactoryBody::Held(held))
        .unwrap();
}

fn answer(rig: &Rig, now: u64, stopped: bool) -> Shown {
    let store = lock(&rig.store);
    let settings = store.settings().unwrap();
    let seen = Seen {
        me: rig.me,
        acting: rig.me,
        stopped,
        now: EpochMs(now),
    };
    let names: Vec<String> = settings.scripts.keys().cloned().collect();
    shown(&store, &settings, seen)
        .unwrap()
        .with_starts(starts_here(rig.home.path(), &names).unwrap())
}

fn listed(events: &[&str]) -> Rig {
    let rig = Rig::new(events);
    machine(&rig, rig.me, "here");
    holds(&rig, rig.me, &rig.digest, true);
    rig
}

fn waits(rig: &Rig, now: u64) -> usize {
    let store = lock(&rig.store);
    let settings = store.settings().unwrap();
    waiting(
        &store,
        &settings,
        NAME,
        &settings.scripts[NAME],
        EpochMs(now),
    )
    .unwrap()
    .len()
}

#[test]
fn a_run_has_the_badges_and_facts_of_the_scripts_that_are_on() {
    let mut rig = listed(&ALL);
    rig.says(|_| {
        Ok(Answer::read(json!({
            "badge": { "text": "up", "tone": "good" },
            "facts": [{ "name": "Preview", "value": "pr-7", "link": "https://p.example.com/7" }],
        }).to_string().as_bytes()).unwrap())
    });
    rig.line(1, 7, START + 1, "run.claimed");
    rig.settle(START + 10);
    let runs = serde_json::to_value(answer(&rig, START + 20, false).runs).unwrap();
    assert_eq!(
        runs,
        json!([{
            "run": run(7),
            "scripts": [{
                "name": NAME,
                "badge": { "text": "up", "tone": "good" },
                "facts": [
                    { "name": "Preview", "value": "pr-7", "link": "https://p.example.com/7" }
                ],
            }],
        }])
    );
    rig.change(NAME, &ScriptChange::TurnOff);
    let off = answer(&rig, START + 20, false);
    assert!(off.runs.is_empty());
    assert_eq!(off.scripts[0].state, State::Off);
}

#[test]
fn safe_mode_shows_no_badge_fact_or_link() {
    let mut rig = listed(&ALL);
    rig.says(|_| {
        Ok(Answer::read(json!({
            "badge": { "text": "badge-text", "tone": "good" },
            "facts": [{ "name": "fact-name", "value": "v", "link": "https://fact.example.com" }],
            "message": "done",
        }).to_string().as_bytes()).unwrap())
    });
    rig.line(1, 7, START + 1, "run.claimed");
    rig.settle(START + 10);
    let on = serde_json::to_string(&answer(&rig, START + 20, false)).unwrap();
    let safe = answer(&rig, START + 20, true);
    assert_eq!(safe.scripts[0].state, State::SafeMode);
    assert!(safe.scripts[0].on);
    let text = serde_json::to_string(&safe).unwrap();
    for gone in [
        "badge-text",
        "fact-name",
        "fact.example.com",
        "previews.example.com",
    ] {
        assert!(on.contains(gone), "{gone} shows while it is off");
        assert!(!text.contains(gone), "{gone} is hidden");
    }
    assert!(text.contains("\"message\":\"done\""));
}

#[test]
fn a_machine_that_lacks_the_script_or_a_secret_is_named() {
    let rig = listed(&ALL);
    let (bare, unset) = (MachineId::random(), MachineId::random());
    machine(&rig, bare, "studio");
    machine(&rig, unset, "laptop");
    holds(&rig, bare, "another-digest", true);
    holds(&rig, unset, &rig.digest, false);
    let shown = answer(&rig, START + 1, false);
    assert_eq!(shown.scripts[0].state, State::On);
    let lacks = serde_json::to_value(&shown.scripts[0].lacks).unwrap();
    assert_eq!(
        lacks,
        json!([
            { "machine": "studio", "script": true, "secrets": [] },
            { "machine": "laptop", "script": false, "secrets": ["PREVIEW_KEY"] },
        ])
    );
    let held: Vec<_> = shown
        .held
        .iter()
        .map(|copy| (copy.digest.clone(), copy.machines.clone()))
        .collect();
    assert_eq!(held.len(), 2);
    assert!(held.contains(&("another-digest".into(), vec!["studio".into()])));
}

#[test]
fn a_script_waits_while_the_machine_that_coordinates_lacks_something() {
    let rig = listed(&ALL);
    holds(&rig, rig.me, &rig.digest, false);
    let state = |rig: &Rig| answer(rig, START + 1, false).scripts[0].state.clone();
    assert_eq!(
        state(&rig),
        State::Waiting("here coordinates and lacks its secret PREVIEW_KEY".into())
    );
    holds(&rig, rig.me, "another-digest", true);
    assert_eq!(
        state(&rig),
        State::Waiting("here coordinates and does not hold it".into())
    );
}

#[test]
fn a_dropped_event_is_named_with_its_run_and_reason() {
    let mut rig = listed(&ALL);
    let id = rig.line(1, 7, START + 1, "run.claimed");
    rig.fails();
    for minute in 0..30 {
        rig.settle(START + 10 + minute * MINUTE);
    }
    let shown = answer(&rig, START + 31 * MINUTE, false);
    let script = &shown.scripts[0];
    assert_eq!(script.dropped.len(), 1);
    assert_eq!(script.dropped[0].run, run(7));
    assert_eq!(script.dropped[0].drop.id, id);
    assert!(!script.dropped[0].drop.reason.is_empty());
    assert_eq!(script.starts.len(), 5);
    assert_eq!(script.starts[0].event_id, id);
    assert_eq!(script.state, State::Failing("it exited with 1".into()));
}

#[test]
fn the_events_that_wait_are_counted_for_each_project() {
    let mut rig = listed(&ALL);
    rig.line(1, 7, START + 1, "run.claimed");
    rig.settle(START + 10);
    assert_eq!(waits(&rig, START + 20), 0);
    rig.held.store(false, Ordering::SeqCst);
    rig.line(2, 7, START + 30, "build.started");
    rig.line(1, 8, START + 31, "run.claimed");
    rig.settle(START + 40);
    assert_eq!(waits(&rig, START + 40), 2);
    let projects = serde_json::to_value(&answer(&rig, START + 40, false).scripts[0].projects);
    assert_eq!(
        projects.unwrap(),
        json!([{ "project": rig.project, "waiting": 2 }])
    );
    assert_eq!(waits(&rig, START + 31 + DAY), 0);
    rig.change(NAME, &ScriptChange::TurnOff);
    assert_eq!(waits(&rig, START + 40), 0);
}

#[test]
fn a_secret_is_in_no_part_of_the_answer() {
    let mut rig = listed(&ALL);
    rig.line(1, 7, START + 1, "run.claimed");
    rig.settle(START + 10);
    let text = serde_json::to_string(&answer(&rig, START + 20, false)).unwrap();
    assert!(!text.contains("sk-secret"));
}
