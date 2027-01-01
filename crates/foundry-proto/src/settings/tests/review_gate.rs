use super::*;
use crate::messages::REVIEW_PERSONAS_SINCE;

fn edited() -> ReviewGateSettings {
    let off = PersonaEdit {
        on: Some(false),
        prompt: None,
    };
    let reworded = PersonaEdit {
        on: None,
        prompt: Some(PromptText("Look for keys.".into())),
    };
    ReviewGateSettings {
        built_in: false,
        personas: [
            ("from-a-later-build".into(), off),
            ("security".into(), reworded),
        ]
        .into(),
        shared: Some(PromptText("Our rules.".into())),
        checker: None,
    }
}

pub(super) fn hold(settings: &mut SharedSettings) {
    let by = settings.machines[0].id;
    let key = SettingKey::ReviewGate;
    settings.review_gate = edited();
    for stamped in [
        StampKey::Setting(key.clone()),
        StampKey::Overwritten(key.clone()),
    ] {
        settings.stamps.insert(stamped, Stamp { seq: 94, by });
    }
    settings.overwritten.insert(
        key,
        Overwritten {
            kept: Some(SettingValue::ReviewGate(edited())),
            lost: None,
            lost_stamp: Stamp { seq: 1, by },
        },
    );
    *settings.review_gate_seen = [(by, 94)].into();
}

#[test]
fn the_family_is_sent_in_the_shape_the_spec_gives_and_reads_back() {
    let json = serde_json::to_value(edited()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "personas": {
                "from-a-later-build": { "on": false },
                "security": { "prompt": "Look for keys." },
            },
            "shared": "Our rules.",
        })
    );
    assert_eq!(
        serde_json::from_value::<ReviewGateSettings>(json).unwrap(),
        edited()
    );
    let on = ReviewGateSettings {
        built_in: true,
        checker: Some(PromptText("Check.".into())),
        ..ReviewGateSettings::default()
    };
    assert_eq!(
        serde_json::to_value(on).unwrap(),
        serde_json::json!({ "built_in": true, "checker": "Check." })
    );
}

#[test]
fn a_copy_written_before_the_change_reads_as_the_defaults() {
    let json = serde_json::to_value(settings()).unwrap();
    assert!(json.get("review_gate").is_none());
    assert!(json.get("review_gate_seen").is_none());
    let back: SharedSettings = serde_json::from_value(json).unwrap();
    assert!(back.review_gate.is_default());
}

#[test]
fn a_machine_below_the_constant_is_sent_none_of_it() {
    let mut held = settings();
    hold(&mut held);
    assert_eq!(held.for_protocol(REVIEW_PERSONAS_SINCE), held);
    let older = held.for_protocol(REVIEW_PERSONAS_SINCE - 1);
    assert!(older.review_gate.is_default());
    assert!(
        !serde_json::to_string(&older)
            .unwrap()
            .contains("review_gate")
    );
}

#[test]
fn the_key_and_the_edit_read_back_and_name_the_constant() {
    let key = SettingKey::ReviewGate;
    assert_eq!(key.to_string(), "review_gate");
    assert_eq!(key.to_string().parse(), Ok(key.clone()));
    assert_eq!(key.since(), REVIEW_PERSONAS_SINCE);
    let change = ReviewGateChange {
        built_in: Some(false),
        personas: [(
            "security".into(),
            PersonaChange {
                on: Some(true),
                prompt: Some(PromptChange::Default),
            },
        )]
        .into(),
        shared: Some(PromptChange::Text(PromptText("Our rules.".into()))),
        checker: None,
    };
    let edit = Edit::SetReviewGate {
        change,
        settings: ReviewGateSettings::default(),
    };
    assert_eq!(edit.key(), StampKey::Setting(key));
    assert_round_trip(&edit);
}

#[test]
fn the_debug_form_gives_a_prompts_size_and_never_its_text() {
    let shown = format!("{:?}", edited());
    assert!(shown.contains("PromptText(14 bytes)"), "{shown}");
    assert!(!shown.contains("keys"), "{shown}");
    assert!(!shown.contains("Our rules"), "{shown}");
}
