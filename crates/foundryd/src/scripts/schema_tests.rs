use std::path::PathBuf;

use foundry_proto::script::{
    ABOUT_MAX, ACTIONS_MAX, HELP_MAX, LABEL_MAX, MINUTES_MAX, OPTION_MAX, OPTIONS_MAX,
    SETTINGS_MAX, ScriptManifest, TEXT_MAX, VERSION_MAX,
};
use jsonschema::Validator;
use schemars::JsonSchema;
use schemars::generate::{Contract, SchemaSettings};
use serde_json::{Value, json};

use super::answer::{Answer, BADGE_MAX, FACT_NAME_MAX, FACT_VALUE_MAX, FACTS_MAX, MESSAGE_MAX};
use super::input::{Input, Press, PressedRun, Settings};
use super::manifest::tests::example;
use super::{manifest, new, sample};
use crate::public_event::PublicEvent;

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundryd script_schemas";
const MANIFEST: &str = "script-manifest.schema.json";
const INPUT: &str = "script-input.schema.json";
const ANSWER: &str = "script-answer.schema.json";

fn schema<T: JsonSchema>(contract: Contract, title: &str) -> Value {
    let mut settings = SchemaSettings::draft2020_12();
    settings.contract = contract;
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    schema.insert("title".into(), title.into());
    schema.to_value()
}

fn manifest_schema() -> Value {
    let mut schema = schema::<ScriptManifest>(Contract::Deserialize, "The plugin.json of a script");
    schema["properties"]["events"]["items"]["enum"] =
        json!(PublicEvent::ALL.map(PublicEvent::name));
    schema
}

fn built() -> [(&'static str, Value); 3] {
    [
        (MANIFEST, manifest_schema()),
        (
            INPUT,
            schema::<Input>(
                Contract::Serialize,
                "What a script reads on its standard input",
            ),
        ),
        (
            ANSWER,
            schema::<Answer>(
                Contract::Serialize,
                "What a script prints on its standard output",
            ),
        ),
    ]
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/guide/contracts")
        .join(name)
}

fn compare(name: &str, expected: &str, file: Option<&str>) -> Result<(), String> {
    match file {
        Some(file) if file == expected => Ok(()),
        Some(_) => Err(format!(
            "docs/guide/contracts/{name} is out of date with the Rust types; regenerate it with: {REGENERATE}"
        )),
        None => Err(format!(
            "docs/guide/contracts/{name} is missing; write it with: {REGENERATE}"
        )),
    }
}

fn committed(name: &str) -> Validator {
    let text = std::fs::read_to_string(path(name)).unwrap_or_else(|_| panic!("{name} is missing"));
    let schema: Value = serde_json::from_str(&text).unwrap();
    jsonschema::meta::validate(&schema).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

fn passes(schema: &Validator, value: &Value) {
    let broken: Vec<String> = schema
        .iter_errors(value)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect();
    assert!(broken.is_empty(), "{value}\n{broken:#?}");
}

fn with(mut value: Value, pointer: &str, to: Value) -> Value {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    match value.pointer_mut(parent).unwrap() {
        Value::Array(items) => items[key.parse::<usize>().unwrap()] = to,
        object => object[key] = to,
    }
    value
}

fn without(mut value: Value, key: &str) -> Value {
    value.as_object_mut().unwrap().remove(key).unwrap();
    value
}

mod script_schemas {
    use super::*;

    #[test]
    fn the_committed_schemas_are_what_the_rust_types_make() {
        let bless = std::env::var_os("FOUNDRY_BLESS").is_some_and(|value| value == "1");
        for (name, schema) in built() {
            let expected = format!("{}\n", serde_json::to_string_pretty(&schema).unwrap());
            let path = path(name);
            if bless {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &expected).unwrap();
                continue;
            }
            let file = std::fs::read_to_string(&path).ok();
            if let Err(refusal) = compare(name, &expected, file.as_deref()) {
                panic!("{refusal}");
            }
        }
    }

    #[test]
    fn a_stale_or_missing_schema_fails_the_check() {
        assert_eq!(compare(ANSWER, "{}\n", Some("{}\n")), Ok(()));
        for file in [Some("{ }\n"), None] {
            let refusal = compare(ANSWER, "{}\n", file).unwrap_err();
            assert!(refusal.contains(ANSWER), "{refusal}");
            assert!(refusal.contains(REGENERATE), "{refusal}");
        }
    }

    #[test]
    fn the_manifest_that_plugin_new_writes_and_the_specs_example_pass() {
        let schema = committed(MANIFEST);
        passes(
            &schema,
            &serde_json::from_str(&new::manifest("my-badge")).unwrap(),
        );
        passes(&schema, &example());
    }

    #[test]
    fn an_empty_text_default_and_an_empty_argument_pass_both() {
        let schema = committed(MANIFEST);
        for (at, to) in [
            (
                "/settings/0",
                json!({ "id": "note", "label": "Note", "type": "text", "default": "" }),
            ),
            ("/run", json!(["./main", ""])),
            ("/name", json!("council-2")),
        ] {
            let value = with(example(), at, to);
            passes(&schema, &value);
            manifest::parse(value.to_string().as_bytes()).unwrap();
        }
    }

    #[test]
    fn a_manifest_the_schema_refuses_is_one_foundry_refuses() {
        let schema = committed(MANIFEST);
        let long = |most: usize| json!("é".repeat(most + 1));
        let action = json!({ "id": "again", "label": "Again" });
        let mut wrong = vec![
            ("/kind", json!("check")),
            ("/contract", json!(2)),
            ("/name", json!("Preview")),
            ("/name", json!("council")),
            ("/name", json!("review-gate")),
            ("/version", json!("v".repeat(VERSION_MAX + 1))),
            ("/version", json!("0 1")),
            ("/about", long(ABOUT_MAX)),
            ("/about", json!("two\nlines")),
            ("/run", json!([])),
            ("/run", json!([""])),
            ("/run", json!(["a\0b"])),
            ("/run", json!(["./main", "a\0b"])),
            ("/minutes", json!(0)),
            ("/minutes", json!(MINUTES_MAX + 1)),
            ("/events", json!(["build.finished"])),
            ("/events", json!(["run.stuck", "run.stuck"])),
            ("/actions/0/id", json!("a b")),
            ("/actions/0/label", json!("")),
            ("/link/url", json!("ftp://example.com")),
            ("/link/url", json!("https://")),
            ("/settings/0/id", json!("a-b")),
            ("/settings/0/label", long(LABEL_MAX)),
            ("/settings/0/help", long(HELP_MAX)),
            ("/settings/0/type", json!("slider")),
            ("/settings/0/options", json!(["Small"])),
            ("/settings/0/options", json!(["Small", "Small"])),
            (
                "/settings/0/options",
                json!(["Small", "é".repeat(OPTION_MAX + 1)]),
            ),
            ("/settings/0/default", json!(1)),
            ("/settings/1/default", json!(1.5)),
            ("/secrets", json!(["1KEY"])),
        ];
        wrong.push(("/actions", json!(vec![action; ACTIONS_MAX + 1])));
        wrong.push(("/settings", {
            let setting = json!({ "id": "on", "label": "On", "type": "switch", "default": true });
            json!(vec![setting; SETTINGS_MAX + 1])
        }));
        wrong.push(("/settings/0/options", {
            let options = (0..=OPTIONS_MAX).map(|at| at.to_string());
            options.collect()
        }));
        wrong.push((
            "/settings/0",
            json!({ "id": "note", "label": "Note", "type": "text", "default": "x".repeat(TEXT_MAX + 1) }),
        ));
        wrong.push((
            "/settings/0",
            json!({ "id": "note", "label": "Note", "type": "text", "default": "line one\nline two" }),
        ));
        let missing = ["kind", "contract", "name", "version", "run"]
            .map(|field| without(example(), field))
            .into_iter();
        for value in wrong
            .into_iter()
            .map(|(at, to)| with(example(), at, to))
            .chain(missing)
        {
            assert!(!schema.is_valid(&value), "the schema passes {value}");
            let read = manifest::parse(value.to_string().as_bytes());
            assert!(read.is_err(), "Foundry reads {value}");
        }
    }

    #[test]
    fn what_plugin_try_sends_passes_for_each_event_and_for_an_action() {
        let schema = committed(INPUT);
        let manifest = manifest::parse(example().to_string().as_bytes()).unwrap();
        for event in PublicEvent::ALL {
            let input = sample::event(&manifest, event, &Settings::new());
            passes(&schema, &serde_json::to_value(input).unwrap());
        }
        let press = sample::press(&manifest, "rebuild", &Settings::new());
        passes(&schema, &serde_json::to_value(press).unwrap());
        let bare = Input::Press {
            contract: 1,
            action: Press {
                id: "rebuild".into(),
                press: "press-1".into(),
            },
            run: PressedRun {
                id: "run-1".into(),
                project: "shop".into(),
                repo: "acme/shop".into(),
                issue: "57".into(),
                pull_request: None,
                head: None,
                link: "https://foundry.example/runs/run-1".into(),
            },
            settings: Settings::new(),
        };
        passes(&schema, &serde_json::to_value(bare).unwrap());
    }

    #[test]
    fn an_input_foundry_never_sends_does_not_pass() {
        let schema = committed(INPUT);
        let manifest = manifest::parse(example().to_string().as_bytes()).unwrap();
        let event = sample::event(&manifest, PublicEvent::RunStuck, &Settings::new());
        let event = serde_json::to_value(event).unwrap();
        for (at, to) in [
            ("/contract", json!(2)),
            ("/event/contract", json!(2)),
            ("/event/event", json!("build.finished")),
            ("/event/head", Value::Null),
            ("/event/pull_request", Value::Null),
            ("/event/code", Value::Null),
            ("/settings/size", Value::Null),
        ] {
            let value = with(event.clone(), at, to);
            assert!(!schema.is_valid(&value), "the schema passes {value}");
        }
        assert!(!schema.is_valid(&without(event, "settings")));
    }

    #[test]
    fn the_answer_schema_and_foundry_agree() {
        let schema = committed(ANSWER);
        let fact = json!({ "name": "Preview", "value": "" });
        let badge = |text: String| json!({ "badge": { "text": text, "tone": "good" } });
        for good in [
            json!({}),
            json!({ "badge": null }),
            json!({ "facts": [] }),
            json!({ "message": "", "later": 1 }),
            badge("é".repeat(BADGE_MAX)),
            json!({ "facts": vec![fact.clone(); FACTS_MAX] }),
            json!({ "facts": [{ "name": "a", "value": "b", "link": "https://example.com/x" }] }),
        ] {
            passes(&schema, &good);
            Answer::read(good.to_string().as_bytes()).unwrap();
        }
        for wrong in [
            json!([]),
            badge("é".repeat(BADGE_MAX + 1)),
            badge(String::new()),
            badge("two\nlines".into()),
            json!({ "badge": { "text": "a", "tone": "loud" } }),
            json!({ "badge": { "text": "a" } }),
            json!({ "facts": null }),
            json!({ "facts": vec![fact; FACTS_MAX + 1] }),
            json!({ "facts": [{ "name": "é".repeat(FACT_NAME_MAX + 1), "value": "" }] }),
            json!({ "facts": [{ "name": "a", "value": "é".repeat(FACT_VALUE_MAX + 1) }] }),
            json!({ "facts": [{ "name": "a", "value": "b", "link": "javascript:x" }] }),
            json!({ "message": null }),
            json!({ "message": "é".repeat(MESSAGE_MAX + 1) }),
        ] {
            assert!(!schema.is_valid(&wrong), "the schema passes {wrong}");
            assert!(
                Answer::read(wrong.to_string().as_bytes()).is_err(),
                "Foundry reads {wrong}"
            );
        }
    }
}
