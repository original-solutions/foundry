use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::factory::{CheckSecret, RunId};
use crate::ids::{MachineId, ProjectId};
use crate::units::EpochMs;

pub const SCRIPT_KIND: &str = "script";
pub const SCRIPT_CONTRACT: u32 = 1;
pub const MANIFEST_BYTES_MAX: usize = 32 * 1024;
pub const VERSION_MAX: usize = 64;
pub const MINUTES_MAX: u32 = 30;
pub const ABOUT_MAX: usize = 120;
pub const ACTIONS_MAX: usize = 5;
pub const SETTINGS_MAX: usize = 20;
pub const LABEL_MAX: usize = 40;
pub const HELP_MAX: usize = 120;
pub const OPTIONS_MIN: usize = 2;
pub const OPTIONS_MAX: usize = 20;
pub const OPTION_MAX: usize = 40;
pub const TEXT_MAX: usize = 500;
pub const NUMBER_MAX: i64 = 9_007_199_254_740_991;
pub const NUMBER_MIN: i64 = -NUMBER_MAX;

#[cfg(feature = "schema")]
pub const ONE_LINE: &str = r"^[^\u0000-\u001f\u007f-\u009f]+$";
#[cfg(feature = "schema")]
pub const NO_CONTROL: &str = r"^[^\u0000-\u001f\u007f-\u009f]*$";
#[cfg(feature = "schema")]
pub const NO_NUL: &str = r"^[^\u0000]*$";
#[cfg(feature = "schema")]
pub const WEB_ADDRESS: &str = r"^[Hh][Tt][Tt][Pp][Ss]?://([^\s/?#\u0000-\u001f\u007f-\u009f]*@)?[^\s/?#@:\u0000-\u001f\u007f-\u009f][^\s\u0000-\u001f\u007f-\u009f]*$";

const fn one_minute() -> u32 {
    1
}

fn is_zero(number: &u64) -> bool {
    *number == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ScriptPlace {
    pub generation: u64,
    pub version: u64,
    pub machine: MachineId,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub press: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptRun {
    pub script: String,
    pub run: RunId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answered: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<ScriptDrop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<ScriptEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press: Option<ScriptPress>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptDrop {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event: String,
    pub reason: String,
    pub at: EpochMs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptEntry {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tries: BTreeMap<String, ScriptTries>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<ScriptRunning>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<Placed<ScriptBadge>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<Placed<Vec<ScriptFact>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptTries {
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<EpochMs>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptRunning {
    pub event: String,
    pub at: EpochMs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed<T> {
    pub place: ScriptPlace,
    #[serde(default = "nothing", skip_serializing_if = "Option::is_none")]
    pub shows: Option<T>,
}

const fn nothing<T>() -> Option<T> {
    None
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum ScriptTone {
    Good,
    Warn,
    Bad,
    #[default]
    #[serde(other)]
    Neutral,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ScriptBadge {
    pub text: String,
    #[serde(default)]
    pub tone: ScriptTone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ScriptFact {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptPress {
    pub id: Uuid,
    pub entry: Uuid,
    pub action: String,
    pub place: ScriptPlace,
    pub state: ScriptPressState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptPressState {
    Running,
    Ended,
    Failed,
    #[serde(other)]
    CutOff,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldScript {
    pub digest: String,
    pub manifest: ScriptManifest,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<CheckSecret>>")
    )]
    pub secrets: Vec<CheckSecret>,
}

pub type ScriptValues = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct FleetScript {
    pub digest: String,
    pub manifest: ScriptManifest,
    #[serde(default)]
    pub on: bool,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub added: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, unknown>")
    )]
    pub values: ScriptValues,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, Record<string, unknown>>")
    )]
    pub project_values: BTreeMap<ProjectId, ScriptValues>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ProjectId, ScriptProject>>")
    )]
    pub projects: BTreeMap<ProjectId, ScriptProject>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ScriptProject {
    #[cfg_attr(any(test, feature = "ts"), ts(type = "string"))]
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, number>")
    )]
    pub since: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ScriptCopy {
    pub digest: String,
    pub manifest: ScriptManifest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "do", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum ScriptChange {
    TurnOn {
        #[cfg_attr(any(test, feature = "ts"), ts(type = "string"))]
        id: Uuid,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        at: u64,
        copy: ScriptCopy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        projects: Option<Vec<ProjectId>>,
    },
    TurnOff,
    AddProject {
        project: ProjectId,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "string"))]
        id: Uuid,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        at: u64,
    },
    RemoveProject {
        project: ProjectId,
    },
    SetValues {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        project: Option<ProjectId>,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
        values: ScriptValues,
    },
    UseVersion {
        #[cfg_attr(any(test, feature = "ts"), ts(type = "string"))]
        id: Uuid,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        at: u64,
        copy: ScriptCopy,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptManifest {
    #[cfg_attr(feature = "schema", schemars(extend("const" = SCRIPT_KIND)))]
    pub kind: String,
    #[cfg_attr(feature = "schema", schemars(extend("const" = SCRIPT_CONTRACT)))]
    pub contract: u32,
    #[cfg_attr(
        feature = "schema",
        schemars(
            regex(pattern = r"^[a-z0-9][a-z0-9-]{0,39}$"),
            extend("not" = { "enum": ["review-gate", "council"] })
        )
    )]
    pub name: String,
    #[cfg_attr(
        feature = "schema",
        schemars(length(min = 1, max = VERSION_MAX), regex(pattern = r"^[!-~]+$"))
    )]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "String", length(min = 1, max = ABOUT_MAX), regex(pattern = ONE_LINE))
    )]
    pub about: Option<String>,
    #[cfg_attr(feature = "schema", schemars(
            length(min = 1),
            inner(regex(pattern = NO_NUL)),
            extend("prefixItems" = [{ "type": "string", "minLength": 1, "pattern": NO_NUL }])
        ))]
    pub run: Vec<String>,
    #[serde(default = "one_minute")]
    #[cfg_attr(feature = "schema", schemars(range(min = 1, max = MINUTES_MAX)))]
    pub minutes: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<String>>"))]
    #[cfg_attr(feature = "schema", schemars(extend("uniqueItems" = true)))]
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<ScriptAction>>")
    )]
    #[cfg_attr(feature = "schema", schemars(length(max = ACTIONS_MAX)))]
    pub actions: Vec<ScriptAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    #[cfg_attr(feature = "schema", schemars(with = "ScriptLink"))]
    pub link: Option<ScriptLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<ScriptSetting>>")
    )]
    #[cfg_attr(feature = "schema", schemars(length(max = SETTINGS_MAX)))]
    pub settings: Vec<ScriptSetting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<String>>"))]
    #[cfg_attr(
        feature = "schema",
        schemars(
            extend("uniqueItems" = true),
            inner(regex(pattern = r"^[A-Za-z_][A-Za-z0-9_]{0,63}$"))
        )
    )]
    pub secrets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptAction {
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"^[A-Za-z0-9_-]+$")))]
    pub id: String,
    #[cfg_attr(feature = "schema", schemars(length(min = 1), regex(pattern = ONE_LINE)))]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    #[cfg_attr(feature = "schema", schemars(with = "String", length(min = 1), regex(pattern = ONE_LINE)))]
    pub confirm: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptLink {
    #[cfg_attr(feature = "schema", schemars(length(min = 1), regex(pattern = ONE_LINE)))]
    pub label: String,
    #[cfg_attr(
        feature = "schema",
        schemars(regex(pattern = WEB_ADDRESS))
    )]
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptSetting {
    #[cfg_attr(feature = "schema", schemars(regex(pattern = r"^[A-Za-z0-9_]+$")))]
    pub id: String,
    #[cfg_attr(feature = "schema", schemars(length(min = 1, max = LABEL_MAX), regex(pattern = ONE_LINE)))]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "String", length(min = 1, max = HELP_MAX), regex(pattern = ONE_LINE))
    )]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    #[cfg_attr(feature = "schema", schemars(with = "String", length(min = 1), regex(pattern = ONE_LINE)))]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub per_project: bool,
    #[serde(flatten)]
    pub control: ScriptControl,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScriptControl {
    Switch {
        default: bool,
    },
    Choice {
        #[cfg_attr(
            feature = "schema",
            schemars(
                length(min = OPTIONS_MIN, max = OPTIONS_MAX),
                extend("uniqueItems" = true),
                inner(length(min = 1, max = OPTION_MAX), regex(pattern = ONE_LINE))
            )
        )]
        options: Vec<String>,
        default: String,
    },
    Number {
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        #[cfg_attr(feature = "schema", schemars(range(min = NUMBER_MIN, max = NUMBER_MAX)))]
        min: i64,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        #[cfg_attr(feature = "schema", schemars(range(min = NUMBER_MIN, max = NUMBER_MAX)))]
        max: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        #[cfg_attr(feature = "schema", schemars(with = "String", length(min = 1), regex(pattern = ONE_LINE)))]
        unit: Option<String>,
        #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
        #[cfg_attr(feature = "schema", schemars(range(min = NUMBER_MIN, max = NUMBER_MAX)))]
        default: i64,
    },
    Text {
        #[cfg_attr(feature = "schema", schemars(length(max = TEXT_MAX), regex(pattern = NO_CONTROL)))]
        default: String,
    },
    #[serde(other)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    Unknown,
}
