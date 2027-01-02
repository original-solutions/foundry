use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::factory::{
    AgentModel, FactorySettings, Follows, HostKind, HostSettings, IdentityKey, Priority,
    ProjectFactory, ProjectHost, ProjectQueue, Provider,
};
use crate::hex::Hex;
use crate::ids::{LensId, LessonId, MachineId, ProjectId, ScheduleId, SessionId, SkillId};
use crate::units::{Bytes, EpochMs};

mod director_responses;
mod review_gate;

pub use director_responses::{DirectorResponses, ProjectNeedsInfo};
pub use review_gate::{
    PersonaChange, PersonaEdit, PromptChange, PromptText, ReviewGateChange, ReviewGateSettings,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct SharedSettings {
    pub seq: u64,
    pub machines: Vec<Machine>,
    pub priority: Vec<MachineId>,
    pub projects: Vec<Project>,
    pub limits: BTreeMap<MachineId, Limits>,
    #[serde(default)]
    pub stamps: BTreeMap<StampKey, Stamp>,
    #[serde(default)]
    pub seen: BTreeMap<MachineId, u64>,
    #[serde(default)]
    pub overwritten: BTreeMap<SettingKey, Overwritten>,
    #[serde(default)]
    pub numbered: BTreeMap<EditId, Stamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub factory: Option<FactorySettings>,
    #[serde(default, skip_serializing_if = "Stamp::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Stamp>"))]
    pub pool_stamp: Stamp,
    #[serde(default, skip_serializing_if = "Stamp::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Stamp>"))]
    pub defaults_stamp: Stamp,
    #[serde(default, skip_serializing_if = "Stamp::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Stamp>"))]
    pub defaults_origin: Stamp,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ProjectId, ProjectFactory>>")
    )]
    pub project_factory: BTreeMap<ProjectId, ProjectFactory>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ProjectId, Stamp>>")
    )]
    pub own_stamps: BTreeMap<ProjectId, Stamp>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ProjectId, Stamp>>")
    )]
    pub director_stamps: BTreeMap<ProjectId, Stamp>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub factory_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<HostKind, HostSettings>>")
    )]
    pub host: BTreeMap<HostKind, HostSettings>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ProjectId, ProjectHost>>")
    )]
    pub project_host: BTreeMap<ProjectId, ProjectHost>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub host_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ScheduleId, Schedule>>")
    )]
    pub schedules: BTreeMap<ScheduleId, Schedule>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub schedule_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<SkillId, Skill>>")
    )]
    pub skills: BTreeMap<SkillId, Skill>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub skill_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<LessonId, Lesson>>")
    )]
    pub lessons: BTreeMap<LessonId, Lesson>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub lesson_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "AccountSettings::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<AccountSettings>")
    )]
    pub accounts: AccountSettings,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub account_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "DirectorSettings::is_default")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<DirectorSettings>")
    )]
    pub director: DirectorSettings,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub director_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "numbered_learnings"
    )]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<ProjectId, BTreeMap<u64, Learning>>>")
    )]
    pub learnings: BTreeMap<ProjectId, BTreeMap<u64, Learning>>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub learning_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeSet<MachineId>>")
    )]
    pub paused: BTreeSet<MachineId>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub pause_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "CouncilSettings::is_default")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<CouncilSettings>")
    )]
    pub council: CouncilSettings,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub council_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub away: Option<AwaySettings>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub away_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub codex_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub queue_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeSet<String>>")
    )]
    pub dismissed: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub dismissed_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub fleet_limits: Option<Limits>,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub fleet_limits_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "ReviewGateSettings::is_default")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<ReviewGateSettings>")
    )]
    pub review_gate: ReviewGateSettings,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub review_gate_seen: Box<BTreeMap<MachineId, u64>>,
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub detailed_sessions: bool,
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>")
    )]
    pub detailed_sessions_seen: Box<BTreeMap<MachineId, u64>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NeedsInfoMode {
    Draft,
    #[default]
    #[serde(other)]
    Off,
}

impl NeedsInfoMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Draft => "draft",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StuckRetryMode {
    Draft,
    Send,
    #[default]
    #[serde(other)]
    Off,
}

impl StuckRetryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Draft => "draft",
            Self::Send => "send",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DisputedFindingMode {
    Rule,
    #[default]
    #[serde(other)]
    Off,
}

impl DisputedFindingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Rule => "rule",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(into = "u8")]
pub struct AnswersPerIssue(u8);

impl AnswersPerIssue {
    pub const FIRST: u8 = 1;
    pub const LAST: u8 = 5;

    pub const fn new(value: u8) -> Option<Self> {
        if value >= Self::FIRST && value <= Self::LAST {
            Some(Self(value))
        } else {
            None
        }
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    fn within(value: i64) -> Self {
        Self(value.clamp(Self::FIRST.into(), Self::LAST.into()) as u8)
    }
}

impl Default for AnswersPerIssue {
    fn default() -> Self {
        Self(Self::FIRST)
    }
}

fn whole_number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Read {
        Count(i64),
        Large(u64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Read::deserialize(deserializer)? {
        Read::Count(count) => Some(count),
        Read::Large(count) => Some(i64::try_from(count).unwrap_or(i64::MAX)),
        Read::Other(_) => None,
    })
}

impl<'de> Deserialize<'de> for AnswersPerIssue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(whole_number(deserializer)?.map_or_else(Self::default, Self::within))
    }
}

impl From<AnswersPerIssue> for u8 {
    fn from(value: AnswersPerIssue) -> u8 {
        value.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AwayKind {
    SessionWaiting,
    SessionStuck,
    SessionFailed,
    RunStuck,
    RunNeedsInfo,
    ScheduledOverLimit,
}

impl AwayKind {
    pub const ALL: [AwayKind; 6] = [
        AwayKind::SessionWaiting,
        AwayKind::SessionStuck,
        AwayKind::SessionFailed,
        AwayKind::RunStuck,
        AwayKind::RunNeedsInfo,
        AwayKind::ScheduledOverLimit,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AwaySettings {
    pub digest_at: String,
    pub zone: String,
    #[serde(deserialize_with = "known_kinds")]
    pub notify: BTreeSet<AwayKind>,
}

fn known_kinds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeSet<AwayKind>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(deserializer)?
        .iter()
        .filter_map(|kind| AwayKind::deserialize(kind).ok())
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(into = "u32")]
pub struct CompactAt(u32);

impl CompactAt {
    pub const FIRST: u32 = 50_000;
    pub const LAST: u32 = 500_000;
    const DEFAULT: Self = Self(150_000);

    pub const fn new(value: u32) -> Option<Self> {
        if value >= Self::FIRST && value <= Self::LAST {
            Some(Self(value))
        } else {
            None
        }
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    fn within(value: i64) -> Self {
        Self(value.clamp(Self::FIRST.into(), Self::LAST.into()) as u32)
    }
}

impl Default for CompactAt {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl<'de> Deserialize<'de> for CompactAt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(whole_number(deserializer)?.map_or(Self::DEFAULT, Self::within))
    }
}

impl From<CompactAt> for u32 {
    fn from(value: CompactAt) -> u32 {
        value.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(into = "u8")]
pub struct DaysKept(u8);

impl DaysKept {
    pub const FIRST: u8 = 1;
    pub const LAST: u8 = 14;
    const DEFAULT: Self = Self(7);

    pub const fn new(value: u8) -> Option<Self> {
        if value >= Self::FIRST && value <= Self::LAST {
            Some(Self(value))
        } else {
            None
        }
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    fn within(value: i64) -> Self {
        Self(value.clamp(Self::FIRST.into(), Self::LAST.into()) as u8)
    }
}

impl Default for DaysKept {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl<'de> Deserialize<'de> for DaysKept {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(whole_number(deserializer)?.map_or(Self::DEFAULT, Self::within))
    }
}

impl From<DaysKept> for u8 {
    fn from(value: DaysKept) -> u8 {
        value.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(
    any(test, feature = "ts"),
    ts(
        type = "\"correctness\" | \"shipping_risk\" | \"intent\" | \"unknown\" | `${string}-${string}`"
    )
)]
pub enum CouncilLens {
    Correctness,
    ShippingRisk,
    Intent,
    Added(LensId),
    Unknown,
}

impl Serialize for CouncilLens {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Added(id) => id.serialize(serializer),
            _ => serializer.serialize_str(self.as_str()),
        }
    }
}

impl<'de> Deserialize<'de> for CouncilLens {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let sent = String::deserialize(deserializer)?;
        let built_in = Self::ALL.into_iter().find(|lens| lens.as_str() == sent);
        let added = || sent.parse().ok().map(|id| Self::Added(LensId(id)));
        Ok(built_in.or_else(added).unwrap_or(Self::Unknown))
    }
}

impl CouncilLens {
    pub fn place(self) -> usize {
        Self::ALL
            .iter()
            .position(|lens| *lens == self)
            .unwrap_or(Self::ALL.len())
    }

    pub fn is_built_in(self) -> bool {
        Self::ALL.contains(&self)
    }

    pub const ALL: [CouncilLens; 3] = [
        CouncilLens::Correctness,
        CouncilLens::ShippingRisk,
        CouncilLens::Intent,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CouncilLens::Correctness => "correctness",
            CouncilLens::ShippingRisk => "shipping_risk",
            CouncilLens::Intent => "intent",
            CouncilLens::Added(_) => "added",
            CouncilLens::Unknown => "unknown",
        }
    }

    pub fn labels(lenses: &[CouncilLens]) -> Vec<String> {
        let count = |lens: CouncilLens, of: &[CouncilLens]| {
            of.iter().filter(|l| l.as_str() == lens.as_str()).count()
        };
        lenses
            .iter()
            .enumerate()
            .map(|(at, lens)| match count(*lens, lenses) {
                1 => lens.as_str().to_owned(),
                _ => format!("{} {}", lens.as_str(), count(*lens, &lenses[..=at])),
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct SeatAgent {
    pub provider: Provider,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct CouncilSeat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub codex: Option<AgentModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub agent: Option<SeatAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub account: Option<IdentityKey>,
}

impl CouncilSeat {
    fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.effort.is_none()
            && self.codex.is_none()
            && self.agent.is_none()
            && self.account.is_none()
    }

    pub fn resolved_agent(&self) -> Option<(Provider, &str, Option<&str>)> {
        match (&self.agent, &self.codex) {
            (Some(agent), _) => Some((agent.provider, &agent.model, agent.effort.as_deref())),
            (None, Some(codex)) => Some((Provider::Codex, &codex.model, Some(&codex.effort))),
            (None, None) => None,
        }
    }

    pub fn model_and_effort(&self, factory: &FactorySettings) -> (String, String) {
        (
            self.model.clone().unwrap_or_else(|| factory.model.clone()),
            self.effort
                .clone()
                .unwrap_or_else(|| factory.effort.clone()),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct LensSeat {
    pub lens: CouncilLens,
    #[serde(flatten)]
    pub seat: CouncilSeat,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AddedLens {
    pub id: LensId,
    pub name: String,
    pub question: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CouncilGate {
    Advises,
    Decides,
    #[default]
    #[serde(other)]
    Off,
}

impl CouncilGate {
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(any(test, feature = "ts"), ts(rename = "CouncilSettings"))]
pub struct CouncilSent {
    #[serde(default, skip_serializing_if = "CouncilSeat::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<CouncilSeat>"))]
    correctness: CouncilSeat,
    #[serde(default, skip_serializing_if = "CouncilSeat::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<CouncilSeat>"))]
    shipping_risk: CouncilSeat,
    #[serde(default, skip_serializing_if = "CouncilSeat::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<CouncilSeat>"))]
    intent: CouncilSeat,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<LensSeat>>"))]
    seats: Vec<LensSeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<CouncilSeat>>")
    )]
    members: Vec<CouncilSeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<AddedLens>>"))]
    lenses: Vec<AddedLens>,
    #[serde(default, skip_serializing_if = "CouncilGate::is_off")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<CouncilGate>"))]
    gate: CouncilGate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(any(test, feature = "ts"), ts(as = "CouncilSent"))]
#[serde(from = "CouncilSent", into = "CouncilSent")]
pub struct CouncilSettings {
    seats: Vec<LensSeat>,
    pub members: Vec<CouncilSeat>,
    pub lenses: Vec<AddedLens>,
    pub gate: CouncilGate,
}

impl Default for CouncilSettings {
    fn default() -> Self {
        CouncilSent::default().into()
    }
}

impl From<CouncilSent> for CouncilSettings {
    fn from(sent: CouncilSent) -> Self {
        let seat = |lens, seat| LensSeat { lens, seat };
        let seats = if sent.seats.is_empty() {
            vec![
                seat(CouncilLens::Correctness, sent.correctness),
                seat(CouncilLens::ShippingRisk, sent.shipping_risk),
                seat(CouncilLens::Intent, sent.intent),
            ]
        } else {
            in_order(sent.seats)
        };
        Self {
            seats,
            members: sent.members,
            lenses: sent.lenses,
            gate: sent.gate,
        }
    }
}

impl From<CouncilSettings> for CouncilSent {
    fn from(council: CouncilSettings) -> Self {
        let one_per_lens = council.one_per_lens();
        let mut sent = Self {
            members: council.members,
            lenses: council.lenses,
            gate: council.gate,
            ..Self::default()
        };
        if !one_per_lens {
            sent.seats = council.seats;
            return sent;
        }
        for LensSeat { lens, seat } in council.seats {
            match lens {
                CouncilLens::Correctness => sent.correctness = seat,
                CouncilLens::ShippingRisk => sent.shipping_risk = seat,
                CouncilLens::Intent => sent.intent = seat,
                CouncilLens::Added(_) | CouncilLens::Unknown => {}
            }
        }
        sent
    }
}

fn one_per_lens(seats: &[LensSeat]) -> bool {
    seats.len() == CouncilLens::ALL.len()
        && CouncilLens::ALL
            .iter()
            .all(|lens| seats.iter().any(|entry| entry.lens == *lens))
}

fn in_order(mut seats: Vec<LensSeat>) -> Vec<LensSeat> {
    if one_per_lens(&seats) {
        seats.sort_by_key(|entry| entry.lens.place());
    }
    seats
}

impl CouncilSettings {
    pub fn of(seats: Vec<LensSeat>) -> Self {
        Self::default().with_seats(seats)
    }

    pub fn with_seats(self, seats: Vec<LensSeat>) -> Self {
        let seats = if seats.is_empty() {
            Self::default().seats
        } else {
            in_order(seats)
        };
        Self { seats, ..self }
    }

    pub fn with(self, lens: CouncilLens, seat: CouncilSeat) -> Self {
        let mut seats = self.seats.clone();
        match seats.iter_mut().find(|entry| entry.lens == lens) {
            Some(entry) => entry.seat = seat,
            None => seats.push(LensSeat { lens, seat }),
        }
        self.with_seats(seats)
    }

    pub fn seats(&self) -> &[LensSeat] {
        &self.seats
    }

    pub fn labels(&self) -> Vec<String> {
        CouncilLens::labels(
            &self
                .seats
                .iter()
                .map(|entry| entry.lens)
                .collect::<Vec<_>>(),
        )
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn one_per_lens(&self) -> bool {
        one_per_lens(&self.seats)
    }

    pub fn names_an_account(&self) -> bool {
        self.seats.iter().any(|entry| entry.seat.account.is_some())
    }

    pub fn has_extras(&self) -> bool {
        !self.members.is_empty()
            || !self.lenses.is_empty()
            || !self.gate.is_off()
            || self.names_an_account()
    }

    pub fn without_accounts(mut self) -> Self {
        for entry in &mut self.seats {
            entry.seat.account = None;
        }
        self
    }

    pub fn keep_accounts(&mut self, held: &Self) {
        let mut left: Vec<LensSeat> = held.seats.clone();
        for entry in &mut self.seats {
            let same = |ours: &LensSeat| {
                let account = entry.seat.account.clone();
                let seat = CouncilSeat {
                    account,
                    ..ours.seat.clone()
                };
                ours.lens == entry.lens && seat == entry.seat
            };
            let Some(at) = left.iter().position(same) else {
                continue;
            };
            let ours = left.remove(at);
            if entry.seat.account.is_none() {
                entry.seat.account = ours.seat.account;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(
    default,
    from = "serde_json::Map<String, serde_json::Value>",
    into = "serde_json::Map<String, serde_json::Value>"
)]
pub struct DirectorSettings {
    pub needs_info: NeedsInfoMode,
    pub stuck_retry: StuckRetryMode,
    pub answers_per_issue: AnswersPerIssue,
    pub paused: bool,
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<DisputedFindingMode>")
    )]
    pub disputed_finding: DisputedFindingMode,
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<CompactAt>"))]
    pub compact_at: CompactAt,
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<DaysKept>"))]
    pub days_kept: DaysKept,
    #[serde(skip)]
    #[cfg_attr(any(test, feature = "ts"), ts(skip))]
    unread: Option<std::sync::Arc<DirectorWords>>,
}

type DirectorWords = serde_json::Map<String, serde_json::Value>;

impl DirectorSettings {
    const COUNT: usize = 7;

    pub const FIELDS: [&str; Self::COUNT] = [
        "needs_info",
        "stuck_retry",
        "answers_per_issue",
        "paused",
        "disputed_finding",
        "compact_at",
        "days_kept",
    ];

    pub const fn new(
        needs_info: NeedsInfoMode,
        stuck_retry: StuckRetryMode,
        answers_per_issue: AnswersPerIssue,
        paused: bool,
        disputed_finding: DisputedFindingMode,
    ) -> Self {
        Self {
            needs_info,
            stuck_retry,
            answers_per_issue,
            paused,
            disputed_finding,
            compact_at: CompactAt::DEFAULT,
            days_kept: DaysKept::DEFAULT,
            unread: None,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn has_unread(&self) -> bool {
        self.unread.is_some()
    }

    pub fn onto(&self, held: &Self, fields: &[String]) -> Self {
        let sent = DirectorWords::from(self.clone());
        let mut words = DirectorWords::from(held.clone());
        for field in fields {
            match sent.get(field) {
                Some(value) => words.insert(field.clone(), value.clone()),
                None => words.remove(field),
            };
        }
        Self::from(words)
    }

    fn read(sent: &DirectorWords) -> Self {
        fn word<T: DeserializeOwned + Default>(sent: &DirectorWords, key: &str) -> T {
            sent.get(key)
                .and_then(|value| T::deserialize(value).ok())
                .unwrap_or_default()
        }
        let [
            needs_info,
            stuck_retry,
            answers_per_issue,
            paused,
            disputed_finding,
            compact_at,
            days_kept,
        ] = Self::FIELDS;
        Self {
            needs_info: word(sent, needs_info),
            stuck_retry: word(sent, stuck_retry),
            answers_per_issue: word(sent, answers_per_issue),
            paused: sent
                .get(paused)
                .is_some_and(|paused| paused.as_bool() != Some(false)),
            disputed_finding: word(sent, disputed_finding),
            compact_at: word(sent, compact_at),
            days_kept: word(sent, days_kept),
            unread: None,
        }
    }

    fn written(&self) -> DirectorWords {
        let Self {
            needs_info,
            stuck_retry,
            answers_per_issue,
            paused,
            disputed_finding,
            compact_at,
            days_kept,
            unread: _,
        } = self;
        let values: [serde_json::Value; Self::COUNT] = [
            needs_info.as_str().into(),
            stuck_retry.as_str().into(),
            answers_per_issue.get().into(),
            (*paused).into(),
            disputed_finding.as_str().into(),
            compact_at.get().into(),
            days_kept.get().into(),
        ];
        Self::FIELDS
            .into_iter()
            .zip(values)
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    }
}

impl From<DirectorWords> for DirectorSettings {
    fn from(sent: DirectorWords) -> Self {
        let settings = Self::read(&sent);
        let unread = (!read_whole(&sent, &settings.written())).then(|| std::sync::Arc::new(sent));
        Self { unread, ..settings }
    }
}

fn read_whole(sent: &DirectorWords, written: &DirectorWords) -> bool {
    sent.iter()
        .all(|(key, value)| written.get(key) == Some(value))
}

fn write_over(
    mut unread: DirectorWords,
    read: &DirectorWords,
    written: DirectorWords,
) -> DirectorWords {
    for (key, value) in written {
        if read.get(&key) != Some(&value) {
            unread.insert(key, value);
        }
    }
    unread
}

impl From<DirectorSettings> for DirectorWords {
    fn from(settings: DirectorSettings) -> Self {
        let written = settings.written();
        let Some(unread) = settings.unread else {
            return written;
        };
        let words = std::sync::Arc::unwrap_or_clone(unread);
        let read = DirectorSettings::read(&words).written();
        write_over(words, &read, written)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AccountSettings {
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "known_providers"
    )]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<Provider, ProviderAccounts>>")
    )]
    pub providers: BTreeMap<Provider, ProviderAccounts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub defaults: Option<SessionDefaults>,
}

impl AccountSettings {
    pub fn is_empty(&self) -> bool {
        self.providers.values().all(ProviderAccounts::is_empty) && self.defaults.is_none()
    }

    pub fn session_defaults(&self) -> SessionDefaults {
        self.defaults
            .clone()
            .filter(|held| held.known_provider().is_some())
            .unwrap_or_else(|| SessionDefaults {
                provider: Provider::Claude.as_str().into(),
                model: "opus".into(),
                effort: "high".into(),
            })
    }
}

fn numbered_learnings<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<ProjectId, BTreeMap<u64, Learning>>, D::Error> {
    let read = BTreeMap::<ProjectId, BTreeMap<String, Learning>>::deserialize(input)?;
    let mut numbered = BTreeMap::new();
    for (project, learnings) in read {
        let mut held = BTreeMap::new();
        for (number, learning) in learnings {
            let number = number.parse::<u64>().map_err(|_| {
                serde::de::Error::custom(format!("{number:?} is not a learning number"))
            })?;
            held.insert(number, learning);
        }
        numbered.insert(project, held);
    }
    Ok(numbered)
}

fn known_providers<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<Provider, ProviderAccounts>, D::Error> {
    let read = BTreeMap::<String, serde_json::Value>::deserialize(input)?;
    let mut known = BTreeMap::new();
    for (name, held) in read {
        let Some(provider) = known_provider(&name) else {
            continue;
        };
        let held = ProviderAccounts::deserialize(held).map_err(serde::de::Error::custom)?;
        if !held.is_empty() {
            known.insert(provider, held);
        }
    }
    Ok(known)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ProviderAccounts {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<IdentityKey>>")
    )]
    pub order: Vec<IdentityKey>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeSet<IdentityKey>>")
    )]
    pub disabled: BTreeSet<IdentityKey>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeSet<IdentityKey>>")
    )]
    pub removed: BTreeSet<IdentityKey>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<IdentityKey, Returned>>")
    )]
    pub returned: BTreeMap<IdentityKey, Returned>,
}

impl ProviderAccounts {
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
            && self.disabled.is_empty()
            && self.removed.is_empty()
            && self.returned.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Returned {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub re_add: Option<ReAddId>,
    pub stamp: Stamp,
    #[serde(default, skip_serializing_if = "Stamp::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Stamp>"))]
    pub vouched: Stamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
#[serde(transparent)]
pub struct ReAddId(pub uuid::Uuid);

impl ReAddId {
    pub fn random() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

impl fmt::Display for ReAddId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for ReAddId {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        uuid::Uuid::parse_str(text).map(Self)
    }
}

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

pub const KNOWN_MODELS: [&str; 12] = [
    "opus",
    "sonnet",
    "haiku",
    "fable",
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
    "claude-haiku-5-5",
    "claude-haiku-4-5-20251001",
    "claude-fable-5-2",
    "claude-fable-5-1",
];

pub fn is_effort(effort: &str) -> bool {
    EFFORTS.contains(&effort)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct SessionDefaults {
    pub provider: String,
    pub model: String,
    pub effort: String,
}

impl SessionDefaults {
    pub fn known_provider(&self) -> Option<Provider> {
        known_provider(&self.provider)
    }
}

fn is_unseen(seen: &BTreeMap<MachineId, u64>) -> bool {
    seen.is_empty()
}

impl SharedSettings {
    pub fn council_gate(&self, project: ProjectId) -> CouncilGate {
        self.project_factory
            .get(&project)
            .and_then(|factory| factory.council_gate)
            .unwrap_or(self.council.gate)
    }

    pub fn council_first(&self, project: ProjectId) -> bool {
        self.project_factory
            .get(&project)
            .is_some_and(|factory| factory.council_first)
    }

    pub fn removed(&self) -> impl Iterator<Item = MachineId> + '_ {
        self.stamps.keys().filter_map(|key| match key {
            StampKey::Setting(SettingKey::Machine(id)) if self.machine(*id).is_none() => Some(*id),
            _ => None,
        })
    }

    pub fn is_removed(&self, machine: MachineId) -> bool {
        self.removed().any(|id| id == machine)
    }

    pub fn behind(
        &self,
        me: MachineId,
        protocols: &BTreeMap<MachineId, u16>,
        needs: u16,
    ) -> Option<(MachineId, Option<u16>)> {
        self.all_behind(me, protocols, needs).next()
    }

    pub fn names_behind(
        &self,
        me: MachineId,
        protocols: &BTreeMap<MachineId, u16>,
        needs: u16,
    ) -> Vec<String> {
        self.all_behind(me, protocols, needs)
            .map(|(machine, _)| self.machine_name(machine))
            .collect()
    }

    fn all_behind(
        &self,
        me: MachineId,
        protocols: &BTreeMap<MachineId, u16>,
        needs: u16,
    ) -> impl Iterator<Item = (MachineId, Option<u16>)> {
        self.machines
            .iter()
            .filter(move |machine| machine.id != me)
            .filter_map(move |machine| match protocols.get(&machine.id) {
                Some(speaks) if *speaks >= needs => None,
                speaks => Some((machine.id, speaks.copied())),
            })
    }

    pub fn machine_name(&self, machine: MachineId) -> String {
        machine_name(&self.machines, machine)
    }

    pub fn machine(&self, id: MachineId) -> Option<&Machine> {
        self.machines.iter().find(|m| m.id == id)
    }

    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn project_named(&self, name: &str) -> Option<&Project> {
        let wanted = name.trim().to_lowercase();
        self.projects
            .iter()
            .find(|p| p.name.trim().to_lowercase() == wanted)
    }

    pub fn skill_named(&self, name: &str) -> Option<&Skill> {
        self.skills
            .values()
            .filter(|skill| skill.name == name)
            .max_by_key(|skill| {
                self.stamps
                    .get(&StampKey::Setting(SettingKey::Skill(skill.id)))
                    .copied()
                    .unwrap_or(Stamp::NONE)
            })
    }

    pub fn priority_of(&self, project: ProjectId) -> Priority {
        self.project_factory
            .get(&project)
            .map(|f| f.priority)
            .unwrap_or_default()
    }

    pub fn for_protocol(&self, protocol: u16) -> SharedSettings {
        let mut copy = self.clone();
        let carried = |key: &SettingKey| key.is_plain() || key.since() <= protocol;
        copy.stamps.retain(|key, _| carried(key.setting()));
        copy.overwritten.retain(|key, _| carried(key));
        for family in Family::ALL {
            if protocol < family.since() {
                copy.clear_family(family);
            }
        }
        if protocol < crate::messages::POOL_SINCE {
            copy.pool_stamp = Stamp::NONE;
            if let Some(factory) = copy.factory.as_mut() {
                factory.pool = crate::factory::PoolMode::Ignore;
            }
            for entry in copy.overwritten.values_mut() {
                for value in [&mut entry.kept, &mut entry.lost].into_iter().flatten() {
                    if let SettingValue::Factory(factory) = value {
                        factory.pool = crate::factory::PoolMode::Ignore;
                    }
                }
            }
        }
        if protocol < crate::messages::RE_ADDS_SINCE {
            for held in copy.accounts.providers.values_mut() {
                held.returned.clear();
            }
            copy.accounts.providers.retain(|_, held| !held.is_empty());
        }
        copy
    }

    pub fn plain(&self) -> SharedSettings {
        let mut copy = self.clone();
        let entries = copy.overwritten.values_mut();
        let overwritten = entries
            .flat_map(|entry| [&mut entry.kept, &mut entry.lost])
            .filter_map(|value| match value {
                Some(SettingValue::ProjectFactory(factory)) => Some(factory),
                _ => None,
            });
        for factory in copy.project_factory.values_mut().chain(overwritten) {
            factory.plain = true;
        }
        copy
    }

    pub fn limits_in_effect(&self) -> BTreeMap<MachineId, Limits> {
        let Some(fleet) = &self.fleet_limits else {
            return self.limits.clone();
        };
        self.machines
            .iter()
            .map(|machine| machine.id)
            .chain(self.limits.keys().copied())
            .map(|id| {
                let own = self.limits.get(&id).unwrap_or(&Limits::NONE);
                (id, own.or(fleet))
            })
            .collect()
    }

    pub fn seen_of(&self, family: Family) -> &BTreeMap<MachineId, u64> {
        match family {
            Family::Factory => &self.factory_seen,
            Family::Host => &self.host_seen,
            Family::Schedule => &self.schedule_seen,
            Family::Skill => &self.skill_seen,
            Family::Lesson => &self.lesson_seen,
            Family::Account => &self.account_seen,
            Family::Director => &self.director_seen,
            Family::Learning => &self.learning_seen,
            Family::Pause => &self.pause_seen,
            Family::Council => &self.council_seen,
            Family::Away => &self.away_seen,
            Family::Codex => &self.codex_seen,
            Family::Queue => &self.queue_seen,
            Family::Dismissed => &self.dismissed_seen,
            Family::FleetLimits => &self.fleet_limits_seen,
            Family::ReviewGate => &self.review_gate_seen,
            Family::DetailedSessions => &self.detailed_sessions_seen,
        }
    }

    pub fn seen_mut(&mut self, family: Family) -> &mut BTreeMap<MachineId, u64> {
        match family {
            Family::Factory => &mut self.factory_seen,
            Family::Host => &mut self.host_seen,
            Family::Schedule => &mut self.schedule_seen,
            Family::Skill => &mut self.skill_seen,
            Family::Lesson => &mut self.lesson_seen,
            Family::Account => &mut self.account_seen,
            Family::Director => &mut self.director_seen,
            Family::Learning => &mut self.learning_seen,
            Family::Pause => &mut self.pause_seen,
            Family::Council => &mut self.council_seen,
            Family::Away => &mut self.away_seen,
            Family::Codex => &mut self.codex_seen,
            Family::Queue => &mut self.queue_seen,
            Family::Dismissed => &mut self.dismissed_seen,
            Family::FleetLimits => &mut self.fleet_limits_seen,
            Family::ReviewGate => &mut self.review_gate_seen,
            Family::DetailedSessions => &mut self.detailed_sessions_seen,
        }
    }

    pub fn clear_family(&mut self, family: Family) {
        match family {
            Family::Factory => {
                self.factory = None;
                self.pool_stamp = Stamp::NONE;
                self.defaults_stamp = Stamp::NONE;
                self.defaults_origin = Stamp::NONE;
                self.project_factory.clear();
                self.own_stamps.clear();
                self.director_stamps.clear();
            }
            Family::Host => {
                self.host.clear();
                self.project_host.clear();
            }
            Family::Schedule => self.schedules.clear(),
            Family::Skill => self.skills.clear(),
            Family::Lesson => self.lessons.clear(),
            Family::Account => {
                self.accounts.defaults = None;
                self.accounts
                    .providers
                    .retain(|provider, _| *provider == Provider::Codex);
            }
            Family::Director => self.director = DirectorSettings::default(),
            Family::Learning => self.learnings.clear(),
            Family::Pause => self.paused.clear(),
            Family::Dismissed => self.dismissed.clear(),
            Family::FleetLimits => self.fleet_limits = None,
            Family::ReviewGate => self.review_gate = ReviewGateSettings::default(),
            Family::DetailedSessions => self.detailed_sessions = false,
            Family::Council => self.council = CouncilSettings::default(),
            Family::Away => self.away = None,
            Family::Codex => {
                self.accounts.providers.remove(&Provider::Codex);
            }
            Family::Queue => {
                for factory in self.project_factory.values_mut() {
                    *factory = std::mem::take(factory).with_queue(ProjectQueue::default());
                }
            }
        }
        self.seen_mut(family).clear();
    }

    pub fn from_json_lenient(json: &str) -> Result<(SharedSettings, usize), serde_json::Error> {
        let mut value: serde_json::Value = serde_json::from_str(json)?;
        let Some(fields) = value.as_object_mut() else {
            return Err(serde::de::Error::custom(
                "the settings are not a JSON object",
            ));
        };
        let dropped = drop_unreadable::<StampKey, Stamp>(fields.get_mut("stamps"))
            + drop_unreadable::<SettingKey, Overwritten>(fields.get_mut("overwritten"))
            + drop_unreadable::<HostKind, HostSettings>(fields.get_mut("host"));
        Ok((serde_json::from_value(value)?, dropped))
    }
}

fn drop_unreadable<K: FromStr, V: DeserializeOwned>(
    entries: Option<&mut serde_json::Value>,
) -> usize {
    let Some(serde_json::Value::Object(entries)) = entries else {
        return 0;
    };
    let held = entries.len();
    entries.retain(|key, value| key.parse::<K>().is_ok() && V::deserialize(&*value).is_ok());
    held - entries.len()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
#[serde(transparent)]
pub struct EditId(pub uuid::Uuid);

impl EditId {
    pub fn random() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

impl fmt::Display for EditId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Numbered {
        stamp: Stamp,
    },
    Refused {
        reason: String,
        #[serde(default, skip_serializing_if = "is_false")]
        conflict: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        runs: Vec<crate::factory::UnendedRun>,
    },
    RefusedInFull {
        sentence: String,
        #[serde(default, skip_serializing_if = "is_false")]
        conflict: bool,
    },
}

impl Outcome {
    pub fn for_protocol(self, protocol: u16) -> Outcome {
        match self {
            Outcome::RefusedInFull { sentence, conflict }
                if protocol < crate::messages::AGENT_PROVIDERS_SINCE =>
            {
                Outcome::Refused {
                    reason: sentence,
                    conflict,
                    field: None,
                    runs: Vec::new(),
                }
            }
            Outcome::Refused {
                reason,
                conflict,
                field,
                ..
            } if protocol < crate::messages::REFUSED_RUNS_SINCE => Outcome::Refused {
                reason,
                conflict,
                field,
                runs: Vec::new(),
            },
            other => other,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub enum SettingKey {
    Machine(MachineId),
    Priority,
    Project(ProjectId),
    Limits(MachineId),
    Factory,
    ProjectFactory(ProjectId),
    Host(HostKind),
    ProjectHost(ProjectId),
    Schedule(ScheduleId),
    Skill(SkillId),
    Lesson(LessonId),
    AccountOrder(Provider),
    AccountDisabled(Provider),
    AccountRemoved(Provider),
    AccountDefaults,
    Director,
    Learning(ProjectId, u64),
    Paused(MachineId),
    Council,
    Away,
    ProjectQueue(ProjectId),
    Dismissed(String),
    FleetLimits,
    ReviewGate,
    DetailedSessions,
}

pub const CODEX_KEYS: [SettingKey; 3] = [
    SettingKey::AccountOrder(Provider::Codex),
    SettingKey::AccountDisabled(Provider::Codex),
    SettingKey::AccountRemoved(Provider::Codex),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Family {
    Factory,
    Host,
    Schedule,
    Skill,
    Lesson,
    Account,
    Director,
    Learning,
    Pause,
    Council,
    Away,
    Codex,
    Queue,
    Dismissed,
    FleetLimits,
    ReviewGate,
    DetailedSessions,
}

impl Family {
    pub const ALL: [Family; 17] = [
        Family::Factory,
        Family::Host,
        Family::Schedule,
        Family::Skill,
        Family::Lesson,
        Family::Account,
        Family::Director,
        Family::Learning,
        Family::Pause,
        Family::Council,
        Family::Away,
        Family::Codex,
        Family::Queue,
        Family::Dismissed,
        Family::FleetLimits,
        Family::ReviewGate,
        Family::DetailedSessions,
    ];

    pub fn since(self) -> u16 {
        match self {
            Family::Factory | Family::Host | Family::Schedule | Family::Skill => {
                crate::messages::MIN_PROTOCOL
            }
            Family::Lesson => crate::messages::LESSONS_SINCE,
            Family::Account => crate::messages::ACCOUNTS_SINCE,
            Family::Director => crate::messages::DIRECTOR_SETTINGS_SINCE,
            Family::Learning => crate::messages::LEARNINGS_SINCE,
            Family::Pause => crate::messages::MACHINE_PAUSE_SINCE,
            Family::Council => crate::messages::COUNCIL_SETTINGS_SINCE,
            Family::Away => crate::messages::AWAY_SINCE,
            Family::Codex => crate::messages::AGENT_PROVIDERS_SINCE,
            Family::Queue => crate::messages::QUEUE_RECORD_SINCE,
            Family::Dismissed => crate::messages::DISMISSED_SINCE,
            Family::FleetLimits => crate::messages::FLEET_LIMITS_SINCE,
            Family::ReviewGate => crate::messages::REVIEW_PERSONAS_SINCE,
            Family::DetailedSessions => crate::messages::DETAILED_SESSIONS_SINCE,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Family::Factory => "factory",
            Family::Host => "host",
            Family::Schedule => "schedule",
            Family::Skill => "skill",
            Family::Lesson => "lesson",
            Family::Account => "account",
            Family::Director => "director",
            Family::Learning => "learning",
            Family::Pause => "machine pause",
            Family::Council => "council",
            Family::Away => "away",
            Family::Codex => "Codex account",
            Family::Queue => "merge queue",
            Family::Dismissed => "dismissed card",
            Family::FleetLimits => "fleet limit",
            Family::ReviewGate => "review gate",
            Family::DetailedSessions => "detailed sessions",
        }
    }
}

impl SettingKey {
    pub fn family(&self) -> Option<Family> {
        match self {
            Self::Machine(_) | Self::Priority | Self::Project(_) | Self::Limits(_) => None,
            Self::Factory | Self::ProjectFactory(_) => Some(Family::Factory),
            Self::Host(_) | Self::ProjectHost(_) => Some(Family::Host),
            Self::Schedule(_) => Some(Family::Schedule),
            Self::Skill(_) => Some(Family::Skill),
            Self::Lesson(_) => Some(Family::Lesson),
            Self::AccountOrder(Provider::Codex)
            | Self::AccountDisabled(Provider::Codex)
            | Self::AccountRemoved(Provider::Codex) => Some(Family::Codex),
            Self::AccountOrder(_)
            | Self::AccountDisabled(_)
            | Self::AccountRemoved(_)
            | Self::AccountDefaults => Some(Family::Account),
            Self::Director => Some(Family::Director),
            Self::Learning(..) => Some(Family::Learning),
            Self::Paused(_) => Some(Family::Pause),
            Self::Council => Some(Family::Council),
            Self::Away => Some(Family::Away),
            Self::ProjectQueue(_) => Some(Family::Queue),
            Self::Dismissed(_) => Some(Family::Dismissed),
            Self::FleetLimits => Some(Family::FleetLimits),
            Self::ReviewGate => Some(Family::ReviewGate),
            Self::DetailedSessions => Some(Family::DetailedSessions),
        }
    }

    pub fn is_factory(&self) -> bool {
        self.family() == Some(Family::Factory)
    }

    pub fn is_host(&self) -> bool {
        self.family() == Some(Family::Host)
    }

    pub fn is_schedule(&self) -> bool {
        self.family() == Some(Family::Schedule)
    }

    pub fn is_skill(&self) -> bool {
        self.family() == Some(Family::Skill)
    }

    pub fn is_lesson(&self) -> bool {
        self.family() == Some(Family::Lesson)
    }

    pub fn is_account(&self) -> bool {
        matches!(self.family(), Some(Family::Account | Family::Codex))
    }

    pub fn is_director(&self) -> bool {
        self.family() == Some(Family::Director)
    }

    pub fn is_away(&self) -> bool {
        matches!(self, Self::Away)
    }

    pub fn is_council(&self) -> bool {
        self.family() == Some(Family::Council)
    }

    pub fn is_learning(&self) -> bool {
        self.family() == Some(Family::Learning)
    }

    pub fn is_pause(&self) -> bool {
        self.family() == Some(Family::Pause)
    }

    pub fn is_plain(&self) -> bool {
        self.family().is_none()
    }

    pub fn since(&self) -> u16 {
        self.family()
            .map_or(crate::messages::MIN_PROTOCOL, Family::since)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub enum StampKey {
    Setting(SettingKey),
    Overwritten(SettingKey),
}

impl StampKey {
    pub fn setting(&self) -> &SettingKey {
        match self {
            Self::Setting(key) | Self::Overwritten(key) => key,
        }
    }
}

impl fmt::Display for SettingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Machine(id) => write!(f, "machine:{id}"),
            Self::Priority => f.write_str("priority"),
            Self::Project(id) => write!(f, "project:{id}"),
            Self::Limits(id) => write!(f, "limits:{id}"),
            Self::Factory => f.write_str("factory"),
            Self::ProjectFactory(id) => write!(f, "factory:{id}"),
            Self::Host(kind) => write!(f, "host:{kind}"),
            Self::ProjectHost(id) => write!(f, "host:{id}"),
            Self::Schedule(id) => write!(f, "schedule:{id}"),
            Self::Skill(id) => write!(f, "skill:{id}"),
            Self::Lesson(id) => write!(f, "lesson:{id}"),
            Self::AccountOrder(provider) => write!(f, "account_order:{}", provider.as_str()),
            Self::AccountDisabled(provider) => {
                write!(f, "account_disabled:{}", provider.as_str())
            }
            Self::AccountRemoved(provider) => write!(f, "account_removed:{}", provider.as_str()),
            Self::AccountDefaults => f.write_str("account_defaults"),
            Self::Director => f.write_str("director"),
            Self::Learning(project, number) => write!(f, "learning:{project}:{number}"),
            Self::Paused(id) => write!(f, "paused:{id}"),
            Self::Council => f.write_str("council"),
            Self::Away => f.write_str("away"),
            Self::ProjectQueue(id) => write!(f, "merge_queue:{id}"),
            Self::Dismissed(card) => write!(f, "dismissed:{card}"),
            Self::FleetLimits => f.write_str("fleet_limits"),
            Self::ReviewGate => f.write_str("review_gate"),
            Self::DetailedSessions => f.write_str("detailed_sessions"),
        }
    }
}

impl FromStr for SettingKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let refused = || format!("`{text}` names no setting");
        let id = |rest: &str| rest.parse::<uuid::Uuid>().map_err(|_| refused());
        match text {
            "priority" => return Ok(Self::Priority),
            "factory" => return Ok(Self::Factory),
            "account_defaults" => return Ok(Self::AccountDefaults),
            "director" => return Ok(Self::Director),
            "council" => return Ok(Self::Council),
            "away" => return Ok(Self::Away),
            "fleet_limits" => return Ok(Self::FleetLimits),
            "review_gate" => return Ok(Self::ReviewGate),
            "detailed_sessions" => return Ok(Self::DetailedSessions),
            _ => {}
        }
        let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
        match kind {
            "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
            "project" => Ok(Self::Project(ProjectId(id(rest)?))),
            "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
            "paused" => Ok(Self::Paused(MachineId(id(rest)?))),
            "factory" => Ok(Self::ProjectFactory(ProjectId(id(rest)?))),
            "dismissed" if !rest.is_empty() => Ok(Self::Dismissed(rest.to_owned())),
            "merge_queue" => Ok(Self::ProjectQueue(ProjectId(id(rest)?))),
            "schedule" => Ok(Self::Schedule(ScheduleId(id(rest)?))),
            "skill" => Ok(Self::Skill(SkillId(id(rest)?))),
            "lesson" => rest
                .parse::<LessonId>()
                .map(Self::Lesson)
                .map_err(|_| refused()),
            "learning" => {
                let (project, number) = rest.split_once(':').ok_or_else(refused)?;
                let parsed = number.parse::<u64>().map_err(|_| refused())?;
                if parsed.to_string() != number {
                    return Err(refused());
                }
                Ok(Self::Learning(ProjectId(id(project)?), parsed))
            }
            "account_order" => known_provider(rest)
                .map(Self::AccountOrder)
                .ok_or_else(refused),
            "account_disabled" => known_provider(rest)
                .map(Self::AccountDisabled)
                .ok_or_else(refused),
            "account_removed" => known_provider(rest)
                .map(Self::AccountRemoved)
                .ok_or_else(refused),
            "host" => match rest.parse::<HostKind>() {
                Ok(kind) => Ok(Self::Host(kind)),
                Err(_) => Ok(Self::ProjectHost(ProjectId(id(rest)?))),
            },
            _ => Err(refused()),
        }
    }
}

fn known_provider(text: &str) -> Option<Provider> {
    match serde_json::from_value(serde_json::Value::String(text.into())) {
        Ok(Provider::Unknown) | Err(_) => None,
        Ok(provider) if provider.as_str() == text => Some(provider),
        Ok(_) => None,
    }
}

impl fmt::Display for StampKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setting(key) => key.fmt(f),
            Self::Overwritten(key) => write!(f, "overwritten:{key}"),
        }
    }
}

impl FromStr for StampKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.strip_prefix("overwritten:") {
            Some(rest) => rest.parse().map(Self::Overwritten),
            None => text.parse().map(Self::Setting),
        }
    }
}

macro_rules! as_text {
    ($key:ty) => {
        impl Serialize for $key {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $key {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}

as_text!(SettingKey);
as_text!(StampKey);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Stamp {
    pub seq: u64,
    pub by: MachineId,
}

impl Stamp {
    pub const NONE: Self = Self {
        seq: 0,
        by: MachineId(uuid::Uuid::nil()),
    };

    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }
}

impl Default for Stamp {
    fn default() -> Self {
        Self::NONE
    }
}

impl Ord for Stamp {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.seq
            .cmp(&other.seq)
            .then_with(|| other.by.cmp(&self.by))
    }
}

impl PartialOrd for Stamp {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "setting", content = "value", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum SettingValue {
    Machine(Machine),
    Priority(Vec<MachineId>),
    Project(Project),
    Limits(Limits),
    Factory(FactorySettings),
    ProjectFactory(ProjectFactory),
    Host(HostSettings),
    ProjectHost(ProjectHost),
    Schedule(Schedule),
    Skill(Skill),
    Lesson(Lesson),
    AccountOrder(Vec<IdentityKey>),
    AccountDisabled(BTreeSet<IdentityKey>),
    AccountRemoved(BTreeSet<IdentityKey>),
    AccountDefaults(SessionDefaults),
    Director(DirectorSettings),
    Learning(Learning),
    Paused,
    Council(CouncilSettings),
    Away(AwaySettings),
    ProjectQueue(ProjectQueue),
    Dismissed,
    ReviewGate(ReviewGateSettings),
    DetailedSessions,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Overwritten {
    pub kept: Option<SettingValue>,
    pub lost: Option<SettingValue>,
    pub lost_stamp: Stamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeptFactory {
    #[serde(default, skip_serializing_if = "is_false")]
    pub machines: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub director: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub priority: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub logins: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub model: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub effort: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub builder: bool,
    #[serde(default, skip_serializing_if = "Follows::is_none")]
    pub follows: Follows,
    #[serde(default, skip_serializing_if = "is_false")]
    pub council_gate: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeptCouncil {
    #[serde(default, skip_serializing_if = "is_false")]
    pub seats: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub members: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub lenses: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub gate: bool,
}

impl KeptCouncil {
    pub const EXTRAS: Self = Self {
        seats: false,
        members: true,
        lenses: true,
        gate: true,
    };

    fn is_none(&self) -> bool {
        *self == Self::default()
    }

    pub fn fill(self, settings: &mut CouncilSettings, held: &CouncilSettings) {
        if self.seats {
            settings.seats.clone_from(&held.seats);
        }
        if self.members {
            settings.members.clone_from(&held.members);
        }
        if self.lenses {
            settings.lenses.clone_from(&held.lenses);
        }
        if self.gate {
            settings.gate = held.gate;
        }
    }
}

impl KeptFactory {
    fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Edit {
    SetMachine {
        machine: Machine,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        protocol: Option<u16>,
    },
    RemoveMachine {
        id: MachineId,
    },
    Priority {
        order: Vec<MachineId>,
    },
    SetProject {
        project: Project,
    },
    RemoveProject {
        id: ProjectId,
    },
    SetLimits {
        machine: MachineId,
        limits: Limits,
    },
    RemoveLimits {
        machine: MachineId,
    },
    Dismiss {
        setting: SettingKey,
    },
    SetFactory {
        settings: FactorySettings,
    },
    SetProjectFactory {
        project: ProjectId,
        factory: ProjectFactory,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<String>,
        #[serde(default, skip_serializing_if = "KeptFactory::is_none")]
        keeps: KeptFactory,
    },
    SetHost {
        settings: HostSettings,
    },
    SetProjectHost {
        project: ProjectId,
        host: ProjectHost,
    },
    CreateSchedule {
        schedule: Schedule,
    },
    PauseSchedule {
        id: ScheduleId,
        paused: bool,
    },
    ScheduleFired {
        id: ScheduleId,
        slot: EpochMs,
    },
    RemoveSchedule {
        id: ScheduleId,
    },
    ChangeSchedule {
        id: ScheduleId,
        model: String,
        prompt: String,
        when: When,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_limit: Option<OnLimit>,
    },
    PutSkill {
        skill: Skill,
    },
    RemoveSkill {
        id: SkillId,
    },
    AddLesson {
        lesson: Lesson,
    },
    ExportLesson {
        id: LessonId,
    },
    RemoveLesson {
        id: LessonId,
    },
    SetAccountOrder {
        provider: Provider,
        order: Vec<IdentityKey>,
    },
    AppendAccount {
        provider: Provider,
        identity: IdentityKey,
    },
    SetDisabledAccounts {
        provider: Provider,
        disabled: BTreeSet<IdentityKey>,
    },
    DisableAccount {
        provider: Provider,
        identity: IdentityKey,
        disabled: bool,
    },
    SetRemovedAccounts {
        provider: Provider,
        removed: BTreeSet<IdentityKey>,
    },
    RemoveAccount {
        provider: Provider,
        identity: IdentityKey,
        removed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        re_add: Option<ReAddId>,
    },
    SetAccountDefaults {
        defaults: SessionDefaults,
    },
    SetDirector {
        settings: DirectorSettings,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<String>,
    },
    AddLearning {
        project: ProjectId,
        text: String,
    },
    SetLearning {
        project: ProjectId,
        number: u64,
        text: String,
    },
    RemoveLearning {
        project: ProjectId,
        number: u64,
    },
    SetPaused {
        machine: MachineId,
        paused: bool,
    },
    SetCouncil {
        settings: CouncilSettings,
        #[serde(default, skip_serializing_if = "KeptCouncil::is_none")]
        keeps: KeptCouncil,
    },
    SetAway {
        settings: AwaySettings,
    },
    SetDismissed {
        card: String,
        dismissed: bool,
    },
    SetFleetLimits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<Limits>,
    },
    SetReviewGate {
        change: ReviewGateChange,
        #[serde(skip)]
        settings: ReviewGateSettings,
    },
    SetDetailedSessions {
        on: bool,
    },
}

impl Edit {
    pub fn key(&self) -> StampKey {
        let setting = match self {
            Self::SetMachine { machine, .. } => SettingKey::Machine(machine.id),
            Self::RemoveMachine { id } => SettingKey::Machine(*id),
            Self::Priority { .. } => SettingKey::Priority,
            Self::SetProject { project } => SettingKey::Project(project.id),
            Self::RemoveProject { id } => SettingKey::Project(*id),
            Self::SetLimits { machine, .. } | Self::RemoveLimits { machine } => {
                SettingKey::Limits(*machine)
            }
            Self::Dismiss { setting } => return StampKey::Overwritten(setting.clone()),
            Self::SetFactory { .. } => SettingKey::Factory,
            Self::SetProjectFactory { project, .. } => SettingKey::ProjectFactory(*project),
            Self::SetHost { settings } => SettingKey::Host(settings.kind()),
            Self::SetProjectHost { project, .. } => SettingKey::ProjectHost(*project),
            Self::CreateSchedule { schedule } => SettingKey::Schedule(schedule.id),
            Self::PauseSchedule { id, .. }
            | Self::ScheduleFired { id, .. }
            | Self::RemoveSchedule { id }
            | Self::ChangeSchedule { id, .. } => SettingKey::Schedule(*id),
            Self::PutSkill { skill } => SettingKey::Skill(skill.id),
            Self::RemoveSkill { id } => SettingKey::Skill(*id),
            Self::AddLesson { lesson } => SettingKey::Lesson(lesson.id),
            Self::ExportLesson { id } | Self::RemoveLesson { id } => SettingKey::Lesson(*id),
            Self::SetAccountOrder { provider, .. } | Self::AppendAccount { provider, .. } => {
                SettingKey::AccountOrder(*provider)
            }
            Self::SetDisabledAccounts { provider, .. } | Self::DisableAccount { provider, .. } => {
                SettingKey::AccountDisabled(*provider)
            }
            Self::SetRemovedAccounts { provider, .. } | Self::RemoveAccount { provider, .. } => {
                SettingKey::AccountRemoved(*provider)
            }
            Self::SetAccountDefaults { .. } => SettingKey::AccountDefaults,
            Self::SetDirector { .. } => SettingKey::Director,
            Self::AddLearning { project, .. } => SettingKey::Learning(*project, 0),
            Self::SetLearning {
                project, number, ..
            }
            | Self::RemoveLearning { project, number } => SettingKey::Learning(*project, *number),
            Self::SetPaused { machine, .. } => SettingKey::Paused(*machine),
            Self::SetCouncil { .. } => SettingKey::Council,
            Self::SetAway { .. } => SettingKey::Away,
            Self::SetDismissed { card, .. } => SettingKey::Dismissed(card.clone()),
            Self::SetFleetLimits { .. } => SettingKey::FleetLimits,
            Self::SetReviewGate { .. } => SettingKey::ReviewGate,
            Self::SetDetailedSessions { .. } => SettingKey::DetailedSessions,
        };
        StampKey::Setting(setting)
    }

    pub fn value(&self) -> EditValue {
        match self {
            Self::SetMachine { machine, .. } => {
                EditValue::Sets(SettingValue::Machine(machine.clone()))
            }
            Self::Priority { order } => EditValue::Sets(SettingValue::Priority(order.clone())),
            Self::SetProject { project } => EditValue::Sets(SettingValue::Project(project.clone())),
            Self::SetLimits { limits, .. } => EditValue::Sets(SettingValue::Limits(limits.clone())),
            Self::SetFactory { settings } => {
                EditValue::Sets(SettingValue::Factory(settings.clone()))
            }
            Self::SetProjectFactory { factory, .. } => {
                EditValue::Sets(SettingValue::ProjectFactory(factory.clone()))
            }
            Self::SetHost { settings } => EditValue::Sets(SettingValue::Host(settings.clone())),
            Self::SetProjectHost { host, .. } => {
                EditValue::Sets(SettingValue::ProjectHost(host.clone()))
            }
            Self::CreateSchedule { schedule } => {
                EditValue::Sets(SettingValue::Schedule(schedule.clone()))
            }
            Self::PutSkill { skill } => EditValue::Sets(SettingValue::Skill(skill.clone())),
            Self::AddLesson { lesson } => EditValue::Sets(SettingValue::Lesson(lesson.clone())),
            Self::SetAccountOrder { order, .. } => {
                EditValue::Sets(SettingValue::AccountOrder(order.clone()))
            }
            Self::SetDisabledAccounts { disabled, .. } => {
                EditValue::Sets(SettingValue::AccountDisabled(disabled.clone()))
            }
            Self::SetRemovedAccounts { removed, .. } => {
                EditValue::Sets(SettingValue::AccountRemoved(removed.clone()))
            }
            Self::SetAccountDefaults { defaults } => {
                EditValue::Sets(SettingValue::AccountDefaults(defaults.clone()))
            }
            Self::SetDirector { settings, .. } => {
                EditValue::Sets(SettingValue::Director(settings.clone()))
            }
            Self::SetLearning { text, .. } => {
                EditValue::Sets(SettingValue::Learning(Learning { text: text.clone() }))
            }
            Self::SetPaused { paused: true, .. } => EditValue::Sets(SettingValue::Paused),
            Self::SetCouncil { settings, .. } => {
                EditValue::Sets(SettingValue::Council(settings.clone()))
            }
            Self::SetAway { settings } => EditValue::Sets(SettingValue::Away(settings.clone())),
            Self::SetFleetLimits {
                limits: Some(limits),
            } => EditValue::Sets(SettingValue::Limits(limits.clone())),
            Self::SetDismissed {
                dismissed: true, ..
            } => EditValue::Sets(SettingValue::Dismissed),
            Self::SetReviewGate { settings, .. } if settings.is_default() => EditValue::Removes,
            Self::SetReviewGate { settings, .. } => {
                EditValue::Sets(SettingValue::ReviewGate(settings.clone()))
            }
            Self::SetDetailedSessions { on: true } => {
                EditValue::Sets(SettingValue::DetailedSessions)
            }
            Self::PauseSchedule { .. }
            | Self::ScheduleFired { .. }
            | Self::ChangeSchedule { .. }
            | Self::AddLearning { .. }
            | Self::ExportLesson { .. }
            | Self::AppendAccount { .. }
            | Self::DisableAccount { .. }
            | Self::RemoveAccount { .. } => EditValue::AdjustsHeld,
            Self::RemoveLesson { .. }
            | Self::RemoveLearning { .. }
            | Self::RemoveSkill { .. }
            | Self::RemoveSchedule { .. }
            | Self::RemoveMachine { .. }
            | Self::RemoveProject { .. }
            | Self::RemoveLimits { .. }
            | Self::SetPaused { paused: false, .. }
            | Self::SetFleetLimits { limits: None }
            | Self::SetDetailedSessions { on: false }
            | Self::SetDismissed {
                dismissed: false, ..
            }
            | Self::Dismiss { .. } => EditValue::Removes,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum EditValue {
    Sets(SettingValue),
    Removes,
    AdjustsHeld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "every", rename_all = "lowercase")]
pub enum When {
    Day {
        hour: Hour,
        minute: Minute,
    },
    Weekday {
        hour: Hour,
        minute: Minute,
    },
    Week {
        day: Day,
        hour: Hour,
        minute: Minute,
    },
}

macro_rules! clock_unit {
    ($name:ident, $noun:literal, $last:literal) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
        #[serde(try_from = "u8", into = "u8")]
        pub struct $name(u8);

        impl $name {
            pub const LAST: u8 = $last;

            pub const fn new(value: u8) -> Option<Self> {
                if value <= Self::LAST {
                    Some(Self(value))
                } else {
                    None
                }
            }

            pub const fn get(self) -> u8 {
                self.0
            }
        }

        impl TryFrom<u8> for $name {
            type Error = String;

            fn try_from(value: u8) -> Result<Self, Self::Error> {
                Self::new(value)
                    .ok_or_else(|| format!("{value} is not {} (0 to {})", $noun, Self::LAST))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl From<$name> for u8 {
            fn from(value: $name) -> u8 {
                value.0
            }
        }
    };
}

clock_unit!(Hour, "an hour", 23);
clock_unit!(Minute, "a minute", 59);

mod empty_is_none {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<String>, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(value.as_deref().unwrap_or_default())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
        let text = String::deserialize(input)?;
        Ok((!text.is_empty()).then_some(text))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Schedule {
    pub id: ScheduleId,
    pub project: ProjectId,
    #[serde(with = "empty_is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "String"))]
    pub base: Option<String>,
    pub name: String,
    pub model: String,
    pub prompt: String,
    pub when: When,
    pub zone: String,
    pub paused: bool,
    pub armed: EpochMs,
    pub fired: Option<EpochMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub limit_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub on_limit: Option<OnLimit>,
    #[serde(default, skip_serializing_if = "Stamp::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Stamp>"))]
    pub limit_stamp: Stamp,
}

impl Schedule {
    pub const DEFAULT_LIMIT_MINUTES: u32 = 120;
    pub const LIMIT_MINUTES: std::ops::RangeInclusive<u32> = 1..=1440;
    pub const LIMIT_OUT_OF_RANGE: &str = "a schedule's limit is 1 to 1440 minutes";

    pub fn limit_minutes(&self) -> u32 {
        self.limit_minutes.unwrap_or(Self::DEFAULT_LIMIT_MINUTES)
    }

    pub fn on_limit(&self) -> OnLimit {
        self.on_limit.unwrap_or(OnLimit::Stop)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum OnLimit {
    Stop,
    Notify,
}

impl<'de> Deserialize<'de> for OnLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(deserializer)?.as_str() {
            "notify" => Self::Notify,
            _ => Self::Stop,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Skill {
    pub id: SkillId,
    pub name: String,
    pub description: String,
    pub digest: String,
    pub size: u64,
    pub files: u32,
}

pub const SKILL_MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const SKILL_MAX_FILES: u32 = 2000;
pub const SKILL_DESCRIPTION_MAX: usize = 1024;
pub const SKILL_NAME_MAX: usize = 64;

pub fn machine_name(machines: &[Machine], machine: MachineId) -> String {
    machines
        .iter()
        .find(|m| m.id == machine)
        .map_or_else(|| machine.to_string(), |m| m.name.clone())
}

pub fn skill_name_ok(name: &str) -> bool {
    let name = name.as_bytes();
    (1..=SKILL_NAME_MAX).contains(&name.len())
        && (name[0].is_ascii_lowercase() || name[0].is_ascii_digit())
        && name
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

impl Skill {
    pub fn refusal(&self) -> Option<&'static str> {
        if !skill_name_ok(&self.name) {
            return Some("the skill name is not 1 to 64 lowercase letters, digits and hyphens");
        }
        if !(1..=SKILL_DESCRIPTION_MAX).contains(&self.description.chars().count()) {
            return Some("the skill description is not 1 to 1024 characters");
        }
        if self.digest.len() != 64
            || !self
                .digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Some("the skill digest is not 64 lowercase hex characters");
        }
        if self.size > SKILL_MAX_BYTES {
            return Some("the skill is larger than 10 MiB");
        }
        if !(1..=SKILL_MAX_FILES).contains(&self.files) {
            return Some("the skill does not hold 1 to 2000 files");
        }
        None
    }
}

pub const LEARNING_MAX_CHARS: usize = 500;

pub const LEARNING_TEXT_RULE: &str = "a learning is 1 to 500 characters";

pub fn learning_text(text: &str) -> Result<&str, &'static str> {
    let text = text.trim();
    let chars = text.chars().count();
    if chars == 0 || chars > LEARNING_MAX_CHARS {
        return Err(LEARNING_TEXT_RULE);
    }
    Ok(text)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Learning {
    pub text: String,
}

pub const LESSON_MAX_BYTES: usize = 4096;
pub const LESSONS_PER_SKILL: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Lesson {
    pub id: LessonId,
    pub skill: String,
    pub text: String,
    pub session: SessionId,
    pub project: Option<ProjectId>,
    pub at: u64,
    pub exported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Machine {
    pub id: MachineId,
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub key: Hex,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub login: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Limits {
    pub max_sessions: u32,
    #[serde(serialize_with = "crate::serialize_finite")]
    pub max_load_per_core: f64,
    pub min_free_disk: Bytes,
}

impl Limits {
    pub const NO_MAX_SESSIONS: u32 = u32::MAX;
    pub const NO_MAX_LOAD_PER_CORE: f64 = f64::MAX;
    pub const NO_MIN_FREE_DISK: Bytes = Bytes(0);
    pub const NONE: Limits = Limits {
        max_sessions: Self::NO_MAX_SESSIONS,
        max_load_per_core: Self::NO_MAX_LOAD_PER_CORE,
        min_free_disk: Self::NO_MIN_FREE_DISK,
    };

    pub fn or(&self, fleet: &Limits) -> Limits {
        Limits {
            max_sessions: if self.max_sessions == Self::NO_MAX_SESSIONS {
                fleet.max_sessions
            } else {
                self.max_sessions
            },
            max_load_per_core: if self.max_load_per_core == Self::NO_MAX_LOAD_PER_CORE {
                fleet.max_load_per_core
            } else {
                self.max_load_per_core
            },
            min_free_disk: if self.min_free_disk == Self::NO_MIN_FREE_DISK {
                fleet.min_free_disk
            } else {
                self.min_free_disk
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
