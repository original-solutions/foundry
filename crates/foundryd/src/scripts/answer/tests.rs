use serde_json::{Value, json};

use super::*;

fn read(value: &Value) -> Result<Answer, Unread> {
    Answer::read(value.to_string().as_bytes())
}

fn broken(value: &Value) -> Vec<String> {
    match read(value) {
        Err(Unread::Broken(broken)) => broken,
        other => panic!("{value} was read as {other:?}"),
    }
}

#[test]
fn an_empty_output_and_an_empty_object_change_nothing() {
    for output in ["", " \n", "{}"] {
        assert_eq!(Answer::read(output.as_bytes()), Ok(Answer::default()));
    }
}

#[test]
fn a_whole_answer_is_read_and_a_field_nobody_knows_is_passed_over() {
    let answer = read(&json!({
        "badge": { "text": "Preview ready", "tone": "good", "icon": "eye" },
        "facts": [
            { "name": "Preview", "value": "pr-57", "link": "http://preview.example" },
            { "name": "Took", "value": "" }
        ],
        "message": "Built in 40 seconds",
        "sound": "ding"
    }));
    assert_eq!(
        answer,
        Ok(Answer {
            badge: Some(Some(Badge {
                text: "Preview ready".into(),
                tone: Tone::Good,
            })),
            facts: Some(vec![
                Fact {
                    name: "Preview".into(),
                    value: "pr-57".into(),
                    link: Some("http://preview.example".into()),
                },
                Fact {
                    name: "Took".into(),
                    value: String::new(),
                    link: None,
                },
            ]),
            message: Some("Built in 40 seconds".into()),
        })
    );
}

#[test]
fn a_null_badge_and_no_badge_are_told_apart_and_so_are_no_facts_and_facts_left_out() {
    assert_eq!(read(&json!({ "badge": null })).unwrap().badge, Some(None));
    assert_eq!(read(&json!({ "facts": [] })).unwrap().badge, None);
    assert_eq!(
        read(&json!({ "facts": [] })).unwrap().facts,
        Some(Vec::new())
    );
    assert_eq!(read(&json!({ "badge": null })).unwrap().facts, None);
}

#[test]
fn each_tone_is_read() {
    for (name, tone) in [
        ("neutral", Tone::Neutral),
        ("good", Tone::Good),
        ("warn", Tone::Warn),
        ("bad", Tone::Bad),
    ] {
        let answer = read(&json!({ "badge": { "text": "x", "tone": name } })).unwrap();
        assert_eq!(answer.badge.unwrap().unwrap().tone, tone);
        assert_eq!(serde_json::to_value(tone).unwrap(), json!(name));
    }
}

#[test]
fn an_output_that_is_not_one_json_object_is_not_read() {
    for output in [
        &b"ready"[..],
        b"[]",
        b"null",
        b"{} {}",
        b"{\"badge\":",
        b"{\"message\":\"\xff\"}",
    ] {
        assert_eq!(Answer::read(output), Err(Unread::NotAnObject));
    }
}

#[test]
fn a_text_as_long_as_its_limit_is_read_and_is_counted_in_characters() {
    let answer = json!({
        "badge": { "text": "é".repeat(24), "tone": "bad" },
        "facts": vec![json!({ "name": "é".repeat(24), "value": "é".repeat(120) }); 8],
        "message": "é".repeat(200),
    });
    assert_eq!(read(&answer).unwrap().facts.unwrap().len(), 8);
}

#[test]
fn each_field_past_its_limit_is_named() {
    let fact = |key: &str, value: Value| {
        let mut fact = json!({ "name": "Preview", "value": "pr-57" });
        fact[key] = value;
        json!({ "facts": [{ "name": "First", "value": "" }, fact] })
    };
    for (answer, reason) in [
        (
            json!({ "badge": { "text": "x".repeat(25), "tone": "good" } }),
            "badge.text: must be one line of 1 to 24 characters",
        ),
        (
            json!({ "badge": { "text": "", "tone": "good" } }),
            "badge.text: must be one line of 1 to 24 characters",
        ),
        (
            json!({ "badge": { "text": "x", "tone": "green" } }),
            "badge.tone: must be neutral, good, warn or bad",
        ),
        (
            json!({ "badge": { "text": "x" } }),
            "badge.tone: is missing; it must be neutral, good, warn or bad",
        ),
        (
            json!({ "badge": "ready" }),
            "badge: must be an object with a text and a tone, or null",
        ),
        (
            json!({ "facts": vec![json!({ "name": "a", "value": "b" }); 9] }),
            "facts: must be a list of at most 8 facts",
        ),
        (
            json!({ "facts": null }),
            "facts: must be a list of at most 8 facts",
        ),
        (
            json!({ "facts": ["x"] }),
            "facts[0]: must be an object with a name and a value",
        ),
        (
            fact("name", json!("x".repeat(25))),
            "facts[1].name: must be one line of 1 to 24 characters",
        ),
        (
            fact("value", json!("x".repeat(121))),
            "facts[1].value: must be text of at most 120 characters",
        ),
        (
            fact("link", json!("javascript:alert(1)")),
            "facts[1].link: must be an http or https address",
        ),
        (
            json!({ "message": "x".repeat(201) }),
            "message: must be text of at most 200 characters",
        ),
        (
            json!({ "message": null }),
            "message: must be text of at most 200 characters",
        ),
    ] {
        assert_eq!(broken(&answer), [reason]);
    }
}

#[test]
fn every_broken_field_is_named_at_once() {
    let answer = json!({
        "badge": { "text": 1, "tone": 2 },
        "facts": [{ "link": "x" }],
        "message": 3,
    });
    let fields: Vec<String> = broken(&answer)
        .iter()
        .map(|reason| reason.split(':').next().unwrap().to_owned())
        .collect();
    assert_eq!(
        fields,
        [
            "badge.text",
            "badge.tone",
            "facts[0].name",
            "facts[0].value",
            "facts[0].link",
            "message"
        ]
    );
}

#[test]
fn a_secret_is_hidden_in_every_text_of_an_answer() {
    let secret = "unique-answer-mark";
    let answer = read(&json!({
        "badge": { "text": secret, "tone": "good" },
        "facts": [{ "name": secret, "value": secret, "link": format!("https://h/{secret}") }],
        "message": format!("used {secret}"),
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_string(&answer)
            .unwrap()
            .matches(secret)
            .count(),
        5
    );
    let hidden = answer.hidden(&Hider::from_values(&[secret.to_owned()]));
    let text = serde_json::to_string(&hidden).unwrap();
    assert!(!text.contains(secret), "{text}");
    assert!(text.contains("used "), "{text}");
}
