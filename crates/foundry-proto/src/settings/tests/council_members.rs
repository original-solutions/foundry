use super::council::council_set;
use super::*;
use crate::factory::AgentModel;

fn on_codex(account: Option<&str>) -> CouncilSeat {
    CouncilSeat {
        codex: Some(AgentModel {
            model: "gpt-5.5-codex".into(),
            effort: "high".into(),
        }),
        account: account.map(|account| IdentityKey::new("org", account)),
        ..CouncilSeat::default()
    }
}

fn lens() -> AddedLens {
    AddedLens {
        id: LensId::random(),
        name: "Docs".into(),
        question: "Do the docs match the change?".into(),
    }
}

fn whole() -> CouncilSettings {
    CouncilSettings {
        members: vec![CouncilSeat::default(), on_codex(Some("codex-1"))],
        lenses: vec![lens()],
        gate: CouncilGate::Advises,
        ..council_set()
    }
}

#[test]
fn a_copy_from_before_the_members_reads_its_seats_no_members_and_the_gate_off() {
    for sent in [
        serde_json::json!({ "correctness": { "model": "opus" }, "shipping_risk": { "effort": "high" } }),
        serde_json::json!({ "seats": [{ "lens": "intent", "model": "opus" }] }),
    ] {
        let read: CouncilSettings = serde_json::from_value(sent.clone()).unwrap();
        assert!(read.members.is_empty());
        assert!(read.lenses.is_empty());
        assert_eq!(read.gate, CouncilGate::Off);
        assert!(
            read.seats()
                .iter()
                .all(|entry| entry.seat.account.is_none())
        );
        assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    }
}

#[test]
fn members_lenses_the_gate_and_accounts_read_back_beside_either_shape_of_seats() {
    let whole = whole();
    assert_round_trip(&whole);
    let json = serde_json::to_value(&whole).unwrap();
    assert_eq!(json["gate"], "advises", "{json}");
    assert_eq!(json["members"][0], serde_json::json!({}), "{json}");
    assert_eq!(json["members"][1]["account"], "org/codex-1", "{json}");
    assert_eq!(json["lenses"][0]["name"], "Docs", "{json}");
    assert_eq!(json["correctness"]["model"], "opus", "{json}");

    let listed = whole.with_seats(vec![LensSeat {
        lens: CouncilLens::Intent,
        seat: on_codex(Some("codex-2")),
    }]);
    assert_eq!(listed.members.len(), 2);
    assert_round_trip(&listed);
    assert_eq!(
        listed
            .with(CouncilLens::Correctness, CouncilSeat::default())
            .members
            .len(),
        2
    );
}

#[test]
fn a_council_with_only_members_is_not_the_default() {
    let council = CouncilSettings {
        members: vec![CouncilSeat::default()],
        ..CouncilSettings::default()
    };
    assert!(!council.is_default());
}

#[test]
fn a_seat_names_an_added_lens_by_its_id() {
    let lens = lens();
    let id = lens.id.to_string();
    let council = CouncilSettings {
        lenses: vec![lens.clone()],
        ..CouncilSettings::of(vec![LensSeat {
            lens: CouncilLens::Added(lens.id),
            seat: CouncilSeat::default(),
        }])
    };
    assert_round_trip(&council);
    let json = serde_json::to_value(&council).unwrap();
    assert_eq!(json["seats"][0]["lens"], id, "{json}");
    assert_eq!(json["lenses"][0]["id"], id, "{json}");
}

#[test]
fn a_lens_that_is_neither_built_in_nor_an_id_reads_as_unknown() {
    let read: CouncilLens = serde_json::from_value("speed".into()).unwrap();
    assert_eq!(read, CouncilLens::Unknown);
    for lens in CouncilLens::ALL {
        assert_eq!(serde_json::to_value(lens).unwrap(), lens.as_str());
        assert_round_trip(&lens);
    }
}

#[test]
fn a_gate_a_later_build_added_reads_as_off() {
    let read: CouncilSettings =
        serde_json::from_value(serde_json::json!({ "gate": "later" })).unwrap();
    assert_eq!(read.gate, CouncilGate::Off);
}

#[test]
fn the_edit_says_what_it_keeps_and_one_that_keeps_nothing_writes_no_keeps() {
    let edit = |keeps| Edit::SetCouncil {
        settings: council_set(),
        keeps,
    };
    let json = serde_json::to_value(edit(KeptCouncil::default())).unwrap();
    assert!(json.get("keeps").is_none(), "{json}");
    let keeps = KeptCouncil {
        members: true,
        ..KeptCouncil::default()
    };
    let json = serde_json::to_value(edit(keeps)).unwrap();
    assert_eq!(json["keeps"], serde_json::json!({ "members": true }));
    assert_round_trip(&edit(keeps));
}

#[test]
fn a_projects_gate_is_empty_until_it_has_its_own_and_an_own_off_is_kept() {
    let read: ProjectFactory = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(read.council_gate, None);
    let json = serde_json::to_value(&read).unwrap();
    assert!(json.get("council_gate").is_none(), "{json}");
    let own = ProjectFactory {
        council_gate: Some(CouncilGate::Off),
        ..ProjectFactory::default()
    };
    assert_ne!(own, read);
    assert_eq!(serde_json::to_value(&own).unwrap()["council_gate"], "off");
    assert_round_trip(&own);
}

mod no_account {
    use serde_json::{Value, json};

    use super::*;

    fn named(key: &str) -> Value {
        json!({ "model": "opus", "effort": "high", "account": key })
    }

    #[test]
    fn a_stored_account_is_read_past_and_the_next_write_drops_it() {
        let members = json!([named("org/two"), { "account": "org/three" }]);
        for (stored, written) in [
            (
                json!({ "intent": named("org/one"), "members": members }),
                json!({
                    "intent": { "model": "opus", "effort": "high" },
                    "members": [{ "model": "opus", "effort": "high" }, {}]
                }),
            ),
            (
                json!({ "seats": [
                    { "lens": "intent", "model": "opus", "account": "org/one" },
                    { "lens": "intent", "account": "not a key" }
                ] }),
                json!({ "seats": [{ "lens": "intent", "model": "opus" }, { "lens": "intent" }] }),
            ),
        ] {
            let read: CouncilSettings = serde_json::from_value(stored.clone()).unwrap();
            assert_eq!(serde_json::to_value(&read).unwrap(), written, "{stored}");
        }
    }

    #[test]
    fn a_seat_with_only_a_stored_account_is_empty() {
        let seat: CouncilSeat = serde_json::from_value(json!({ "account": "org/one" })).unwrap();
        assert_eq!(seat, CouncilSeat::default());
    }
}
