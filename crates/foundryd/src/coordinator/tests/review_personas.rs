use std::collections::BTreeMap;

use foundry_proto::messages::{BUILT_IN_REVIEW_SINCE, REVIEW_PERSONAS_SINCE};
use foundry_proto::settings::{
    Family, PersonaChange, PersonaEdit, PromptChange, PromptText, ReviewGateChange,
    ReviewGateSettings,
};

use super::*;
use crate::coordinator::merge::keep_family;
use crate::review_personas::PERSONAS;

const LATER: &str = "from-a-later-build";
const SECRET: &str = "Never print this line of a prompt.";

fn off(ids: &[&str]) -> ReviewGateSettings {
    ReviewGateSettings {
        personas: ids
            .iter()
            .map(|id| {
                let edit = PersonaEdit {
                    on: Some(false),
                    prompt: None,
                };
                ((*id).to_owned(), edit)
            })
            .collect(),
        ..ReviewGateSettings::default()
    }
}

fn saved(settings: ReviewGateSettings) -> Edit {
    Edit::SetReviewGate {
        change: ReviewGateChange::default(),
        settings,
    }
}

fn sent(change: ReviewGateChange) -> Edit {
    Edit::SetReviewGate {
        change,
        settings: ReviewGateSettings::default(),
    }
}

fn turn(ids: &[&str], on: bool) -> ReviewGateChange {
    let change = PersonaChange {
        on: Some(on),
        prompt: None,
    };
    ReviewGateChange {
        personas: ids
            .iter()
            .map(|id| ((*id).to_owned(), change.clone()))
            .collect(),
        ..ReviewGateChange::default()
    }
}

fn shared(text: &str) -> ReviewGateChange {
    ReviewGateChange {
        shared: Some(PromptChange::Text(PromptText(text.to_owned()))),
        ..ReviewGateChange::default()
    }
}

fn with_a_later_persona() -> ReviewGateSettings {
    let mut settings = off(&["security"]);
    let edit = PersonaEdit {
        on: Some(true),
        prompt: Some(PromptText("Ask what comes next.".to_owned())),
    };
    settings.personas.insert(LATER.to_owned(), edit);
    settings
}

fn key() -> StampKey {
    StampKey::Setting(SettingKey::ReviewGate)
}

fn acting(held: SharedSettings, other: Option<u16>) -> (tempfile::TempDir, Arc<Coordinator>) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    store.apply_settings(held).unwrap();
    if let Some(protocol) = other {
        store.note_factory_link(id(B), protocol).unwrap();
    }
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(id(A), store.clone(), Arc::new(NoDial));
    (dir, Arc::new(Coordinator::new(id(A), store, peers)))
}

async fn made(
    coordinator: &Arc<Coordinator>,
    change: ReviewGateChange,
) -> Result<Stamp, CoordinatorError> {
    let since = Instant::now().checked_sub(OFFLINE_AFTER).unwrap();
    coordinator
        .edit_from(Some(id(B)), since, EditId::random(), sent(change))
        .await
}

fn held(coordinator: &Coordinator) -> SharedSettings {
    lock(&coordinator.store).settings().unwrap()
}

#[test]
fn a_copy_from_a_machine_below_review_personas_since_keeps_the_held_family() {
    let held = numbered(&base(), &saved(with_a_later_persona()), id(A));
    assert!(held.stamps.contains_key(&key()));
    assert_eq!(held.review_gate_seen.get(&id(A)), Some(&held.seq));
    let mut copy = held.for_protocol(REVIEW_PERSONAS_SINCE - 1);
    assert!(copy.review_gate.is_default());
    copy.seq = held.seq + 5;
    let out = with_copy(&held, REVIEW_PERSONAS_SINCE - 1, copy);
    assert_eq!(out.review_gate, held.review_gate);
    assert_eq!(out.review_gate_seen, held.review_gate_seen);
    assert_eq!(out.stamps.get(&key()), held.stamps.get(&key()));
}

#[test]
fn keeping_the_family_takes_its_value_and_its_stamp_from_the_held_copy() {
    let held = numbered(&base(), &saved(with_a_later_persona()), id(A));
    let mut copy = numbered(&held, &saved(off(&["security"])), id(B));
    assert_ne!(copy.review_gate, held.review_gate);
    keep_family(&held, &mut copy, Family::ReviewGate);
    assert_eq!(copy.review_gate, held.review_gate);
    assert_eq!(copy.review_gate_seen, held.review_gate_seen);
    assert_eq!(copy.stamps.get(&key()), held.stamps.get(&key()));
}

#[test]
fn a_copy_at_review_personas_since_is_taken_as_sent() {
    let held = numbered(&base(), &saved(off(&["security"])), id(A));
    let cleared = numbered(&held, &saved(ReviewGateSettings::default()), id(B));
    let out = with_copy(&held, REVIEW_PERSONAS_SINCE, cleared);
    assert!(out.review_gate.is_default());
}

#[test]
fn two_different_edits_merge_to_one_of_them_whole() {
    let ids: Vec<&str> = PERSONAS.iter().map(|persona| persona.id).collect();
    let (first, second) = ids.split_at(ids.len() / 2);
    let (first, second) = (off(first), off(second));
    let a = numbered(&base(), &saved(first.clone()), id(A));
    let b = numbered(&base(), &set_project(8, "b's other"), id(B));
    let b = numbered(&b, &saved(second.clone()), id(B));
    let out = merged(&a, &b);
    assert_eq!(out.review_gate, second);
    assert!(
        PERSONAS
            .iter()
            .any(|persona| persona.is_on(&out.review_gate))
    );
    assert_eq!(
        out.overwritten[&SettingKey::ReviewGate],
        Overwritten {
            kept: Some(SettingValue::ReviewGate(second)),
            lost: Some(SettingValue::ReviewGate(first)),
            lost_stamp: Stamp { seq: 2, by: id(A) },
        }
    );
}

#[test]
fn a_persona_this_build_does_not_know_survives_a_merge_and_a_send() {
    let a = numbered(&base(), &saved(with_a_later_persona()), id(A));
    let b = numbered(&base(), &set_project(7, "from b"), id(B));
    let out = merged(&a, &b);
    assert_eq!(out.review_gate, with_a_later_persona());
    let wire = serde_json::to_string(&out.for_protocol(REVIEW_PERSONAS_SINCE)).unwrap();
    let back: SharedSettings = serde_json::from_str(&wire).unwrap();
    assert_eq!(back.review_gate, with_a_later_persona());
}

#[tokio::test]
async fn the_acting_machine_folds_a_change_into_the_family_it_holds() {
    let start = numbered(&base(), &saved(with_a_later_persona()), id(A));
    let (_dir, coordinator) = acting(start, Some(REVIEW_PERSONAS_SINCE));
    made(&coordinator, shared("Our own rules.")).await.unwrap();
    made(&coordinator, turn(&["security"], true)).await.unwrap();
    let now = held(&coordinator).review_gate;
    assert_eq!(now.shared, Some(PromptText("Our own rules.".to_owned())));
    assert_eq!(
        now.personas,
        BTreeMap::from([(
            LATER.to_owned(),
            with_a_later_persona().personas[LATER].clone()
        )])
    );
}

#[tokio::test]
async fn while_a_listed_machine_is_below_the_constant_or_unknown_a_save_is_refused() {
    let older = "m1 runs an older Foundry, which cannot run the review personas you chose. \
                 Update it, or remove it from the fleet, then try again.";
    let unknown = "Foundry cannot tell yet whether m1 can run the review personas you chose. \
                   Bring it online, or remove it from the fleet, then try again.";
    for (protocol, sentence) in [(Some(REVIEW_PERSONAS_SINCE - 1), older), (None, unknown)] {
        let mut start = base();
        start.machines = vec![
            listed_machine(A, "100.64.0.1"),
            listed_machine(B, "100.64.0.2"),
        ];
        let named = start.machine_name(id(B));
        let (_dir, coordinator) = acting(start, protocol);
        let before = held(&coordinator);
        for change in [turn(&["security"], false), shared(SECRET)] {
            let refused = made(&coordinator, change).await.unwrap_err().to_string();
            assert_eq!(refused, sentence.replace("m1", &named));
        }
        assert_eq!(held(&coordinator), before);
    }
}

#[tokio::test]
async fn the_acting_machine_refuses_what_the_routes_refuse_and_repeats_no_prompt() {
    let all: Vec<&str> = PERSONAS.iter().map(|persona| persona.id).collect();
    let over = SECRET.repeat(1_000);
    let (_dir, coordinator) = acting(base(), Some(REVIEW_PERSONAS_SINCE));
    let before = held(&coordinator);
    for (change, why) in [
        (turn(&all, false), "Keep at least one persona on."),
        (shared(" \n"), "This needs a prompt."),
        (shared(&over), "A prompt can be 16 KB at most."),
    ] {
        let shown = format!("{:?}", sent(change.clone()));
        assert!(!shown.contains(SECRET), "{shown}");
        let refused = made(&coordinator, change).await.unwrap_err();
        assert_eq!(refused.to_string(), why);
        assert!(!format!("{refused:?}").contains(SECRET));
    }
    assert_eq!(held(&coordinator), before);
}

mod built_in_review {
    use super::*;

    fn switched(on: bool) -> ReviewGateChange {
        ReviewGateChange {
            built_in: Some(on),
            ..ReviewGateChange::default()
        }
    }

    fn two_machines() -> SharedSettings {
        let mut start = base();
        start.machines = vec![
            listed_machine(A, "100.64.0.1"),
            listed_machine(B, "100.64.0.2"),
        ];
        start
    }

    #[tokio::test]
    async fn it_turns_on_once_every_listed_machine_speaks_the_constant() {
        let (_dir, coordinator) = acting(two_machines(), Some(BUILT_IN_REVIEW_SINCE));
        made(&coordinator, switched(true)).await.unwrap();
        assert!(held(&coordinator).review_gate.built_in);
        made(&coordinator, switched(false)).await.unwrap();
        assert!(held(&coordinator).review_gate.is_default());
    }

    #[tokio::test]
    async fn it_stays_off_while_a_listed_machine_is_below_the_constant() {
        let name = two_machines().machine_name(id(B));
        let (_dir, coordinator) = acting(two_machines(), Some(BUILT_IN_REVIEW_SINCE - 1));
        let refused = made(&coordinator, switched(true)).await.unwrap_err();
        assert_eq!(
            refused.to_string(),
            format!(
                "{name} runs an older Foundry, which cannot run the built-in review. Update it, \
                 or remove it from the fleet, then try again."
            )
        );
        assert!(!held(&coordinator).review_gate.built_in);
        made(&coordinator, turn(&["security"], false))
            .await
            .unwrap();
        made(&coordinator, switched(false)).await.unwrap();
    }

    #[test]
    fn while_it_is_on_a_machine_below_the_constant_cannot_join() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        let listing = |on, protocol| {
            let mut settings = base();
            settings.review_gate.built_in = on;
            codex_listing_refusal(&store, &settings, "studio-mac", protocol).unwrap()
        };
        let older = "studio-mac runs an older Foundry. Update it, then add it again.";
        assert_eq!(
            listing(true, Some(BUILT_IN_REVIEW_SINCE - 1)).as_deref(),
            Some(older)
        );
        assert_eq!(listing(true, None).as_deref(), Some(older));
        assert_eq!(listing(true, Some(BUILT_IN_REVIEW_SINCE)), None);
        assert_eq!(listing(false, Some(BUILT_IN_REVIEW_SINCE - 1)), None);
    }
}
