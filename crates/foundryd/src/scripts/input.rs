use std::collections::BTreeMap;

use foundry_proto::script::{ScriptControl, ScriptManifest};
use serde::Serialize;
use serde_json::Value;

use crate::public_event::Payload;

pub(crate) type Settings = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(untagged)]
pub(crate) enum Input {
    Event {
        #[cfg_attr(test, schemars(extend("const" = foundry_proto::script::SCRIPT_CONTRACT)))]
        contract: u32,
        event: Payload,
        #[cfg_attr(test, schemars(with = "BTreeMap<String, SettingValue>"))]
        settings: Settings,
    },
    Press {
        #[cfg_attr(test, schemars(extend("const" = foundry_proto::script::SCRIPT_CONTRACT)))]
        contract: u32,
        action: Press,
        run: PressedRun,
        #[cfg_attr(test, schemars(with = "BTreeMap<String, SettingValue>"))]
        settings: Settings,
    },
}

impl Input {
    pub(crate) fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("an input is JSON")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(crate) struct Press {
    pub(crate) id: String,
    pub(crate) press: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(crate) struct PressedRun {
    pub(crate) id: String,
    pub(crate) project: String,
    pub(crate) repo: String,
    pub(crate) issue: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "String"))]
    pub(crate) pull_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "String"))]
    pub(crate) head: Option<String>,
    pub(crate) link: String,
}

#[cfg(test)]
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum SettingValue {
    Switch(bool),
    Number(i64),
    Text(String),
}

pub(crate) fn settings(manifest: &ScriptManifest, set: &Settings) -> Settings {
    manifest
        .settings
        .iter()
        .map(|setting| {
            let value = set
                .get(&setting.id)
                .cloned()
                .unwrap_or_else(|| default_of(&setting.control));
            (setting.id.clone(), value)
        })
        .collect()
}

pub(crate) fn default_of(control: &ScriptControl) -> Value {
    match control {
        ScriptControl::Switch { default } => Value::from(*default),
        ScriptControl::Choice { default, .. } | ScriptControl::Text { default } => {
            Value::from(default.clone())
        }
        ScriptControl::Number { default, .. } => Value::from(*default),
        ScriptControl::Unknown => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::script::SCRIPT_CONTRACT;
    use serde_json::json;

    use super::*;
    use crate::public_event::{CONTRACT, PublicEvent};
    use crate::scripts::manifest;
    use crate::scripts::manifest::tests::example;

    fn payload(some: Option<&str>) -> Payload {
        Payload {
            contract: CONTRACT,
            id: "event-1".into(),
            event: PublicEvent::RunStuck,
            seq: 4,
            at: "2027-01-01T00:00:00Z".into(),
            project: "shop".into(),
            repo: "you/shop".into(),
            issue: "ISS-123".into(),
            run: "run-1".into(),
            head: some.map(str::to_owned),
            pull_request: some.map(str::to_owned),
            code: some.map(str::to_owned),
            link: "https://foundry.example/runs/run-1".into(),
        }
    }

    fn pressed(some: Option<&str>) -> Input {
        Input::Press {
            contract: SCRIPT_CONTRACT,
            action: Press {
                id: "rebuild".into(),
                press: "press-1".into(),
            },
            run: PressedRun {
                id: "run-1".into(),
                project: "shop".into(),
                repo: "you/shop".into(),
                issue: "ISS-123".into(),
                pull_request: some.map(str::to_owned),
                head: some.map(str::to_owned),
                link: "https://foundry.example/runs/run-1".into(),
            },
            settings: Settings::new(),
        }
    }

    #[test]
    fn an_event_is_its_payload_and_what_there_is_none_of_is_left_out() {
        let event = |some| {
            serde_json::to_value(Input::Event {
                contract: SCRIPT_CONTRACT,
                event: payload(some),
                settings: Settings::from([("days".to_owned(), json!(7))]),
            })
            .unwrap()
        };
        let bare = json!({
            "contract": 1,
            "event": {
                "contract": 1, "id": "event-1", "event": "run.stuck", "seq": 4,
                "at": "2027-01-01T00:00:00Z", "project": "shop", "repo": "you/shop",
                "issue": "ISS-123", "run": "run-1",
                "link": "https://foundry.example/runs/run-1"
            },
            "settings": { "days": 7 }
        });
        assert_eq!(event(None), bare);
        let mut full = bare;
        for name in ["head", "pull_request", "code"] {
            full["event"][name] = json!("x");
        }
        assert_eq!(event(Some("x")), full);
    }

    #[test]
    fn a_press_names_its_action_and_its_run_and_what_there_is_none_of_is_left_out() {
        let bare = json!({
            "contract": 1,
            "action": { "id": "rebuild", "press": "press-1" },
            "run": {
                "id": "run-1", "project": "shop", "repo": "you/shop", "issue": "ISS-123",
                "link": "https://foundry.example/runs/run-1"
            },
            "settings": {}
        });
        assert_eq!(serde_json::to_value(pressed(None)).unwrap(), bare);
        let mut full = bare;
        for name in ["head", "pull_request"] {
            full["run"][name] = json!("x");
        }
        assert_eq!(serde_json::to_value(pressed(Some("x"))).unwrap(), full);
    }

    #[test]
    fn every_setting_of_the_manifest_is_there_with_its_value_or_its_default() {
        let mut value = example();
        value["settings"] = json!([
            { "id": "on", "label": "On", "type": "switch", "default": true },
            { "id": "size", "label": "Size", "type": "choice",
              "options": ["Small", "Full"], "default": "Small" },
            { "id": "days", "label": "Days", "type": "number", "min": 1, "max": 30,
              "default": 7 },
            { "id": "note", "label": "Note", "type": "text", "default": "hello" }
        ]);
        let manifest = manifest::parse(value.to_string().as_bytes()).unwrap();
        let as_json = |set: &Settings| serde_json::to_value(settings(&manifest, set)).unwrap();
        assert_eq!(
            as_json(&Settings::new()),
            json!({ "on": true, "size": "Small", "days": 7, "note": "hello" })
        );
        let set = Settings::from([
            ("days".to_owned(), json!(3)),
            ("gone".to_owned(), json!("from an older version")),
        ]);
        assert_eq!(
            as_json(&set),
            json!({ "on": true, "size": "Small", "days": 3, "note": "hello" })
        );
    }
}
