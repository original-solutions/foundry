use foundry_proto::script::{ScriptAction, ScriptControl, ScriptLink, ScriptSetting};
use serde_json::{Value, json};

use super::*;
use crate::public_event::PublicEvent;

pub(crate) fn example() -> Value {
    json!({
        "kind": "script",
        "contract": 1,
        "name": "preview-link",
        "version": "0.1.0",
        "about": "Shows where a pull request can be tried.",
        "run": ["./main.py"],
        "minutes": 2,
        "events": ["build.pull_request"],
        "actions": [
            { "id": "rebuild", "label": "Rebuild preview", "confirm": "Build the preview again?" }
        ],
        "link": { "label": "Previews", "url": "https://previews.example.com" },
        "settings": [
            { "id": "size", "label": "Preview size", "help": "How much of the app is built.",
              "type": "choice", "options": ["Small", "Full"], "default": "Small",
              "per_project": true },
            { "id": "days", "label": "Days to keep a preview", "type": "number",
              "min": 1, "max": 30, "unit": "days", "default": 7 }
        ],
        "secrets": ["PREVIEW_KEY"]
    })
}

fn read(value: &Value) -> Result<ScriptManifest, String> {
    parse(value.to_string().as_bytes())
}

fn with(field: &str, value: Value) -> Result<ScriptManifest, String> {
    let mut manifest = example();
    manifest[field] = value;
    read(&manifest)
}

fn setting(value: Value) -> Result<ScriptManifest, String> {
    let mut setting = json!({ "id": "one", "label": "One" });
    for (name, value) in value.as_object().unwrap() {
        setting[name] = value.clone();
    }
    with("settings", json!([setting]))
}

#[track_caller]
fn refused(read: Result<ScriptManifest, String>, field: &str) {
    let refused = read.unwrap_err();
    assert!(
        refused.starts_with(&format!("plugin.json: {field}: must be ")),
        "{refused}"
    );
}

#[track_caller]
fn missing(read: Result<ScriptManifest, String>, field: &str) {
    let refused = read.unwrap_err();
    assert!(
        refused.starts_with(&format!("plugin.json: {field}: is missing; it must be ")),
        "{refused}"
    );
}

#[test]
fn the_specs_example_is_read_whole() {
    assert_eq!(
        read(&example()).unwrap(),
        ScriptManifest {
            kind: "script".into(),
            contract: 1,
            name: "preview-link".into(),
            version: "0.1.0".into(),
            about: Some("Shows where a pull request can be tried.".into()),
            run: vec!["./main.py".into()],
            minutes: 2,
            events: vec!["build.pull_request".into()],
            actions: vec![ScriptAction {
                id: "rebuild".into(),
                label: "Rebuild preview".into(),
                confirm: Some("Build the preview again?".into()),
            }],
            link: Some(ScriptLink {
                label: "Previews".into(),
                url: "https://previews.example.com".into(),
            }),
            settings: vec![
                ScriptSetting {
                    id: "size".into(),
                    label: "Preview size".into(),
                    help: Some("How much of the app is built.".into()),
                    section: None,
                    per_project: true,
                    control: ScriptControl::Choice {
                        options: vec!["Small".into(), "Full".into()],
                        default: "Small".into(),
                    },
                },
                ScriptSetting {
                    id: "days".into(),
                    label: "Days to keep a preview".into(),
                    help: None,
                    section: None,
                    per_project: false,
                    control: ScriptControl::Number {
                        min: 1,
                        max: 30,
                        unit: Some("days".into()),
                        default: 7,
                    },
                },
            ],
            secrets: vec!["PREVIEW_KEY".into()],
        }
    );
}

#[test]
fn only_the_kind_the_contract_the_name_the_version_and_the_command_are_required() {
    let least = json!({
        "kind": "script", "contract": 1, "name": "least", "version": "1", "run": ["./main"]
    });
    let manifest = read(&least).unwrap();
    assert_eq!(manifest.minutes, 1);
    assert_eq!((manifest.about, manifest.link), (None, None));
    assert!(manifest.events.is_empty() && manifest.actions.is_empty());
    assert!(manifest.settings.is_empty() && manifest.secrets.is_empty());
    for field in ["kind", "contract", "name", "version", "run"] {
        let mut without = least.clone();
        without.as_object_mut().unwrap().remove(field);
        missing(read(&without), field);
    }
}

#[test]
fn a_field_this_version_does_not_know_is_passed_over() {
    let mut manifest = example();
    manifest["colour"] = json!("red");
    manifest["settings"][0]["shape"] = json!("round");
    manifest["actions"][0]["icon"] = json!("star");
    assert_eq!(read(&manifest).unwrap(), read(&example()).unwrap());
}

#[test]
fn a_file_that_is_not_one_json_object_is_refused() {
    for text in ["", "[]", "{", "\"script\""] {
        let refused = parse(text.as_bytes()).unwrap_err();
        assert!(
            refused.starts_with("plugin.json: must be one JSON object: "),
            "{refused}"
        );
    }
}

#[test]
fn a_file_over_32_kb_is_refused_and_one_of_32_kb_is_read() {
    let text = example().to_string();
    let padded = |length: usize| text.clone() + &" ".repeat(length - text.len());
    parse(padded(32 * 1024).as_bytes()).unwrap();
    assert_eq!(
        parse(padded(32 * 1024 + 1).as_bytes()).unwrap_err(),
        "plugin.json: must be at most 32 KB"
    );
}

#[test]
fn a_kind_that_is_not_script_is_refused() {
    refused(with("kind", json!("check")), "kind");
    refused(with("kind", json!(null)), "kind");
}

#[test]
fn a_contract_other_than_1_is_refused() {
    refused(with("contract", json!(2)), "contract");
    refused(with("contract", json!("1")), "contract");
}

#[test]
fn a_name_a_check_could_not_have_is_refused() {
    let long = "a".repeat(41);
    for name in [
        "",
        "Preview",
        "a b",
        "-a",
        "../a",
        "council",
        "review-gate",
        &long,
    ] {
        refused(with("name", json!(name)), "name");
    }
    refused(with("name", json!(7)), "name");
}

#[test]
fn a_version_that_is_not_one_short_word_is_refused() {
    let long = "1".repeat(65);
    for version in ["", "1 2", "1\n", &long] {
        refused(with("version", json!(version)), "version");
    }
    refused(with("version", json!(1)), "version");
}

#[test]
fn a_run_with_no_command_is_refused() {
    for run in [
        json!("./main"),
        json!([]),
        json!([""]),
        json!(["a", 1]),
        json!(["a\u{0}"]),
    ] {
        refused(with("run", run), "run");
    }
}

#[test]
fn minutes_outside_1_to_30_are_refused() {
    for minutes in [json!(0), json!(31), json!(1.5), json!("2"), json!(null)] {
        refused(with("minutes", minutes), "minutes");
    }
    assert_eq!(with("minutes", json!(30)).unwrap().minutes, 30);
}

#[test]
fn an_about_that_is_not_one_line_of_120_characters_is_refused() {
    for about in [json!(""), json!("a\nb"), json!("é".repeat(121)), json!(1)] {
        refused(with("about", about), "about");
    }
    with("about", json!("é".repeat(120))).unwrap();
}

#[test]
fn an_event_that_is_not_one_of_the_twelve_is_refused() {
    for events in [
        json!(["build.done"]),
        json!("run.claimed"),
        json!([1]),
        json!(["run.claimed", "run.claimed"]),
    ] {
        refused(with("events", events), "events");
    }
    let all: Vec<&str> = PublicEvent::ALL.iter().map(|event| event.name()).collect();
    assert_eq!(with("events", json!(all)).unwrap().events, all);
}

#[test]
fn more_than_5_actions_are_refused() {
    let actions = |count: usize| {
        let each = |at: usize| json!({ "id": format!("a{at}"), "label": "Go" });
        Value::from((0..count).map(each).collect::<Vec<_>>())
    };
    assert_eq!(with("actions", actions(5)).unwrap().actions.len(), 5);
    refused(with("actions", actions(6)), "actions");
    refused(with("actions", json!({})), "actions");
}

#[test]
fn an_action_with_a_wrong_field_is_refused_by_name() {
    for (action, field) in [
        (json!({ "id": "a b", "label": "Go" }), "actions[1].id"),
        (json!({ "id": "", "label": "Go" }), "actions[1].id"),
        (json!({ "id": "a", "label": "" }), "actions[1].label"),
        (json!({ "id": "a", "label": "a\nb" }), "actions[1].label"),
        (
            json!({ "id": "a", "label": "Go", "confirm": 1 }),
            "actions[1].confirm",
        ),
        (json!("a"), "actions[1]"),
    ] {
        let first = json!({ "id": "first", "label": "First" });
        refused(with("actions", json!([first, action])), field);
    }
    missing(with("actions", json!([{ "label": "Go" }])), "actions[0].id");
    missing(with("actions", json!([{ "id": "a" }])), "actions[0].label");
}

#[test]
fn a_repeated_id_is_refused() {
    let action = json!({ "id": "a", "label": "Go" });
    refused(
        with("actions", json!([action.clone(), action])),
        "actions[1].id",
    );
    let setting = json!({ "id": "a", "label": "A", "type": "switch", "default": true });
    refused(
        with("settings", json!([setting.clone(), setting])),
        "settings[1].id",
    );
}

#[test]
fn a_link_that_is_not_http_or_https_is_refused() {
    let link = |url: &str| with("link", json!({ "label": "Previews", "url": url }));
    for url in [
        "ftp://a.example",
        "javascript:alert(1)",
        "https://",
        "a.example",
    ] {
        refused(link(url), "link.url");
    }
    link("http://a.example/x").unwrap();
    refused(with("link", json!("https://a.example")), "link");
    missing(with("link", json!({ "label": "Previews" })), "link.url");
    refused(
        with("link", json!({ "label": "", "url": "https://a.example" })),
        "link.label",
    );
}

#[test]
fn more_than_20_settings_are_refused() {
    let settings = |count: usize| {
        let each = |at: usize| json!({ "id": format!("s{at}"), "label": "A", "type": "switch", "default": true });
        Value::from((0..count).map(each).collect::<Vec<_>>())
    };
    assert_eq!(with("settings", settings(20)).unwrap().settings.len(), 20);
    refused(with("settings", settings(21)), "settings");
    refused(with("settings", json!("none")), "settings");
}

#[test]
fn a_setting_with_a_wrong_field_is_refused_by_name() {
    let switch = json!({ "type": "switch", "default": true });
    for (field, wrong) in [
        ("id", json!("a-b")),
        ("id", json!("")),
        ("label", json!("")),
        ("label", json!("é".repeat(41))),
        ("help", json!("é".repeat(121))),
        ("help", json!("a\nb")),
        ("section", json!("")),
        ("section", json!("a\nb")),
        ("per_project", json!("yes")),
        ("type", json!("slider")),
        ("default", json!("true")),
    ] {
        let mut setting = switch.clone();
        setting[field] = wrong;
        refused(self::setting(setting), &format!("settings[0].{field}"));
    }
    setting(json!({
        "type": "switch", "default": false,
        "label": "é".repeat(40), "help": "é".repeat(120), "section": "Where"
    }))
    .unwrap();
    for field in ["id", "label", "type", "default"] {
        let mut without = json!({ "id": "a", "label": "A", "type": "switch", "default": true });
        without.as_object_mut().unwrap().remove(field);
        missing(
            with("settings", json!([without])),
            &format!("settings[0].{field}"),
        );
    }
}

#[test]
fn a_choice_has_2_to_20_options_of_at_most_40_characters_and_its_default_is_one_of_them() {
    let choice = |options: Value, default: &str| {
        setting(json!({ "type": "choice", "options": options, "default": default }))
    };
    let many = |count: usize| (0..count).map(|at| format!("o{at}")).collect::<Vec<_>>();
    choice(json!(many(20)), "o19").unwrap();
    choice(json!(["a", "é".repeat(40)]), "a").unwrap();
    for options in [
        json!(many(1)),
        json!(many(21)),
        json!(["o0", "é".repeat(41)]),
        json!(["o0", ""]),
        json!(["o0", "o0"]),
        json!(["o0", 1]),
        json!("o0"),
    ] {
        refused(choice(options, "o0"), "settings[0].options");
    }
    refused(choice(json!(["a", "b"]), "c"), "settings[0].default");
    missing(
        setting(json!({ "type": "choice", "default": "a" })),
        "settings[0].options",
    );
}

#[test]
fn a_number_is_whole_and_its_default_is_from_min_to_max() {
    let number = |min: Value, max: Value, default: Value| {
        setting(json!({ "type": "number", "min": min, "max": max, "default": default }))
    };
    number(json!(1), json!(30), json!(1)).unwrap();
    number(json!(-5), json!(-5), json!(-5)).unwrap();
    for default in [json!(0), json!(31), json!(1.5), json!("2")] {
        refused(number(json!(1), json!(30), default), "settings[0].default");
    }
    refused(number(json!(1.5), json!(30), json!(2)), "settings[0].min");
    refused(number(json!(3), json!(2), json!(3)), "settings[0].max");
    refused(
        number(json!(1), json!(9_007_199_254_740_992_i64), json!(1)),
        "settings[0].max",
    );
    let least = json!({ "type": "number", "min": 1, "max": 2, "default": 1 });
    for field in ["min", "max"] {
        let mut without = least.clone();
        without.as_object_mut().unwrap().remove(field);
        missing(setting(without), &format!("settings[0].{field}"));
    }
    let mut unit = least;
    unit["unit"] = json!("");
    refused(setting(unit), "settings[0].unit");
}

#[test]
fn a_text_default_is_one_line_of_at_most_500_characters() {
    let text = |default: Value| setting(json!({ "type": "text", "default": default }));
    text(json!("")).unwrap();
    text(json!("é".repeat(500))).unwrap();
    for default in [json!("é".repeat(501)), json!("a\nb"), json!(1)] {
        refused(text(default), "settings[0].default");
    }
}

#[test]
fn a_secret_that_is_not_a_name_or_is_named_twice_is_refused() {
    for secrets in [json!(["A B"]), json!(["1A"]), json!(["A", "A"]), json!("A")] {
        refused(with("secrets", secrets), "secrets");
    }
}
