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
use crate::ids::{LessonId, MachineId, ProjectId, ScheduleId, SessionId, SkillId};
use crate::units::{Bytes, EpochMs};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CouncilLens {
    Correctness,
    ShippingRisk,
    Intent,
    #[serde(other)]
    Unknown,
}

impl CouncilLens {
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
            CouncilLens::Unknown => "unknown",
        }
    }

    pub fn labels(lenses: &[CouncilLens]) -> Vec<String> {
        let count =
            |lens: CouncilLens, of: &[CouncilLens]| of.iter().filter(|l| **l == lens).count();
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
}

impl CouncilSeat {
    fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.effort.is_none()
            && self.codex.is_none()
            && self.agent.is_none()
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[cfg_attr(any(test, feature = "ts"), ts(as = "CouncilSent"))]
#[serde(from = "CouncilSent", into = "CouncilSent")]
pub struct CouncilSettings {
    seats: Vec<LensSeat>,
}

impl Default for CouncilSettings {
    fn default() -> Self {
        CouncilSent::default().into()
    }
}

impl From<CouncilSent> for CouncilSettings {
    fn from(sent: CouncilSent) -> Self {
        if !sent.seats.is_empty() {
            return Self::of(sent.seats);
        }
        let seat = |lens, seat| LensSeat { lens, seat };
        Self {
            seats: vec![
                seat(CouncilLens::Correctness, sent.correctness),
                seat(CouncilLens::ShippingRisk, sent.shipping_risk),
                seat(CouncilLens::Intent, sent.intent),
            ],
        }
    }
}

impl From<CouncilSettings> for CouncilSent {
    fn from(council: CouncilSettings) -> Self {
        let mut sent = Self::default();
        if !council.one_per_lens() {
            sent.seats = council.seats;
            return sent;
        }
        for LensSeat { lens, seat } in council.seats {
            match lens {
                CouncilLens::Correctness => sent.correctness = seat,
                CouncilLens::ShippingRisk => sent.shipping_risk = seat,
                CouncilLens::Intent => sent.intent = seat,
                CouncilLens::Unknown => {}
            }
        }
        sent
    }
}

impl CouncilSettings {
    pub fn of(seats: Vec<LensSeat>) -> Self {
        if seats.is_empty() {
            return Self::default();
        }
        let mut council = Self { seats };
        if council.one_per_lens() {
            council.seats.sort_by_key(|entry| entry.lens as u8);
        }
        council
    }

    pub fn with(mut self, lens: CouncilLens, seat: CouncilSeat) -> Self {
        match self.seats.iter_mut().find(|entry| entry.lens == lens) {
            Some(entry) => entry.seat = seat,
            None => self.seats.push(LensSeat { lens, seat }),
        }
        Self::of(self.seats)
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
        self.seats.len() == CouncilLens::ALL.len()
            && CouncilLens::ALL
                .iter()
                .all(|lens| self.seats.iter().any(|entry| entry.lens == *lens))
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
        if protocol < crate::messages::LOGINS_SINCE {
            for factory in copy.project_factory.values_mut() {
                factory.legacy_login = true;
            }
            for entry in copy.overwritten.values_mut() {
                for value in [&mut entry.kept, &mut entry.lost].into_iter().flatten() {
                    if let SettingValue::ProjectFactory(factory) = value {
                        factory.legacy_login = true;
                    }
                }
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
                reason, conflict, ..
            } if protocol < crate::messages::REFUSED_FIELDS_SINCE => Outcome::Refused {
                reason,
                conflict,
                field: None,
                runs: Vec::new(),
            },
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
}

impl Family {
    pub const ALL: [Family; 15] = [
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
    ];

    pub fn since(self) -> u16 {
        match self {
            Family::Factory => crate::messages::MIN_PROTOCOL,
            Family::Host => crate::messages::HOSTS_SINCE,
            Family::Schedule => crate::messages::SCHEDULES_SINCE,
            Family::Skill => crate::messages::SKILLS_SINCE,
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
    #[serde(default, skip_serializing_if = "Follows::is_none")]
    pub follows: Follows,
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
}

impl Edit {
    pub fn for_protocol(self, protocol: u16) -> Edit {
        match self {
            Self::SetProjectFactory {
                project,
                mut factory,
                fields,
                keeps,
            } if protocol < crate::messages::LOGINS_SINCE => {
                factory.legacy_login = true;
                Self::SetProjectFactory {
                    project,
                    factory,
                    fields,
                    keeps,
                }
            }
            other => other,
        }
    }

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
            Self::SetCouncil { settings } => {
                EditValue::Sets(SettingValue::Council(settings.clone()))
            }
            Self::SetAway { settings } => EditValue::Sets(SettingValue::Away(settings.clone())),
            Self::SetFleetLimits {
                limits: Some(limits),
            } => EditValue::Sets(SettingValue::Limits(limits.clone())),
            Self::SetDismissed {
                dismissed: true, ..
            } => EditValue::Sets(SettingValue::Dismissed),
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
pub(crate) mod tests {
    use super::*;
    use crate::factory::{
        HostKind, HostOptions, HostSettings, IdentityKey, MergeQueue, ProjectHost, ProjectQueue,
        Provider, VimsOptions, VimsSettings,
    };
    use crate::{assert_round_trip, parse_error};

    mod known_efforts {
        use super::*;

        #[test]
        fn the_efforts_are_the_five_claude_code_takes_in_order() {
            assert_eq!(EFFORTS, ["low", "medium", "high", "xhigh", "max"]);
        }

        #[test]
        fn the_known_models_are_the_four_aliases_then_two_versions_of_each_family() {
            assert_eq!(
                KNOWN_MODELS.to_vec(),
                [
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
                ]
            );
        }

        #[test]
        fn is_effort_takes_each_listed_effort_exactly() {
            for effort in EFFORTS {
                assert!(is_effort(effort), "{effort}");
            }
            for effort in ["", "High", " high", "high ", "hihg", "ultra", "auto"] {
                assert!(!is_effort(effort), "{effort:?}");
            }
        }
    }

    mod schedule_effort {
        use super::*;

        #[test]
        fn a_schedule_with_an_effort_writes_it_and_reads_it_back() {
            let mut held = schedule(ProjectId::random());
            held.effort = Some("high".into());
            let written = serde_json::to_value(&held).unwrap();
            assert_eq!(written["effort"], "high", "{written}");
            let read: Schedule = serde_json::from_value(written).unwrap();
            assert_eq!(read, held);
        }

        #[test]
        fn a_schedule_with_no_effort_writes_no_effort_key() {
            let held = schedule(ProjectId::random());
            assert_eq!(held.effort, None);
            let written = serde_json::to_value(&held).unwrap();
            assert!(written.get("effort").is_none(), "{written}");
        }

        #[test]
        fn a_schedule_written_before_the_effort_reads_with_none() {
            let held = schedule(ProjectId::random());
            let mut written = serde_json::to_value(&held).unwrap();
            written.as_object_mut().unwrap().remove("effort");
            let read: Schedule = serde_json::from_value(written).unwrap();
            assert_eq!(read.effort, None);
            assert_eq!(read, held);
        }

        #[test]
        fn a_schedule_change_carries_its_effort_and_one_without_reads_with_none() {
            let change = Edit::ChangeSchedule {
                id: ScheduleId::random(),
                model: "sonnet".into(),
                prompt: "Triage the old issues.".into(),
                when: When::Day {
                    hour: Hour::new(15).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                effort: Some("max".into()),
                limit_minutes: None,
                on_limit: None,
            };
            let written = serde_json::to_value(&change).unwrap();
            assert_eq!(written["effort"], "max", "{written}");
            assert_eq!(
                serde_json::from_value::<Edit>(written.clone()).unwrap(),
                change
            );
            let mut older = written;
            older.as_object_mut().unwrap().remove("effort");
            let Edit::ChangeSchedule { effort, .. } = serde_json::from_value(older).unwrap() else {
                panic!("not a schedule change");
            };
            assert_eq!(effort, None);
            let Edit::ChangeSchedule {
                id,
                model,
                prompt,
                when,
                ..
            } = change
            else {
                unreachable!()
            };
            let none = Edit::ChangeSchedule {
                id,
                model,
                prompt,
                when,
                effort: None,
                limit_minutes: None,
                on_limit: None,
            };
            let written = serde_json::to_value(&none).unwrap();
            assert!(written.get("effort").is_none(), "{written}");
        }
    }

    mod removed_machines {
        use super::*;

        fn id(n: u128) -> MachineId {
            MachineId(uuid::Uuid::from_u128(n))
        }

        fn stamped(listed: &[u128], stamped: &[u128]) -> SharedSettings {
            SharedSettings {
                machines: listed
                    .iter()
                    .map(|n| Machine {
                        id: id(*n),
                        name: format!("m{n}"),
                        address: format!("100.64.0.{n}"),
                        key: Hex::default(),
                    })
                    .collect(),
                stamps: stamped
                    .iter()
                    .map(|n| {
                        (
                            StampKey::Setting(SettingKey::Machine(id(*n))),
                            Stamp { seq: 1, by: id(1) },
                        )
                    })
                    .chain([(
                        StampKey::Setting(SettingKey::Limits(id(5))),
                        Stamp { seq: 2, by: id(1) },
                    )])
                    .collect(),
                ..SharedSettings::default()
            }
        }

        #[test]
        fn a_machine_stamped_and_not_listed_is_removed_and_no_other_is() {
            let held = stamped(&[1, 2], &[1, 2, 3, 4]);
            assert_eq!(held.removed().collect::<Vec<_>>(), [id(3), id(4)]);
            assert!(held.is_removed(id(3)) && held.is_removed(id(4)));
            assert!(!held.is_removed(id(1)) && !held.is_removed(id(2)));
            assert!(!held.is_removed(id(5)));
            assert!(!held.is_removed(id(6)));
        }
    }

    mod machine_name {
        use super::*;

        #[test]
        fn a_machine_is_named_by_the_settings_else_by_its_id() {
            let settings = settings();
            let listed = settings.machines[1].id;
            assert_eq!(settings.machine_name(listed), "vps");
            let unknown = MachineId(uuid::Uuid::from_u128(0x5));
            assert_eq!(settings.machine_name(unknown), unknown.to_string());
        }
    }

    mod behind {
        use super::*;
        use crate::messages::{HOSTS_SINCE, SCHEDULES_SINCE};

        fn id(n: u128) -> MachineId {
            MachineId(uuid::Uuid::from_u128(n))
        }

        fn listing(ids: &[u128]) -> SharedSettings {
            SharedSettings {
                machines: ids
                    .iter()
                    .map(|n| Machine {
                        id: id(*n),
                        name: format!("m{n}"),
                        address: format!("100.64.0.{n}"),
                        key: Hex::default(),
                    })
                    .collect(),
                ..SharedSettings::default()
            }
        }

        fn speaking(protocols: &[(u128, u16)]) -> BTreeMap<MachineId, u16> {
            protocols.iter().map(|(n, p)| (id(*n), *p)).collect()
        }

        #[test]
        fn names_behind_lists_every_listed_peer_below_the_protocol_or_not_known() {
            let held = listing(&[1, 5, 6, 7]);
            let me = id(1);
            let below = HOSTS_SINCE - 1;
            let some = speaking(&[(1, below), (5, below), (6, HOSTS_SINCE), (9, below)]);
            assert_eq!(held.names_behind(me, &some, HOSTS_SINCE), ["m5", "m7"]);
            let all = speaking(&[(5, HOSTS_SINCE), (6, SCHEDULES_SINCE), (7, HOSTS_SINCE)]);
            assert!(held.names_behind(me, &all, HOSTS_SINCE).is_empty());
        }

        #[test]
        fn behind_names_the_first_listed_peer_below_the_protocol_or_not_known() {
            let held = listing(&[1, 5, 6]);
            let me = id(1);
            let below = HOSTS_SINCE - 1;
            assert_eq!(
                held.behind(
                    me,
                    &speaking(&[(5, HOSTS_SINCE), (6, SCHEDULES_SINCE)]),
                    HOSTS_SINCE
                ),
                None
            );
            assert_eq!(
                held.behind(me, &speaking(&[(5, below), (6, HOSTS_SINCE)]), HOSTS_SINCE),
                Some((id(5), Some(below)))
            );
            assert_eq!(
                held.behind(me, &speaking(&[(5, HOSTS_SINCE)]), HOSTS_SINCE),
                Some((id(6), None))
            );
            assert_eq!(
                held.behind(
                    me,
                    &speaking(&[(5, HOSTS_SINCE), (6, HOSTS_SINCE)]),
                    HOSTS_SINCE
                ),
                None
            );
            assert_eq!(
                held.behind(
                    me,
                    &speaking(&[(1, below), (5, HOSTS_SINCE), (6, HOSTS_SINCE)]),
                    HOSTS_SINCE
                ),
                None
            );
        }
    }

    #[test]
    fn only_a_key_that_is_not_factory_host_or_schedule_is_plain() {
        let plain = [
            SettingKey::Machine(MachineId::random()),
            SettingKey::Priority,
            SettingKey::Project(ProjectId::random()),
            SettingKey::Limits(MachineId::random()),
        ];
        let not_plain = [
            SettingKey::Factory,
            SettingKey::ProjectFactory(ProjectId::random()),
            SettingKey::Host(HostKind::Vims),
            SettingKey::ProjectHost(ProjectId::random()),
            SettingKey::Schedule(ScheduleId::random()),
            SettingKey::Skill(SkillId::random()),
            SettingKey::Lesson(LessonId([1; 16])),
            SettingKey::AccountOrder(Provider::Claude),
            SettingKey::AccountDisabled(Provider::Claude),
            SettingKey::AccountRemoved(Provider::Claude),
            SettingKey::AccountDefaults,
            SettingKey::Director,
            SettingKey::Learning(ProjectId::random(), 1),
            SettingKey::Paused(MachineId::random()),
            SettingKey::Council,
            SettingKey::Away,
            SettingKey::ProjectQueue(ProjectId::random()),
            SettingKey::Dismissed("factory_idle:one".into()),
        ];
        assert!(plain.iter().all(SettingKey::is_plain));
        assert!(not_plain.iter().all(|key| !key.is_plain()));
    }

    mod settings_family {
        use std::collections::BTreeSet;

        use super::*;
        use crate::messages::{
            ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, AWAY_SINCE, COUNCIL_SETTINGS_SINCE,
            DIRECTOR_SETTINGS_SINCE, DISMISSED_SINCE, FLEET_LIMITS_SINCE, HOSTS_SINCE,
            LEARNINGS_SINCE, LESSONS_SINCE, MACHINE_PAUSE_SINCE, MIN_PROTOCOL, PROTOCOL,
            QUEUE_RECORD_SINCE, SCHEDULES_SINCE, SKILLS_SINCE,
        };

        fn variant(key: &SettingKey) -> (&'static str, Option<Family>) {
            match key {
                SettingKey::Machine(_) => ("machine", None),
                SettingKey::Priority => ("priority", None),
                SettingKey::Project(_) => ("project", None),
                SettingKey::Limits(_) => ("limits", None),
                SettingKey::Factory => ("factory", Some(Family::Factory)),
                SettingKey::ProjectFactory(_) => ("project_factory", Some(Family::Factory)),
                SettingKey::Host(_) => ("host", Some(Family::Host)),
                SettingKey::ProjectHost(_) => ("project_host", Some(Family::Host)),
                SettingKey::Schedule(_) => ("schedule", Some(Family::Schedule)),
                SettingKey::Skill(_) => ("skill", Some(Family::Skill)),
                SettingKey::Lesson(_) => ("lesson", Some(Family::Lesson)),
                SettingKey::AccountOrder(Provider::Codex) => ("codex_order", Some(Family::Codex)),
                SettingKey::AccountOrder(_) => ("account_order", Some(Family::Account)),
                SettingKey::AccountDisabled(Provider::Codex) => {
                    ("codex_disabled", Some(Family::Codex))
                }
                SettingKey::AccountDisabled(_) => ("account_disabled", Some(Family::Account)),
                SettingKey::AccountRemoved(Provider::Codex) => {
                    ("codex_removed", Some(Family::Codex))
                }
                SettingKey::AccountRemoved(_) => ("account_removed", Some(Family::Account)),
                SettingKey::AccountDefaults => ("account_defaults", Some(Family::Account)),
                SettingKey::Director => ("director", Some(Family::Director)),
                SettingKey::Learning(..) => ("learning", Some(Family::Learning)),
                SettingKey::Paused(_) => ("paused", Some(Family::Pause)),
                SettingKey::Council => ("council", Some(Family::Council)),
                SettingKey::Away => ("away", Some(Family::Away)),
                SettingKey::ProjectQueue(_) => ("project_queue", Some(Family::Queue)),
                SettingKey::Dismissed(_) => ("dismissed", Some(Family::Dismissed)),
                SettingKey::FleetLimits => ("fleet_limits", Some(Family::FleetLimits)),
            }
        }

        const VARIANTS: usize = 26;

        fn account_values(held: &ProviderAccounts) -> usize {
            usize::from(!held.order.is_empty())
                + usize::from(!held.disabled.is_empty())
                + usize::from(!held.removed.is_empty())
        }

        fn held(settings: &SharedSettings, family: Family) -> (usize, BTreeMap<MachineId, u64>) {
            let (values, seen) = match family {
                Family::Factory => (
                    usize::from(settings.factory.is_some()) + settings.project_factory.len(),
                    &settings.factory_seen,
                ),
                Family::Host => (
                    settings.host.len() + settings.project_host.len(),
                    &settings.host_seen,
                ),
                Family::Schedule => (settings.schedules.len(), &settings.schedule_seen),
                Family::Skill => (settings.skills.len(), &settings.skill_seen),
                Family::Lesson => (settings.lessons.len(), &settings.lesson_seen),
                Family::Account => (
                    settings
                        .accounts
                        .providers
                        .iter()
                        .filter(|(provider, _)| **provider != Provider::Codex)
                        .map(|(_, held)| account_values(held))
                        .sum::<usize>()
                        + usize::from(settings.accounts.defaults.is_some()),
                    &settings.account_seen,
                ),
                Family::Director => (
                    usize::from(!settings.director.is_default()),
                    &settings.director_seen,
                ),
                Family::Learning => (
                    settings.learnings.values().map(BTreeMap::len).sum(),
                    &settings.learning_seen,
                ),
                Family::Pause => (settings.paused.len(), &settings.pause_seen),
                Family::Council => (
                    usize::from(!settings.council.is_default()),
                    &settings.council_seen,
                ),
                Family::Away => (usize::from(settings.away.is_some()), &settings.away_seen),
                Family::Codex => (
                    settings
                        .accounts
                        .providers
                        .get(&Provider::Codex)
                        .map_or(0, account_values),
                    &settings.codex_seen,
                ),
                Family::Queue => (
                    settings
                        .project_factory
                        .values()
                        .filter(|factory| factory.queue() != ProjectQueue::default())
                        .count(),
                    &settings.queue_seen,
                ),
                Family::Dismissed => (settings.dismissed.len(), &settings.dismissed_seen),
                Family::FleetLimits => (
                    usize::from(settings.fleet_limits.is_some()),
                    &settings.fleet_limits_seen,
                ),
            };
            (values, (**seen).clone())
        }

        fn every_key_and_family() -> SharedSettings {
            let mut settings = super::away::settings_with_away();
            super::account_setting::hold_codex(&mut settings);
            super::project_queue::hold_queue(&mut settings);
            super::dismissed::hold_dismissed(&mut settings);
            super::fleet_limits::hold(&mut settings);
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            let project = settings.projects[0].id;
            let plain = [
                SettingKey::Machine(mac),
                SettingKey::Priority,
                SettingKey::Project(project),
                SettingKey::Limits(mac),
            ];
            for (seq, key) in (70..).zip(plain) {
                settings
                    .stamps
                    .insert(StampKey::Setting(key.clone()), Stamp { seq, by: vps });
                settings
                    .stamps
                    .insert(StampKey::Overwritten(key.clone()), Stamp { seq, by: vps });
                settings.overwritten.insert(
                    key,
                    Overwritten {
                        kept: None,
                        lost: None,
                        lost_stamp: Stamp { seq: 1, by: mac },
                    },
                );
            }
            *settings.factory_seen = [(mac, 46), (vps, 12)].into();
            settings.seq = 73;
            settings
        }

        #[test]
        fn the_fixture_holds_a_value_a_stamp_and_an_item_for_every_key_and_a_seen_for_every_family()
        {
            let settings = every_key_and_family();
            let names = |keys: Vec<&SettingKey>| -> BTreeSet<&'static str> {
                keys.into_iter().map(|key| variant(key).0).collect()
            };
            let set: Vec<&SettingKey> = settings
                .stamps
                .keys()
                .filter_map(|key| match key {
                    StampKey::Setting(key) => Some(key),
                    StampKey::Overwritten(_) => None,
                })
                .collect();
            let over: Vec<&SettingKey> = settings
                .stamps
                .keys()
                .filter_map(|key| match key {
                    StampKey::Overwritten(key) => Some(key),
                    StampKey::Setting(_) => None,
                })
                .collect();
            assert_eq!(names(set).len(), VARIANTS);
            assert_eq!(names(over).len(), VARIANTS);
            assert_eq!(names(settings.overwritten.keys().collect()).len(), VARIANTS);
            for family in Family::ALL {
                let (values, seen) = held(&settings, family);
                assert!(values > 0 && !seen.is_empty(), "{family:?}");
            }
        }

        #[test]
        fn each_key_belongs_to_its_family_and_a_plain_key_to_none() {
            let settings = every_key_and_family();
            for key in settings.overwritten.keys() {
                let family = variant(key).1;
                assert_eq!(key.family(), family, "{key}");
                assert_eq!(key.is_plain(), family.is_none(), "{key}");
                assert_eq!(key.is_factory(), family == Some(Family::Factory), "{key}");
                assert_eq!(key.is_host(), family == Some(Family::Host), "{key}");
                assert_eq!(key.is_schedule(), family == Some(Family::Schedule), "{key}");
                assert_eq!(key.is_skill(), family == Some(Family::Skill), "{key}");
                assert_eq!(key.is_lesson(), family == Some(Family::Lesson), "{key}");
                assert_eq!(
                    key.is_account(),
                    matches!(family, Some(Family::Account | Family::Codex)),
                    "{key}"
                );
                assert_eq!(key.is_director(), family == Some(Family::Director), "{key}");
                assert_eq!(key.is_learning(), family == Some(Family::Learning), "{key}");
                assert_eq!(key.is_pause(), family == Some(Family::Pause), "{key}");
                assert_eq!(key.is_council(), family == Some(Family::Council), "{key}");
                assert_eq!(key.is_away(), family == Some(Family::Away), "{key}");
                assert_eq!(
                    key.since(),
                    family.map_or(MIN_PROTOCOL, Family::since),
                    "{key}"
                );
            }
        }

        #[test]
        fn every_family_is_carried_by_today_s_protocol_and_they_rise_in_order() {
            assert_eq!(
                Family::ALL,
                [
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
                ]
            );
            assert_eq!(
                Family::ALL.map(Family::since),
                [
                    MIN_PROTOCOL,
                    HOSTS_SINCE,
                    SCHEDULES_SINCE,
                    SKILLS_SINCE,
                    LESSONS_SINCE,
                    ACCOUNTS_SINCE,
                    DIRECTOR_SETTINGS_SINCE,
                    LEARNINGS_SINCE,
                    MACHINE_PAUSE_SINCE,
                    COUNCIL_SETTINGS_SINCE,
                    AWAY_SINCE,
                    AGENT_PROVIDERS_SINCE,
                    QUEUE_RECORD_SINCE,
                    DISMISSED_SINCE,
                    FLEET_LIMITS_SINCE,
                ]
            );
            assert_eq!(
                Family::ALL.map(Family::name),
                [
                    "factory",
                    "host",
                    "schedule",
                    "skill",
                    "lesson",
                    "account",
                    "director",
                    "learning",
                    "machine pause",
                    "council",
                    "away",
                    "Codex account",
                    "merge queue",
                    "dismissed card",
                    "fleet limit"
                ]
            );
            for family in Family::ALL {
                assert!(family.since() <= PROTOCOL, "{family:?}");
                assert!(family.since() >= MIN_PROTOCOL, "{family:?}");
            }
            for pair in Family::ALL.windows(2) {
                assert!(pair[0].since() < pair[1].since(), "{pair:?}");
            }
        }

        #[test]
        fn a_copy_for_each_protocol_holds_only_the_keys_and_families_it_carries() {
            let settings = every_key_and_family();
            for protocol in MIN_PROTOCOL..=PROTOCOL {
                let copy = settings.for_protocol(protocol);
                let carried = |key: &SettingKey| key.since() <= protocol;
                let stamps: BTreeSet<&StampKey> = settings
                    .stamps
                    .keys()
                    .filter(|key| carried(key.setting()))
                    .collect();
                assert_eq!(
                    copy.stamps.keys().collect::<BTreeSet<_>>(),
                    stamps,
                    "protocol {protocol}"
                );
                let items: BTreeSet<&SettingKey> = settings
                    .overwritten
                    .keys()
                    .filter(|key| carried(key))
                    .collect();
                assert_eq!(
                    copy.overwritten.keys().collect::<BTreeSet<_>>(),
                    items,
                    "protocol {protocol}"
                );
                for family in Family::ALL {
                    if family.since() > protocol {
                        assert_eq!(
                            held(&copy, family),
                            (0, BTreeMap::new()),
                            "protocol {protocol}, {family:?}"
                        );
                    } else {
                        assert_eq!(
                            held(&copy, family),
                            held(&settings, family),
                            "protocol {protocol}, {family:?}"
                        );
                    }
                }
                assert_eq!(copy.seen, settings.seen, "protocol {protocol}");
                assert_eq!(copy.machines, settings.machines, "protocol {protocol}");
            }
        }

        #[test]
        fn clearing_a_family_empties_its_fields_and_its_seen_and_nothing_else() {
            let settings = every_key_and_family();
            for family in Family::ALL {
                let mut copy = settings.clone();
                copy.clear_family(family);
                assert_eq!(held(&copy, family), (0, BTreeMap::new()), "{family:?}");
                let inside = |other| (family, other) == (Family::Factory, Family::Queue);
                for other in Family::ALL.into_iter().filter(|other| *other != family) {
                    let before = held(&settings, other);
                    let after = held(&copy, other);
                    if inside(other) {
                        assert_eq!(after, (0, before.1), "{family:?}");
                    } else {
                        assert_eq!(after, before, "{family:?}");
                    }
                }
                assert_eq!(copy.stamps, settings.stamps, "{family:?}");
                assert_eq!(copy.overwritten, settings.overwritten, "{family:?}");
                assert_eq!(copy.seen, settings.seen, "{family:?}");
            }
        }

        #[test]
        fn a_family_s_seen_is_read_and_written_through_seen_of_and_seen_mut() {
            let mut settings = every_key_and_family();
            let mac = settings.machines[0].id;
            for (seq, family) in (100..).zip(Family::ALL) {
                assert_eq!(*settings.seen_of(family), held(&settings, family).1);
                settings.seen_mut(family).insert(mac, seq);
                assert_eq!(held(&settings, family).1.get(&mac), Some(&seq));
            }
            assert_eq!(settings.factory_seen.get(&mac), Some(&100));
            assert_eq!(settings.lesson_seen.get(&mac), Some(&104));
            assert_eq!(settings.account_seen.get(&mac), Some(&105));
            assert_eq!(settings.director_seen.get(&mac), Some(&106));
            assert_eq!(settings.learning_seen.get(&mac), Some(&107));
            assert_eq!(settings.council_seen.get(&mac), Some(&109));
            assert_eq!(settings.codex_seen.get(&mac), Some(&111));
        }
    }

    #[test]
    fn a_host_kind_name_is_never_read_as_a_project_id() {
        for kind in HostKind::ALL {
            assert!(
                kind.as_str().parse::<uuid::Uuid>().is_err(),
                "{kind} parses as an id"
            );
            let key = format!("host:{kind}").parse::<SettingKey>().unwrap();
            assert_eq!(key, SettingKey::Host(*kind));
            assert_eq!(key.to_string(), format!("host:{kind}"));
        }
        let project = ProjectId::random();
        let key = format!("host:{project}").parse::<SettingKey>().unwrap();
        assert_eq!(key, SettingKey::ProjectHost(project));
    }

    #[test]
    fn an_hour_is_zero_to_23_and_written_as_a_bare_number() {
        for hour in [0u8, 9, 23] {
            let read: Hour = serde_json::from_str(&hour.to_string()).unwrap();
            assert_eq!(read.get(), hour);
            assert_eq!(Hour::new(hour), Some(read));
            assert_eq!(serde_json::to_string(&read).unwrap(), hour.to_string());
        }
        for hour in [24u8, 25, 255] {
            assert_eq!(Hour::new(hour), None);
            let error = parse_error::<Hour>(&hour.to_string());
            assert!(error.contains(&hour.to_string()), "{error}");
            assert!(error.contains("0 to 23"), "{error}");
        }
        assert!(serde_json::from_str::<Hour>("-1").is_err());
        assert!(serde_json::from_str::<Hour>("256").is_err());
        assert!(serde_json::from_str::<Hour>("\"9\"").is_err());
    }

    #[test]
    fn a_minute_is_zero_to_59_and_written_as_a_bare_number() {
        for minute in [0u8, 30, 59] {
            let read: Minute = serde_json::from_str(&minute.to_string()).unwrap();
            assert_eq!(read.get(), minute);
            assert_eq!(Minute::new(minute), Some(read));
            assert_eq!(serde_json::to_string(&read).unwrap(), minute.to_string());
        }
        for minute in [60u8, 61, 255] {
            assert_eq!(Minute::new(minute), None);
            let error = parse_error::<Minute>(&minute.to_string());
            assert!(error.contains(&minute.to_string()), "{error}");
            assert!(error.contains("0 to 59"), "{error}");
        }
        assert!(serde_json::from_str::<Minute>("-1").is_err());
    }

    #[test]
    fn a_schedule_time_out_of_range_is_refused_on_read_and_written_as_before() {
        let day = When::Day {
            hour: Hour::new(23).unwrap(),
            minute: Minute::new(59).unwrap(),
        };
        let json = serde_json::json!({ "every": "day", "hour": 23, "minute": 59 });
        assert_eq!(serde_json::to_value(day).unwrap(), json);
        assert_eq!(serde_json::from_value::<When>(json).unwrap(), day);
        for refused in [
            serde_json::json!({ "every": "day", "hour": 24, "minute": 0 }),
            serde_json::json!({ "every": "weekday", "hour": 9, "minute": 60 }),
            serde_json::json!({ "every": "week", "day": "mon", "hour": 200, "minute": 0 }),
        ] {
            assert!(
                serde_json::from_value::<When>(refused.clone()).is_err(),
                "{refused}"
            );
        }
    }

    pub(crate) fn settings() -> SharedSettings {
        let mac = MachineId::random();
        let vps = MachineId::random();
        SharedSettings {
            seq: 42,
            machines: vec![
                Machine {
                    id: mac,
                    name: "trilogy-mac".into(),
                    address: "100.64.0.1".into(),
                    key: Hex::default(),
                },
                Machine {
                    id: vps,
                    name: "vps".into(),
                    address: "100.64.0.2".into(),
                    key: Hex::default(),
                },
            ],
            priority: vec![vps, mac],
            projects: vec![Project {
                id: ProjectId::random(),
                name: "foundry".into(),
                repo: "https://github.com/original-solutions/foundry.git".into(),
            }],
            limits: [(
                mac,
                Limits {
                    max_sessions: 6,
                    max_load_per_core: 1.0,
                    min_free_disk: Bytes(20 * 1024 * 1024 * 1024),
                },
            )]
            .into(),
            stamps: [
                (
                    StampKey::Setting(SettingKey::Machine(mac)),
                    Stamp { seq: 40, by: vps },
                ),
                (
                    StampKey::Setting(SettingKey::Priority),
                    Stamp { seq: 42, by: mac },
                ),
                (
                    StampKey::Overwritten(SettingKey::Limits(vps)),
                    Stamp { seq: 41, by: vps },
                ),
            ]
            .into(),
            seen: [(mac, 42), (vps, 41)].into(),
            overwritten: [(
                SettingKey::Limits(vps),
                Overwritten {
                    kept: None,
                    lost: Some(SettingValue::Limits(Limits {
                        max_sessions: 2,
                        max_load_per_core: 0.5,
                        min_free_disk: Bytes(1),
                    })),
                    lost_stamp: Stamp { seq: 40, by: vps },
                },
            )]
            .into(),
            numbered: [(EditId::random(), Stamp { seq: 42, by: mac })].into(),
            factory: None,
            pool_stamp: Stamp::NONE,
            defaults_stamp: Stamp::NONE,
            defaults_origin: Stamp::NONE,
            project_factory: BTreeMap::new(),
            own_stamps: BTreeMap::new(),
            factory_seen: Box::default(),
            host: BTreeMap::new(),
            project_host: BTreeMap::new(),
            host_seen: Box::default(),
            schedules: BTreeMap::new(),
            schedule_seen: Box::default(),
            skills: BTreeMap::new(),
            skill_seen: Box::default(),
            lessons: BTreeMap::new(),
            lesson_seen: Box::default(),
            accounts: AccountSettings::default(),
            account_seen: Box::default(),
            director: DirectorSettings::default(),
            director_seen: Box::default(),
            learnings: BTreeMap::new(),
            learning_seen: Box::default(),
            paused: BTreeSet::new(),
            pause_seen: Box::default(),
            council: CouncilSettings::default(),
            council_seen: Box::default(),
            away: None,
            away_seen: Box::default(),
            codex_seen: Box::default(),
            queue_seen: Box::default(),
            dismissed: BTreeSet::new(),
            dismissed_seen: Box::default(),
            fleet_limits: None,
            fleet_limits_seen: Box::default(),
        }
    }

    #[test]
    fn a_project_is_found_by_its_id_and_an_unknown_id_finds_none() {
        let settings = settings();
        let held = &settings.projects[0];
        assert_eq!(settings.project(held.id), Some(held));
        assert_eq!(settings.project(ProjectId::random()), None);
    }

    #[test]
    fn a_project_is_found_by_its_name_trimmed_and_in_any_case() {
        let mut settings = settings();
        settings.projects[0].name = " Foundry ".into();
        let id = settings.projects[0].id;
        for name in ["foundry", "  FOUNDRY", "fOuNdRy\t"] {
            assert_eq!(
                settings.project_named(name).map(|p| p.id),
                Some(id),
                "{name:?}"
            );
        }
        for name in ["found", "foundry2", "", "foun dry"] {
            assert_eq!(settings.project_named(name), None, "{name:?}");
        }
    }

    #[test]
    fn a_projects_priority_is_its_factory_settings_or_normal_without_one() {
        let mut settings = settings();
        let id = settings.projects[0].id;
        assert_eq!(settings.priority_of(id), Priority::Normal);
        settings.project_factory.insert(
            id,
            ProjectFactory {
                priority: Priority::High,
                ..Default::default()
            },
        );
        assert_eq!(settings.priority_of(id), Priority::High);
        settings.project_factory.get_mut(&id).unwrap().priority = Priority::Low;
        assert_eq!(settings.priority_of(id), Priority::Low);
    }

    #[test]
    fn settings_round_trip() {
        assert_round_trip(&settings());
        assert_round_trip(&SharedSettings::default());
    }

    #[test]
    fn limits_are_keyed_by_machine_id() {
        let settings = settings();
        let json = serde_json::to_value(&settings).unwrap();
        let mac = settings.machines[0].id.to_string();
        assert_eq!(json["limits"][&mac]["max_sessions"], 6);
    }

    #[test]
    fn an_unknown_field_is_ignored() {
        let settings = settings();
        let mut json = serde_json::to_value(&settings).unwrap();
        json["added_later"] = serde_json::json!([]);
        json["machines"][0]["added_later"] = serde_json::json!({});
        json["projects"][0]["added_later"] = serde_json::json!(0);
        let mac = settings.machines[0].id.to_string();
        json["limits"][&mac]["added_later"] = serde_json::json!(null);
        let back: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn settings_read_from_their_wire_form() {
        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let project = "11111111-1111-4111-8111-111111111111";
        let json = format!(
            r#"{{"seq":3,"machines":[{{"id":"{mac}","name":"m","address":"100.64.0.1"}}],"priority":["{mac}"],"projects":[{{"id":"{project}","name":"p","repo":"r"}}],"limits":{{"{mac}":{{"max_sessions":2,"max_load_per_core":1.5,"min_free_disk":10}}}}}}"#
        );
        let mac = MachineId(mac.parse().unwrap());
        let expected = SharedSettings {
            seq: 3,
            machines: vec![Machine {
                id: mac,
                name: "m".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            }],
            priority: vec![mac],
            projects: vec![Project {
                id: ProjectId(project.parse().unwrap()),
                name: "p".into(),
                repo: "r".into(),
            }],
            limits: [(
                mac,
                Limits {
                    max_sessions: 2,
                    max_load_per_core: 1.5,
                    min_free_disk: Bytes(10),
                },
            )]
            .into(),
            ..SharedSettings::default()
        };
        assert_eq!(
            serde_json::from_str::<SharedSettings>(&json).unwrap(),
            expected
        );
    }

    #[test]
    fn a_machine_carries_its_public_key_through_the_json_round_trip() {
        let machine = Machine {
            id: MachineId::random(),
            name: "personal-mac".into(),
            address: "100.91.54.18".into(),
            key: Hex::of(&[0xab; 32]),
        };
        assert_round_trip(&machine);
        let json = serde_json::to_value(&machine).unwrap();
        assert_eq!(json["key"], "ab".repeat(32));
    }

    #[test]
    fn a_machine_from_an_older_machine_reads_with_an_empty_key() {
        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let json = format!(r#"{{"id":"{mac}","name":"m","address":"100.64.0.1"}}"#);
        let read: Machine = serde_json::from_str(&json).unwrap();
        assert_eq!(
            read,
            Machine {
                id: MachineId(mac.parse().unwrap()),
                name: "m".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            }
        );
    }

    #[test]
    fn the_older_form_without_stamps_still_reads() {
        let json = r#"{"seq":7,"machines":[],"priority":[],"projects":[],"limits":{}}"#;
        let read: SharedSettings = serde_json::from_str(json).unwrap();
        assert_eq!(
            read,
            SharedSettings {
                seq: 7,
                ..SharedSettings::default()
            }
        );
        assert!(read.stamps.is_empty() && read.seen.is_empty() && read.overwritten.is_empty());
        assert!(read.numbered.is_empty());
    }

    #[test]
    fn stamped_settings_read_from_their_wire_form() {
        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let edit = "22222222-2222-4222-8222-222222222222";
        let json = format!(
            r#"{{"seq":5,"machines":[],"priority":[],"projects":[],"limits":{{}},
                "stamps":{{"priority":{{"seq":5,"by":"{mac}"}},"overwritten:limits:{mac}":{{"seq":4,"by":"{mac}"}}}},
                "seen":{{"{mac}":5}},
                "numbered":{{"{edit}":{{"seq":5,"by":"{mac}"}}}},
                "overwritten":{{"limits:{mac}":{{"kept":{{"setting":"priority","value":["{mac}"]}},"lost":null,"lost_stamp":{{"seq":3,"by":"{mac}"}}}}}}}}"#
        );
        let id = MachineId(mac.parse().unwrap());
        let read: SharedSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(
            read.stamps[&StampKey::Setting(SettingKey::Priority)],
            Stamp { seq: 5, by: id }
        );
        assert_eq!(
            read.stamps[&StampKey::Overwritten(SettingKey::Limits(id))],
            Stamp { seq: 4, by: id }
        );
        assert_eq!(read.seen, [(id, 5)].into());
        assert_eq!(
            read.numbered,
            [(EditId(edit.parse().unwrap()), Stamp { seq: 5, by: id })].into()
        );
        assert_eq!(
            read.overwritten[&SettingKey::Limits(id)],
            Overwritten {
                kept: Some(SettingValue::Priority(vec![id])),
                lost: None,
                lost_stamp: Stamp { seq: 3, by: id },
            }
        );
    }

    #[test]
    fn a_setting_key_is_written_as_text_and_read_back() {
        let id = MachineId::random();
        let project = ProjectId::random();
        let keys = [
            (SettingKey::Machine(id), format!("machine:{id}")),
            (SettingKey::Priority, "priority".to_owned()),
            (SettingKey::Project(project), format!("project:{project}")),
            (SettingKey::Limits(id), format!("limits:{id}")),
        ];
        for (key, text) in keys {
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            let stamp_key = StampKey::Setting(key.clone());
            assert_eq!(stamp_key.to_string(), text);
            assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
            assert_round_trip(&stamp_key);
            let item = StampKey::Overwritten(key);
            let text = format!("overwritten:{text}");
            assert_eq!(item.to_string(), text);
            assert_eq!(text.parse::<StampKey>().unwrap(), item);
            assert_round_trip(&item);
        }
    }

    #[test]
    fn a_setting_key_that_names_nothing_is_refused() {
        let id = MachineId::random();
        for text in [
            "".to_owned(),
            "gossip".to_owned(),
            "machine:not-a-uuid".to_owned(),
            "priority:x".to_owned(),
            format!("overwritten:overwritten:machine:{id}"),
            "overwritten:".to_owned(),
        ] {
            assert!(text.parse::<SettingKey>().is_err(), "{text}");
            parse_error::<SettingKey>(&format!("\"{text}\""));
            assert!(text.parse::<StampKey>().is_err(), "{text}");
            parse_error::<StampKey>(&format!("\"{text}\""));
        }
        let item = format!("overwritten:machine:{id}");
        assert!(item.parse::<SettingKey>().is_err(), "{item}");
        parse_error::<Edit>(&format!(r#"{{"kind":"dismiss","setting":"{item}"}}"#));
    }

    #[test]
    fn a_higher_seq_beats_and_an_equal_seq_goes_to_the_lower_machine() {
        let low = MachineId(uuid::Uuid::from_u128(1));
        let high = MachineId(uuid::Uuid::from_u128(2));
        assert!(Stamp { seq: 3, by: high } > Stamp { seq: 2, by: low });
        assert!(Stamp { seq: 2, by: low } > Stamp { seq: 2, by: high });
        assert!(Stamp { seq: 1, by: high } > Stamp::NONE);
        assert_eq!(Stamp::default(), Stamp::NONE);
    }

    #[test]
    fn each_edit_names_its_setting_and_the_value_it_leaves() {
        let settings = settings();
        let machine = settings.machines[0].clone();
        let project = settings.projects[0].clone();
        let limits = settings.limits[&machine.id].clone();
        let edits = [
            (
                Edit::SetMachine {
                    machine: machine.clone(),
                    protocol: None,
                },
                StampKey::Setting(SettingKey::Machine(machine.id)),
                EditValue::Sets(SettingValue::Machine(machine.clone())),
            ),
            (
                Edit::RemoveMachine { id: machine.id },
                StampKey::Setting(SettingKey::Machine(machine.id)),
                EditValue::Removes,
            ),
            (
                Edit::Priority {
                    order: settings.priority.clone(),
                },
                StampKey::Setting(SettingKey::Priority),
                EditValue::Sets(SettingValue::Priority(settings.priority.clone())),
            ),
            (
                Edit::SetProject {
                    project: project.clone(),
                },
                StampKey::Setting(SettingKey::Project(project.id)),
                EditValue::Sets(SettingValue::Project(project.clone())),
            ),
            (
                Edit::RemoveProject { id: project.id },
                StampKey::Setting(SettingKey::Project(project.id)),
                EditValue::Removes,
            ),
            (
                Edit::SetLimits {
                    machine: machine.id,
                    limits: limits.clone(),
                },
                StampKey::Setting(SettingKey::Limits(machine.id)),
                EditValue::Sets(SettingValue::Limits(limits)),
            ),
            (
                Edit::RemoveLimits {
                    machine: machine.id,
                },
                StampKey::Setting(SettingKey::Limits(machine.id)),
                EditValue::Removes,
            ),
            (
                Edit::Dismiss {
                    setting: SettingKey::Priority,
                },
                StampKey::Overwritten(SettingKey::Priority),
                EditValue::Removes,
            ),
        ];
        for (edit, key, value) in edits {
            assert_eq!(edit.key(), key, "{edit:?}");
            assert_eq!(edit.value(), value, "{edit:?}");
            assert_round_trip(&edit);
        }
    }

    #[test]
    fn an_edit_reads_from_its_wire_form() {
        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let id = MachineId(mac.parse().unwrap());
        let cases = [
            (
                format!(r#"{{"kind":"remove_machine","id":"{mac}"}}"#),
                Edit::RemoveMachine { id },
            ),
            (
                format!(r#"{{"kind":"priority","order":["{mac}"]}}"#),
                Edit::Priority { order: vec![id] },
            ),
            (
                format!(r#"{{"kind":"dismiss","setting":"limits:{mac}"}}"#),
                Edit::Dismiss {
                    setting: SettingKey::Limits(id),
                },
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(serde_json::from_str::<Edit>(&json).expect(&json), expected);
        }
    }

    #[test]
    fn an_edit_id_and_each_outcome_round_trip_and_read_from_their_wire_form() {
        let edit = EditId::random();
        assert_round_trip(&edit);
        assert_eq!(serde_json::to_value(edit).unwrap(), edit.to_string());
        assert_ne!(EditId::random(), edit);

        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let by = MachineId(mac.parse().unwrap());
        let cases = [
            (
                format!(r#"{{"kind":"numbered","stamp":{{"seq":9,"by":"{mac}"}}}}"#),
                Outcome::Numbered {
                    stamp: Stamp { seq: 9, by },
                },
            ),
            (
                r#"{"kind":"refused","reason":"it could not be stored"}"#.to_owned(),
                Outcome::Refused {
                    reason: "it could not be stored".into(),
                    conflict: false,
                    field: None,
                    runs: Vec::new(),
                },
            ),
            (
                r#"{"kind":"refused","reason":"another has that name","conflict":true}"#.to_owned(),
                Outcome::Refused {
                    reason: "another has that name".into(),
                    conflict: true,
                    field: None,
                    runs: Vec::new(),
                },
            ),
            (
                r#"{"kind":"refused","reason":"no","conflict":true,"field":"template"}"#.to_owned(),
                Outcome::Refused {
                    reason: "no".into(),
                    conflict: true,
                    field: Some("template".into()),
                    runs: Vec::new(),
                },
            ),
        ];
        for (json, expected) in cases {
            assert_round_trip(&expected);
            assert_eq!(
                serde_json::from_str::<Outcome>(&json).expect(&json),
                expected
            );
            assert_eq!(serde_json::to_string(&expected).unwrap(), json);
        }
    }

    #[test]
    fn a_refusal_lists_its_runs_only_on_a_link_at_refused_runs_since_or_later() {
        let runs = vec![crate::factory::UnendedRun {
            run: crate::factory::RunId::new("Trilogy-Care/portal", 5, 1).unwrap(),
            step: "stuck".into(),
        }];
        let refused = Outcome::Refused {
            reason: "no".into(),
            conflict: true,
            field: Some("on".into()),
            runs,
        };
        assert_eq!(
            refused
                .clone()
                .for_protocol(crate::messages::REFUSED_RUNS_SINCE),
            refused
        );
        let json = serde_json::to_string(&refused).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"refused","reason":"no","conflict":true,"field":"on","runs":[{"run":"trilogy-care__portal__5__1","step":"stuck"}]}"#
        );
        assert_eq!(serde_json::from_str::<Outcome>(&json).unwrap(), refused);
        assert_eq!(
            refused
                .clone()
                .for_protocol(crate::messages::REFUSED_RUNS_SINCE - 1),
            Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: Some("on".into()),
                runs: Vec::new(),
            }
        );
        assert_eq!(
            refused.for_protocol(crate::messages::REFUSED_FIELDS_SINCE - 1),
            Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: None,
                runs: Vec::new(),
            }
        );
    }

    #[test]
    fn a_refusal_in_full_is_a_plain_refusal_on_a_link_below_agent_providers() {
        for conflict in [false, true] {
            let refused = Outcome::RefusedInFull {
                sentence: "Update it.".into(),
                conflict,
            };
            let json = serde_json::to_string(&refused).unwrap();
            assert_eq!(serde_json::from_str::<Outcome>(&json).unwrap(), refused);
            assert_eq!(
                refused
                    .clone()
                    .for_protocol(crate::messages::AGENT_PROVIDERS_SINCE),
                refused
            );
            for protocol in [0, crate::messages::AGENT_PROVIDERS_SINCE - 1] {
                assert_eq!(
                    refused.clone().for_protocol(protocol),
                    Outcome::Refused {
                        reason: "Update it.".into(),
                        conflict,
                        field: None,
                        runs: Vec::new(),
                    }
                );
            }
        }
    }

    #[test]
    fn a_refusal_names_its_field_only_on_a_link_at_protocol_10_or_later() {
        let refused = Outcome::Refused {
            reason: "no".into(),
            conflict: false,
            field: Some("owners".into()),
            runs: Vec::new(),
        };
        assert_eq!(
            refused
                .clone()
                .for_protocol(crate::messages::REFUSED_FIELDS_SINCE),
            refused
        );
        assert_eq!(refused.clone().for_protocol(u16::MAX), refused);
        let older = refused
            .clone()
            .for_protocol(crate::messages::REFUSED_FIELDS_SINCE - 1);
        assert_eq!(
            older,
            Outcome::Refused {
                reason: "no".into(),
                conflict: false,
                field: None,
                runs: Vec::new(),
            }
        );
        assert_eq!(
            serde_json::to_string(&older).unwrap(),
            r#"{"kind":"refused","reason":"no"}"#
        );
        assert_eq!(
            serde_json::from_str::<Outcome>(r#"{"kind":"refused","reason":"no"}"#).unwrap(),
            older
        );
        let numbered = Outcome::Numbered {
            stamp: Stamp {
                seq: 1,
                by: MachineId::random(),
            },
        };
        assert_eq!(
            numbered.clone().for_protocol(crate::messages::MIN_PROTOCOL),
            numbered
        );
    }

    #[test]
    fn a_non_finite_load_limit_cannot_be_written() {
        let mut settings = settings();
        let mac = settings.machines[0].id;
        for load in [f64::NAN, f64::INFINITY] {
            settings.limits.get_mut(&mac).unwrap().max_load_per_core = load;
            assert!(serde_json::to_string(&settings).is_err(), "{load}");
        }
    }

    pub(crate) fn factory_settings() -> FactorySettings {
        FactorySettings {
            project_defaults: None,
            codex: None,
            paused: true,
            poll_seconds: 15,
            feedback_seconds: 300,
            max_runs: 4,
            max_gates: 1,
            model: "sonnet".into(),
            effort: "medium".into(),
            pool: crate::factory::PoolMode::Ignore,
        }
    }

    pub(crate) fn project_factory() -> ProjectFactory {
        ProjectFactory {
            on: true,
            logins: vec!["rawphp".into()],
            paused: false,
            ..Default::default()
        }
    }

    pub(crate) fn settings_with_factory() -> SharedSettings {
        let mut settings = settings();
        let project = settings.projects[0].id;
        let mac = settings.machines[0].id;
        settings.factory = Some(factory_settings());
        settings.project_factory.insert(project, project_factory());
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Factory),
            Stamp { seq: 43, by: mac },
        );
        settings.stamps.insert(
            StampKey::Setting(SettingKey::ProjectFactory(project)),
            Stamp { seq: 44, by: mac },
        );
        settings.stamps.insert(
            StampKey::Overwritten(SettingKey::Factory),
            Stamp { seq: 45, by: mac },
        );
        settings.stamps.insert(
            StampKey::Overwritten(SettingKey::ProjectFactory(project)),
            Stamp { seq: 46, by: mac },
        );
        settings.overwritten.insert(
            SettingKey::Factory,
            Overwritten {
                kept: Some(SettingValue::Factory(factory_settings())),
                lost: Some(SettingValue::Factory(FactorySettings::default())),
                lost_stamp: Stamp { seq: 42, by: mac },
            },
        );
        settings.overwritten.insert(
            SettingKey::ProjectFactory(project),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::ProjectFactory(project_factory())),
                lost_stamp: Stamp { seq: 41, by: mac },
            },
        );
        settings.seq = 46;
        settings
    }

    #[test]
    fn factory_settings_have_the_spec_defaults() {
        let defaults = FactorySettings::default();
        assert_eq!(
            defaults,
            FactorySettings {
                project_defaults: None,
                codex: None,
                paused: false,
                poll_seconds: 30,
                feedback_seconds: 600,
                max_runs: 3,
                max_gates: 2,
                model: "opus".into(),
                effort: "high".into(),
                pool: crate::factory::PoolMode::Ignore,
            }
        );
        assert_eq!(
            serde_json::from_str::<FactorySettings>("{}").unwrap(),
            defaults
        );
        assert_eq!(
            serde_json::from_str::<FactorySettings>(r#"{"max_runs":5}"#).unwrap(),
            FactorySettings {
                max_runs: 5,
                ..defaults
            }
        );
        assert_eq!(
            ProjectFactory::default(),
            ProjectFactory {
                on: false,
                logins: vec![],
                paused: false,
                ..Default::default()
            }
        );
        assert_eq!(
            serde_json::from_str::<ProjectFactory>("{}").unwrap(),
            ProjectFactory::default()
        );
    }

    #[test]
    fn factory_settings_round_trip() {
        assert_round_trip(&factory_settings());
        assert_round_trip(&FactorySettings::default());
        assert_round_trip(&project_factory());
        assert_round_trip(&settings_with_factory());
        let json = serde_json::to_value(factory_settings()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "paused": true,
                "poll_seconds": 15,
                "feedback_seconds": 300,
                "max_runs": 4,
                "max_gates": 1,
                "model": "sonnet",
                "effort": "medium",
            })
        );
    }

    #[test]
    fn poll_seconds_outside_10_to_60_does_not_parse() {
        for seconds in [0, 1, 9, 61, 600, u64::from(u32::MAX) + 1] {
            let error = parse_error::<FactorySettings>(&format!(r#"{{"poll_seconds":{seconds}}}"#));
            assert!(error.contains("poll_seconds"), "{seconds}: {error}");
            let mut json = serde_json::to_value(settings_with_factory()).unwrap();
            json["factory"]["poll_seconds"] = serde_json::json!(seconds);
            assert!(
                serde_json::from_value::<SharedSettings>(json).is_err(),
                "{seconds}"
            );
        }
        parse_error::<FactorySettings>(r#"{"poll_seconds":-10}"#);
        for seconds in [10, 11, 30, 59, 60] {
            let read: FactorySettings =
                serde_json::from_str(&format!(r#"{{"poll_seconds":{seconds}}}"#)).unwrap();
            assert_eq!(read.poll_seconds, seconds);
        }
    }

    #[test]
    fn poll_seconds_outside_10_to_60_cannot_be_written() {
        for seconds in [0, 9, 61, u32::MAX] {
            let factory = FactorySettings {
                poll_seconds: seconds,
                ..FactorySettings::default()
            };
            let error = serde_json::to_string(&factory).expect_err("written");
            assert!(error.to_string().contains("poll_seconds"), "{error}");
            let mut settings = settings_with_factory();
            settings.factory = Some(factory.clone());
            assert!(serde_json::to_string(&settings).is_err(), "{seconds}");
            assert!(
                serde_json::to_string(&Edit::SetFactory { settings: factory }).is_err(),
                "{seconds}"
            );
        }
        for seconds in [10, 60] {
            assert_round_trip(&FactorySettings {
                poll_seconds: seconds,
                ..FactorySettings::default()
            });
        }
    }

    #[test]
    fn shared_settings_hold_the_factory_keys_by_name() {
        let settings = settings_with_factory();
        let project = settings.projects[0].id;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["factory"]["max_runs"], 4, "{json}");
        assert_eq!(
            json["project_factory"][project.to_string()]["logins"],
            serde_json::json!(["rawphp"])
        );
        assert_eq!(json["stamps"]["factory"]["seq"], 43);
        assert_eq!(json["stamps"][format!("factory:{project}")]["seq"], 44);
        assert_eq!(json["stamps"]["overwritten:factory"]["seq"], 45);
        assert_eq!(json["overwritten"]["factory"]["kept"]["setting"], "factory");
        assert_eq!(
            json["overwritten"][format!("factory:{project}")]["lost"]["setting"],
            "project_factory"
        );
    }

    #[test]
    fn settings_written_before_the_factory_still_parse_and_are_written_as_before() {
        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let json = format!(
            r#"{{"seq":5,"machines":[],"priority":["{mac}"],"projects":[],"limits":{{}},
                "stamps":{{"priority":{{"seq":5,"by":"{mac}"}}}},
                "seen":{{"{mac}":5}},
                "overwritten":{{"priority":{{"kept":null,"lost":{{"setting":"priority","value":[]}},"lost_stamp":{{"seq":3,"by":"{mac}"}}}}}}}}"#
        );
        let read: SharedSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(read.factory, None);
        assert!(read.project_factory.is_empty());
        assert_eq!(read.seq, 5);
        let written = serde_json::to_value(&read).unwrap();
        assert!(written.get("factory").is_none(), "{written}");
        assert!(written.get("project_factory").is_none(), "{written}");
        let old = serde_json::to_value(SharedSettings::default()).unwrap();
        assert!(old.get("factory").is_none() && old.get("project_factory").is_none());
    }

    #[test]
    fn a_factory_setting_key_is_written_as_text_and_read_back() {
        let project = ProjectId::random();
        let keys = [
            (SettingKey::Factory, "factory".to_owned()),
            (
                SettingKey::ProjectFactory(project),
                format!("factory:{project}"),
            ),
        ];
        for (key, text) in keys {
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert!(key.is_factory(), "{key}");
            let stamp_key = StampKey::Setting(key.clone());
            assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
            assert_round_trip(&stamp_key);
            let item = StampKey::Overwritten(key);
            assert_eq!(
                format!("overwritten:{text}").parse::<StampKey>().unwrap(),
                item
            );
            assert_round_trip(&item);
        }
        for key in [
            SettingKey::Machine(MachineId::random()),
            SettingKey::Priority,
            SettingKey::Project(project),
            SettingKey::Limits(MachineId::random()),
        ] {
            assert!(!key.is_factory(), "{key}");
        }
        for text in ["factory:", "factory:not-a-uuid", "factory:x:y", "factories"] {
            assert!(text.parse::<SettingKey>().is_err(), "{text}");
            parse_error::<SettingKey>(&format!("\"{text}\""));
        }
    }

    #[test]
    fn a_host_setting_key_that_names_neither_a_kind_nor_a_project_is_refused() {
        for text in [
            "host:",
            "host:not-a-kind-or-id",
            "host:x:y",
            "host:Vims",
            "host:vims:x",
            "host",
            "hosts",
        ] {
            assert!(text.parse::<SettingKey>().is_err(), "{text}");
            parse_error::<SettingKey>(&format!("\"{text}\""));
        }
    }

    #[test]
    fn each_factory_edit_names_its_setting_and_the_value_it_leaves() {
        let project = ProjectId::random();
        let edits = [
            (
                Edit::SetFactory {
                    settings: factory_settings(),
                },
                StampKey::Setting(SettingKey::Factory),
                EditValue::Sets(SettingValue::Factory(factory_settings())),
            ),
            (
                Edit::SetProjectFactory {
                    project,
                    factory: project_factory(),
                    fields: Vec::new(),
                    keeps: KeptFactory::default(),
                },
                StampKey::Setting(SettingKey::ProjectFactory(project)),
                EditValue::Sets(SettingValue::ProjectFactory(project_factory())),
            ),
        ];
        for (edit, key, value) in edits {
            assert_eq!(edit.key(), key, "{edit:?}");
            assert_eq!(edit.value(), value, "{edit:?}");
            assert_round_trip(&edit);
        }
        let json = format!(
            r#"{{"kind":"set_project_factory","project":"{project}","factory":{{"on":true,"login":"rawphp","paused":false}}}}"#
        );
        assert_eq!(
            serde_json::from_str::<Edit>(&json).unwrap(),
            Edit::SetProjectFactory {
                project,
                factory: project_factory(),
                fields: Vec::new(),
                keeps: KeptFactory::default()
            }
        );
        parse_error::<Edit>(r#"{"kind":"set_factory","settings":{"poll_seconds":5}}"#);
    }

    mod project_queue {
        use super::*;
        use crate::messages::QUEUE_RECORD_SINCE;

        pub(super) fn hold_queue(settings: &mut SharedSettings) {
            let by = settings.machines[0].id;
            let project = *settings.project_factory.keys().next().unwrap();
            let factory = settings.project_factory.get_mut(&project).unwrap();
            factory.merge_queue = MergeQueue::Press;
            factory.release_manager = false;
            let key = SettingKey::ProjectQueue(project);
            for stamped in [
                StampKey::Setting(key.clone()),
                StampKey::Overwritten(key.clone()),
            ] {
                settings.stamps.insert(stamped, Stamp { seq: 91, by });
            }
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(SettingValue::ProjectQueue(factory.queue())),
                    lost: Some(SettingValue::ProjectQueue(ProjectQueue::default())),
                    lost_stamp: Stamp { seq: 1, by },
                },
            );
            *settings.queue_seen = [(by, 91)].into();
        }

        #[test]
        fn a_copy_for_an_older_peer_holds_nothing_of_the_queue_and_a_current_one_all_of_it() {
            let bare = settings_with_factory();
            let mut settings = bare.clone();
            hold_queue(&mut settings);
            assert_ne!(settings, bare);
            assert_round_trip(&settings);
            assert_eq!(settings.for_protocol(QUEUE_RECORD_SINCE), settings);
            assert_eq!(
                settings.for_protocol(QUEUE_RECORD_SINCE - 1),
                bare.for_protocol(QUEUE_RECORD_SINCE - 1)
            );
        }

        #[test]
        fn a_queue_key_is_named_merge_queue_and_its_project() {
            let project = ProjectId::random();
            let key = SettingKey::ProjectQueue(project);
            assert_eq!(key.to_string(), format!("merge_queue:{project}"));
            assert_eq!(key.to_string().parse(), Ok(key.clone()));
            for bad in ["merge_queue".to_owned(), "merge_queue:nope".to_owned()] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
            assert_eq!(key.since(), QUEUE_RECORD_SINCE);
            assert_eq!(
                serde_json::to_value(SettingValue::ProjectQueue(ProjectQueue::default())).unwrap(),
                serde_json::json!({
                    "setting": "project_queue",
                    "value": {"merge_queue": "off", "release_manager": true},
                })
            );
        }

        #[test]
        fn queue_seen_is_written_by_that_name_and_only_when_it_holds_a_mark() {
            let mut settings = settings_with_factory();
            let bare = serde_json::to_value(&settings).unwrap();
            assert!(bare.get("queue_seen").is_none(), "{bare}");
            hold_queue(&mut settings);
            let by = settings.machines[0].id;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["queue_seen"][by.to_string()], 91, "{json}");
        }
    }

    #[test]
    fn a_project_factory_edit_names_the_queue_settings_it_chooses_and_an_older_one_names_none() {
        let project = ProjectId::random();
        let sent = ProjectFactory {
            merge_queue: MergeQueue::Auto,
            release_manager: false,
            ..project_factory()
        };
        let edit = |names: &[&str]| Edit::SetProjectFactory {
            project,
            factory: sent.clone(),
            fields: names.iter().map(|name| (*name).to_owned()).collect(),
            keeps: KeptFactory::default(),
        };
        let named = edit(&["merge_queue"]);
        assert_round_trip(&named);
        let json = serde_json::to_value(&named).unwrap();
        assert_eq!(json["fields"], serde_json::json!(["merge_queue"]));
        for speaks in [
            crate::messages::MIN_PROTOCOL,
            crate::messages::LOGINS_SINCE - 1,
        ] {
            let Edit::SetProjectFactory { fields, .. } = named.clone().for_protocol(speaks) else {
                panic!("{speaks}");
            };
            assert_eq!(fields, ["merge_queue"], "{speaks}");
        }
        assert!(
            serde_json::to_value(edit(&[]))
                .unwrap()
                .get("fields")
                .is_none()
        );
        let held = project_factory();
        for (names, queue) in [
            (&[][..], (MergeQueue::Off, true)),
            (&["merge_queue"][..], (MergeQueue::Auto, true)),
            (&["release_manager"][..], (MergeQueue::Off, false)),
            (
                &["merge_queue", "release_manager"][..],
                (MergeQueue::Auto, false),
            ),
            (&["paused", "not_heard_of"][..], (MergeQueue::Off, true)),
        ] {
            let Edit::SetProjectFactory { fields, .. } = edit(names) else {
                panic!("{names:?}");
            };
            let chosen = held.queue_with(&sent, &fields);
            assert_eq!(
                (chosen.merge_queue, chosen.release_manager),
                queue,
                "{names:?}"
            );
        }
    }

    #[test]
    fn a_copy_at_the_floor_or_later_is_the_whole_copy() {
        let settings = settings_with_factory();
        assert!(!settings.project_factory.is_empty());
        assert_eq!(
            settings.for_protocol(crate::messages::MIN_PROTOCOL),
            settings
        );
        assert_eq!(
            settings.for_protocol(crate::messages::LOGINS_SINCE),
            settings
        );
    }

    fn settings_with_factory_seen() -> SharedSettings {
        let mut settings = settings_with_factory();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        *settings.factory_seen = [(mac, 46), (vps, 12)].into();
        settings
    }

    #[test]
    fn the_factory_seen_round_trips_and_is_written_by_name() {
        let settings = settings_with_factory_seen();
        assert_round_trip(&settings);
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["factory_seen"][mac.to_string()], 46, "{json}");
        assert_eq!(json["factory_seen"][vps.to_string()], 12, "{json}");
        assert_eq!(json["seen"][vps.to_string()], 41, "{json}");
    }

    #[test]
    fn a_copy_without_the_factory_seen_parses_with_it_empty_and_is_written_without_it() {
        let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let json = format!(
            r#"{{"seq":5,"machines":[],"priority":[],"projects":[],"limits":{{}},
                "stamps":{{"factory":{{"seq":5,"by":"{mac}"}}}},
                "seen":{{"{mac}":5}},
                "factory":{{"max_runs":4}}}}"#
        );
        let read: SharedSettings = serde_json::from_str(&json).unwrap();
        assert!(read.factory_seen.is_empty(), "{:?}", read.factory_seen);
        assert_eq!(read.seen, [(MachineId(mac.parse().unwrap()), 5)].into());
        let written = serde_json::to_value(&read).unwrap();
        assert!(written.get("factory_seen").is_none(), "{written}");
        let plain = serde_json::to_value(SharedSettings::default()).unwrap();
        assert!(plain.get("factory_seen").is_none(), "{plain}");
    }

    #[test]
    fn a_copy_at_the_floor_keeps_the_factory_seen() {
        let settings = settings_with_factory_seen();
        assert!(!settings.factory_seen.is_empty());
        let copy = settings.for_protocol(crate::messages::MIN_PROTOCOL);
        assert_eq!(copy.factory_seen, settings.factory_seen);
        assert_eq!(copy, settings);
    }

    pub(crate) fn vims_settings() -> HostSettings {
        HostSettings::Vims(VimsSettings {
            login: "rawphp".into(),
            vcpu_limit: 12,
            relay: false,
        })
    }

    pub(crate) fn project_host() -> ProjectHost {
        ProjectHost {
            on: true,
            paused: false,
            login: "tomkaczocha".into(),
            options: HostOptions::Vims(VimsOptions {
                template: "tc-supplier-portal-v2".into(),
                gate_template: "tc-supplier-portal-v2-gate".into(),
            }),
        }
    }

    pub(crate) fn settings_with_hosts() -> SharedSettings {
        let mut settings = settings_with_factory();
        let project = settings.projects[0].id;
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        settings.host.insert(HostKind::Vims, vims_settings());
        settings.project_host.insert(project, project_host());
        for (key, seq) in [
            (StampKey::Setting(SettingKey::Host(HostKind::Vims)), 47),
            (StampKey::Setting(SettingKey::ProjectHost(project)), 48),
            (StampKey::Overwritten(SettingKey::Host(HostKind::Vims)), 49),
            (StampKey::Overwritten(SettingKey::ProjectHost(project)), 50),
        ] {
            settings.stamps.insert(key, Stamp { seq, by: mac });
        }
        settings.overwritten.insert(
            SettingKey::Host(HostKind::Vims),
            Overwritten {
                kept: Some(SettingValue::Host(vims_settings())),
                lost: Some(SettingValue::Host(HostSettings::Vims(
                    VimsSettings::default(),
                ))),
                lost_stamp: Stamp { seq: 40, by: vps },
            },
        );
        settings.overwritten.insert(
            SettingKey::ProjectHost(project),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::ProjectHost(project_host())),
                lost_stamp: Stamp { seq: 39, by: vps },
            },
        );
        *settings.host_seen = [(mac, 50), (vps, 40)].into();
        settings.seq = 50;
        settings
    }

    #[test]
    fn host_settings_have_the_spec_defaults() {
        let defaults = VimsSettings::default();
        assert_eq!(
            defaults,
            VimsSettings {
                login: String::new(),
                vcpu_limit: 8,
                relay: false,
            }
        );
        assert_eq!(
            serde_json::from_str::<HostSettings>(r#"{"kind":"vims"}"#).unwrap(),
            HostSettings::Vims(defaults.clone())
        );
        assert_eq!(
            serde_json::from_str::<HostSettings>(r#"{"kind":"vims","vcpu_limit":4}"#).unwrap(),
            HostSettings::Vims(VimsSettings {
                vcpu_limit: 4,
                ..defaults
            })
        );
        assert_eq!(
            serde_json::from_str::<ProjectHost>(r#"{"kind":"vims"}"#).unwrap(),
            ProjectHost {
                on: false,
                paused: false,
                login: String::new(),
                options: HostOptions::Vims(VimsOptions::default()),
            }
        );
        parse_error::<ProjectHost>(r#"{"on":true}"#);
        parse_error::<HostSettings>(r#"{"owners":[]}"#);
        parse_error::<ProjectHost>(r#"{"kind":"kubernetes"}"#);
        parse_error::<HostSettings>(r#"{"kind":"kubernetes"}"#);
    }

    #[test]
    fn host_settings_name_their_kind_and_are_written_flat() {
        assert_eq!(vims_settings().kind(), HostKind::Vims);
        assert_eq!(project_host().kind(), HostKind::Vims);
        assert_round_trip(&vims_settings());
        assert_round_trip(&project_host());
        assert_eq!(
            serde_json::to_value(vims_settings()).unwrap(),
            serde_json::json!({
                "kind": "vims",
                "login": "rawphp",
                "vcpu_limit": 12,
            })
        );
        assert_eq!(
            serde_json::to_value(project_host()).unwrap(),
            serde_json::json!({
                "kind": "vims",
                "on": true,
                "paused": false,
                "login": "tomkaczocha",
                "template": "tc-supplier-portal-v2",
                "gate_template": "tc-supplier-portal-v2-gate",
            })
        );
    }

    #[test]
    fn a_blank_vims_template_means_none() {
        let named = VimsOptions {
            template: "portal".into(),
            gate_template: "portal-gate".into(),
        };
        assert_eq!(named.template(), Some("portal"));
        assert_eq!(named.gate_template(), Some("portal-gate"));
        for blank in ["", "  ", "\t"] {
            let options = VimsOptions {
                template: blank.into(),
                gate_template: blank.into(),
            };
            assert_eq!(options.template(), None, "{blank:?}");
            assert_eq!(options.gate_template(), None, "{blank:?}");
        }
    }

    #[test]
    fn a_host_setting_key_is_written_as_text_and_read_back() {
        let project = ProjectId::random();
        let keys = [
            (SettingKey::Host(HostKind::Vims), "host:vims".to_owned()),
            (SettingKey::ProjectHost(project), format!("host:{project}")),
        ];
        for (key, text) in keys {
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert!(key.is_host(), "{key}");
            assert!(!key.is_factory(), "{key}");
            let stamp_key = StampKey::Setting(key.clone());
            assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
            assert_round_trip(&stamp_key);
            let item = StampKey::Overwritten(key);
            assert_eq!(
                format!("overwritten:{text}").parse::<StampKey>().unwrap(),
                item
            );
            assert_round_trip(&item);
        }
        for key in [
            SettingKey::Machine(MachineId::random()),
            SettingKey::Priority,
            SettingKey::Project(project),
            SettingKey::Limits(MachineId::random()),
            SettingKey::Factory,
            SettingKey::ProjectFactory(project),
        ] {
            assert!(!key.is_host(), "{key}");
        }
    }

    #[test]
    fn each_key_needs_the_protocol_that_first_carries_it() {
        use crate::messages::{HOSTS_SINCE, MIN_PROTOCOL};
        let project = ProjectId::random();
        let machine = MachineId::random();
        for key in [
            SettingKey::Machine(machine),
            SettingKey::Priority,
            SettingKey::Project(project),
            SettingKey::Limits(machine),
        ] {
            assert_eq!(key.since(), MIN_PROTOCOL, "{key}");
        }
        for key in [SettingKey::Factory, SettingKey::ProjectFactory(project)] {
            assert_eq!(key.since(), MIN_PROTOCOL, "{key}");
        }
        for key in [
            SettingKey::Host(HostKind::Vims),
            SettingKey::ProjectHost(project),
        ] {
            assert_eq!(key.since(), HOSTS_SINCE, "{key}");
        }
    }

    #[test]
    fn each_host_edit_names_its_setting_and_the_value_it_leaves() {
        let project = ProjectId::random();
        let edits = [
            (
                Edit::SetHost {
                    settings: vims_settings(),
                },
                StampKey::Setting(SettingKey::Host(HostKind::Vims)),
                EditValue::Sets(SettingValue::Host(vims_settings())),
            ),
            (
                Edit::SetProjectHost {
                    project,
                    host: project_host(),
                },
                StampKey::Setting(SettingKey::ProjectHost(project)),
                EditValue::Sets(SettingValue::ProjectHost(project_host())),
            ),
            (
                Edit::Dismiss {
                    setting: SettingKey::ProjectHost(project),
                },
                StampKey::Overwritten(SettingKey::ProjectHost(project)),
                EditValue::Removes,
            ),
        ];
        for (edit, key, value) in edits {
            assert_eq!(edit.key(), key, "{edit:?}");
            assert_eq!(edit.value(), value, "{edit:?}");
            assert_round_trip(&edit);
        }
        let json = format!(
            r#"{{"kind":"set_project_host","project":"{project}","host":{{"kind":"vims","on":true,"login":"tomkaczocha","template":"tc-supplier-portal-v2","gate_template":"tc-supplier-portal-v2-gate"}}}}"#
        );
        assert_eq!(
            serde_json::from_str::<Edit>(&json).unwrap(),
            Edit::SetProjectHost {
                project,
                host: project_host(),
            }
        );
        assert_eq!(
            serde_json::from_str::<Edit>(r#"{"kind":"set_host","settings":{"kind":"vims"}}"#)
                .unwrap(),
            Edit::SetHost {
                settings: HostSettings::Vims(VimsSettings::default()),
            }
        );
    }

    #[test]
    fn shared_settings_hold_the_host_keys_by_name() {
        let settings = settings_with_hosts();
        assert_round_trip(&settings);
        let project = settings.projects[0].id;
        let mac = settings.machines[0].id;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["host"]["vims"]["vcpu_limit"], 12, "{json}");
        assert_eq!(
            json["project_host"][project.to_string()]["template"],
            "tc-supplier-portal-v2"
        );
        assert_eq!(json["stamps"]["host:vims"]["seq"], 47);
        assert_eq!(json["stamps"][format!("host:{project}")]["seq"], 48);
        assert_eq!(json["overwritten"]["host:vims"]["kept"]["setting"], "host");
        assert_eq!(
            json["overwritten"][format!("host:{project}")]["lost"]["setting"],
            "project_host"
        );
        assert_eq!(json["host_seen"][mac.to_string()], 50, "{json}");
        assert!(json.get("factory_seen").is_none(), "{json}");
    }

    #[test]
    fn settings_without_hosts_parse_with_none_and_are_written_without_them() {
        let settings = settings_with_factory();
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["host", "project_host", "host_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert!(read.host.is_empty() && read.project_host.is_empty());
        assert!(read.host_seen.is_empty());
        assert_eq!(read, settings);
    }

    #[test]
    fn a_copy_for_protocol_8_is_the_whole_copy() {
        let settings = settings_with_hosts();
        assert_eq!(settings.for_protocol(8), settings);
        assert_eq!(settings.for_protocol(9), settings);
    }

    #[test]
    fn a_copy_before_protocol_8_drops_the_host_keys_their_stamps_their_items_and_their_seen() {
        let settings = settings_with_hosts();
        for protocol in crate::messages::MIN_PROTOCOL..crate::messages::HOSTS_SINCE {
            let copy = settings.for_protocol(protocol);
            assert!(copy.host.is_empty(), "protocol {protocol}");
            assert!(copy.project_host.is_empty(), "protocol {protocol}");
            assert!(copy.host_seen.is_empty(), "protocol {protocol}");
            assert!(copy.stamps.keys().all(|key| !key.setting().is_host()));
            assert!(copy.overwritten.keys().all(|key| !key.is_host()));
            assert_eq!(
                copy,
                settings_with_factory_and(&settings),
                "protocol {protocol}"
            );
        }
        fn settings_with_factory_and(settings: &SharedSettings) -> SharedSettings {
            let mut settings = settings.clone();
            settings.host.clear();
            settings.project_host.clear();
            settings.host_seen.clear();
            settings.stamps.retain(|key, _| {
                !matches!(
                    key,
                    StampKey::Setting(SettingKey::Host(_) | SettingKey::ProjectHost(_))
                        | StampKey::Overwritten(SettingKey::Host(_) | SettingKey::ProjectHost(_))
                )
            });
            settings
                .overwritten
                .retain(|key, _| !matches!(key, SettingKey::Host(_) | SettingKey::ProjectHost(_)));
            settings
        }
    }

    #[test]
    fn a_copy_for_protocol_7_parses_with_the_protocol_7_settings_parser() {
        let settings = settings_with_hosts();
        let whole = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<v7::SharedSettings>(&whole).is_err());

        let copy = serde_json::to_string(&settings.for_protocol(7)).unwrap();
        let read: v7::SharedSettings = serde_json::from_str(&copy).expect(&copy);
        assert_eq!(read.seq, settings.seq);
        assert_eq!(read.factory, settings.factory);
        assert_eq!(read.project_factory, settings.project_factory);
        assert_eq!(read.seen, settings.seen);
        assert_eq!(read.stamps.len(), 7);
        assert_eq!(read.overwritten.len(), 3);
    }

    pub(crate) fn schedule(project: ProjectId) -> Schedule {
        Schedule {
            id: ScheduleId::random(),
            project,
            base: Some("main".into()),
            name: "morning-triage".into(),
            model: "opus".into(),
            prompt: "Triage the new issues.".into(),
            when: When::Weekday {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            zone: "Australia/Brisbane".into(),
            paused: false,
            armed: EpochMs(1_700_000_000_000),
            fired: Some(EpochMs(1_700_086_400_000)),
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: Stamp::NONE,
        }
    }

    pub(crate) fn settings_with_schedules() -> SharedSettings {
        let mut settings = settings_with_hosts();
        let project = settings.projects[0].id;
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let held = schedule(project);
        let key = SettingKey::Schedule(held.id);
        settings.schedules.insert(held.id, held.clone());
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq: 52, by: mac });
        settings.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 53, by: mac },
        );
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Schedule(held.clone())),
                lost: Some(SettingValue::Schedule(Schedule {
                    paused: true,
                    ..held
                })),
                lost_stamp: Stamp { seq: 51, by: vps },
            },
        );
        *settings.schedule_seen = [(mac, 53), (vps, 51)].into();
        settings.seq = 53;
        settings
    }

    #[test]
    fn a_when_has_exactly_three_json_shapes() {
        let cases = [
            (
                When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                r#"{"every":"day","hour":9,"minute":0}"#,
            ),
            (
                When::Weekday {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(30).unwrap(),
                },
                r#"{"every":"weekday","hour":9,"minute":30}"#,
            ),
            (
                When::Week {
                    day: Day::Mon,
                    hour: Hour::new(23).unwrap(),
                    minute: Minute::new(59).unwrap(),
                },
                r#"{"every":"week","day":"mon","hour":23,"minute":59}"#,
            ),
        ];
        for (when, json) in cases {
            assert_eq!(serde_json::to_string(&when).unwrap(), json);
            assert_eq!(serde_json::from_str::<When>(json).unwrap(), when);
            assert_round_trip(&when);
        }
    }

    #[test]
    fn a_week_day_takes_only_mon_to_sun() {
        for (text, day) in [
            ("mon", Day::Mon),
            ("tue", Day::Tue),
            ("wed", Day::Wed),
            ("thu", Day::Thu),
            ("fri", Day::Fri),
            ("sat", Day::Sat),
            ("sun", Day::Sun),
        ] {
            let json = format!(r#"{{"every":"week","day":"{text}","hour":1,"minute":2}}"#);
            assert_eq!(
                serde_json::from_str::<When>(&json).unwrap(),
                When::Week {
                    day,
                    hour: Hour::new(1).unwrap(),
                    minute: Minute::new(2).unwrap()
                }
            );
        }
        for bad in ["Mon", "monday", "mo", "", "7", "weekday"] {
            parse_error::<When>(&format!(
                r#"{{"every":"week","day":"{bad}","hour":1,"minute":2}}"#
            ));
        }
        parse_error::<When>(r#"{"every":"week","hour":1,"minute":2}"#);
        parse_error::<When>(r#"{"every":"month","hour":1,"minute":2}"#);
        parse_error::<When>(r#"{"every":"day","hour":-1,"minute":2}"#);
        parse_error::<When>(r#"{"every":"day","hour":1}"#);
    }

    #[test]
    fn a_schedule_with_no_base_is_written_as_an_empty_string_and_read_back_as_none() {
        let project = ProjectId::random();
        let none = Schedule {
            base: None,
            ..schedule(project)
        };
        assert_round_trip(&none);
        let json = serde_json::to_value(&none).unwrap();
        assert_eq!(json["base"], "");
        let some = Schedule {
            base: Some("develop".into()),
            ..schedule(project)
        };
        assert_round_trip(&some);
        assert_eq!(serde_json::to_value(&some).unwrap()["base"], "develop");
        let mut old = serde_json::to_value(&some).unwrap();
        old["base"] = serde_json::json!("");
        let read: Schedule = serde_json::from_value(old).unwrap();
        assert_eq!(read.base, None);
        let mut old = serde_json::to_value(&some).unwrap();
        old["base"] = serde_json::json!(7);
        assert!(serde_json::from_value::<Schedule>(old).is_err());
    }

    #[test]
    fn a_schedule_is_written_with_the_spec_fields() {
        let project = ProjectId::random();
        let held = schedule(project);
        assert_round_trip(&held);
        let json = serde_json::to_value(&held).unwrap();
        assert_eq!(json["id"], held.id.to_string());
        assert_eq!(json["project"], project.to_string());
        assert_eq!(json["base"], "main");
        assert_eq!(json["name"], "morning-triage");
        assert_eq!(json["model"], "opus");
        assert_eq!(json["prompt"], "Triage the new issues.");
        assert_eq!(json["when"]["every"], "weekday");
        assert_eq!(json["zone"], "Australia/Brisbane");
        assert_eq!(json["paused"], false);
        assert_eq!(json["armed"], 1_700_000_000_000u64);
        assert_eq!(json["fired"], 1_700_086_400_000u64);
        assert_eq!(held.armed, EpochMs(1_700_000_000_000));
        assert_eq!(held.fired, Some(EpochMs(1_700_086_400_000)));
        let unfired = Schedule {
            fired: None,
            ..held
        };
        assert_round_trip(&unfired);
        assert!(serde_json::to_value(&unfired).unwrap()["fired"].is_null());
    }

    #[test]
    fn a_schedule_setting_key_is_written_as_text_and_read_back() {
        let id = ScheduleId::random();
        let key = SettingKey::Schedule(id);
        let text = format!("schedule:{id}");
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert!(key.is_schedule());
        assert!(!key.is_host() && !key.is_factory());
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        let item = StampKey::Overwritten(key);
        assert_eq!(
            format!("overwritten:{text}").parse::<StampKey>().unwrap(),
            item
        );
        assert_round_trip(&item);
        for bad in ["schedule", "schedule:", "schedule:nope", "schedules:x"] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
        for key in [
            SettingKey::Priority,
            SettingKey::Project(ProjectId::random()),
            SettingKey::Host(HostKind::Vims),
            SettingKey::ProjectHost(ProjectId::random()),
        ] {
            assert!(!key.is_schedule(), "{key}");
        }
    }

    #[test]
    fn a_schedule_key_needs_protocol_9() {
        assert_eq!(
            SettingKey::Schedule(ScheduleId::random()).since(),
            crate::messages::SCHEDULES_SINCE
        );
        assert_eq!(crate::messages::SCHEDULES_SINCE, 9);
    }

    #[test]
    fn a_pause_and_a_fired_slot_adjust_the_schedule_held_and_are_not_removals() {
        let id = ScheduleId::random();
        let pause = Edit::PauseSchedule { id, paused: true }.value();
        let fired = Edit::ScheduleFired {
            id,
            slot: EpochMs(1),
        }
        .value();
        let removed = Edit::RemoveSchedule { id }.value();
        let changed = Edit::ChangeSchedule {
            id,
            model: "sonnet".into(),
            prompt: "Triage the old issues.".into(),
            when: When::Day {
                hour: Hour::new(15).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            effort: None,
            limit_minutes: None,
            on_limit: None,
        }
        .value();
        assert_eq!(pause, EditValue::AdjustsHeld);
        assert_eq!(fired, EditValue::AdjustsHeld);
        assert_eq!(changed, EditValue::AdjustsHeld);
        assert_eq!(removed, EditValue::Removes);
        assert_ne!(pause, removed);
        assert_ne!(fired, removed);
        assert_ne!(changed, removed);
    }

    #[test]
    fn each_schedule_edit_names_its_setting_and_the_value_it_leaves() {
        let project = ProjectId::random();
        let held = schedule(project);
        let id = held.id;
        let key = StampKey::Setting(SettingKey::Schedule(id));
        let edits = [
            (
                Edit::CreateSchedule {
                    schedule: held.clone(),
                },
                EditValue::Sets(SettingValue::Schedule(held.clone())),
            ),
            (
                Edit::PauseSchedule { id, paused: true },
                EditValue::AdjustsHeld,
            ),
            (
                Edit::ScheduleFired {
                    id,
                    slot: EpochMs(1_700_172_800_000),
                },
                EditValue::AdjustsHeld,
            ),
            (Edit::RemoveSchedule { id }, EditValue::Removes),
            (
                Edit::ChangeSchedule {
                    id,
                    model: "sonnet".into(),
                    prompt: "Triage the old issues.".into(),
                    when: When::Day {
                        hour: Hour::new(15).unwrap(),
                        minute: Minute::new(0).unwrap(),
                    },
                    effort: None,
                    limit_minutes: None,
                    on_limit: None,
                },
                EditValue::AdjustsHeld,
            ),
        ];
        for (edit, value) in edits {
            assert_eq!(edit.key(), key, "{edit:?}");
            assert_eq!(edit.value(), value, "{edit:?}");
            assert_round_trip(&edit);
        }
        assert_eq!(
            serde_json::from_str::<Edit>(&format!(
                r#"{{"kind":"pause_schedule","id":"{id}","paused":true}}"#
            ))
            .unwrap(),
            Edit::PauseSchedule { id, paused: true }
        );
        assert_eq!(
            serde_json::from_str::<Edit>(&format!(
                r#"{{"kind":"schedule_fired","id":"{id}","slot":5}}"#
            ))
            .unwrap(),
            Edit::ScheduleFired {
                id,
                slot: EpochMs(5)
            }
        );
        assert_eq!(
            serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_schedule","id":"{id}"}}"#))
                .unwrap(),
            Edit::RemoveSchedule { id }
        );
        assert_eq!(
            serde_json::from_str::<Edit>(&format!(
                r#"{{"kind":"change_schedule","id":"{id}","model":"sonnet","prompt":"Triage the old issues.","when":{{"every":"day","hour":15,"minute":0}}}}"#
            ))
            .unwrap(),
            Edit::ChangeSchedule {
                id,
                model: "sonnet".into(),
                prompt: "Triage the old issues.".into(),
                when: When::Day {
                    hour: Hour::new(15).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                effort: None,
                limit_minutes: None,
                on_limit: None,
            }
        );
        assert_eq!(
            Edit::Dismiss {
                setting: SettingKey::Schedule(id)
            }
            .key(),
            StampKey::Overwritten(SettingKey::Schedule(id))
        );
    }

    #[test]
    fn shared_settings_hold_the_schedules_by_id() {
        let settings = settings_with_schedules();
        let (id, held) = settings.schedules.iter().next().unwrap();
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["schedules"][id.to_string()]["name"], "morning-triage");
        assert_eq!(json["stamps"][format!("schedule:{id}")]["seq"], 52);
        assert_eq!(
            json["overwritten"][format!("schedule:{id}")]["kept"]["setting"],
            "schedule"
        );
        assert_eq!(
            held.when,
            When::Weekday {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap()
            }
        );
        let mac = settings.machines[0].id;
        assert_eq!(json["schedule_seen"][mac.to_string()], 53, "{json}");
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn settings_without_schedules_are_written_as_they_were_before_them() {
        let settings = settings_with_hosts();
        assert!(settings.schedules.is_empty() && settings.schedule_seen.is_empty());
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["schedules", "schedule_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn a_copy_for_protocol_9_is_the_whole_copy() {
        let settings = settings_with_schedules();
        assert_eq!(settings.for_protocol(9), settings);
        assert_eq!(settings.for_protocol(10), settings);
    }

    #[test]
    fn a_copy_before_protocol_9_drops_the_schedules_their_stamps_their_items_and_their_seen() {
        let settings = settings_with_schedules();
        for protocol in crate::messages::MIN_PROTOCOL..crate::messages::SCHEDULES_SINCE {
            let copy = settings.for_protocol(protocol);
            assert!(copy.schedules.is_empty(), "protocol {protocol}");
            assert!(copy.schedule_seen.is_empty(), "protocol {protocol}");
            assert!(
                copy.stamps.keys().all(|key| !key.setting().is_schedule()),
                "protocol {protocol}"
            );
            assert!(
                copy.overwritten.keys().all(|key| !key.is_schedule()),
                "protocol {protocol}"
            );
        }
        let mut bare = settings.clone();
        bare.schedules.clear();
        bare.schedule_seen.clear();
        bare.stamps.retain(|key, _| !key.setting().is_schedule());
        bare.overwritten.retain(|key, _| !key.is_schedule());
        assert_eq!(settings.for_protocol(8), bare);
    }

    #[test]
    fn a_copy_for_protocol_8_parses_with_the_protocol_8_settings_parser() {
        let settings = settings_with_schedules();
        let whole = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<v8::SharedSettings>(&whole).is_err());

        let copy = serde_json::to_string(&settings.for_protocol(8)).unwrap();
        let read: v8::SharedSettings = serde_json::from_str(&copy).expect(&copy);
        assert_eq!(read.seq, settings.seq);
        assert_eq!(read.host, settings.host);
        assert_eq!(read.project_host, settings.project_host);
        assert_eq!(read.host_seen, *settings.host_seen);
        assert_eq!(read.seen, settings.seen);
        assert_eq!(read.stamps.len(), 11);
        assert_eq!(read.overwritten.len(), 5);
    }

    #[derive(Debug, Default, Deserialize)]
    #[serde(transparent)]
    pub struct Frozen<T>(pub T);

    impl<T: DeserializeOwned + PartialEq, U: Serialize> PartialEq<U> for Frozen<T> {
        fn eq(&self, today: &U) -> bool {
            serde_json::to_value(today)
                .and_then(|json| T::deserialize(json))
                .is_ok_and(|read| read == self.0)
        }
    }

    #[test]
    fn a_frozen_value_equals_only_a_today_value_it_reads_as_the_same() {
        let today = Limits {
            max_sessions: 6,
            max_load_per_core: 1.5,
            min_free_disk: Bytes(20 * 1024 * 1024 * 1024),
        };
        let frozen = Frozen(v8::Limits {
            max_sessions: 6,
            max_load_per_core: 1.5,
            min_free_disk: Bytes(20 * 1024 * 1024 * 1024),
        });
        assert_eq!(frozen, today);

        let changed = Limits {
            max_sessions: 7,
            ..today.clone()
        };
        assert_ne!(frozen, changed);

        assert_ne!(frozen, "six sessions");
    }

    mod no_limit_values {
        use super::*;

        #[test]
        fn each_limit_has_a_no_limit_value_at_the_end_of_its_range() {
            assert_eq!(Limits::NO_MAX_SESSIONS, u32::MAX);
            assert_eq!(Limits::NO_MAX_LOAD_PER_CORE.to_bits(), f64::MAX.to_bits());
            assert_eq!(Limits::NO_MIN_FREE_DISK, Bytes(0));
        }

        #[test]
        fn limits_at_their_no_limit_values_round_trip_and_read_the_same_in_an_older_build() {
            let today = Limits {
                max_sessions: Limits::NO_MAX_SESSIONS,
                max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                min_free_disk: Limits::NO_MIN_FREE_DISK,
            };
            let read: Limits =
                serde_json::from_str(&serde_json::to_string(&today).unwrap()).unwrap();
            assert_eq!(read, today);
            let frozen = Frozen(v8::Limits {
                max_sessions: u32::MAX,
                max_load_per_core: f64::MAX,
                min_free_disk: Bytes(0),
            });
            assert_eq!(frozen, today);
        }
    }

    mod v8 {
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::str::FromStr;

        use serde::{Deserialize, Deserializer};

        use super::Frozen;
        use crate::hex::Hex;
        use crate::ids::{MachineId, ProjectId};
        use crate::units::Bytes;

        #[derive(Debug, Deserialize)]
        pub struct SharedSettings {
            pub seq: u64,
            pub machines: Frozen<Vec<Machine>>,
            pub priority: Vec<MachineId>,
            pub projects: Frozen<Vec<Project>>,
            pub limits: Frozen<BTreeMap<MachineId, Limits>>,
            #[serde(default)]
            pub stamps: BTreeMap<StampKey, Stamp>,
            #[serde(default)]
            pub seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub overwritten: BTreeMap<SettingKey, Overwritten>,
            #[serde(default)]
            pub numbered: Frozen<BTreeMap<EditId, Stamp>>,
            #[serde(default)]
            pub factory: Frozen<Option<FactorySettings>>,
            #[serde(default)]
            pub project_factory: Frozen<BTreeMap<ProjectId, ProjectFactory>>,
            #[serde(default)]
            pub factory_seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub host: Frozen<BTreeMap<HostKind, HostSettings>>,
            #[serde(default)]
            pub project_host: Frozen<BTreeMap<ProjectId, ProjectHost>>,
            #[serde(default)]
            pub host_seen: BTreeMap<MachineId, u64>,
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum SettingKey {
            Machine(MachineId),
            Priority,
            Project(ProjectId),
            Limits(MachineId),
            Factory,
            ProjectFactory(ProjectId),
            Host(HostKind),
            ProjectHost(ProjectId),
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum StampKey {
            Setting(SettingKey),
            Overwritten(SettingKey),
        }

        impl FromStr for SettingKey {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                let refused = || format!("`{text}` names no setting");
                let id = |rest: &str| rest.parse::<uuid::Uuid>().map_err(|_| refused());
                match text {
                    "priority" => return Ok(Self::Priority),
                    "factory" => return Ok(Self::Factory),
                    _ => {}
                }
                let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
                match kind {
                    "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
                    "project" => Ok(Self::Project(ProjectId(id(rest)?))),
                    "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
                    "factory" => Ok(Self::ProjectFactory(ProjectId(id(rest)?))),
                    "host" => match rest.parse::<HostKind>() {
                        Ok(kind) => Ok(Self::Host(kind)),
                        Err(_) => Ok(Self::ProjectHost(ProjectId(id(rest)?))),
                    },
                    _ => Err(refused()),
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

        macro_rules! from_text {
            ($key:ty) => {
                impl<'de> Deserialize<'de> for $key {
                    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        String::deserialize(d)?
                            .parse()
                            .map_err(serde::de::Error::custom)
                    }
                }
            };
        }

        from_text!(SettingKey);
        from_text!(StampKey);

        #[derive(Debug, Deserialize)]
        #[serde(tag = "setting", content = "value", rename_all = "snake_case")]
        pub enum SettingValue {
            Machine(Machine),
            Priority(Vec<MachineId>),
            Project(Project),
            Limits(Limits),
            Factory(FactorySettings),
            ProjectFactory(ProjectFactory),
            Host(HostSettings),
            ProjectHost(ProjectHost),
        }

        #[derive(Debug, Deserialize)]
        pub struct Overwritten {
            pub kept: Option<SettingValue>,
            pub lost: Option<SettingValue>,
            pub lost_stamp: Stamp,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
        pub struct Stamp {
            pub seq: u64,
            pub by: MachineId,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
        #[serde(transparent)]
        pub struct EditId(pub uuid::Uuid);

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Machine {
            pub id: MachineId,
            pub name: String,
            pub address: String,
            #[serde(default)]
            pub key: Hex,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Project {
            pub id: ProjectId,
            pub name: String,
            pub repo: String,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Limits {
            pub max_sessions: u32,
            pub max_load_per_core: f64,
            pub min_free_disk: Bytes,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct FactorySettings {
            pub paused: bool,
            #[serde(deserialize_with = "read_poll_seconds")]
            pub poll_seconds: u32,
            pub feedback_seconds: u64,
            pub max_runs: u32,
            pub max_gates: u32,
            pub model: String,
            pub effort: String,
        }

        impl Default for FactorySettings {
            fn default() -> Self {
                Self {
                    paused: false,
                    poll_seconds: 30,
                    feedback_seconds: 600,
                    max_runs: 3,
                    max_gates: 2,
                    model: "opus".into(),
                    effort: "high".into(),
                }
            }
        }

        fn read_poll_seconds<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
            let seconds = u64::deserialize(d)?;
            u32::try_from(seconds)
                .ok()
                .filter(|s| (10..=60).contains(s))
                .ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "poll_seconds is {seconds}: it must be from 10 to 60"
                    ))
                })
        }

        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Priority {
            High,
            #[default]
            Normal,
            Low,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(from = "ProjectFactoryRead")]
        pub struct ProjectFactory {
            pub on: bool,
            pub logins: Vec<String>,
            pub paused: bool,
            pub priority: Priority,
        }

        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct ProjectFactoryRead {
            on: bool,
            login: Option<String>,
            logins: Option<Vec<String>>,
            paused: bool,
            priority: Priority,
        }

        impl From<ProjectFactoryRead> for ProjectFactory {
            fn from(read: ProjectFactoryRead) -> Self {
                let logins = match (read.logins, read.login) {
                    (Some(logins), _) => logins,
                    (None, Some(login)) if !login.is_empty() => vec![login],
                    (None, _) => Vec::new(),
                };
                Self {
                    on: read.on,
                    logins,
                    paused: read.paused,
                    priority: read.priority,
                }
            }
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
        pub enum HostKind {
            #[serde(rename = "vims")]
            Vims,
        }

        impl FromStr for HostKind {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    "vims" => Ok(Self::Vims),
                    _ => Err(format!("{text:?} is not a host kind this build knows")),
                }
            }
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "kind", rename_all = "lowercase")]
        pub enum HostSettings {
            Vims(VimsSettings),
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct VimsSettings {
            pub owners: Vec<String>,
            pub login: String,
            pub vcpu_limit: u32,
        }

        impl Default for VimsSettings {
            fn default() -> Self {
                Self {
                    owners: vec!["Trilogy-Care".into()],
                    login: "tomkaczocha".into(),
                    vcpu_limit: 8,
                }
            }
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct ProjectHost {
            #[serde(default)]
            pub on: bool,
            #[serde(default)]
            pub paused: bool,
            #[serde(default)]
            pub login: String,
            #[serde(flatten)]
            pub options: HostOptions,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "kind", rename_all = "lowercase")]
        pub enum HostOptions {
            Vims(VimsOptions),
        }

        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct VimsOptions {
            pub template: String,
            pub gate_template: String,
        }
    }

    pub(crate) fn skill(n: u128) -> Skill {
        Skill {
            id: SkillId(uuid::Uuid::from_u128(n)),
            name: "weekly-deps".into(),
            description: "Update the dependencies each week.".into(),
            digest: "0123456789abcdef".repeat(4),
            size: 4096,
            files: 3,
        }
    }

    pub(crate) fn settings_with_skills() -> SharedSettings {
        let mut settings = settings_with_schedules();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let held = skill(1);
        let key = SettingKey::Skill(held.id);
        settings.skills.insert(held.id, held.clone());
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq: 54, by: mac });
        settings.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 55, by: mac },
        );
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Skill(held.clone())),
                lost: Some(SettingValue::Skill(Skill {
                    digest: "f".repeat(64),
                    ..held
                })),
                lost_stamp: Stamp { seq: 53, by: vps },
            },
        );
        *settings.skill_seen = [(mac, 55), (vps, 53)].into();
        settings.seq = 55;
        settings
    }

    #[test]
    fn a_skill_is_written_with_the_spec_fields() {
        let held = skill(1);
        let json = serde_json::to_value(&held).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": "00000000-0000-0000-0000-000000000001",
                "name": "weekly-deps",
                "description": "Update the dependencies each week.",
                "digest": "0123456789abcdef".repeat(4),
                "size": 4096,
                "files": 3,
            })
        );
        assert_round_trip(&held);
    }

    #[test]
    fn a_skill_setting_key_is_written_as_text_and_read_back() {
        let id = SkillId::random();
        let key = SettingKey::Skill(id);
        let text = format!("skill:{id}");
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert!(key.is_skill());
        assert!(!key.is_host() && !key.is_factory() && !key.is_schedule() && !key.is_plain());
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        let item = StampKey::Overwritten(key);
        assert_eq!(
            format!("overwritten:{text}").parse::<StampKey>().unwrap(),
            item
        );
        assert_round_trip(&item);
        for bad in ["skill", "skill:", "skill:nope", "skills:x"] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
        for key in [
            SettingKey::Priority,
            SettingKey::Host(HostKind::Vims),
            SettingKey::Schedule(ScheduleId::random()),
        ] {
            assert!(!key.is_skill(), "{key}");
        }
    }

    #[test]
    fn a_skill_key_needs_protocol_12() {
        assert_eq!(
            SettingKey::Skill(SkillId::random()).since(),
            crate::messages::SKILLS_SINCE
        );
        assert_eq!(crate::messages::SKILLS_SINCE, 12);
    }

    #[test]
    fn each_skill_edit_names_its_setting_and_the_value_it_leaves() {
        let held = skill(1);
        let id = held.id;
        let key = StampKey::Setting(SettingKey::Skill(id));
        let edits = [
            (
                Edit::PutSkill {
                    skill: held.clone(),
                },
                EditValue::Sets(SettingValue::Skill(held.clone())),
            ),
            (Edit::RemoveSkill { id }, EditValue::Removes),
        ];
        for (edit, value) in edits {
            assert_eq!(edit.key(), key, "{edit:?}");
            assert_eq!(edit.value(), value, "{edit:?}");
            assert_round_trip(&edit);
        }
        assert_eq!(
            serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_skill","id":"{id}"}}"#))
                .unwrap(),
            Edit::RemoveSkill { id }
        );
        let put = serde_json::to_value(Edit::PutSkill { skill: held }).unwrap();
        assert_eq!(put["kind"], "put_skill");
        assert_eq!(put["skill"]["name"], "weekly-deps");
        assert_eq!(
            Edit::Dismiss {
                setting: SettingKey::Skill(id)
            }
            .key(),
            StampKey::Overwritten(SettingKey::Skill(id))
        );
    }

    #[test]
    fn shared_settings_hold_the_skills_by_id() {
        let settings = settings_with_skills();
        let (id, _) = settings.skills.iter().next().unwrap();
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["skills"][id.to_string()]["name"], "weekly-deps");
        assert_eq!(json["stamps"][format!("skill:{id}")]["seq"], 54);
        assert_eq!(
            json["overwritten"][format!("skill:{id}")]["kept"]["setting"],
            "skill"
        );
        let mac = settings.machines[0].id;
        assert_eq!(json["skill_seen"][mac.to_string()], 55, "{json}");
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn settings_without_skills_are_written_as_they_were_before_them() {
        let settings = settings_with_schedules();
        assert!(settings.skills.is_empty() && settings.skill_seen.is_empty());
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["skills", "skill_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn a_skill_at_every_cap_is_a_few_kilobytes_on_the_wire_and_holds_no_file_content() {
        let largest = Skill {
            id: SkillId::random(),
            name: "z".repeat(SKILL_NAME_MAX),
            description: "\u{1}".repeat(SKILL_DESCRIPTION_MAX),
            digest: "f".repeat(64),
            size: SKILL_MAX_BYTES,
            files: SKILL_MAX_FILES,
        };
        assert_eq!(largest.refusal(), None);
        let edit = serde_json::to_vec(&Edit::PutSkill {
            skill: largest.clone(),
        })
        .unwrap();
        assert!(edit.len() <= 8 * 1024, "{}", edit.len());
        let mut settings = settings_with_skills();
        let before = serde_json::to_vec(&settings).unwrap().len();
        settings.skills.insert(largest.id, largest);
        let after = serde_json::to_vec(&settings).unwrap().len();
        assert!(after - before <= 8 * 1024, "{}", after - before);
        let json = serde_json::to_value(skill(1)).unwrap();
        let mut fields: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            ["description", "digest", "files", "id", "name", "size"]
        );
    }

    #[test]
    fn a_copy_naming_a_setting_kind_this_build_does_not_know_is_refused_whole() {
        let stamp = serde_json::json!({ "seq": 56, "by": MachineId::random() });
        let with = |kind: &str| {
            let mut json = serde_json::to_value(settings_with_skills()).unwrap();
            json["stamps"][format!("{kind}:{}", SkillId::random())] = stamp.clone();
            serde_json::from_value::<SharedSettings>(json)
        };
        assert!(with("skill").is_ok());
        assert!(with("widget").is_err());
    }

    #[test]
    fn a_copy_for_protocol_12_is_the_whole_copy() {
        let settings = settings_with_skills();
        assert_eq!(settings.for_protocol(12), settings);
        assert_eq!(settings.for_protocol(13), settings);
    }

    #[test]
    fn a_copy_before_protocol_12_drops_the_skills_their_stamps_their_items_and_their_seen() {
        let settings = settings_with_skills();
        for protocol in crate::messages::MIN_PROTOCOL..crate::messages::SKILLS_SINCE {
            let copy = settings.for_protocol(protocol);
            assert!(copy.skills.is_empty(), "protocol {protocol}");
            assert!(copy.skill_seen.is_empty(), "protocol {protocol}");
            assert!(
                copy.stamps.keys().all(|key| !key.setting().is_skill()),
                "protocol {protocol}"
            );
            assert!(
                copy.overwritten.keys().all(|key| !key.is_skill()),
                "protocol {protocol}"
            );
        }
        let mut bare = settings.clone();
        bare.skills.clear();
        bare.skill_seen.clear();
        bare.stamps.retain(|key, _| !key.setting().is_skill());
        bare.overwritten.retain(|key, _| !key.is_skill());
        assert_eq!(settings.for_protocol(11), bare);
        assert_eq!(settings.for_protocol(9).schedules, settings.schedules);
        assert_eq!(settings.for_protocol(8).schedules.len(), 0);
    }

    #[test]
    fn a_copy_for_protocol_11_parses_with_the_protocol_11_settings_parser() {
        let settings = settings_with_skills();
        let copy = serde_json::to_string(&settings.for_protocol(11)).unwrap();
        let read: v11::SharedSettings = serde_json::from_str(&copy).expect(&copy);
        assert_eq!(read.seq, settings.seq);
        assert_eq!(read.host, settings.host);
        assert_eq!(read.schedules, settings.schedules);
        assert_eq!(read.schedule_seen, *settings.schedule_seen);
        assert_eq!(read.seen, settings.seen);
        assert_eq!(read.stamps.len(), 13);
        assert_eq!(read.overwritten.len(), 6);

        let whole = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<v11::SharedSettings>(&whole).is_err());
    }

    mod v11 {
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::str::FromStr;

        use serde::{Deserialize, Deserializer};

        use super::Frozen;
        use crate::hex::Hex;
        use crate::ids::{MachineId, ProjectId, ScheduleId};
        use crate::units::{Bytes, EpochMs};

        #[derive(Debug, Deserialize)]
        pub struct SharedSettings {
            pub seq: u64,
            pub machines: Frozen<Vec<Machine>>,
            pub priority: Vec<MachineId>,
            pub projects: Frozen<Vec<Project>>,
            pub limits: Frozen<BTreeMap<MachineId, Limits>>,
            #[serde(default)]
            pub stamps: BTreeMap<StampKey, Stamp>,
            #[serde(default)]
            pub seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub overwritten: BTreeMap<SettingKey, Overwritten>,
            #[serde(default)]
            pub numbered: Frozen<BTreeMap<EditId, Stamp>>,
            #[serde(default)]
            pub factory: Frozen<Option<FactorySettings>>,
            #[serde(default)]
            pub project_factory: Frozen<BTreeMap<ProjectId, ProjectFactory>>,
            #[serde(default)]
            pub factory_seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub host: Frozen<BTreeMap<HostKind, HostSettings>>,
            #[serde(default)]
            pub project_host: Frozen<BTreeMap<ProjectId, ProjectHost>>,
            #[serde(default)]
            pub host_seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub schedules: Frozen<BTreeMap<ScheduleId, Schedule>>,
            #[serde(default)]
            pub schedule_seen: BTreeMap<MachineId, u64>,
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum StampKey {
            Setting(SettingKey),
            Overwritten(SettingKey),
        }

        impl FromStr for SettingKey {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                let refused = || format!("`{text}` names no setting");
                let id = |rest: &str| rest.parse::<uuid::Uuid>().map_err(|_| refused());
                match text {
                    "priority" => return Ok(Self::Priority),
                    "factory" => return Ok(Self::Factory),
                    _ => {}
                }
                let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
                match kind {
                    "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
                    "project" => Ok(Self::Project(ProjectId(id(rest)?))),
                    "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
                    "factory" => Ok(Self::ProjectFactory(ProjectId(id(rest)?))),
                    "schedule" => Ok(Self::Schedule(ScheduleId(id(rest)?))),
                    "host" => match rest.parse::<HostKind>() {
                        Ok(kind) => Ok(Self::Host(kind)),
                        Err(_) => Ok(Self::ProjectHost(ProjectId(id(rest)?))),
                    },
                    _ => Err(refused()),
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

        macro_rules! from_text {
            ($key:ty) => {
                impl<'de> Deserialize<'de> for $key {
                    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        String::deserialize(d)?
                            .parse()
                            .map_err(serde::de::Error::custom)
                    }
                }
            };
        }

        from_text!(SettingKey);
        from_text!(StampKey);

        #[derive(Debug, Deserialize)]
        #[serde(tag = "setting", content = "value", rename_all = "snake_case")]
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
        }

        #[derive(Debug, Deserialize)]
        pub struct Overwritten {
            pub kept: Option<SettingValue>,
            pub lost: Option<SettingValue>,
            pub lost_stamp: Stamp,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
        pub struct Stamp {
            pub seq: u64,
            pub by: MachineId,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
        #[serde(transparent)]
        pub struct EditId(pub uuid::Uuid);

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Machine {
            pub id: MachineId,
            pub name: String,
            pub address: String,
            #[serde(default)]
            pub key: Hex,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Project {
            pub id: ProjectId,
            pub name: String,
            pub repo: String,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Limits {
            pub max_sessions: u32,
            pub max_load_per_core: f64,
            pub min_free_disk: Bytes,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct FactorySettings {
            pub paused: bool,
            #[serde(deserialize_with = "read_poll_seconds")]
            pub poll_seconds: u32,
            pub feedback_seconds: u64,
            pub max_runs: u32,
            pub max_gates: u32,
            pub model: String,
            pub effort: String,
        }

        impl Default for FactorySettings {
            fn default() -> Self {
                Self {
                    paused: false,
                    poll_seconds: 30,
                    feedback_seconds: 600,
                    max_runs: 3,
                    max_gates: 2,
                    model: "opus".into(),
                    effort: "high".into(),
                }
            }
        }

        fn read_poll_seconds<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
            let seconds = u64::deserialize(d)?;
            u32::try_from(seconds)
                .ok()
                .filter(|s| (10..=60).contains(s))
                .ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "poll_seconds is {seconds}: it must be from 10 to 60"
                    ))
                })
        }

        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Priority {
            High,
            #[default]
            Normal,
            Low,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(from = "ProjectFactoryRead")]
        pub struct ProjectFactory {
            pub on: bool,
            pub logins: Vec<String>,
            pub paused: bool,
            pub priority: Priority,
        }

        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct ProjectFactoryRead {
            on: bool,
            login: Option<String>,
            logins: Option<Vec<String>>,
            paused: bool,
            priority: Priority,
        }

        impl From<ProjectFactoryRead> for ProjectFactory {
            fn from(read: ProjectFactoryRead) -> Self {
                let logins = match (read.logins, read.login) {
                    (Some(logins), _) => logins,
                    (None, Some(login)) if !login.is_empty() => vec![login],
                    (None, _) => Vec::new(),
                };
                Self {
                    on: read.on,
                    logins,
                    paused: read.paused,
                    priority: read.priority,
                }
            }
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
        pub enum HostKind {
            #[serde(rename = "vims")]
            Vims,
        }

        impl FromStr for HostKind {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    "vims" => Ok(Self::Vims),
                    _ => Err(format!("{text:?} is not a host kind this build knows")),
                }
            }
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "kind", rename_all = "lowercase")]
        pub enum HostSettings {
            Vims(VimsSettings),
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct VimsSettings {
            pub owners: Vec<String>,
            pub login: String,
            pub vcpu_limit: u32,
        }

        impl Default for VimsSettings {
            fn default() -> Self {
                Self {
                    owners: vec!["Trilogy-Care".into()],
                    login: "tomkaczocha".into(),
                    vcpu_limit: 8,
                }
            }
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct ProjectHost {
            #[serde(default)]
            pub on: bool,
            #[serde(default)]
            pub paused: bool,
            #[serde(default)]
            pub login: String,
            #[serde(flatten)]
            pub options: HostOptions,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "kind", rename_all = "lowercase")]
        pub enum HostOptions {
            Vims(VimsOptions),
        }

        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct VimsOptions {
            pub template: String,
            pub gate_template: String,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Schedule {
            pub id: ScheduleId,
            pub project: ProjectId,
            #[serde(deserialize_with = "empty_is_none")]
            pub base: Option<String>,
            pub name: String,
            pub model: String,
            pub prompt: String,
            pub when: When,
            pub zone: String,
            pub paused: bool,
            pub armed: EpochMs,
            pub fired: Option<EpochMs>,
        }

        fn empty_is_none<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
            let text = String::deserialize(input)?;
            Ok((!text.is_empty()).then_some(text))
        }

        #[derive(Debug, PartialEq, Deserialize)]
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

        #[derive(Debug, PartialEq, Deserialize)]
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

        macro_rules! clock_unit {
            ($name:ident, $noun:literal, $last:literal) => {
                #[derive(Debug, PartialEq, Deserialize)]
                #[serde(try_from = "u8")]
                pub struct $name(u8);

                impl TryFrom<u8> for $name {
                    type Error = String;

                    fn try_from(value: u8) -> Result<Self, Self::Error> {
                        (value <= $last)
                            .then_some(Self(value))
                            .ok_or_else(|| format!("{value} is not {} (0 to {})", $noun, $last))
                    }
                }
            };
        }

        clock_unit!(Hour, "an hour", 23);
        clock_unit!(Minute, "a minute", 59);
    }

    mod v7 {
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::str::FromStr;

        use serde::{Deserialize, Deserializer};

        use super::Frozen;
        use crate::hex::Hex;
        use crate::ids::{MachineId, ProjectId};
        use crate::units::Bytes;

        #[derive(Debug, Deserialize)]
        pub struct SharedSettings {
            pub seq: u64,
            pub machines: Frozen<Vec<Machine>>,
            pub priority: Vec<MachineId>,
            pub projects: Frozen<Vec<Project>>,
            pub limits: Frozen<BTreeMap<MachineId, Limits>>,
            #[serde(default)]
            pub stamps: BTreeMap<StampKey, Stamp>,
            #[serde(default)]
            pub seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub overwritten: BTreeMap<SettingKey, Overwritten>,
            #[serde(default)]
            pub numbered: Frozen<BTreeMap<EditId, Stamp>>,
            #[serde(default)]
            pub factory: Frozen<Option<FactorySettings>>,
            #[serde(default)]
            pub project_factory: Frozen<BTreeMap<ProjectId, ProjectFactory>>,
            #[serde(default)]
            pub factory_seen: BTreeMap<MachineId, u64>,
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum SettingKey {
            Machine(MachineId),
            Priority,
            Project(ProjectId),
            Limits(MachineId),
            Factory,
            ProjectFactory(ProjectId),
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum StampKey {
            Setting(SettingKey),
            Overwritten(SettingKey),
        }

        impl FromStr for SettingKey {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                let refused = || format!("`{text}` names no setting");
                let id = |rest: &str| rest.parse::<uuid::Uuid>().map_err(|_| refused());
                match text {
                    "priority" => return Ok(Self::Priority),
                    "factory" => return Ok(Self::Factory),
                    _ => {}
                }
                let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
                match kind {
                    "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
                    "project" => Ok(Self::Project(ProjectId(id(rest)?))),
                    "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
                    "factory" => Ok(Self::ProjectFactory(ProjectId(id(rest)?))),
                    _ => Err(refused()),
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

        macro_rules! from_text {
            ($key:ty) => {
                impl<'de> Deserialize<'de> for $key {
                    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        String::deserialize(d)?
                            .parse()
                            .map_err(serde::de::Error::custom)
                    }
                }
            };
        }

        from_text!(SettingKey);
        from_text!(StampKey);

        #[derive(Debug, Deserialize)]
        #[serde(tag = "setting", content = "value", rename_all = "snake_case")]
        pub enum SettingValue {
            Machine(Machine),
            Priority(Vec<MachineId>),
            Project(Project),
            Limits(Limits),
            Factory(FactorySettings),
            ProjectFactory(ProjectFactory),
        }

        #[derive(Debug, Deserialize)]
        pub struct Overwritten {
            pub kept: Option<SettingValue>,
            pub lost: Option<SettingValue>,
            pub lost_stamp: Stamp,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
        pub struct Stamp {
            pub seq: u64,
            pub by: MachineId,
        }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
        #[serde(transparent)]
        pub struct EditId(pub uuid::Uuid);

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Machine {
            pub id: MachineId,
            pub name: String,
            pub address: String,
            #[serde(default)]
            pub key: Hex,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Project {
            pub id: ProjectId,
            pub name: String,
            pub repo: String,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        pub struct Limits {
            pub max_sessions: u32,
            pub max_load_per_core: f64,
            pub min_free_disk: Bytes,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(default)]
        pub struct FactorySettings {
            pub paused: bool,
            #[serde(deserialize_with = "read_poll_seconds")]
            pub poll_seconds: u32,
            pub feedback_seconds: u64,
            pub max_runs: u32,
            pub max_gates: u32,
            pub model: String,
            pub effort: String,
        }

        impl Default for FactorySettings {
            fn default() -> Self {
                Self {
                    paused: false,
                    poll_seconds: 30,
                    feedback_seconds: 600,
                    max_runs: 3,
                    max_gates: 2,
                    model: "opus".into(),
                    effort: "high".into(),
                }
            }
        }

        fn read_poll_seconds<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
            let seconds = u64::deserialize(d)?;
            u32::try_from(seconds)
                .ok()
                .filter(|s| (10..=60).contains(s))
                .ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "poll_seconds is {seconds}: it must be from 10 to 60"
                    ))
                })
        }

        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Priority {
            High,
            #[default]
            Normal,
            Low,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(from = "ProjectFactoryRead")]
        pub struct ProjectFactory {
            pub on: bool,
            pub logins: Vec<String>,
            pub paused: bool,
            pub priority: Priority,
        }

        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct ProjectFactoryRead {
            on: bool,
            login: Option<String>,
            logins: Option<Vec<String>>,
            paused: bool,
            priority: Priority,
        }

        impl From<ProjectFactoryRead> for ProjectFactory {
            fn from(read: ProjectFactoryRead) -> Self {
                let logins = match (read.logins, read.login) {
                    (Some(logins), _) => logins,
                    (None, Some(login)) if !login.is_empty() => vec![login],
                    (None, _) => Vec::new(),
                };
                Self {
                    on: read.on,
                    logins,
                    paused: read.paused,
                    priority: read.priority,
                }
            }
        }
    }

    fn machine_json(key: &str) -> String {
        format!(
            r#"{{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","name":"m","address":"a","key":"{key}"}}"#
        )
    }

    #[test]
    fn a_machine_key_that_is_not_hex_is_refused() {
        for key in ["zz", "abc"] {
            assert!(
                parse_error::<Machine>(&machine_json(key)).contains("not hex"),
                "{key}"
            );
        }
        for key in ["", "00ff", "ABCD"] {
            serde_json::from_str::<Machine>(&machine_json(key)).expect(key);
        }
    }

    fn rules_skill() -> Skill {
        skill(1)
    }

    #[test]
    fn a_skill_within_every_rule_has_no_refusal() {
        assert_eq!(rules_skill().refusal(), None);
        let edge = Skill {
            name: format!("a{}", "-".repeat(63)),
            description: "d".repeat(SKILL_DESCRIPTION_MAX),
            digest: "f".repeat(64),
            size: SKILL_MAX_BYTES,
            files: SKILL_MAX_FILES,
            ..rules_skill()
        };
        assert_eq!(edge.refusal(), None);
        let least = Skill {
            name: "0".into(),
            description: "d".into(),
            size: 0,
            files: 1,
            ..rules_skill()
        };
        assert_eq!(least.refusal(), None);
    }

    #[test]
    fn each_skill_field_rule_refuses_with_its_own_phrase() {
        let named = |name: &str| Skill {
            name: name.into(),
            ..rules_skill()
        };
        for name in ["", "-a", "A", "a_b", "a b", "\u{e9}", &"a".repeat(65)] {
            assert_eq!(
                named(name).refusal(),
                Some("the skill name is not 1 to 64 lowercase letters, digits and hyphens"),
                "{name:?}"
            );
        }
        for description in [String::new(), "d".repeat(SKILL_DESCRIPTION_MAX + 1)] {
            let skill = Skill {
                description,
                ..rules_skill()
            };
            assert_eq!(
                skill.refusal(),
                Some("the skill description is not 1 to 1024 characters")
            );
        }
        let wide = Skill {
            description: "\u{e9}".repeat(SKILL_DESCRIPTION_MAX),
            ..rules_skill()
        };
        assert_eq!(wide.refusal(), None);
        for digest in [
            "",
            "a",
            &"a".repeat(63),
            &"a".repeat(65),
            &"A".repeat(64),
            &"g".repeat(64),
        ] {
            let skill = Skill {
                digest: digest.into(),
                ..rules_skill()
            };
            assert_eq!(
                skill.refusal(),
                Some("the skill digest is not 64 lowercase hex characters"),
                "{digest:?}"
            );
        }
        let big = Skill {
            size: SKILL_MAX_BYTES + 1,
            ..rules_skill()
        };
        assert_eq!(big.refusal(), Some("the skill is larger than 10 MiB"));
        for files in [0, SKILL_MAX_FILES + 1] {
            let skill = Skill {
                files,
                ..rules_skill()
            };
            assert_eq!(
                skill.refusal(),
                Some("the skill does not hold 1 to 2000 files")
            );
        }
    }

    #[test]
    fn skill_name_ok_accepts_only_a_lowercase_slug_of_up_to_64() {
        assert!(skill_name_ok("a"));
        assert!(skill_name_ok("9-lives"));
        assert!(skill_name_ok(&"a".repeat(64)));
        assert!(!skill_name_ok(""));
        assert!(!skill_name_ok("-x"));
        assert!(!skill_name_ok("X"));
        assert!(!skill_name_ok(&"a".repeat(65)));
    }

    #[test]
    fn skill_named_picks_the_live_skill_with_the_higher_stamp() {
        let low = MachineId(uuid::Uuid::from_u128(1));
        let high = MachineId(uuid::Uuid::from_u128(2));
        let (one, two) = (skill(1), skill(2));
        let other = Skill {
            name: "other".into(),
            ..skill(3)
        };
        let mut settings = SharedSettings::default();
        assert!(settings.skill_named("weekly-deps").is_none());
        for held in [&one, &two, &other] {
            settings.skills.insert(held.id, held.clone());
        }
        let mut stamped = |a: (u64, MachineId), b: (u64, MachineId)| {
            for (held, (seq, by)) in [(&one, a), (&two, b)] {
                settings.stamps.insert(
                    StampKey::Setting(SettingKey::Skill(held.id)),
                    Stamp { seq, by },
                );
            }
            settings.clone()
        };
        let named = |s: &SharedSettings| s.skill_named("weekly-deps").cloned();
        assert_eq!(named(&stamped((3, low), (4, low))), Some(two.clone()));
        assert_eq!(named(&stamped((5, low), (4, high))), Some(one.clone()));
        assert_eq!(named(&stamped((4, high), (4, low))), Some(two.clone()));
        assert_eq!(named(&stamped((4, low), (4, high))), Some(one.clone()));
        let both = stamped((1, low), (1, low));
        assert_eq!(both.skill_named("other"), Some(&other));
        assert_eq!(both.skill_named("absent"), None);
        let mut settings = both;
        settings.skills.remove(&two.id);
        assert_eq!(named(&settings), Some(one.clone()));
        settings.skills.remove(&one.id);
        assert_eq!(named(&settings), None);
    }

    const LATER_KEY: &str = "later:00000000-0000-0000-0000-000000000001";

    fn settings_a_later_build_wrote() -> (String, SharedSettings) {
        let by = MachineId(uuid::Uuid::from_u128(5));
        let project = Project {
            id: ProjectId(uuid::Uuid::from_u128(6)),
            name: "web".into(),
            repo: "acme/web".into(),
        };
        let key = SettingKey::Project(project.id);
        let stamp = Stamp { seq: 3, by };
        let json = serde_json::json!({
            "seq": 3,
            "machines": [],
            "priority": [],
            "projects": [project],
            "limits": {},
            "stamps": {
                key.to_string(): stamp,
                LATER_KEY: { "seq": 2, "by": by },
            },
            "overwritten": {
                LATER_KEY: { "kept": null, "lost": null, "lost_stamp": { "seq": 1, "by": by } },
                key.to_string(): {
                    "kept": { "setting": "later", "value": {} },
                    "lost": null,
                    "lost_stamp": { "seq": 1, "by": by },
                },
            },
            "host": { "later": { "kind": "later" } },
        });
        let readable = SharedSettings {
            seq: 3,
            projects: vec![project],
            stamps: [(StampKey::Setting(key), stamp)].into(),
            ..SharedSettings::default()
        };
        (json.to_string(), readable)
    }

    #[test]
    fn a_lenient_read_leaves_out_and_counts_what_this_build_cannot_name() {
        let (json, readable) = settings_a_later_build_wrote();
        assert!(serde_json::from_str::<SharedSettings>(&json).is_err());
        let (read, dropped) = SharedSettings::from_json_lenient(&json).unwrap();
        assert_eq!(read, readable);
        assert_eq!(dropped, 4);
    }

    #[test]
    fn a_lenient_read_of_settings_this_build_reads_strictly_drops_nothing() {
        let mut held = settings_with_accounts();
        held.host
            .insert(HostKind::Vims, HostSettings::Vims(VimsSettings::default()));
        for settings in [held, SharedSettings::default()] {
            let json = serde_json::to_string(&settings).unwrap();
            let strict = serde_json::from_str::<SharedSettings>(&json).unwrap();
            let (read, dropped) = SharedSettings::from_json_lenient(&json).unwrap();
            assert_eq!(read, strict);
            assert_eq!(read, settings);
            assert_eq!(dropped, 0);
        }
    }

    #[test]
    fn a_lenient_read_of_what_is_not_settings_is_an_error() {
        for json in [
            "{",
            r#"{"machines":[],"priority":[],"projects":[],"limits":{}}"#,
            "[]",
            "3",
        ] {
            assert!(SharedSettings::from_json_lenient(json).is_err(), "{json}");
        }
    }

    pub(crate) fn lesson(n: u8) -> Lesson {
        Lesson {
            id: LessonId([n; 16]),
            skill: "weekly-deps".into(),
            text: "- run the audit before the bump".into(),
            session: crate::ids::SessionId(uuid::Uuid::from_u128(9)),
            project: Some(ProjectId(uuid::Uuid::from_u128(7))),
            at: 1_700_000_000_000,
            exported: false,
        }
    }

    pub(crate) fn settings_with_lessons() -> SharedSettings {
        let mut settings = settings_with_skills();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let held = lesson(1);
        let key = SettingKey::Lesson(held.id);
        settings.lessons.insert(held.id, held.clone());
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq: 56, by: mac });
        settings.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 57, by: mac },
        );
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Lesson(held.clone())),
                lost: Some(SettingValue::Lesson(Lesson {
                    exported: true,
                    ..held
                })),
                lost_stamp: Stamp { seq: 55, by: vps },
            },
        );
        *settings.lesson_seen = [(mac, 57), (vps, 55)].into();
        settings.seq = 57;
        settings
    }

    pub(crate) fn identity(n: u8) -> IdentityKey {
        IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
    }

    pub(crate) fn settings_with_accounts() -> SharedSettings {
        let mut settings = settings_with_lessons();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let claude = settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default();
        claude.order = vec![identity(1), identity(2)];
        claude.disabled = [identity(2)].into();
        claude.removed = [identity(3)].into();
        let defaults = SessionDefaults {
            provider: Provider::Claude.as_str().into(),
            model: "sonnet".into(),
            effort: "max".into(),
        };
        settings.accounts.defaults = Some(defaults.clone());
        let items = [
            (
                SettingKey::AccountOrder(Provider::Claude),
                SettingValue::AccountOrder(vec![identity(1), identity(2)]),
                SettingValue::AccountOrder(vec![identity(2), identity(1)]),
            ),
            (
                SettingKey::AccountDisabled(Provider::Claude),
                SettingValue::AccountDisabled([identity(2)].into()),
                SettingValue::AccountDisabled([identity(1)].into()),
            ),
            (
                SettingKey::AccountRemoved(Provider::Claude),
                SettingValue::AccountRemoved([identity(3)].into()),
                SettingValue::AccountRemoved(Default::default()),
            ),
            (
                SettingKey::AccountDefaults,
                SettingValue::AccountDefaults(defaults.clone()),
                SettingValue::AccountDefaults(SessionDefaults {
                    model: "opus".into(),
                    ..defaults
                }),
            ),
        ];
        for (seq, (key, kept, lost)) in (58..).zip(items) {
            settings
                .stamps
                .insert(StampKey::Setting(key.clone()), Stamp { seq, by: mac });
            settings.stamps.insert(
                StampKey::Overwritten(key.clone()),
                Stamp {
                    seq: seq + 4,
                    by: mac,
                },
            );
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(kept),
                    lost: Some(lost),
                    lost_stamp: Stamp {
                        seq: seq - 1,
                        by: vps,
                    },
                },
            );
        }
        *settings.account_seen = [(mac, 65), (vps, 60)].into();
        settings.seq = 65;
        settings
    }

    mod account_setting {
        use std::collections::BTreeSet;

        use super::*;
        use crate::messages::{ACCOUNTS_SINCE, PROTOCOL};

        fn keys() -> [(SettingKey, &'static str); 4] {
            [
                (
                    SettingKey::AccountOrder(Provider::Claude),
                    "account_order:claude",
                ),
                (
                    SettingKey::AccountDisabled(Provider::Claude),
                    "account_disabled:claude",
                ),
                (
                    SettingKey::AccountRemoved(Provider::Claude),
                    "account_removed:claude",
                ),
                (SettingKey::AccountDefaults, "account_defaults"),
            ]
        }

        #[test]
        fn an_account_setting_key_is_written_as_text_and_read_back() {
            for (key, text) in keys() {
                assert_eq!(key.to_string(), text);
                assert_eq!(text.parse::<SettingKey>().unwrap(), key);
                assert_round_trip(&key);
                assert!(key.is_account(), "{key}");
                assert_eq!(key.family(), Some(Family::Account), "{key}");
                assert!(
                    !key.is_plain()
                        && !key.is_lesson()
                        && !key.is_skill()
                        && !key.is_host()
                        && !key.is_factory()
                        && !key.is_schedule(),
                    "{key}"
                );
                let stamp_key = StampKey::Setting(key.clone());
                assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
                assert_round_trip(&stamp_key);
                let item = StampKey::Overwritten(key);
                assert_eq!(
                    format!("overwritten:{text}").parse::<StampKey>().unwrap(),
                    item
                );
                assert_round_trip(&item);
            }
            for bad in [
                "account_order",
                "account_order:",
                "account_order:unknown",
                "account_order:gemini",
                "account_order:Claude",
                "account_disabled:",
                "account_removed:openai",
                "account_defaults:claude",
                "account:claude",
                "accounts_order:claude",
                "account_default",
            ] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
            for key in [
                SettingKey::Priority,
                SettingKey::Factory,
                SettingKey::Host(HostKind::Vims),
                SettingKey::Lesson(LessonId([1; 16])),
            ] {
                assert!(!key.is_account(), "{key}");
            }
        }

        fn read_before_agent_providers(key: &str) -> Result<(), String> {
            let key = key.strip_prefix("overwritten:").unwrap_or(key);
            match key.split_once(':') {
                Some(("account_order" | "account_disabled" | "account_removed", "claude")) => {
                    Ok(())
                }
                Some(("account_order" | "account_disabled" | "account_removed", _)) => {
                    Err(format!("`{key}` names no setting"))
                }
                _ => Ok(()),
            }
        }

        pub(super) fn hold_codex(settings: &mut SharedSettings) {
            let claude = settings.accounts.providers[&Provider::Claude].clone();
            settings.accounts.providers.insert(Provider::Codex, claude);
            let by = settings.machines[0].id;
            for key in CODEX_KEYS {
                for stamped in [
                    StampKey::Setting(key.clone()),
                    StampKey::Overwritten(key.clone()),
                ] {
                    settings.stamps.insert(stamped, Stamp { seq: 90, by });
                }
                settings.overwritten.insert(
                    key,
                    Overwritten {
                        kept: None,
                        lost: None,
                        lost_stamp: Stamp { seq: 1, by },
                    },
                );
            }
            *settings.codex_seen = [(by, 90)].into();
        }

        fn holding_codex() -> SharedSettings {
            let mut settings = settings_with_accounts();
            hold_codex(&mut settings);
            settings
        }

        #[test]
        fn a_copy_below_agent_providers_holds_no_key_an_older_peer_cannot_read() {
            let settings = holding_codex();
            let read = |copy: &SharedSettings| -> Result<(), String> {
                copy.stamps
                    .keys()
                    .map(ToString::to_string)
                    .chain(copy.overwritten.keys().map(ToString::to_string))
                    .try_for_each(|key| read_before_agent_providers(&key))
            };
            assert!(read(&settings).is_err());
            for protocol in ACCOUNTS_SINCE..crate::messages::AGENT_PROVIDERS_SINCE {
                let copy = settings.for_protocol(protocol);
                assert_eq!(read(&copy), Ok(()), "protocol {protocol}");
                assert!(!copy.accounts.providers.contains_key(&Provider::Codex));
                assert!(copy.codex_seen.is_empty(), "protocol {protocol}");
                assert!(!copy.account_seen.is_empty(), "protocol {protocol}");
                assert_eq!(copy.account_seen, settings.account_seen);
                assert!(copy.accounts.providers.contains_key(&Provider::Claude));
                assert!(
                    copy.stamps
                        .contains_key(&StampKey::Setting(SettingKey::AccountOrder(
                            Provider::Claude
                        )))
                );
            }
            assert_eq!(
                settings.for_protocol(crate::messages::AGENT_PROVIDERS_SINCE),
                settings
            );
        }

        #[test]
        fn codex_seen_is_written_by_that_name_and_only_when_it_holds_a_mark() {
            let settings = holding_codex();
            let by = settings.machines[0].id;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["codex_seen"][by.to_string()], 90, "{json}");
            assert_round_trip(&settings);
            let bare = serde_json::to_value(settings_with_accounts()).unwrap();
            assert!(bare.get("codex_seen").is_none(), "{bare}");
        }

        #[test]
        fn an_account_key_needs_accounts_since_and_its_family_is_named_account() {
            for (key, _) in keys() {
                assert_eq!(key.since(), ACCOUNTS_SINCE, "{key}");
            }
            assert_eq!(Family::Account.since(), ACCOUNTS_SINCE);
            assert_eq!(Family::Account.name(), "account");
            const { assert!(ACCOUNTS_SINCE <= PROTOCOL) };
        }

        #[test]
        fn each_account_edit_names_its_setting_and_the_value_it_leaves() {
            let claude = Provider::Claude;
            let order = vec![identity(2), identity(1)];
            let set: BTreeSet<IdentityKey> = [identity(1)].into();
            let defaults = SessionDefaults {
                provider: claude.as_str().into(),
                model: "sonnet".into(),
                effort: "low".into(),
            };
            let edits = [
                (
                    Edit::SetAccountOrder {
                        provider: claude,
                        order: order.clone(),
                    },
                    SettingKey::AccountOrder(claude),
                    EditValue::Sets(SettingValue::AccountOrder(order.clone())),
                    "set_account_order",
                ),
                (
                    Edit::AppendAccount {
                        provider: claude,
                        identity: identity(3),
                    },
                    SettingKey::AccountOrder(claude),
                    EditValue::AdjustsHeld,
                    "append_account",
                ),
                (
                    Edit::SetDisabledAccounts {
                        provider: claude,
                        disabled: set.clone(),
                    },
                    SettingKey::AccountDisabled(claude),
                    EditValue::Sets(SettingValue::AccountDisabled(set.clone())),
                    "set_disabled_accounts",
                ),
                (
                    Edit::DisableAccount {
                        provider: claude,
                        identity: identity(1),
                        disabled: false,
                    },
                    SettingKey::AccountDisabled(claude),
                    EditValue::AdjustsHeld,
                    "disable_account",
                ),
                (
                    Edit::SetRemovedAccounts {
                        provider: claude,
                        removed: set.clone(),
                    },
                    SettingKey::AccountRemoved(claude),
                    EditValue::Sets(SettingValue::AccountRemoved(set.clone())),
                    "set_removed_accounts",
                ),
                (
                    Edit::RemoveAccount {
                        provider: claude,
                        identity: identity(1),
                        removed: true,
                        re_add: None,
                    },
                    SettingKey::AccountRemoved(claude),
                    EditValue::AdjustsHeld,
                    "remove_account",
                ),
                (
                    Edit::SetAccountDefaults {
                        defaults: defaults.clone(),
                    },
                    SettingKey::AccountDefaults,
                    EditValue::Sets(SettingValue::AccountDefaults(defaults.clone())),
                    "set_account_defaults",
                ),
            ];
            for (edit, key, value, kind) in edits {
                assert_eq!(edit.key(), StampKey::Setting(key.clone()), "{edit:?}");
                assert_eq!(edit.value(), value, "{edit:?}");
                assert_round_trip(&edit);
                let json = serde_json::to_value(&edit).unwrap();
                assert_eq!(json["kind"], kind, "{json}");
                assert_eq!(
                    Edit::Dismiss {
                        setting: key.clone()
                    }
                    .key(),
                    StampKey::Overwritten(key)
                );
            }
            let append: Edit = serde_json::from_str(&format!(
                r#"{{"kind":"append_account","provider":"claude","identity":"{}"}}"#,
                identity(3)
            ))
            .unwrap();
            assert_eq!(
                append,
                Edit::AppendAccount {
                    provider: claude,
                    identity: identity(3)
                }
            );
            let json = serde_json::to_value(Edit::SetAccountDefaults { defaults }).unwrap();
            assert_eq!(
                json["defaults"],
                serde_json::json!({"provider": "claude", "model": "sonnet", "effort": "low"})
            );
        }

        #[test]
        fn shared_settings_hold_the_accounts_per_provider_and_the_defaults() {
            let settings = settings_with_accounts();
            let json = serde_json::to_value(&settings).unwrap();
            let claude = &json["accounts"]["providers"]["claude"];
            assert_eq!(
                claude["order"],
                serde_json::json!([identity(1), identity(2)]),
                "{json}"
            );
            assert_eq!(claude["disabled"], serde_json::json!([identity(2)]));
            assert_eq!(claude["removed"], serde_json::json!([identity(3)]));
            assert_eq!(
                json["accounts"]["defaults"],
                serde_json::json!({"provider": "claude", "model": "sonnet", "effort": "max"})
            );
            assert_eq!(json["stamps"]["account_order:claude"]["seq"], 58);
            assert_eq!(json["stamps"]["account_defaults"]["seq"], 61);
            assert_eq!(
                json["overwritten"]["account_order:claude"]["kept"]["setting"],
                "account_order"
            );
            assert_eq!(
                json["overwritten"]["account_defaults"]["lost"]["value"]["model"],
                "opus"
            );
            let mac = settings.machines[0].id;
            assert_eq!(json["account_seen"][mac.to_string()], 65, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn an_empty_list_is_left_out_of_what_is_written() {
            let mut settings = settings_with_lessons();
            settings
                .accounts
                .providers
                .entry(Provider::Claude)
                .or_default()
                .disabled = [identity(1)].into();
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["accounts"],
                serde_json::json!({"providers": {"claude": {"disabled": [identity(1)]}}}),
            );
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn settings_without_accounts_are_written_as_they_were_before_them() {
            let settings = settings_with_lessons();
            assert!(settings.accounts.is_empty() && settings.account_seen.is_empty());
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["accounts", "account_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn a_copy_written_before_accounts_still_parses_with_none_held() {
            let old = r#"{"seq":4,"machines":[],"priority":[],"projects":[],"limits":{},"lesson_seen":{}}"#;
            let read: SharedSettings = serde_json::from_str(old).unwrap();
            assert!(read.accounts.is_empty());
            assert!(read.account_seen.is_empty());
            assert_eq!(read.seq, 4);
        }

        #[test]
        fn with_no_defaults_set_the_defaults_read_as_claude_opus_high() {
            let none = AccountSettings::default();
            assert_eq!(
                none.session_defaults(),
                SessionDefaults {
                    provider: Provider::Claude.as_str().into(),
                    model: "opus".into(),
                    effort: "high".into(),
                }
            );
            let settings = settings_with_accounts();
            assert_eq!(
                settings.accounts.session_defaults(),
                SessionDefaults {
                    provider: Provider::Claude.as_str().into(),
                    model: "sonnet".into(),
                    effort: "max".into(),
                }
            );
        }

        #[test]
        fn a_provider_this_build_does_not_know_is_left_out_when_read() {
            let json = serde_json::json!({
                "providers": {
                    "claude": {"order": [identity(1)]},
                    "mistral": {"order": [identity(2)]},
                    "gemini": {"removed": [identity(3)]},
                },
            });
            let read: AccountSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read.providers.len(), 1, "{read:?}");
            assert_eq!(read.providers[&Provider::Claude].order, vec![identity(1)]);
            let empty = serde_json::json!({"providers": {"claude": {}}});
            let read: AccountSettings = serde_json::from_value(empty).unwrap();
            assert!(read.is_empty() && read.providers.is_empty(), "{read:?}");
        }

        #[test]
        fn defaults_naming_a_provider_this_build_does_not_know_are_written_as_they_were_read() {
            let defaults =
                serde_json::json!({"provider": "gemini", "model": "gpt", "effort": "low"});
            let json = serde_json::json!({"defaults": defaults});
            let read: AccountSettings = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(serde_json::to_value(&read).unwrap(), json);
            let value = serde_json::json!({"setting": "account_defaults", "value": defaults});
            let carried: SettingValue = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(&carried).unwrap(), value);
            let edit = serde_json::json!({"kind": "set_account_defaults", "defaults": defaults});
            let sent: Edit = serde_json::from_value(edit.clone()).unwrap();
            assert_eq!(serde_json::to_value(&sent).unwrap(), edit);
        }

        #[test]
        fn defaults_naming_a_provider_this_build_does_not_know_read_as_claude_opus_high() {
            for provider in ["gemini", "unknown", "Claude", ""] {
                let json = serde_json::json!({
                    "defaults": {"provider": provider, "model": "gpt", "effort": "low"},
                });
                let read: AccountSettings = serde_json::from_value(json).unwrap();
                assert_eq!(
                    read.session_defaults(),
                    AccountSettings::default().session_defaults(),
                    "{provider}"
                );
            }
        }

        #[test]
        fn a_provider_in_a_setting_key_is_read_by_its_wire_name() {
            let provider = Provider::Claude;
            let wire = serde_json::to_value(provider).unwrap();
            assert_eq!(wire, provider.as_str());
            assert_eq!(known_provider(provider.as_str()), Some(provider));
            for text in ["unknown", "gemini", "Claude", ""] {
                assert_eq!(known_provider(text), None, "{text}");
            }
        }

        #[test]
        fn a_copy_for_accounts_since_is_the_whole_copy() {
            let settings = settings_with_accounts();
            assert_eq!(settings.for_protocol(ACCOUNTS_SINCE), settings);
            assert_eq!(settings.for_protocol(ACCOUNTS_SINCE + 1), settings);
        }

        #[test]
        fn a_copy_before_accounts_since_drops_the_accounts_their_stamps_their_items_and_their_seen()
        {
            let settings = settings_with_accounts();
            for protocol in crate::messages::MIN_PROTOCOL..ACCOUNTS_SINCE {
                let copy = settings.for_protocol(protocol);
                assert!(copy.accounts.is_empty(), "protocol {protocol}");
                assert!(copy.account_seen.is_empty(), "protocol {protocol}");
                assert!(
                    copy.stamps.keys().all(|key| !key.setting().is_account()),
                    "protocol {protocol}"
                );
                assert!(
                    copy.overwritten.keys().all(|key| !key.is_account()),
                    "protocol {protocol}"
                );
            }
            let mut bare = settings.clone();
            bare.accounts = AccountSettings::default();
            bare.account_seen.clear();
            bare.stamps.retain(|key, _| !key.setting().is_account());
            bare.overwritten.retain(|key, _| !key.is_account());
            assert_eq!(settings.for_protocol(ACCOUNTS_SINCE - 1), bare);
            assert_eq!(
                settings.for_protocol(ACCOUNTS_SINCE - 1).lessons,
                settings.lessons
            );
        }

        #[test]
        fn a_copy_for_protocol_12_parses_with_the_protocol_12_settings_parser() {
            let settings = settings_with_accounts();
            let copy = serde_json::to_string(&settings.for_protocol(12)).unwrap();
            let read: super::lesson_setting::v12::SharedSettings =
                serde_json::from_str(&copy).expect(&copy);
            assert_eq!(read.seq, settings.seq);
            assert_eq!(read.skills, settings.skills);
            let whole = serde_json::to_string(&settings).unwrap();
            assert!(
                serde_json::from_str::<super::lesson_setting::v12::SharedSettings>(&whole).is_err()
            );
        }

        #[test]
        fn each_account_value_is_written_with_its_setting_name() {
            let values = [
                (
                    SettingValue::AccountOrder(vec![identity(1)]),
                    "account_order",
                ),
                (
                    SettingValue::AccountDisabled([identity(1)].into()),
                    "account_disabled",
                ),
                (
                    SettingValue::AccountRemoved([identity(1)].into()),
                    "account_removed",
                ),
                (
                    SettingValue::AccountDefaults(AccountSettings::default().session_defaults()),
                    "account_defaults",
                ),
            ];
            for (value, name) in values {
                let json = serde_json::to_value(&value).unwrap();
                assert_eq!(json["setting"], name, "{json}");
                assert_round_trip(&value);
            }
        }

        mod re_adds {
            use super::*;
            use crate::messages::RE_ADDS_SINCE;

            fn re_added() -> SharedSettings {
                let mut settings = settings_with_accounts();
                let stamp = Stamp {
                    seq: 66,
                    by: settings.machines[0].id,
                };
                let held = settings
                    .accounts
                    .providers
                    .entry(Provider::Claude)
                    .or_default();
                held.returned.insert(
                    identity(1),
                    Returned {
                        re_add: Some(ReAddId::random()),
                        stamp,
                        vouched: Stamp {
                            seq: 67,
                            by: stamp.by,
                        },
                    },
                );
                settings
            }

            #[test]
            fn a_remove_account_without_a_re_add_reads_as_none_and_is_written_without_one() {
                let json = format!(
                    r#"{{"kind":"remove_account","provider":"claude","identity":"{}","removed":true}}"#,
                    identity(1)
                );
                let edit: Edit = serde_json::from_str(&json).unwrap();
                assert_eq!(
                    edit,
                    Edit::RemoveAccount {
                        provider: Provider::Claude,
                        identity: identity(1),
                        removed: true,
                        re_add: None,
                    }
                );
                let written = serde_json::to_value(&edit).unwrap();
                assert!(written.get("re_add").is_none(), "{written}");
            }

            #[test]
            fn a_remove_account_with_a_re_add_is_written_and_read_back() {
                let mark = ReAddId::random();
                let edit = Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity(1),
                    removed: true,
                    re_add: Some(mark),
                };
                assert_round_trip(&edit);
                let json = serde_json::to_value(&edit).unwrap();
                assert_eq!(json["re_add"], mark.to_string(), "{json}");
                assert_eq!(mark.to_string().parse::<ReAddId>().unwrap(), mark);
            }

            #[test]
            fn the_re_adds_are_held_with_the_provider_and_read_back() {
                let settings = re_added();
                let json = serde_json::to_value(&settings).unwrap();
                assert_eq!(
                    json["accounts"]["providers"]["claude"]["returned"][identity(1).to_string()]["stamp"]
                        ["seq"],
                    66,
                    "{json}"
                );
                assert_eq!(
                    json["accounts"]["providers"]["claude"]["returned"][identity(1).to_string()]["vouched"]
                        ["seq"],
                    67,
                    "{json}"
                );
                let read: SharedSettings = serde_json::from_value(json).unwrap();
                assert_eq!(read, settings);
            }

            #[test]
            fn a_copy_for_a_protocol_below_re_adds_holds_none() {
                let settings = re_added();
                let copy = settings.for_protocol(RE_ADDS_SINCE - 1);
                assert!(
                    copy.accounts
                        .providers
                        .values()
                        .all(|held| held.returned.is_empty())
                );
                let json = serde_json::to_value(&copy).unwrap();
                assert!(!json.to_string().contains("returned"), "{json}");
                assert!(!json.to_string().contains("vouched"), "{json}");
                assert_eq!(settings.for_protocol(RE_ADDS_SINCE), settings);
            }

            #[test]
            fn a_provider_holding_only_re_adds_is_dropped_for_a_protocol_below_re_adds() {
                let mut settings = SharedSettings::default();
                settings.accounts.providers.insert(
                    Provider::Claude,
                    ProviderAccounts {
                        returned: [(
                            identity(1),
                            Returned {
                                re_add: None,
                                stamp: Stamp::NONE,
                                vouched: Stamp::NONE,
                            },
                        )]
                        .into(),
                        ..ProviderAccounts::default()
                    },
                );
                assert!(!settings.accounts.providers[&Provider::Claude].is_empty());
                let copy = settings.for_protocol(RE_ADDS_SINCE - 1);
                assert!(copy.accounts.providers.is_empty());
            }
        }
    }

    pub(crate) fn director_on() -> DirectorSettings {
        DirectorSettings::new(
            NeedsInfoMode::Off,
            StuckRetryMode::Off,
            AnswersPerIssue::new(3).unwrap(),
            true,
            DisputedFindingMode::Off,
        )
    }

    pub(crate) fn settings_with_director() -> SharedSettings {
        let mut settings = settings_with_accounts();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        settings.director = director_on();
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Director),
            Stamp { seq: 66, by: mac },
        );
        settings.stamps.insert(
            StampKey::Overwritten(SettingKey::Director),
            Stamp { seq: 67, by: mac },
        );
        settings.overwritten.insert(
            SettingKey::Director,
            Overwritten {
                kept: Some(SettingValue::Director(director_on())),
                lost: Some(SettingValue::Director(DirectorSettings::new(
                    NeedsInfoMode::Draft,
                    StuckRetryMode::Send,
                    AnswersPerIssue::new(5).unwrap(),
                    false,
                    DisputedFindingMode::Rule,
                ))),
                lost_stamp: Stamp { seq: 65, by: vps },
            },
        );
        *settings.director_seen = [(mac, 67), (vps, 66)].into();
        settings.seq = 67;
        settings
    }

    mod director {
        use super::*;
        use crate::messages::{DIRECTOR_SETTINGS_SINCE, MIN_PROTOCOL, PROTOCOL};

        #[test]
        fn a_fleet_that_never_saved_the_director_reads_off_off_one_answer_and_not_paused() {
            let none = DirectorSettings::default();
            assert_eq!(none.needs_info, NeedsInfoMode::Off);
            assert_eq!(none.stuck_retry, StuckRetryMode::Off);
            assert_eq!(none.answers_per_issue.get(), 1);
            assert!(!none.paused);
            assert_eq!(none.disputed_finding, DisputedFindingMode::Off);
            assert!(none.is_default());
            assert!(!director_on().is_default());
            let old = r#"{"seq":4,"machines":[],"priority":[],"projects":[],"limits":{}}"#;
            let read: SharedSettings = serde_json::from_str(old).unwrap();
            assert_eq!(read.director, none);
            assert!(read.director_seen.is_empty());
        }

        #[test]
        fn the_director_fields_are_the_fields_of_the_struct_the_web_is_told_about() {
            let decl = <DirectorSettings as ts_rs::TS>::decl(&ts_rs::Config::new());
            let body = decl
                .split_once('{')
                .and_then(|(_, rest)| rest.rsplit_once('}'))
                .map(|(body, _)| body)
                .unwrap();
            let declared: Vec<&str> = body
                .split(',')
                .filter_map(|field| field.split_once(':'))
                .map(|(name, _)| name.trim().trim_end_matches('?'))
                .collect();
            assert_eq!(declared, DirectorSettings::FIELDS, "{decl}");
        }

        #[test]
        fn the_director_fields_are_the_keys_every_value_is_written_with() {
            for settings in [DirectorSettings::default(), director_on()] {
                let json = serde_json::to_value(&settings).unwrap();
                let mut keys: Vec<&str> = json
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect();
                let mut fields = DirectorSettings::FIELDS.to_vec();
                keys.sort_unstable();
                fields.sort_unstable();
                assert_eq!(keys, fields);
            }
        }

        #[test]
        fn settings_without_the_director_are_written_as_they_were_before_it() {
            let settings = settings_with_accounts();
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["director", "director_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn shared_settings_hold_the_four_director_values_and_read_them_back() {
            let settings = settings_with_director();
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["director"],
                serde_json::json!({
                    "needs_info": "off",
                    "stuck_retry": "off",
                    "answers_per_issue": 3,
                    "paused": true,
                    "disputed_finding": "off",
                    "compact_at": 150000,
                    "days_kept": 7,
                }),
                "{json}"
            );
            assert_eq!(json["stamps"]["director"]["seq"], 66);
            assert_eq!(
                json["overwritten"]["director"]["kept"]["setting"],
                "director"
            );
            assert_eq!(
                json["overwritten"]["director"]["lost"]["value"],
                serde_json::json!({
                    "needs_info": "draft",
                    "stuck_retry": "send",
                    "answers_per_issue": 5,
                    "paused": false,
                    "disputed_finding": "rule",
                    "compact_at": 150000,
                    "days_kept": 7,
                })
            );
            let mac = settings.machines[0].id;
            assert_eq!(json["director_seen"][mac.to_string()], 67, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn a_director_value_left_out_reads_as_its_default() {
            let read: DirectorSettings =
                serde_json::from_value(serde_json::json!({"paused": true})).unwrap();
            assert_eq!(
                read,
                DirectorSettings {
                    paused: true,
                    ..DirectorSettings::default()
                }
            );
        }

        #[test]
        fn a_mode_word_from_a_later_build_reads_as_off() {
            for words in [
                serde_json::json!({"needs_info": "send"}),
                serde_json::json!({"needs_info": "Off"}),
                serde_json::json!({"stuck_retry": "always"}),
                serde_json::json!({"stuck_retry": ""}),
                serde_json::json!({"disputed_finding": "draft"}),
                serde_json::json!({"disputed_finding": "Rule"}),
                serde_json::json!({"disputed_finding": true}),
            ] {
                let read: DirectorSettings = serde_json::from_value(words.clone()).unwrap();
                assert_eq!(read.needs_info, NeedsInfoMode::Off, "{words}");
                assert_eq!(read.stuck_retry, StuckRetryMode::Off, "{words}");
                assert_eq!(read.disputed_finding, DisputedFindingMode::Off, "{words}");
                assert!(read.has_unread(), "{words}");
                assert!(!read.is_default(), "{words}");
            }
        }

        #[test]
        fn a_director_from_a_later_build_is_written_back_exactly_as_it_was_read() {
            let sent = serde_json::json!({
                "needs_info": "ask",
                "stuck_retry": "draft",
                "answers_per_issue": 9,
                "paused": true,
                "budget": 4,
            });
            let read: DirectorSettings = serde_json::from_value(sent.clone()).unwrap();
            assert!(read.has_unread());
            assert_eq!(read.needs_info, NeedsInfoMode::Off);
            assert_eq!(read.stuck_retry, StuckRetryMode::Draft);
            assert_eq!(read.answers_per_issue.get(), 5);
            assert!(read.paused);
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
            assert_eq!(read.clone(), read);

            let mut settings = settings_with_director();
            settings.director =
                serde_json::from_value(serde_json::json!({"needs_info": "ask"})).unwrap();
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["director"], serde_json::json!({"needs_info": "ask"}));
            let again: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(again, settings);
        }

        #[test]
        fn one_field_this_build_cannot_read_leaves_the_others_as_they_were_sent() {
            let read: DirectorSettings = serde_json::from_value(serde_json::json!({
                "paused": true,
                "needs_info": {"mode": "ask"},
                "answers_per_issue": 3,
                "stuck_retry": "send",
            }))
            .unwrap();
            assert!(read.paused);
            assert_eq!(read.needs_info, NeedsInfoMode::Off);
            assert_eq!(read.answers_per_issue.get(), 3);
            assert_eq!(read.stuck_retry, StuckRetryMode::Send);
            assert!(read.has_unread());
        }

        #[test]
        fn a_paused_this_build_cannot_read_reads_as_paused() {
            for paused in [
                serde_json::json!("yes"),
                serde_json::json!(1),
                serde_json::Value::Null,
                serde_json::json!({"until": 4}),
            ] {
                let sent = serde_json::json!({"paused": paused});
                let read: DirectorSettings = serde_json::from_value(sent.clone()).unwrap();
                assert!(read.paused, "{sent}");
                assert_eq!(serde_json::to_value(&read).unwrap(), sent);
            }
            let read: DirectorSettings =
                serde_json::from_value(serde_json::json!({"paused": false})).unwrap();
            assert!(!read.paused);
        }

        #[test]
        fn the_fields_an_edit_names_land_on_the_held_value_and_keep_what_this_build_cannot_read() {
            let held: DirectorSettings = serde_json::from_value(serde_json::json!({
                "needs_info": "ask",
                "stuck_retry": "draft",
                "answers_per_issue": 9,
                "paused": false,
                "budget": 4,
            }))
            .unwrap();
            let sent = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(2).unwrap(),
                true,
                DisputedFindingMode::Off,
            );
            let paused = sent.onto(&held, &["paused".to_owned()]);
            assert!(paused.paused);
            assert!(paused.has_unread());
            assert_eq!(
                serde_json::to_value(&paused).unwrap(),
                serde_json::json!({
                    "needs_info": "ask",
                    "stuck_retry": "draft",
                    "answers_per_issue": 9,
                    "paused": true,
                    "budget": 4,
                })
            );
            let both = sent.onto(
                &held,
                &["answers_per_issue".to_owned(), "needs_info".to_owned()],
            );
            assert_eq!(
                serde_json::to_value(&both).unwrap(),
                serde_json::json!({
                    "needs_info": "off",
                    "stuck_retry": "draft",
                    "answers_per_issue": 2,
                    "paused": false,
                    "budget": 4,
                })
            );
            assert_eq!(sent.onto(&held, &[]), held);

            let later: DirectorSettings =
                serde_json::from_value(serde_json::json!({"budget": 7})).unwrap();
            let budget = later.onto(&held, &["budget".to_owned()]);
            assert_eq!(serde_json::to_value(&budget).unwrap()["budget"], 7);
            let gone = sent.onto(&held, &["budget".to_owned()]);
            assert!(serde_json::to_value(&gone).unwrap().get("budget").is_none());

            let plain = DirectorSettings::default();
            let onto_plain = sent.onto(&plain, &["paused".to_owned()]);
            assert_eq!(
                onto_plain,
                DirectorSettings {
                    paused: true,
                    ..DirectorSettings::default()
                }
            );
            assert!(!onto_plain.has_unread());
        }

        #[test]
        fn a_field_changed_in_place_is_written_over_what_was_read_and_the_rest_kept() {
            let mut held: DirectorSettings = serde_json::from_value(serde_json::json!({
                "needs_info": "ask",
                "answers_per_issue": 9,
                "paused": false,
                "budget": 4,
            }))
            .unwrap();
            held.paused = true;
            held.stuck_retry = StuckRetryMode::Send;
            assert_eq!(
                serde_json::to_value(&held).unwrap(),
                serde_json::json!({
                    "needs_info": "ask",
                    "stuck_retry": "send",
                    "answers_per_issue": 9,
                    "paused": true,
                    "budget": 4,
                })
            );
        }

        #[test]
        fn a_director_this_build_reads_whole_is_not_from_a_later_build() {
            let all = serde_json::json!({
                "needs_info": "draft",
                "stuck_retry": "send",
                "answers_per_issue": 4,
                "paused": true,
                "disputed_finding": "rule",
                "compact_at": 150000,
                "days_kept": 7,
            });
            let read: DirectorSettings = serde_json::from_value(all.clone()).unwrap();
            assert!(!read.has_unread());
            assert_eq!(serde_json::to_value(&read).unwrap(), all);

            let some: DirectorSettings =
                serde_json::from_value(serde_json::json!({"paused": true})).unwrap();
            assert!(!some.has_unread());
            assert_eq!(
                serde_json::to_value(&some).unwrap(),
                serde_json::json!({
                    "needs_info": "off",
                    "stuck_retry": "off",
                    "answers_per_issue": 1,
                    "paused": true,
                    "disputed_finding": "off",
                    "compact_at": 150000,
                    "days_kept": 7,
                })
            );
            assert!(!DirectorSettings::default().has_unread());
        }

        #[test]
        fn an_answer_count_outside_one_to_five_is_brought_within_it_when_read() {
            for (sent, read) in [
                ("0", 1u8),
                ("6", 5),
                ("255", 5),
                ("1000", 5),
                ("18446744073709551615", 5),
                ("-1", 1),
                ("2.5", 1),
                (r#""3""#, 1),
                ("null", 1),
            ] {
                let got: AnswersPerIssue = serde_json::from_str(sent).unwrap();
                assert_eq!(got.get(), read, "{sent}");
            }
            for count in [0u8, 6, 255] {
                assert_eq!(AnswersPerIssue::new(count), None);
            }
            for count in 1u8..=5 {
                let read: AnswersPerIssue = serde_json::from_str(&count.to_string()).unwrap();
                assert_eq!(read.get(), count);
                assert_eq!(serde_json::to_string(&read).unwrap(), count.to_string());
            }
            assert_eq!(AnswersPerIssue::FIRST, 1);
            assert_eq!(AnswersPerIssue::LAST, 5);
        }

        #[test]
        fn settings_from_a_later_build_with_a_new_mode_and_a_higher_count_still_load_whole() {
            let held = settings_with_director();
            let mut json = serde_json::to_value(&held).unwrap();
            json["director"] = serde_json::json!({
                "needs_info": "send",
                "stuck_retry": "always",
                "answers_per_issue": 9,
                "paused": true,
            });
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read.director.needs_info, NeedsInfoMode::Off);
            assert_eq!(read.director.stuck_retry, StuckRetryMode::Off);
            assert_eq!(read.director.answers_per_issue.get(), 5);
            assert!(read.director.paused);
            assert!(read.director.has_unread());
            assert_eq!(read.machines, held.machines);
            assert_eq!(read.stamps, held.stamps);
        }

        #[test]
        fn each_mode_names_its_wire_word() {
            for mode in [NeedsInfoMode::Off, NeedsInfoMode::Draft] {
                assert_eq!(
                    serde_json::to_value(mode).unwrap(),
                    serde_json::Value::from(mode.as_str())
                );
            }
            for mode in [
                StuckRetryMode::Off,
                StuckRetryMode::Draft,
                StuckRetryMode::Send,
            ] {
                assert_eq!(
                    serde_json::to_value(mode).unwrap(),
                    serde_json::Value::from(mode.as_str())
                );
            }
            for mode in [DisputedFindingMode::Off, DisputedFindingMode::Rule] {
                assert_eq!(
                    serde_json::to_value(mode).unwrap(),
                    serde_json::Value::from(mode.as_str())
                );
            }
            assert_eq!(DisputedFindingMode::Rule.as_str(), "rule");
            assert_eq!(NeedsInfoMode::Draft.as_str(), "draft");
            assert_eq!(StuckRetryMode::Send.as_str(), "send");
        }

        #[test]
        fn the_director_key_is_written_as_text_and_belongs_to_the_director_family() {
            let key = SettingKey::Director;
            assert_eq!(key.to_string(), "director");
            assert_eq!("director".parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert_eq!(key.family(), Some(Family::Director));
            assert!(key.is_director() && !key.is_plain() && !key.is_account());
            assert_eq!(key.since(), DIRECTOR_SETTINGS_SINCE);
            assert_eq!(Family::Director.since(), DIRECTOR_SETTINGS_SINCE);
            assert_eq!(Family::Director.name(), "director");
            assert_eq!(
                "overwritten:director".parse::<StampKey>().unwrap(),
                StampKey::Overwritten(key)
            );
            for bad in ["director:", "director:x", "directors", "Director"] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
            for other in [SettingKey::Factory, SettingKey::AccountDefaults] {
                assert!(!other.is_director(), "{other}");
            }
            const { assert!(DIRECTOR_SETTINGS_SINCE <= PROTOCOL) };
        }

        #[test]
        fn a_director_edit_names_the_fields_it_changes_and_one_written_before_it_names_none() {
            let edit = Edit::SetDirector {
                settings: director_on(),
                fields: vec!["paused".to_owned()],
            };
            assert_round_trip(&edit);
            assert_eq!(
                serde_json::to_value(&edit).unwrap()["fields"],
                serde_json::json!(["paused"])
            );
            assert_eq!(
                edit.value(),
                EditValue::Sets(SettingValue::Director(director_on()))
            );
            let before: Edit = serde_json::from_value(serde_json::json!({
                "kind": "set_director",
                "settings": {"paused": true},
            }))
            .unwrap();
            match before {
                Edit::SetDirector { settings, fields } => {
                    assert!(settings.paused);
                    assert!(fields.is_empty());
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn the_director_edit_sets_the_whole_setting() {
            let edit = Edit::SetDirector {
                settings: director_on(),
                fields: Vec::new(),
            };
            assert_eq!(edit.key(), StampKey::Setting(SettingKey::Director));
            assert_eq!(
                edit.value(),
                EditValue::Sets(SettingValue::Director(director_on()))
            );
            assert_round_trip(&edit);
            assert_eq!(
                serde_json::to_value(&edit).unwrap(),
                serde_json::json!({
                    "kind": "set_director",
                    "settings": {
                        "needs_info": "off",
                        "stuck_retry": "off",
                        "answers_per_issue": 3,
                        "paused": true,
                        "disputed_finding": "off",
                        "compact_at": 150000,
                        "days_kept": 7,
                    },
                })
            );
        }

        #[test]
        fn a_copy_for_director_settings_since_is_the_whole_copy() {
            let settings = settings_with_director();
            assert_eq!(settings.for_protocol(DIRECTOR_SETTINGS_SINCE), settings);
            assert_eq!(settings.for_protocol(PROTOCOL), settings);
        }

        #[test]
        fn a_copy_below_director_settings_since_holds_nothing_of_the_director_and_the_rest_unharmed()
         {
            let settings = settings_with_director();
            let mut bare = settings.clone();
            bare.director = DirectorSettings::default();
            bare.director_seen.clear();
            bare.stamps.retain(|key, _| !key.setting().is_director());
            bare.overwritten.retain(|key, _| !key.is_director());
            assert_eq!(settings.for_protocol(DIRECTOR_SETTINGS_SINCE - 1), bare);
            for protocol in MIN_PROTOCOL..DIRECTOR_SETTINGS_SINCE {
                let copy = settings.for_protocol(protocol);
                let json = serde_json::to_value(&copy).unwrap();
                for field in ["director", "director_seen"] {
                    assert!(json.get(field).is_none(), "protocol {protocol}, {field}");
                }
                assert!(
                    copy.stamps.keys().all(|key| !key.setting().is_director()),
                    "protocol {protocol}"
                );
                assert!(
                    copy.overwritten.keys().all(|key| !key.is_director()),
                    "protocol {protocol}"
                );
            }
        }
        mod director_thread {
            use super::*;

            fn known_without_them(settings: &DirectorSettings) -> DirectorWords {
                let mut known = settings.written();
                assert!(known.remove("compact_at").is_some());
                assert!(known.remove("days_kept").is_some());
                known
            }

            fn chosen() -> DirectorWords {
                let serde_json::Value::Object(words) = serde_json::json!({
                    "needs_info": "draft",
                    "stuck_retry": "off",
                    "answers_per_issue": 2,
                    "paused": false,
                    "disputed_finding": "rule",
                    "compact_at": 90001,
                    "days_kept": 11,
                }) else {
                    panic!("not an object");
                };
                words
            }

            #[test]
            fn a_director_that_never_named_them_reads_150000_tokens_and_7_days() {
                assert_eq!(CompactAt::default().get(), 150_000);
                assert_eq!(DaysKept::default().get(), 7);
                assert_eq!(DirectorSettings::default().compact_at.get(), 150_000);
                assert_eq!(DirectorSettings::default().days_kept.get(), 7);
                let read: DirectorSettings = serde_json::from_value(serde_json::json!({
                    "needs_info": "draft",
                    "stuck_retry": "send",
                    "answers_per_issue": 2,
                    "paused": false,
                    "disputed_finding": "rule",
                }))
                .unwrap();
                assert_eq!(read.compact_at.get(), 150_000);
                assert_eq!(read.days_kept.get(), 7);
                assert!(!read.has_unread());
            }

            #[test]
            fn compact_at_takes_50000_to_500000_tokens() {
                assert_eq!(CompactAt::new(50_000).unwrap().get(), 50_000);
                assert_eq!(CompactAt::new(500_000).unwrap().get(), 500_000);
                assert_eq!(CompactAt::new(49_999), None);
                assert_eq!(CompactAt::new(500_001), None);
            }

            #[test]
            fn days_kept_takes_1_to_14_days() {
                assert_eq!(DaysKept::new(1).unwrap().get(), 1);
                assert_eq!(DaysKept::new(14).unwrap().get(), 14);
                assert_eq!(DaysKept::new(0), None);
                assert_eq!(DaysKept::new(15), None);
            }

            #[test]
            fn a_stored_number_outside_the_bounds_is_brought_within_them_and_any_other_value_is_the_default()
             {
                for (sent, tokens, days) in [
                    ("-1", 50_000u32, 1u8),
                    ("0", 50_000, 1),
                    ("9", 50_000, 9),
                    ("49999", 50_000, 14),
                    ("50000", 50_000, 14),
                    ("90001", 90_001, 14),
                    ("500000", 500_000, 14),
                    ("500001", 500_000, 14),
                    ("4294967297", 500_000, 14),
                    ("18446744073709551615", 500_000, 14),
                    ("2.5", 150_000, 7),
                    (r#""90000""#, 150_000, 7),
                    ("null", 150_000, 7),
                ] {
                    let json = format!(r#"{{"compact_at":{sent},"days_kept":{sent}}}"#);
                    let read: DirectorSettings = serde_json::from_str(&json).unwrap();
                    assert_eq!(read.compact_at.get(), tokens, "{sent}");
                    assert_eq!(read.days_kept.get(), days, "{sent}");
                }
            }

            #[test]
            fn a_build_without_them_keeps_both_when_it_saves_the_fields_it_knows() {
                let sent = chosen();
                let read = known_without_them(&DirectorSettings::read(&sent));
                assert!(!read_whole(&sent, &read));
                let saved = known_without_them(&DirectorSettings {
                    paused: true,
                    ..DirectorSettings::read(&sent)
                });
                let written = write_over(sent.clone(), &read, saved);
                let mut expected = sent;
                expected.insert("paused".to_owned(), true.into());
                assert_eq!(written, expected);
                let back = DirectorSettings::from(written);
                assert!(back.paused);
                assert_eq!(back.compact_at.get(), 90_001);
                assert_eq!(back.days_kept.get(), 11);
                assert!(!back.has_unread());
            }

            #[test]
            fn an_edit_from_a_build_without_them_keeps_both() {
                let held: DirectorSettings =
                    serde_json::from_value(serde_json::Value::Object(chosen())).unwrap();
                let older = serde_json::json!({
                    "kind": "set_director",
                    "settings": {
                        "needs_info": "draft",
                        "stuck_retry": "off",
                        "answers_per_issue": 2,
                        "paused": true,
                        "disputed_finding": "rule",
                    },
                    "fields": ["paused"],
                });
                let Edit::SetDirector { settings, fields } =
                    serde_json::from_value::<Edit>(older).unwrap()
                else {
                    panic!("not a director edit");
                };
                let landed = settings.onto(&held, &fields);
                assert!(landed.paused);
                assert_eq!(landed.compact_at.get(), 90_001);
                assert_eq!(landed.days_kept.get(), 11);
            }

            #[test]
            fn an_edit_that_names_one_of_them_changes_that_one_alone() {
                let held: DirectorSettings =
                    serde_json::from_value(serde_json::Value::Object(chosen())).unwrap();
                let sent = DirectorSettings {
                    compact_at: CompactAt::new(200_000).unwrap(),
                    days_kept: DaysKept::new(3).unwrap(),
                    ..DirectorSettings::default()
                };
                for (field, tokens, days) in [("compact_at", 200_000, 11), ("days_kept", 90_001, 3)]
                {
                    let landed = sent.onto(&held, &[field.to_owned()]);
                    assert_eq!(landed.compact_at.get(), tokens, "{field}");
                    assert_eq!(landed.days_kept.get(), days, "{field}");
                    assert_eq!(landed.needs_info, NeedsInfoMode::Draft);
                    assert_eq!(landed.disputed_finding, DisputedFindingMode::Rule);
                }
            }
        }

        mod disputed_finding {
            use super::*;

            #[test]
            fn a_director_that_never_named_the_mode_reads_it_as_off() {
                assert_eq!(DisputedFindingMode::default(), DisputedFindingMode::Off);
                let read: DirectorSettings = serde_json::from_value(serde_json::json!({
                    "needs_info": "draft",
                    "stuck_retry": "send",
                    "answers_per_issue": 2,
                    "paused": false,
                }))
                .unwrap();
                assert_eq!(read.disputed_finding, DisputedFindingMode::Off);
                assert!(!read.has_unread());
                let ruling = DirectorSettings::new(
                    NeedsInfoMode::Off,
                    StuckRetryMode::Off,
                    AnswersPerIssue::default(),
                    false,
                    DisputedFindingMode::Rule,
                );
                assert!(!ruling.is_default());
                assert_eq!(
                    serde_json::to_value(&ruling).unwrap()["disputed_finding"],
                    "rule"
                );
            }

            #[test]
            fn a_director_with_the_mode_and_a_later_word_is_written_back_exactly_as_it_was_read() {
                let sent = r#"{"needs_info":"off","stuck_retry":"off","answers_per_issue":1,"paused":false,"disputed_finding":"rule","later":1}"#;
                let read: DirectorSettings = serde_json::from_str(sent).unwrap();
                assert_eq!(read.disputed_finding, DisputedFindingMode::Rule);
                assert!(read.has_unread());
                assert_eq!(
                    serde_json::to_value(&read).unwrap(),
                    serde_json::from_str::<serde_json::Value>(sent).unwrap()
                );
            }

            #[test]
            fn an_edit_from_a_build_without_the_mode_that_names_only_pause_keeps_rule() {
                let held = DirectorSettings::new(
                    NeedsInfoMode::Draft,
                    StuckRetryMode::Off,
                    AnswersPerIssue::new(2).unwrap(),
                    false,
                    DisputedFindingMode::Rule,
                );
                let older = serde_json::json!({
                    "kind": "set_director",
                    "settings": {
                        "needs_info": "draft",
                        "stuck_retry": "off",
                        "answers_per_issue": 2,
                        "paused": true,
                    },
                    "fields": ["paused"],
                });
                let Edit::SetDirector { settings, fields } =
                    serde_json::from_value::<Edit>(older).unwrap()
                else {
                    panic!("not a director edit");
                };
                assert_eq!(fields, ["paused"]);
                let landed = settings.onto(&held, &fields);
                assert_eq!(landed.disputed_finding, DisputedFindingMode::Rule);
                assert!(landed.paused);
            }
        }
    }

    pub(crate) mod director_learnings {
        use super::*;
        use crate::messages::{LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE};

        pub(crate) fn learning(n: u64) -> Learning {
            Learning {
                text: format!("Check the changelog before you answer {n}."),
            }
        }

        pub(crate) fn settings_with_learnings() -> SharedSettings {
            let mut settings = settings_with_director();
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            let project = settings.projects[0].id;
            let key = SettingKey::Learning(project, 1);
            settings
                .learnings
                .entry(project)
                .or_default()
                .insert(1, learning(1));
            settings
                .stamps
                .insert(StampKey::Setting(key.clone()), Stamp { seq: 68, by: mac });
            settings.stamps.insert(
                StampKey::Overwritten(key.clone()),
                Stamp { seq: 69, by: mac },
            );
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(SettingValue::Learning(learning(1))),
                    lost: Some(SettingValue::Learning(Learning {
                        text: "the other side".into(),
                    })),
                    lost_stamp: Stamp { seq: 67, by: vps },
                },
            );
            *settings.learning_seen = [(mac, 69), (vps, 67)].into();
            settings.seq = 69;
            settings
        }

        #[test]
        fn a_learning_key_is_written_as_text_and_read_back() {
            let project = ProjectId(uuid::Uuid::from_u128(7));
            let key = SettingKey::Learning(project, 12);
            let text = format!("learning:{project}:12");
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert_eq!(key.family(), Some(Family::Learning));
            assert_eq!(key.since(), LEARNINGS_SINCE);
            assert!(!key.is_plain());
            let stamp_key = StampKey::Setting(key.clone());
            assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
            assert_round_trip(&stamp_key);
            let item = StampKey::Overwritten(key);
            assert_eq!(
                format!("overwritten:{text}").parse::<StampKey>().unwrap(),
                item
            );
            for bad in [
                "learning".to_owned(),
                "learning:".to_owned(),
                format!("learning:{project}"),
                format!("learning:{project}:"),
                format!("learning:{project}:x"),
                format!("learning:{project}:-1"),
                format!("learning:{project}:1:2"),
                "learning:nope:1".to_owned(),
                format!("learnings:{project}:1"),
            ] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
        }

        #[test]
        fn learnings_are_a_family_of_their_own_named_learning_after_the_director() {
            assert_eq!(Family::ALL[7], Family::Learning);
            assert_eq!(Family::ALL[6], Family::Director);
            assert_eq!(Family::Learning.name(), "learning");
            assert_eq!(Family::Learning.since(), LEARNINGS_SINCE);
            assert_eq!(LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE + 1);
            assert!(Family::Director.since() < Family::Learning.since());
        }

        #[test]
        fn a_learning_is_text_alone_and_the_limit_is_500_characters() {
            assert_eq!(LEARNING_MAX_CHARS, 500);
            assert_eq!(
                serde_json::to_value(learning(1)).unwrap(),
                serde_json::json!({ "text": "Check the changelog before you answer 1." })
            );
            assert_round_trip(&learning(2));
        }

        #[test]
        fn a_learning_text_is_trimmed_and_1_to_500_characters_with_one_rule_to_say_so() {
            assert_eq!(
                learning_text("  Read the thread.\n"),
                Ok("Read the thread.")
            );
            let longest = "é".repeat(LEARNING_MAX_CHARS);
            assert_eq!(learning_text(&format!(" {longest} ")), Ok(longest.as_str()));
            let too_long = "x".repeat(LEARNING_MAX_CHARS + 1);
            for bad in ["", "   ", "\n\t ", too_long.as_str()] {
                assert_eq!(learning_text(bad), Err(LEARNING_TEXT_RULE), "{bad:?}");
            }
            assert_eq!(LEARNING_TEXT_RULE, "a learning is 1 to 500 characters");
        }

        #[test]
        fn each_learning_edit_names_its_setting_and_the_value_it_leaves() {
            let project = ProjectId(uuid::Uuid::from_u128(7));
            let text = "Ask for the log.".to_owned();
            let edits = [
                (
                    Edit::AddLearning {
                        project,
                        text: text.clone(),
                    },
                    StampKey::Setting(SettingKey::Learning(project, 0)),
                    EditValue::AdjustsHeld,
                ),
                (
                    Edit::SetLearning {
                        project,
                        number: 3,
                        text: text.clone(),
                    },
                    StampKey::Setting(SettingKey::Learning(project, 3)),
                    EditValue::Sets(SettingValue::Learning(Learning { text })),
                ),
                (
                    Edit::RemoveLearning { project, number: 3 },
                    StampKey::Setting(SettingKey::Learning(project, 3)),
                    EditValue::Removes,
                ),
            ];
            for (edit, key, value) in edits {
                assert_eq!(edit.key(), key, "{edit:?}");
                assert_eq!(edit.value(), value, "{edit:?}");
                assert_round_trip(&edit);
            }
            let add = serde_json::to_value(Edit::AddLearning {
                project,
                text: "x".into(),
            })
            .unwrap();
            assert_eq!(add["kind"], "add_learning");
            assert_eq!(
                Edit::Dismiss {
                    setting: SettingKey::Learning(project, 2)
                }
                .key(),
                StampKey::Overwritten(SettingKey::Learning(project, 2))
            );
        }

        #[test]
        fn shared_settings_hold_the_learnings_by_project_and_number_and_read_them_back() {
            let settings = settings_with_learnings();
            let project = settings.projects[0].id;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["learnings"][project.to_string()]["1"]["text"],
                "Check the changelog before you answer 1."
            );
            assert_eq!(json["stamps"][format!("learning:{project}:1")]["seq"], 68);
            assert_eq!(
                json["overwritten"][format!("learning:{project}:1")]["kept"]["setting"],
                "learning"
            );
            let mac = settings.machines[0].id;
            assert_eq!(json["learning_seen"][mac.to_string()], 69, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn settings_without_learnings_are_written_as_they_were_before_them() {
            let settings = settings_with_director();
            assert!(settings.learnings.is_empty() && settings.learning_seen.is_empty());
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["learnings", "learning_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn a_copy_for_a_peer_below_learnings_since_carries_no_learning_key_value_or_stamp() {
            let settings = settings_with_learnings();
            let copy = settings.for_protocol(SCHEDULE_CHANGES_SINCE);
            assert!(copy.learnings.is_empty());
            assert!(copy.learning_seen.is_empty());
            assert!(
                copy.stamps
                    .keys()
                    .all(|key| key.setting().family() != Some(Family::Learning))
            );
            assert!(
                copy.overwritten
                    .keys()
                    .all(|key| key.family() != Some(Family::Learning))
            );
            let json = serde_json::to_string(&copy).unwrap();
            assert!(!json.contains("learning"), "{json}");
            assert_eq!(copy.director, settings.director);
            assert_eq!(settings.for_protocol(LEARNINGS_SINCE), settings);
        }
    }

    pub(crate) mod machine_pause {
        use super::*;
        use crate::messages::{LEARNINGS_SINCE, MACHINE_PAUSE_SINCE};

        pub(crate) fn settings_with_pause() -> SharedSettings {
            let mut settings = super::director_learnings::settings_with_learnings();
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            let key = SettingKey::Paused(vps);
            settings.paused.insert(vps);
            settings
                .stamps
                .insert(StampKey::Setting(key.clone()), Stamp { seq: 70, by: mac });
            settings.stamps.insert(
                StampKey::Overwritten(key.clone()),
                Stamp { seq: 71, by: mac },
            );
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(SettingValue::Paused),
                    lost: None,
                    lost_stamp: Stamp { seq: 69, by: vps },
                },
            );
            *settings.pause_seen = [(mac, 71), (vps, 69)].into();
            settings.seq = 71;
            settings
        }

        #[test]
        fn a_paused_key_is_written_as_text_and_read_back() {
            let machine = MachineId(uuid::Uuid::from_u128(9));
            let key = SettingKey::Paused(machine);
            let text = format!("paused:{machine}");
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert_eq!(key.family(), Some(Family::Pause));
            assert_eq!(key.since(), MACHINE_PAUSE_SINCE);
            assert!(!key.is_plain());
            assert!(key.is_pause());
            assert!(!SettingKey::Limits(machine).is_pause());
            let stamp_key = StampKey::Setting(key.clone());
            assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
            assert_round_trip(&stamp_key);
            assert_eq!(
                format!("overwritten:{text}").parse::<StampKey>().unwrap(),
                StampKey::Overwritten(key)
            );
            for bad in [
                "paused".to_owned(),
                "paused:".to_owned(),
                "paused:nope".to_owned(),
                format!("paused:{machine}:1"),
                format!("pause:{machine}"),
            ] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
        }

        #[test]
        fn a_machine_pause_is_a_family_of_its_own_named_machine_pause_and_before_the_council() {
            assert_eq!(Family::ALL[8], Family::Pause);
            assert_eq!(Family::ALL.len(), 15);
            assert_eq!(Family::Pause.name(), "machine pause");
            assert_eq!(Family::Pause.since(), MACHINE_PAUSE_SINCE);
            assert!(Family::Learning.since() < Family::Pause.since());
        }

        #[test]
        fn a_pause_value_is_written_as_its_tag_alone_and_read_back() {
            let json = serde_json::to_value(SettingValue::Paused).unwrap();
            assert_eq!(json, serde_json::json!({ "setting": "paused" }));
            assert_eq!(
                serde_json::from_value::<SettingValue>(json).unwrap(),
                SettingValue::Paused
            );
            assert_round_trip(&SettingValue::Paused);
        }

        #[test]
        fn pausing_sets_the_machine_s_pause_and_unpausing_removes_it() {
            let machine = MachineId(uuid::Uuid::from_u128(9));
            let key = StampKey::Setting(SettingKey::Paused(machine));
            let pause = Edit::SetPaused {
                machine,
                paused: true,
            };
            assert_eq!(pause.key(), key);
            assert_eq!(pause.value(), EditValue::Sets(SettingValue::Paused));
            assert_round_trip(&pause);
            let unpause = Edit::SetPaused {
                machine,
                paused: false,
            };
            assert_eq!(unpause.key(), key);
            assert_eq!(unpause.value(), EditValue::Removes);
            assert_round_trip(&unpause);
            let json = serde_json::to_value(&pause).unwrap();
            assert_eq!(json["kind"], "set_paused", "{json}");
            assert_eq!(json["machine"], machine.to_string(), "{json}");
            assert_eq!(json["paused"], true, "{json}");
            assert_eq!(
                Edit::Dismiss {
                    setting: SettingKey::Paused(machine)
                }
                .key(),
                StampKey::Overwritten(SettingKey::Paused(machine))
            );
        }

        #[test]
        fn shared_settings_hold_the_paused_machines_and_read_them_back() {
            let settings = settings_with_pause();
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["paused"],
                serde_json::json!([vps.to_string()]),
                "{json}"
            );
            assert_eq!(json["stamps"][format!("paused:{vps}")]["seq"], 70);
            assert_eq!(
                json["overwritten"][format!("paused:{vps}")]["kept"]["setting"],
                "paused"
            );
            assert_eq!(json["pause_seen"][mac.to_string()], 71, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn settings_with_no_pause_are_written_as_they_were_before_it_and_an_old_copy_parses() {
            let settings = super::director_learnings::settings_with_learnings();
            assert!(settings.paused.is_empty() && settings.pause_seen.is_empty());
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["paused", "pause_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
            assert!(read.paused.is_empty());
        }

        #[test]
        fn a_copy_for_a_peer_below_machine_pause_since_carries_no_pause_key_value_or_stamp() {
            let settings = settings_with_pause();
            let copy = settings.for_protocol(LEARNINGS_SINCE);
            assert!(copy.paused.is_empty());
            assert!(copy.pause_seen.is_empty());
            assert!(
                copy.stamps
                    .keys()
                    .all(|key| key.setting().family() != Some(Family::Pause))
            );
            assert!(
                copy.overwritten
                    .keys()
                    .all(|key| key.family() != Some(Family::Pause))
            );
            let json = serde_json::to_string(&copy).unwrap();
            let fields = serde_json::to_value(&copy).unwrap();
            assert!(fields.get("paused").is_none(), "{json}");
            assert!(fields.get("pause_seen").is_none(), "{json}");
            assert!(!json.contains("\"paused:"), "{json}");
            assert!(!json.contains("overwritten:paused:"), "{json}");
            assert!(!json.contains(r#""setting":"paused""#), "{json}");
            assert_eq!(copy.limits, settings.limits);
            assert_eq!(copy.learnings, settings.learnings);
            assert_eq!(settings.for_protocol(MACHINE_PAUSE_SINCE), settings);
        }
    }

    pub(crate) mod fleet_limits {
        use super::*;
        use crate::messages::FLEET_LIMITS_SINCE;

        fn limits(max_sessions: u32, max_load_per_core: f64, disk: u64) -> Limits {
            Limits {
                max_sessions,
                max_load_per_core,
                min_free_disk: Bytes(disk),
            }
        }

        pub(super) fn hold(settings: &mut SharedSettings) {
            let by = settings.machines[0].id;
            let key = SettingKey::FleetLimits;
            settings.fleet_limits = Some(limits(2, 2.0, 50));
            for stamped in [
                StampKey::Setting(key.clone()),
                StampKey::Overwritten(key.clone()),
            ] {
                settings.stamps.insert(stamped, Stamp { seq: 93, by });
            }
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(SettingValue::Limits(limits(2, 2.0, 50))),
                    lost: None,
                    lost_stamp: Stamp { seq: 1, by },
                },
            );
            *settings.fleet_limits_seen = [(by, 93)].into();
        }

        #[test]
        fn a_machine_takes_the_fleet_s_limit_wherever_its_own_is_unset() {
            let mut settings = settings();
            let (own, plain) = (settings.machines[0].id, settings.machines[1].id);
            settings.fleet_limits = Some(limits(2, 2.0, 50));
            settings.limits = [(
                own,
                Limits {
                    max_sessions: 0,
                    ..Limits::NONE
                },
            )]
            .into();
            assert_eq!(
                settings.limits_in_effect(),
                [(own, limits(0, 2.0, 50)), (plain, limits(2, 2.0, 50))].into()
            );
        }

        #[test]
        fn without_a_fleet_limit_each_machine_keeps_exactly_its_own() {
            let settings = settings();
            assert_eq!(settings.limits_in_effect(), settings.limits);
        }

        #[test]
        fn the_key_and_the_edit_read_back_and_name_the_constant() {
            let key = SettingKey::FleetLimits;
            assert_eq!(key.to_string(), "fleet_limits");
            assert_eq!(key.to_string().parse(), Ok(key.clone()));
            assert_eq!(key.since(), FLEET_LIMITS_SINCE);
            for limits in [Some(limits(3, 1.5, 10)), None] {
                let edit = Edit::SetFleetLimits { limits };
                assert_eq!(edit.key(), StampKey::Setting(key.clone()));
                assert_round_trip(&edit);
            }
        }

        #[test]
        fn a_copy_written_before_the_change_still_parses_with_no_fleet_limit() {
            let json = serde_json::to_value(settings()).unwrap();
            assert!(json.get("fleet_limits").is_none());
            assert!(json.get("fleet_limits_seen").is_none());
            let back: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(back.fleet_limits, None);
        }
    }

    pub(crate) mod dismissed {
        use super::*;
        use crate::messages::DISMISSED_SINCE;

        const IDLE: &str = "factory_idle:one";

        pub(super) fn hold_dismissed(settings: &mut SharedSettings) {
            let by = settings.machines[0].id;
            let key = SettingKey::Dismissed(IDLE.into());
            settings.dismissed.insert(IDLE.into());
            for stamped in [
                StampKey::Setting(key.clone()),
                StampKey::Overwritten(key.clone()),
            ] {
                settings.stamps.insert(stamped, Stamp { seq: 92, by });
            }
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(SettingValue::Dismissed),
                    lost: None,
                    lost_stamp: Stamp { seq: 1, by },
                },
            );
            *settings.dismissed_seen = [(by, 92)].into();
        }

        #[test]
        fn a_dismissed_key_is_the_card_s_own_key_after_its_name_and_reads_back() {
            for card in [
                IDLE,
                "run_stuck:run:unreadable",
                "setting_overwritten:a:b@4.c",
            ] {
                let key = SettingKey::Dismissed(card.into());
                assert_eq!(key.to_string(), format!("dismissed:{card}"));
                assert_round_trip(&key);
                assert_eq!(key.to_string().parse(), Ok(key.clone()));
                for stamped in [
                    StampKey::Setting(key.clone()),
                    StampKey::Overwritten(key.clone()),
                ] {
                    assert_eq!(stamped.to_string().parse(), Ok(stamped));
                }
                assert_eq!(key.since(), DISMISSED_SINCE);
            }
            for bad in ["dismissed", "dismissed:"] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
        }

        #[test]
        fn dismissing_sets_the_card_s_key_and_restoring_removes_it() {
            let edit = |dismissed| Edit::SetDismissed {
                card: IDLE.into(),
                dismissed,
            };
            let key = StampKey::Setting(SettingKey::Dismissed(IDLE.into()));
            assert_eq!((edit(true).key(), edit(false).key()), (key.clone(), key));
            assert_eq!(edit(true).value(), EditValue::Sets(SettingValue::Dismissed));
            assert_eq!(edit(false).value(), EditValue::Removes);
            assert_round_trip(&edit(true));
            assert_round_trip(&edit(false));
            assert_eq!(
                serde_json::to_value(edit(true)).unwrap(),
                serde_json::json!({"kind": "set_dismissed", "card": IDLE, "dismissed": true})
            );
        }

        #[test]
        fn settings_carry_the_dismissed_cards_to_a_current_peer_and_nothing_of_them_to_an_older_one()
         {
            let bare = settings_with_factory();
            let mut settings = bare.clone();
            hold_dismissed(&mut settings);
            assert_round_trip(&settings);
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["dismissed"], serde_json::json!([IDLE]));
            assert_eq!(settings.for_protocol(DISMISSED_SINCE), settings);
            assert_eq!(
                settings.for_protocol(DISMISSED_SINCE - 1),
                bare.for_protocol(DISMISSED_SINCE - 1)
            );
        }

        #[test]
        fn settings_with_nothing_dismissed_are_written_as_they_were_and_an_old_copy_parses() {
            let settings = settings_with_factory();
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["dismissed", "dismissed_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            assert_eq!(
                serde_json::from_value::<SharedSettings>(json).unwrap(),
                settings
            );
        }
    }

    pub(crate) mod council {
        use super::*;
        use crate::messages::{COUNCIL_SETTINGS_SINCE, MACHINE_PAUSE_SINCE, PROTOCOL};

        fn factory(model: &str, effort: &str) -> FactorySettings {
            FactorySettings {
                model: model.into(),
                effort: effort.into(),
                ..FactorySettings::default()
            }
        }

        pub(crate) fn council_set() -> CouncilSettings {
            CouncilSettings::default()
                .with(
                    CouncilLens::Correctness,
                    CouncilSeat {
                        model: Some("opus".into()),
                        ..CouncilSeat::default()
                    },
                )
                .with(
                    CouncilLens::ShippingRisk,
                    CouncilSeat {
                        effort: Some("high".into()),
                        ..CouncilSeat::default()
                    },
                )
        }

        pub(crate) fn settings_with_council() -> SharedSettings {
            let mut settings = super::machine_pause::settings_with_pause();
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            settings.council = council_set();
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Council),
                Stamp { seq: 72, by: mac },
            );
            settings.stamps.insert(
                StampKey::Overwritten(SettingKey::Council),
                Stamp { seq: 73, by: mac },
            );
            settings.overwritten.insert(
                SettingKey::Council,
                Overwritten {
                    kept: Some(SettingValue::Council(council_set())),
                    lost: Some(SettingValue::Council(CouncilSettings::default())),
                    lost_stamp: Stamp { seq: 71, by: vps },
                },
            );
            *settings.council_seen = [(mac, 73), (vps, 71)].into();
            settings.seq = 73;
            settings
        }

        #[test]
        fn a_fleet_that_never_saved_the_council_reads_three_unset_seats() {
            let read: SharedSettings = serde_json::from_value(serde_json::json!({
                "seq": 1,
                "machines": [],
                "priority": [],
                "projects": [],
                "limits": {},
            }))
            .unwrap();
            assert_eq!(read.council, CouncilSettings::default());
            assert!(read.council.is_default());
            assert!(read.council_seen.is_empty());
            assert_eq!(
                read.council.seats(),
                CouncilLens::ALL.map(|lens| LensSeat {
                    lens,
                    seat: CouncilSeat::default()
                })
            );
        }

        #[test]
        fn settings_without_the_council_are_written_with_no_council_or_council_seen_key() {
            let settings = super::machine_pause::settings_with_pause();
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["council", "council_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn shared_settings_hold_the_council_and_read_it_back() {
            let settings = settings_with_council();
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["council"],
                serde_json::json!({
                    "correctness": { "model": "opus" },
                    "shipping_risk": { "effort": "high" },
                }),
                "{json}"
            );
            assert_eq!(json["stamps"]["council"]["seq"], 72);
            assert_eq!(json["council_seen"][mac.to_string()], 73, "{json}");
            assert_eq!(json["council_seen"][vps.to_string()], 71, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn a_value_with_one_seat_s_model_only_reads_back_as_sent() {
            let sent = serde_json::json!({ "intent": { "model": "sonnet" } });
            let read: CouncilSettings = serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(
                read.seats()[2].seat,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("sonnet".into()),
                    effort: None,
                }
            );
            assert_eq!(read.seats()[0].seat, CouncilSeat::default());
            assert_eq!(read.seats()[1].seat, CouncilSeat::default());
            assert!(!read.is_default());
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
        }

        #[test]
        fn a_seat_with_only_codex_is_written_and_one_without_it_writes_no_codex() {
            let codex = AgentModel {
                model: "gpt-5.5-codex".into(),
                effort: "high".into(),
            };
            let settings = council_set().with(
                CouncilLens::Intent,
                CouncilSeat {
                    codex: Some(codex),
                    ..CouncilSeat::default()
                },
            );
            assert_round_trip(&settings);
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["intent"],
                serde_json::json!({ "codex": { "model": "gpt-5.5-codex", "effort": "high" } })
            );
            assert!(json["correctness"].get("codex").is_none(), "{json}");
        }

        #[test]
        fn an_unknown_key_in_the_value_or_in_a_seat_is_ignored() {
            let read: CouncilSettings = serde_json::from_value(serde_json::json!({
                "correctness": { "model": "opus", "temperature": 3 },
                "fourth": { "model": "x" },
            }))
            .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(read.seats()[0].seat.model.as_deref(), Some("opus"));
            assert_eq!(read.seats()[0].seat.effort, None);
            assert_eq!(read.seats()[1].seat, CouncilSeat::default());
            assert_eq!(
                serde_json::to_value(&read).unwrap(),
                serde_json::json!({ "correctness": { "model": "opus" } })
            );
        }

        #[test]
        fn the_lenses_are_listed_in_order_and_named_the_same_in_serde() {
            assert_eq!(
                CouncilLens::ALL,
                [
                    CouncilLens::Correctness,
                    CouncilLens::ShippingRisk,
                    CouncilLens::Intent
                ]
            );
            assert_eq!(
                CouncilLens::ALL.map(CouncilLens::as_str),
                ["correctness", "shipping_risk", "intent"]
            );
            for lens in CouncilLens::ALL {
                assert_eq!(
                    serde_json::to_value(lens).unwrap(),
                    serde_json::json!(lens.as_str())
                );
                assert_round_trip(&lens);
            }
        }

        #[test]
        fn the_council_key_is_written_as_text_and_belongs_to_the_council_family() {
            let key = SettingKey::Council;
            assert_eq!(key.to_string(), "council");
            assert_eq!("council".parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert_eq!(key.family(), Some(Family::Council));
            assert!(key.is_council() && !key.is_plain() && !key.is_director());
            assert_eq!(key.since(), COUNCIL_SETTINGS_SINCE);
            assert_eq!(Family::Council.since(), COUNCIL_SETTINGS_SINCE);
            assert_eq!(Family::Council.name(), "council");
            assert_eq!(Family::ALL[9], Family::Council);
            assert_eq!(
                "overwritten:council".parse::<StampKey>().unwrap(),
                StampKey::Overwritten(key)
            );
            for bad in ["council:", "council:x", "councils", "Council"] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
            assert!(!SettingKey::Factory.is_council());
        }

        #[test]
        fn the_council_edit_sets_the_whole_value() {
            let edit = Edit::SetCouncil {
                settings: council_set(),
            };
            assert_eq!(edit.key(), StampKey::Setting(SettingKey::Council));
            assert_eq!(
                edit.value(),
                EditValue::Sets(SettingValue::Council(council_set()))
            );
            assert_round_trip(&edit);
            assert_eq!(
                serde_json::to_value(&edit).unwrap(),
                serde_json::json!({
                    "kind": "set_council",
                    "settings": {
                        "correctness": { "model": "opus" },
                        "shipping_risk": { "effort": "high" },
                    },
                })
            );
            let value = SettingValue::Council(council_set());
            assert_eq!(serde_json::to_value(&value).unwrap()["setting"], "council");
            assert_round_trip(&value);
        }

        #[test]
        fn a_copy_below_the_constant_holds_nothing_of_the_council_and_leaves_the_rest_whole() {
            let settings = settings_with_council();
            let mut bare = settings.clone();
            bare.council = CouncilSettings::default();
            bare.council_seen.clear();
            bare.stamps.retain(|key, _| !key.setting().is_council());
            bare.overwritten.retain(|key, _| !key.is_council());
            assert_eq!(settings.for_protocol(COUNCIL_SETTINGS_SINCE - 1), bare);
            let json = serde_json::to_value(settings.for_protocol(MACHINE_PAUSE_SINCE)).unwrap();
            for field in ["council", "council_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            assert!(json["stamps"].get("council").is_none(), "{json}");
            assert!(json["overwritten"].get("council").is_none(), "{json}");
            assert_eq!(settings.for_protocol(COUNCIL_SETTINGS_SINCE), settings);
            assert_eq!(settings.for_protocol(PROTOCOL), settings);
        }

        #[test]
        fn a_seat_reads_its_own_model_and_effort_and_each_falls_back_on_its_own() {
            let base = factory("sonnet", "medium");
            let of = |council: &CouncilSettings| {
                council
                    .seats()
                    .iter()
                    .map(|entry| entry.seat.model_and_effort(&base))
                    .collect::<Vec<_>>()
            };
            let pair = |model: &str, effort: &str| (model.to_owned(), effort.to_owned());
            assert_eq!(
                of(&CouncilSettings::default()),
                vec![pair("sonnet", "medium"); 3]
            );
            assert_eq!(
                of(&council_set()),
                [
                    pair("opus", "medium"),
                    pair("sonnet", "high"),
                    pair("sonnet", "medium"),
                ]
            );
            let both = CouncilSettings::default().with(
                CouncilLens::Intent,
                CouncilSeat {
                    model: Some("haiku".into()),
                    effort: Some("low".into()),
                    ..CouncilSeat::default()
                },
            );
            assert_eq!(of(&both)[2], pair("haiku", "low"));
        }
    }

    mod council_list {
        use super::council::settings_with_council;
        use super::*;

        fn on(lens: CouncilLens, model: &str) -> LensSeat {
            LensSeat {
                lens,
                seat: CouncilSeat {
                    model: Some(model.into()),
                    ..CouncilSeat::default()
                },
            }
        }

        #[test]
        fn a_list_of_five_with_two_lenses_shared_is_written_as_seats_and_reads_back_in_order() {
            let sent = serde_json::json!({ "seats": [
                { "lens": "correctness", "model": "opus" },
                { "lens": "intent" },
                { "lens": "correctness", "codex": { "model": "gpt-5.5-codex", "effort": "high" } },
                { "lens": "shipping_risk", "effort": "low" },
                { "lens": "correctness", "agent": { "provider": "grok", "model": "grok-4.5" } },
            ] });
            let read: CouncilSettings = serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(
                read.seats()
                    .iter()
                    .map(|seat| seat.lens)
                    .collect::<Vec<_>>(),
                [
                    CouncilLens::Correctness,
                    CouncilLens::Intent,
                    CouncilLens::Correctness,
                    CouncilLens::ShippingRisk,
                    CouncilLens::Correctness,
                ]
            );
            assert!(!read.is_default() && !read.one_per_lens());
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
        }

        #[test]
        fn a_council_stored_before_the_list_keeps_every_seat_through_the_next_save() {
            let stored = r#"{"correctness":{"model":"opus","effort":"high"},"shipping_risk":{"model":"sonnet","codex":{"model":"gpt-5.5-codex","effort":"xhigh"}},"intent":{"agent":{"provider":"grok","model":"grok-4.5","effort":"low"}}}"#;
            let read: CouncilSettings = serde_json::from_str(stored).unwrap();
            assert_eq!(
                read.seats(),
                [
                    LensSeat {
                        lens: CouncilLens::Correctness,
                        seat: CouncilSeat {
                            model: Some("opus".into()),
                            effort: Some("high".into()),
                            ..CouncilSeat::default()
                        },
                    },
                    LensSeat {
                        lens: CouncilLens::ShippingRisk,
                        seat: CouncilSeat {
                            model: Some("sonnet".into()),
                            codex: Some(AgentModel {
                                model: "gpt-5.5-codex".into(),
                                effort: "xhigh".into(),
                            }),
                            ..CouncilSeat::default()
                        },
                    },
                    LensSeat {
                        lens: CouncilLens::Intent,
                        seat: CouncilSeat {
                            agent: Some(SeatAgent {
                                provider: Provider::Grok,
                                model: "grok-4.5".into(),
                                effort: Some("low".into()),
                            }),
                            ..CouncilSeat::default()
                        },
                    },
                ]
            );
            assert_eq!(serde_json::to_string(&read).unwrap(), stored);
            let mut more = read.seats().to_vec();
            more.push(on(CouncilLens::Intent, "haiku"));
            let more = CouncilSettings::of(more);
            let json = serde_json::to_value(&more).unwrap();
            assert_eq!(json["seats"].as_array().unwrap().len(), 4, "{json}");
            let again: CouncilSettings = serde_json::from_value(json).unwrap();
            assert_eq!(again.seats()[..3], *read.seats());
        }

        #[test]
        fn one_seat_per_lens_in_any_order_is_written_in_the_shape_an_older_build_reads() {
            let council = CouncilSettings::of(vec![
                on(CouncilLens::Intent, "haiku"),
                on(CouncilLens::Correctness, "opus"),
                on(CouncilLens::ShippingRisk, "sonnet"),
            ]);
            assert!(council.one_per_lens());
            let json = serde_json::to_value(&council).unwrap();
            assert_eq!(
                json,
                serde_json::json!({
                    "correctness": { "model": "opus" },
                    "shipping_risk": { "model": "sonnet" },
                    "intent": { "model": "haiku" },
                })
            );
            assert_eq!(
                serde_json::from_value::<CouncilSettings>(json).unwrap(),
                council
            );
        }

        #[test]
        fn a_list_that_leaves_a_lens_out_or_repeats_one_is_not_one_per_lens() {
            for lenses in [
                vec![CouncilLens::Correctness],
                vec![CouncilLens::Correctness, CouncilLens::Intent],
                vec![
                    CouncilLens::Correctness,
                    CouncilLens::Correctness,
                    CouncilLens::Intent,
                ],
            ] {
                let council =
                    CouncilSettings::of(lenses.iter().map(|lens| on(*lens, "opus")).collect());
                assert!(!council.one_per_lens(), "{lenses:?}");
                assert_eq!(council.seats().len(), lenses.len());
                assert_round_trip(&council);
            }
        }

        #[test]
        fn a_lens_from_a_later_build_reads_as_unknown_and_keeps_the_rest_of_the_copy() {
            let held = settings_with_council();
            let mut sent = serde_json::to_value(&held).unwrap();
            sent["council"] = serde_json::json!({ "seats": [
                { "lens": "correctness", "model": "opus" },
                { "lens": "performance", "model": "sonnet" },
                { "lens": "intent" },
            ] });
            let read: SharedSettings = serde_json::from_value(sent).unwrap();
            assert_eq!(read.machines, held.machines);
            assert_eq!(
                read.council.seats(),
                [
                    on(CouncilLens::Correctness, "opus"),
                    on(CouncilLens::Unknown, "sonnet"),
                    LensSeat {
                        lens: CouncilLens::Intent,
                        seat: CouncilSeat::default(),
                    },
                ]
            );
            assert!(!read.council.one_per_lens());
            assert_eq!(read.council.labels(), ["correctness", "unknown", "intent"]);
            assert_round_trip(&read.council);
        }

        #[test]
        fn a_list_has_no_largest_size_and_an_empty_one_reads_as_no_list() {
            let many = CouncilSettings::of(vec![on(CouncilLens::Intent, "opus"); 500]);
            assert_eq!(many.seats().len(), 500);
            assert_round_trip(&many);
            let empty: CouncilSettings =
                serde_json::from_value(serde_json::json!({ "seats": [] })).unwrap();
            assert_eq!(empty, CouncilSettings::default());
        }

        #[test]
        fn a_seat_is_named_by_its_lens_and_numbered_only_when_the_lens_has_more() {
            use CouncilLens::{Correctness, Intent, ShippingRisk};
            assert_eq!(
                CouncilLens::labels(&CouncilLens::ALL),
                ["correctness", "shipping_risk", "intent"]
            );
            assert_eq!(
                CouncilLens::labels(&[Correctness, Intent, Correctness, ShippingRisk, Intent]),
                [
                    "correctness 1",
                    "intent 1",
                    "correctness 2",
                    "shipping_risk",
                    "intent 2",
                ]
            );
        }
    }

    mod seat_agent {
        use super::*;

        fn seat(provider: Provider, model: &str, effort: Option<&str>) -> CouncilSeat {
            CouncilSeat {
                agent: Some(SeatAgent {
                    provider,
                    model: model.into(),
                    effort: effort.map(Into::into),
                }),
                ..CouncilSeat::default()
            }
        }

        fn codex(model: &str, effort: &str) -> CouncilSeat {
            CouncilSeat {
                codex: Some(AgentModel {
                    model: model.into(),
                    effort: effort.into(),
                }),
                ..CouncilSeat::default()
            }
        }

        #[test]
        fn a_seat_with_an_agent_is_written_and_reads_back_as_sent() {
            for (held, sent) in [
                (
                    seat(Provider::Grok, "grok-4.5", Some("high")),
                    serde_json::json!({ "agent": {
                        "provider": "grok", "model": "grok-4.5", "effort": "high",
                    } }),
                ),
                (
                    seat(Provider::Antigravity, "gemini-3.6-flash-high", None),
                    serde_json::json!({ "agent": {
                        "provider": "antigravity", "model": "gemini-3.6-flash-high",
                    } }),
                ),
            ] {
                let council = CouncilSettings::default().with(CouncilLens::Intent, held);
                assert!(!council.is_default());
                let json = serde_json::to_value(&council).unwrap();
                assert_eq!(json, serde_json::json!({ "intent": sent }));
                assert_eq!(
                    serde_json::from_value::<CouncilSettings>(json).unwrap(),
                    council
                );
            }
        }

        #[test]
        fn a_seat_saved_before_agents_reads_with_no_agent_and_is_written_as_it_was() {
            let sent = serde_json::json!({
                "model": "opus",
                "codex": { "model": "gpt-5.5-codex", "effort": "high" },
            });
            let read: CouncilSeat = serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(read.agent, None);
            assert_eq!(
                read.resolved_agent(),
                Some((Provider::Codex, "gpt-5.5-codex", Some("high")))
            );
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
        }

        #[test]
        fn an_agent_this_build_does_not_know_reads_as_unknown() {
            let read: CouncilSeat = serde_json::from_value(serde_json::json!({
                "agent": { "provider": "later", "model": "later-1" },
            }))
            .unwrap();
            assert_eq!(
                read.resolved_agent(),
                Some((Provider::Unknown, "later-1", None))
            );
        }

        #[test]
        fn a_seat_resolves_its_agent_first_then_its_codex_then_neither() {
            assert_eq!(CouncilSeat::default().resolved_agent(), None);
            let claude = CouncilSeat {
                model: Some("opus".into()),
                effort: Some("high".into()),
                ..CouncilSeat::default()
            };
            assert_eq!(claude.resolved_agent(), None);
            assert_eq!(
                codex("gpt-5.5-codex", "low").resolved_agent(),
                Some((Provider::Codex, "gpt-5.5-codex", Some("low")))
            );
            let both = CouncilSeat {
                codex: codex("gpt-5.5-codex", "low").codex,
                ..seat(Provider::Grok, "grok-4.5", Some("high"))
            };
            assert_eq!(
                both.resolved_agent(),
                Some((Provider::Grok, "grok-4.5", Some("high")))
            );
            assert_eq!(
                seat(Provider::Antigravity, "gemini-3.6-flash-high", None).resolved_agent(),
                Some((Provider::Antigravity, "gemini-3.6-flash-high", None))
            );
        }
    }

    pub(crate) mod away {
        use super::*;
        use crate::messages::{AWAY_SINCE, PROTOCOL};

        pub(crate) fn away_set() -> AwaySettings {
            AwaySettings {
                digest_at: "07:30".into(),
                zone: "Australia/Brisbane".into(),
                notify: [AwayKind::RunStuck, AwayKind::SessionWaiting].into(),
            }
        }

        pub(crate) fn settings_with_away() -> SharedSettings {
            let mut settings = super::council::settings_with_council();
            let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
            settings.away = Some(away_set());
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Away),
                Stamp { seq: 74, by: mac },
            );
            settings.stamps.insert(
                StampKey::Overwritten(SettingKey::Away),
                Stamp { seq: 75, by: mac },
            );
            settings.overwritten.insert(
                SettingKey::Away,
                Overwritten {
                    kept: Some(SettingValue::Away(away_set())),
                    lost: None,
                    lost_stamp: Stamp { seq: 73, by: vps },
                },
            );
            *settings.away_seen = [(mac, 75), (vps, 73)].into();
            settings.seq = 75;
            settings
        }

        fn change(limit_minutes: Option<u32>, on_limit: Option<OnLimit>) -> Edit {
            Edit::ChangeSchedule {
                id: ScheduleId::random(),
                model: "sonnet".into(),
                prompt: "Triage the old issues.".into(),
                when: When::Day {
                    hour: Hour::new(15).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                effort: None,
                limit_minutes,
                on_limit,
            }
        }

        #[test]
        fn a_schedule_without_the_limit_fields_reads_120_minutes_and_stop_and_writes_neither_key() {
            let held = schedule(ProjectId::random());
            assert_eq!((held.limit_minutes, held.on_limit), (None, None));
            let written = serde_json::to_value(&held).unwrap();
            for field in ["limit_minutes", "on_limit", "limit_stamp"] {
                assert!(written.get(field).is_none(), "{field}: {written}");
            }
            let read: Schedule = serde_json::from_value(written).unwrap();
            assert_eq!(read, held);
            assert_eq!(read.limit_minutes(), 120);
            assert_eq!(read.on_limit(), OnLimit::Stop);
        }

        #[test]
        fn a_schedule_with_a_limit_writes_both_fields_and_their_stamp_and_reads_them_back() {
            let held = Schedule {
                limit_minutes: Some(45),
                on_limit: Some(OnLimit::Notify),
                limit_stamp: Stamp {
                    seq: 10,
                    by: MachineId::random(),
                },
                ..schedule(ProjectId::random())
            };
            let written = serde_json::to_value(&held).unwrap();
            assert_eq!(written["limit_stamp"]["seq"], 10, "{written}");
            assert_eq!(written["limit_minutes"], 45, "{written}");
            assert_eq!(written["on_limit"], "notify", "{written}");
            assert_eq!(serde_json::to_value(OnLimit::Stop).unwrap(), "stop");
            assert_round_trip(&held);
            assert_eq!(held.limit_minutes(), 45);
            assert_eq!(held.on_limit(), OnLimit::Notify);
        }

        #[test]
        fn an_unknown_on_limit_reads_stop() {
            for (text, reads) in [
                ("stop", OnLimit::Stop),
                ("notify", OnLimit::Notify),
                ("suspend", OnLimit::Stop),
                ("Notify", OnLimit::Stop),
                ("", OnLimit::Stop),
            ] {
                let mut written = serde_json::to_value(schedule(ProjectId::random())).unwrap();
                written["on_limit"] = text.into();
                let read: Schedule = serde_json::from_value(written).unwrap();
                assert_eq!(read.on_limit, Some(reads), "{text}");
            }
        }

        #[test]
        fn a_schedule_change_carries_its_limit_and_one_without_writes_neither_key() {
            let carries = change(Some(1440), Some(OnLimit::Stop));
            let written = serde_json::to_value(&carries).unwrap();
            assert_eq!(written["limit_minutes"], 1440, "{written}");
            assert_eq!(written["on_limit"], "stop", "{written}");
            assert_round_trip(&carries);
            let plain = change(None, None);
            let written = serde_json::to_value(&plain).unwrap();
            for field in ["limit_minutes", "on_limit"] {
                assert!(written.get(field).is_none(), "{field}: {written}");
            }
            assert_eq!(serde_json::from_value::<Edit>(written).unwrap(), plain);
        }

        #[test]
        fn the_kinds_are_listed_in_order_and_named_in_snake_case() {
            assert_eq!(
                serde_json::to_value(AwayKind::ALL).unwrap(),
                serde_json::json!([
                    "session_waiting",
                    "session_stuck",
                    "session_failed",
                    "run_stuck",
                    "run_needs_info",
                    "scheduled_over_limit",
                ])
            );
            for kind in AwayKind::ALL {
                assert_round_trip(&kind);
            }
        }

        #[test]
        fn a_fleet_that_never_saved_away_reads_none_and_writes_no_away_or_away_seen_key() {
            let settings = super::council::settings_with_council();
            assert_eq!(settings.away, None);
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["away", "away_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
            assert_eq!(read.away, None);
            assert!(read.away_seen.is_empty());
        }

        #[test]
        fn shared_settings_hold_the_away_value_and_read_it_back() {
            let settings = settings_with_away();
            let mac = settings.machines[0].id;
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["away"],
                serde_json::json!({
                    "digest_at": "07:30",
                    "zone": "Australia/Brisbane",
                    "notify": ["session_waiting", "run_stuck"],
                }),
                "{json}"
            );
            assert_eq!(json["stamps"]["away"]["seq"], 74);
            assert_eq!(json["away_seen"][mac.to_string()], 75, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn an_unknown_kind_in_a_stored_notify_is_skipped_and_not_written_back() {
            let mut json = serde_json::to_value(settings_with_away()).unwrap();
            json["away"]["notify"] =
                serde_json::json!(["pull_request_open", "session_failed", { "later": 1 }]);
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            let away = read.away.unwrap();
            assert_eq!(away.notify, [AwayKind::SessionFailed].into());
            assert_eq!(
                (away.digest_at.as_str(), away.zone.as_str()),
                ("07:30", "Australia/Brisbane")
            );
            assert_eq!(
                serde_json::to_value(&away).unwrap()["notify"],
                serde_json::json!(["session_failed"])
            );
        }

        #[test]
        fn the_away_key_is_written_as_text_and_belongs_to_the_away_family() {
            let key = SettingKey::Away;
            assert_eq!(key.to_string(), "away");
            assert_eq!("away".parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert_eq!(key.family(), Some(Family::Away));
            assert_eq!(key.since(), AWAY_SINCE);
            assert_eq!(Family::Away.since(), AWAY_SINCE);
            assert_eq!(Family::Away.name(), "away");
            assert_eq!(Family::ALL[10], Family::Away);
            assert_eq!(
                "overwritten:away".parse::<StampKey>().unwrap(),
                StampKey::Overwritten(key)
            );
            for bad in ["away:", "away:x", "aways", "Away"] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
        }

        #[test]
        fn the_away_edit_sets_the_whole_value() {
            let edit = Edit::SetAway {
                settings: away_set(),
            };
            assert_eq!(edit.key(), StampKey::Setting(SettingKey::Away));
            assert_eq!(
                edit.value(),
                EditValue::Sets(SettingValue::Away(away_set()))
            );
            assert_round_trip(&edit);
            assert_eq!(
                serde_json::to_value(&edit).unwrap(),
                serde_json::json!({
                    "kind": "set_away",
                    "settings": {
                        "digest_at": "07:30",
                        "zone": "Australia/Brisbane",
                        "notify": ["session_waiting", "run_stuck"],
                    },
                })
            );
            let value = SettingValue::Away(away_set());
            assert_eq!(serde_json::to_value(&value).unwrap()["setting"], "away");
            assert_round_trip(&value);
        }

        #[test]
        fn a_copy_below_the_constant_holds_nothing_of_away_and_leaves_the_rest_whole() {
            let settings = settings_with_away();
            let mut bare = settings.clone();
            bare.away = None;
            bare.away_seen.clear();
            bare.stamps
                .retain(|key, _| *key.setting() != SettingKey::Away);
            bare.overwritten.remove(&SettingKey::Away);
            let copy = settings.for_protocol(AWAY_SINCE - 1);
            assert_eq!(copy, bare);
            let json = serde_json::to_value(copy).unwrap();
            for field in ["away", "away_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            assert!(json["stamps"].get("away").is_none(), "{json}");
            assert!(json["overwritten"].get("away").is_none(), "{json}");
            assert_eq!(settings.for_protocol(PROTOCOL), settings);
        }
    }

    mod pool_setting {
        use super::*;
        use crate::factory::PoolMode;
        use crate::messages::POOL_SINCE;

        fn deferring() -> SharedSettings {
            let mut settings = settings_with_factory();
            let held = settings.factory.as_mut().unwrap();
            held.pool = PoolMode::DeferBulk;
            settings.pool_stamp = Stamp {
                seq: 43,
                by: settings.machines[0].id,
            };
            for entry in settings.overwritten.values_mut() {
                for value in [&mut entry.kept, &mut entry.lost].into_iter().flatten() {
                    if let SettingValue::Factory(factory) = value {
                        factory.pool = PoolMode::DeferBulk;
                    }
                }
            }
            settings
        }

        #[test]
        fn a_copy_for_a_peer_below_pool_since_carries_ignore_and_one_from_pool_since_carries_defer_bulk()
         {
            let settings = deferring();
            assert_eq!(
                settings.for_protocol(POOL_SINCE).factory.unwrap().pool,
                PoolMode::DeferBulk
            );
            assert_eq!(settings.for_protocol(POOL_SINCE), settings);
            assert_eq!(
                settings.for_protocol(POOL_SINCE).pool_stamp,
                settings.pool_stamp
            );
            let copy = settings.for_protocol(POOL_SINCE - 1);
            assert_eq!(copy.factory.as_ref().unwrap().pool, PoolMode::Ignore);
            assert_eq!(copy.pool_stamp, Stamp::NONE);
            let entry = &copy.overwritten[&SettingKey::Factory];
            for value in [&entry.kept, &entry.lost].into_iter().flatten() {
                match value {
                    SettingValue::Factory(factory) => assert_eq!(factory.pool, PoolMode::Ignore),
                    other => panic!("{other:?}"),
                }
            }
            let json = serde_json::to_string(&copy).unwrap();
            assert!(!json.contains("defer_bulk"), "{json}");
        }

        #[test]
        fn a_copy_without_a_pool_stamp_parses_with_none_and_one_with_none_writes_none() {
            let settings = deferring();
            let mut json = serde_json::to_value(&settings).unwrap();
            assert!(json.get("pool_stamp").is_some());
            json.as_object_mut().unwrap().remove("pool_stamp");
            let parsed: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(parsed.pool_stamp, Stamp::NONE);
            let written = serde_json::to_value(&parsed).unwrap();
            assert!(written.get("pool_stamp").is_none(), "{written}");
        }
    }

    mod project_defaults_stamps {
        use super::*;

        #[test]
        fn the_stamps_of_the_defaults_and_of_a_projects_own_settings_cross_the_wire() {
            let mut settings = settings();
            let (project, by) = (settings.projects[0].id, settings.machines[0].id);
            settings.defaults_stamp = Stamp { seq: 50, by };
            settings.defaults_origin = Stamp { seq: 49, by };
            settings.own_stamps.insert(project, Stamp { seq: 48, by });
            let json = serde_json::to_value(&settings).unwrap();
            let at = |seq: u64| serde_json::to_value(Stamp { seq, by }).unwrap();
            assert_eq!(json["defaults_stamp"], at(50));
            assert_eq!(json["defaults_origin"], at(49));
            assert_eq!(
                json["own_stamps"],
                serde_json::json!({ project.to_string(): at(48) })
            );
            assert_eq!(
                serde_json::from_value::<SharedSettings>(json).unwrap(),
                settings
            );
        }

        #[test]
        fn settings_without_them_read_as_none_and_write_no_key() {
            let settings = settings();
            let json = serde_json::to_value(&settings).unwrap();
            for key in ["defaults_stamp", "defaults_origin", "own_stamps"] {
                assert!(json.get(key).is_none(), "{key}: {json}");
            }
            assert_eq!(
                serde_json::from_value::<SharedSettings>(json).unwrap(),
                settings
            );
        }
    }

    mod set_machine_protocol {
        use super::*;
        use crate::messages::{HOST_SESSIONS_SINCE, PROTOCOL, PeerMessage, RELAY_TURNS_SINCE};

        fn joining() -> Machine {
            settings().machines[0].clone()
        }

        #[test]
        fn a_set_machine_from_an_older_build_parses_naming_no_protocol() {
            let machine = joining();
            let older = serde_json::json!({
                "kind": "set_machine",
                "machine": serde_json::to_value(&machine).unwrap(),
            });
            assert_eq!(
                serde_json::from_value::<Edit>(older.clone()).unwrap(),
                Edit::SetMachine {
                    machine: machine.clone(),
                    protocol: None,
                }
            );
            let written = serde_json::to_value(Edit::SetMachine {
                machine,
                protocol: None,
            })
            .unwrap();
            assert_eq!(written, older);
        }

        #[test]
        fn a_set_machine_carries_the_joining_machines_protocol() {
            let edit = Edit::SetMachine {
                machine: joining(),
                protocol: Some(HOST_SESSIONS_SINCE),
            };
            let json = serde_json::to_value(&edit).unwrap();
            assert_eq!(json["protocol"], serde_json::json!(HOST_SESSIONS_SINCE));
            assert_eq!(serde_json::from_value::<Edit>(json).unwrap(), edit);
        }

        #[test]
        fn a_set_machine_from_a_later_build_parses_past_a_field_it_cannot_name() {
            let machine = joining();
            let mut later = serde_json::to_value(Edit::SetMachine {
                machine: machine.clone(),
                protocol: Some(RELAY_TURNS_SINCE + 1),
            })
            .unwrap();
            later["joined_by"] = serde_json::json!("a field from a later build");
            assert_eq!(
                serde_json::from_value::<Edit>(later.clone()).unwrap(),
                Edit::SetMachine {
                    machine,
                    protocol: Some(RELAY_TURNS_SINCE + 1),
                }
            );
            let message = serde_json::json!({
                "type": "edit",
                "protocol": PROTOCOL,
                "id": EditId::random(),
                "edit": later,
            });
            let read: PeerMessage = serde_json::from_value(message).unwrap();
            assert!(
                matches!(
                    read,
                    PeerMessage::Edit {
                        edit: Edit::SetMachine {
                            protocol: Some(_),
                            ..
                        },
                        ..
                    }
                ),
                "{read:?}"
            );
        }

        #[test]
        fn the_protocol_is_no_part_of_the_setting_a_set_machine_leaves() {
            let machine = joining();
            let edit = Edit::SetMachine {
                machine: machine.clone(),
                protocol: Some(RELAY_TURNS_SINCE),
            };
            assert_eq!(
                edit.value(),
                EditValue::Sets(SettingValue::Machine(machine.clone()))
            );
            assert_eq!(
                edit.key(),
                StampKey::Setting(SettingKey::Machine(machine.id))
            );
        }
    }

    mod the_arbiter_login {
        use super::*;

        #[test]
        fn a_project_setting_naming_an_arbiter_reads_in_a_protocol_12_build_with_its_other_fields()
        {
            let mut settings = settings_with_factory();
            let project = settings.projects[0].id;
            settings.project_factory.insert(
                project,
                ProjectFactory {
                    arbiter: "foundry-arbiter".into(),
                    ..project_factory()
                },
            );
            let copy = serde_json::to_string(&settings.for_protocol(12)).unwrap();
            assert!(copy.contains("\"arbiter\":\"foundry-arbiter\""), "{copy}");
            let read: super::lesson_setting::v12::SharedSettings =
                serde_json::from_str(&copy).expect(&copy);
            assert_eq!(read.project_factory, settings.project_factory);
            assert_eq!(
                read.project_factory.0[&project].logins,
                vec!["rawphp".to_owned()]
            );
        }

        #[test]
        fn a_settings_copy_from_before_the_arbiter_reads_each_project_with_none() {
            let settings = settings_with_factory();
            let mut json = serde_json::to_value(&settings).unwrap();
            for factory in json["project_factory"]
                .as_object_mut()
                .unwrap()
                .values_mut()
            {
                factory.as_object_mut().unwrap().remove("arbiter");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert!(read.project_factory.values().all(|f| f.arbiter.is_empty()));
            assert_eq!(read, settings);
        }
    }

    mod lesson_setting {
        use super::*;
        use crate::messages::LESSONS_SINCE;

        #[test]
        fn a_lesson_is_written_with_the_spec_fields() {
            let held = lesson(1);
            let json = serde_json::to_value(&held).unwrap();
            assert_eq!(
                json,
                serde_json::json!({
                    "id": "01".repeat(16),
                    "skill": "weekly-deps",
                    "text": "- run the audit before the bump",
                    "session": "00000000-0000-0000-0000-000000000009",
                    "project": "00000000-0000-0000-0000-000000000007",
                    "at": 1_700_000_000_000_u64,
                    "exported": false,
                })
            );
            assert_round_trip(&held);
            let none = Lesson {
                project: None,
                exported: true,
                ..lesson(2)
            };
            assert_round_trip(&none);
        }

        #[test]
        fn the_lesson_rules_are_4096_bytes_and_50_a_skill() {
            assert_eq!(LESSON_MAX_BYTES, 4096);
            assert_eq!(LESSONS_PER_SKILL, 50);
        }

        #[test]
        fn a_lesson_setting_key_is_written_as_text_and_read_back() {
            let id = LessonId([0xab; 16]);
            let key = SettingKey::Lesson(id);
            let text = format!("lesson:{id}");
            assert_eq!(text, format!("lesson:{}", "ab".repeat(16)));
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<SettingKey>().unwrap(), key);
            assert_round_trip(&key);
            assert!(key.is_lesson());
            assert!(
                !key.is_skill()
                    && !key.is_host()
                    && !key.is_factory()
                    && !key.is_schedule()
                    && !key.is_plain()
            );
            let stamp_key = StampKey::Setting(key.clone());
            assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
            assert_round_trip(&stamp_key);
            let item = StampKey::Overwritten(key);
            assert_eq!(
                format!("overwritten:{text}").parse::<StampKey>().unwrap(),
                item
            );
            assert_round_trip(&item);
            let upper = format!("lesson:{}", "AB".repeat(16));
            let uuid = format!("lesson:{}", uuid::Uuid::new_v4());
            let short = format!("lesson:{}", "ab".repeat(15));
            for bad in [
                "lesson",
                "lesson:",
                "lesson:nope",
                "lessons:x",
                &upper,
                &uuid,
                &short,
            ] {
                assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
            }
            for key in [
                SettingKey::Priority,
                SettingKey::Host(HostKind::Vims),
                SettingKey::Schedule(ScheduleId::random()),
                SettingKey::Skill(SkillId::random()),
            ] {
                assert!(!key.is_lesson(), "{key}");
            }
        }

        #[test]
        fn a_lesson_key_needs_protocol_13() {
            assert_eq!(SettingKey::Lesson(LessonId([1; 16])).since(), LESSONS_SINCE);
            assert_eq!(LESSONS_SINCE, 13);
        }

        #[test]
        fn each_lesson_edit_names_its_setting_and_the_value_it_leaves() {
            let held = lesson(1);
            let id = held.id;
            let key = StampKey::Setting(SettingKey::Lesson(id));
            let edits = [
                (
                    Edit::AddLesson {
                        lesson: held.clone(),
                    },
                    EditValue::Sets(SettingValue::Lesson(held.clone())),
                ),
                (Edit::ExportLesson { id }, EditValue::AdjustsHeld),
                (Edit::RemoveLesson { id }, EditValue::Removes),
            ];
            for (edit, value) in edits {
                assert_eq!(edit.key(), key, "{edit:?}");
                assert_eq!(edit.value(), value, "{edit:?}");
                assert_round_trip(&edit);
            }
            assert_eq!(
                serde_json::from_str::<Edit>(&format!(r#"{{"kind":"export_lesson","id":"{id}"}}"#))
                    .unwrap(),
                Edit::ExportLesson { id }
            );
            assert_eq!(
                serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_lesson","id":"{id}"}}"#))
                    .unwrap(),
                Edit::RemoveLesson { id }
            );
            let add = serde_json::to_value(Edit::AddLesson { lesson: held }).unwrap();
            assert_eq!(add["kind"], "add_lesson");
            assert_eq!(add["lesson"]["skill"], "weekly-deps");
            assert_eq!(
                Edit::Dismiss {
                    setting: SettingKey::Lesson(id)
                }
                .key(),
                StampKey::Overwritten(SettingKey::Lesson(id))
            );
        }

        #[test]
        fn shared_settings_hold_the_lessons_by_id() {
            let settings = settings_with_lessons();
            let (id, _) = settings.lessons.iter().next().unwrap();
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["lessons"][id.to_string()]["skill"], "weekly-deps");
            assert_eq!(json["stamps"][format!("lesson:{id}")]["seq"], 56);
            assert_eq!(
                json["overwritten"][format!("lesson:{id}")]["kept"]["setting"],
                "lesson"
            );
            let mac = settings.machines[0].id;
            assert_eq!(json["lesson_seen"][mac.to_string()], 57, "{json}");
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn settings_without_lessons_are_written_as_they_were_before_them() {
            let settings = settings_with_skills();
            assert!(settings.lessons.is_empty() && settings.lesson_seen.is_empty());
            let json = serde_json::to_value(&settings).unwrap();
            for field in ["lessons", "lesson_seen"] {
                assert!(json.get(field).is_none(), "{field}: {json}");
            }
            let read: SharedSettings = serde_json::from_value(json).unwrap();
            assert_eq!(read, settings);
        }

        #[test]
        fn a_lesson_at_every_cap_is_at_most_26_kilobytes_on_the_wire_and_a_full_skill_at_most_1300()
        {
            let largest = |n: u8| Lesson {
                id: LessonId([n; 16]),
                skill: "z".repeat(SKILL_NAME_MAX),
                text: "\u{1}".repeat(LESSON_MAX_BYTES),
                ..lesson(n)
            };
            let edit = serde_json::to_vec(&Edit::AddLesson { lesson: largest(1) }).unwrap();
            assert!(edit.len() > 24 * 1024, "{}", edit.len());
            assert!(edit.len() <= 26 * 1024, "{}", edit.len());
            let plain = serde_json::to_vec(&Edit::AddLesson {
                lesson: Lesson {
                    text: "z".repeat(LESSON_MAX_BYTES),
                    ..largest(1)
                },
            })
            .unwrap();
            assert!(plain.len() <= 5 * 1024, "{}", plain.len());
            let mut settings = settings_with_skills();
            let by = settings.machines[0].id;
            let before = serde_json::to_vec(&settings).unwrap().len();
            for n in 0..LESSONS_PER_SKILL as u8 {
                let held = largest(n);
                settings.stamps.insert(
                    StampKey::Setting(SettingKey::Lesson(held.id)),
                    Stamp { seq: u64::MAX, by },
                );
                settings.lessons.insert(held.id, held);
            }
            let after = serde_json::to_vec(&settings).unwrap().len();
            assert!(after - before <= 1300 * 1024, "{}", after - before);
        }

        #[test]
        fn a_copy_for_protocol_13_is_the_whole_copy() {
            let settings = settings_with_lessons();
            assert_eq!(settings.for_protocol(13), settings);
            assert_eq!(settings.for_protocol(14), settings);
        }

        #[test]
        fn a_copy_before_protocol_13_drops_the_lessons_their_stamps_their_items_and_their_seen() {
            let settings = settings_with_lessons();
            for protocol in crate::messages::MIN_PROTOCOL..crate::messages::LESSONS_SINCE {
                let copy = settings.for_protocol(protocol);
                assert!(copy.lessons.is_empty(), "protocol {protocol}");
                assert!(copy.lesson_seen.is_empty(), "protocol {protocol}");
                assert!(
                    copy.stamps.keys().all(|key| !key.setting().is_lesson()),
                    "protocol {protocol}"
                );
                assert!(
                    copy.overwritten.keys().all(|key| !key.is_lesson()),
                    "protocol {protocol}"
                );
            }
            let mut bare = settings.clone();
            bare.lessons.clear();
            bare.lesson_seen.clear();
            bare.stamps.retain(|key, _| !key.setting().is_lesson());
            bare.overwritten.retain(|key, _| !key.is_lesson());
            assert_eq!(settings.for_protocol(12), bare);
            assert_eq!(settings.for_protocol(12).skills, settings.skills);
            assert_eq!(settings.for_protocol(11).skills.len(), 0);
        }

        #[test]
        fn a_copy_for_protocol_12_parses_with_the_protocol_12_settings_parser() {
            let settings = settings_with_lessons();
            let copy = serde_json::to_string(&settings.for_protocol(12)).unwrap();
            let read: v12::SharedSettings = serde_json::from_str(&copy).expect(&copy);
            let skills = settings_with_skills();
            assert_eq!(read.seq, settings.seq);
            assert_eq!(read.host, settings.host);
            assert_eq!(read.schedules, settings.schedules);
            assert_eq!(read.skills, settings.skills);
            assert_eq!(read.skill_seen, *settings.skill_seen);
            assert_eq!(read.seen, settings.seen);
            assert_eq!(read.stamps.len(), skills.stamps.len());
            assert_eq!(read.overwritten.len(), skills.overwritten.len());

            let whole = serde_json::to_string(&settings).unwrap();
            assert!(serde_json::from_str::<v12::SharedSettings>(&whole).is_err());
        }

        pub(super) mod v12 {
            #![allow(dead_code)]

            use std::collections::BTreeMap;
            use std::str::FromStr;

            use serde::{Deserialize, Deserializer};

            use super::super::Frozen;
            use crate::hex::Hex;
            use crate::ids::{MachineId, ProjectId, ScheduleId, SkillId};
            use crate::units::{Bytes, EpochMs};

            #[derive(Debug, Deserialize)]
            pub struct SharedSettings {
                pub seq: u64,
                pub machines: Frozen<Vec<Machine>>,
                pub priority: Vec<MachineId>,
                pub projects: Frozen<Vec<Project>>,
                pub limits: Frozen<BTreeMap<MachineId, Limits>>,
                #[serde(default)]
                pub stamps: BTreeMap<StampKey, Stamp>,
                #[serde(default)]
                pub seen: BTreeMap<MachineId, u64>,
                #[serde(default)]
                pub overwritten: BTreeMap<SettingKey, Overwritten>,
                #[serde(default)]
                pub numbered: Frozen<BTreeMap<EditId, Stamp>>,
                #[serde(default)]
                pub factory: Frozen<Option<FactorySettings>>,
                #[serde(default)]
                pub project_factory: Frozen<BTreeMap<ProjectId, ProjectFactory>>,
                #[serde(default)]
                pub factory_seen: BTreeMap<MachineId, u64>,
                #[serde(default)]
                pub host: Frozen<BTreeMap<HostKind, HostSettings>>,
                #[serde(default)]
                pub project_host: Frozen<BTreeMap<ProjectId, ProjectHost>>,
                #[serde(default)]
                pub host_seen: BTreeMap<MachineId, u64>,
                #[serde(default)]
                pub schedules: Frozen<BTreeMap<ScheduleId, Schedule>>,
                #[serde(default)]
                pub schedule_seen: BTreeMap<MachineId, u64>,
                #[serde(default)]
                pub skills: Frozen<BTreeMap<SkillId, Skill>>,
                #[serde(default)]
                pub skill_seen: BTreeMap<MachineId, u64>,
            }

            #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
            }

            #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
            pub enum StampKey {
                Setting(SettingKey),
                Overwritten(SettingKey),
            }

            impl FromStr for SettingKey {
                type Err = String;

                fn from_str(text: &str) -> Result<Self, Self::Err> {
                    let refused = || format!("`{text}` names no setting");
                    let id = |rest: &str| rest.parse::<uuid::Uuid>().map_err(|_| refused());
                    match text {
                        "priority" => return Ok(Self::Priority),
                        "factory" => return Ok(Self::Factory),
                        _ => {}
                    }
                    let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
                    match kind {
                        "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
                        "project" => Ok(Self::Project(ProjectId(id(rest)?))),
                        "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
                        "factory" => Ok(Self::ProjectFactory(ProjectId(id(rest)?))),
                        "schedule" => Ok(Self::Schedule(ScheduleId(id(rest)?))),
                        "skill" => Ok(Self::Skill(SkillId(id(rest)?))),
                        "host" => match rest.parse::<HostKind>() {
                            Ok(kind) => Ok(Self::Host(kind)),
                            Err(_) => Ok(Self::ProjectHost(ProjectId(id(rest)?))),
                        },
                        _ => Err(refused()),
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

            macro_rules! from_text {
                ($key:ty) => {
                    impl<'de> Deserialize<'de> for $key {
                        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                            String::deserialize(d)?
                                .parse()
                                .map_err(serde::de::Error::custom)
                        }
                    }
                };
            }

            from_text!(SettingKey);
            from_text!(StampKey);

            #[derive(Debug, Deserialize)]
            #[serde(tag = "setting", content = "value", rename_all = "snake_case")]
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
            }

            #[derive(Debug, Deserialize)]
            pub struct Overwritten {
                pub kept: Option<SettingValue>,
                pub lost: Option<SettingValue>,
                pub lost_stamp: Stamp,
            }

            #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
            pub struct Stamp {
                pub seq: u64,
                pub by: MachineId,
            }

            #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
            #[serde(transparent)]
            pub struct EditId(pub uuid::Uuid);

            #[derive(Debug, PartialEq, Deserialize)]
            pub struct Machine {
                pub id: MachineId,
                pub name: String,
                pub address: String,
                #[serde(default)]
                pub key: Hex,
            }

            #[derive(Debug, PartialEq, Deserialize)]
            pub struct Project {
                pub id: ProjectId,
                pub name: String,
                pub repo: String,
            }

            #[derive(Debug, PartialEq, Deserialize)]
            pub struct Limits {
                pub max_sessions: u32,
                pub max_load_per_core: f64,
                pub min_free_disk: Bytes,
            }

            #[derive(Debug, PartialEq, Deserialize)]
            #[serde(default)]
            pub struct FactorySettings {
                pub paused: bool,
                #[serde(deserialize_with = "read_poll_seconds")]
                pub poll_seconds: u32,
                pub feedback_seconds: u64,
                pub max_runs: u32,
                pub max_gates: u32,
                pub model: String,
                pub effort: String,
            }

            impl Default for FactorySettings {
                fn default() -> Self {
                    Self {
                        paused: false,
                        poll_seconds: 30,
                        feedback_seconds: 600,
                        max_runs: 3,
                        max_gates: 2,
                        model: "opus".into(),
                        effort: "high".into(),
                    }
                }
            }

            fn read_poll_seconds<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
                let seconds = u64::deserialize(d)?;
                u32::try_from(seconds)
                    .ok()
                    .filter(|s| (10..=60).contains(s))
                    .ok_or_else(|| {
                        serde::de::Error::custom(format!(
                            "poll_seconds is {seconds}: it must be from 10 to 60"
                        ))
                    })
            }

            #[derive(Debug, Default, PartialEq, Deserialize)]
            #[serde(rename_all = "lowercase")]
            pub enum Priority {
                High,
                #[default]
                Normal,
                Low,
            }

            #[derive(Debug, PartialEq, Deserialize)]
            #[serde(from = "ProjectFactoryRead")]
            pub struct ProjectFactory {
                pub on: bool,
                pub logins: Vec<String>,
                pub paused: bool,
                pub priority: Priority,
            }

            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct ProjectFactoryRead {
                on: bool,
                login: Option<String>,
                logins: Option<Vec<String>>,
                paused: bool,
                priority: Priority,
            }

            impl From<ProjectFactoryRead> for ProjectFactory {
                fn from(read: ProjectFactoryRead) -> Self {
                    let logins = match (read.logins, read.login) {
                        (Some(logins), _) => logins,
                        (None, Some(login)) if !login.is_empty() => vec![login],
                        (None, _) => Vec::new(),
                    };
                    Self {
                        on: read.on,
                        logins,
                        paused: read.paused,
                        priority: read.priority,
                    }
                }
            }

            #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
            pub enum HostKind {
                #[serde(rename = "vims")]
                Vims,
            }

            impl FromStr for HostKind {
                type Err = String;

                fn from_str(text: &str) -> Result<Self, Self::Err> {
                    match text {
                        "vims" => Ok(Self::Vims),
                        _ => Err(format!("{text:?} is not a host kind this build knows")),
                    }
                }
            }

            #[derive(Debug, PartialEq, Deserialize)]
            #[serde(tag = "kind", rename_all = "lowercase")]
            pub enum HostSettings {
                Vims(VimsSettings),
            }

            #[derive(Debug, PartialEq, Deserialize)]
            #[serde(default)]
            pub struct VimsSettings {
                pub owners: Vec<String>,
                pub login: String,
                pub vcpu_limit: u32,
            }

            impl Default for VimsSettings {
                fn default() -> Self {
                    Self {
                        owners: vec!["Trilogy-Care".into()],
                        login: "tomkaczocha".into(),
                        vcpu_limit: 8,
                    }
                }
            }

            #[derive(Debug, PartialEq, Deserialize)]
            pub struct ProjectHost {
                #[serde(default)]
                pub on: bool,
                #[serde(default)]
                pub paused: bool,
                #[serde(default)]
                pub login: String,
                #[serde(flatten)]
                pub options: HostOptions,
            }

            #[derive(Debug, PartialEq, Deserialize)]
            #[serde(tag = "kind", rename_all = "lowercase")]
            pub enum HostOptions {
                Vims(VimsOptions),
            }

            #[derive(Debug, Default, PartialEq, Deserialize)]
            #[serde(default)]
            pub struct VimsOptions {
                pub template: String,
                pub gate_template: String,
            }

            #[derive(Debug, PartialEq, Deserialize)]
            pub struct Schedule {
                pub id: ScheduleId,
                pub project: ProjectId,
                #[serde(deserialize_with = "empty_is_none")]
                pub base: Option<String>,
                pub name: String,
                pub model: String,
                pub prompt: String,
                pub when: When,
                pub zone: String,
                pub paused: bool,
                pub armed: EpochMs,
                pub fired: Option<EpochMs>,
            }

            fn empty_is_none<'de, D: Deserializer<'de>>(
                input: D,
            ) -> Result<Option<String>, D::Error> {
                let text = String::deserialize(input)?;
                Ok((!text.is_empty()).then_some(text))
            }

            #[derive(Debug, PartialEq, Deserialize)]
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

            #[derive(Debug, PartialEq, Deserialize)]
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

            macro_rules! clock_unit {
                ($name:ident, $noun:literal, $last:literal) => {
                    #[derive(Debug, PartialEq, Deserialize)]
                    #[serde(try_from = "u8")]
                    pub struct $name(u8);

                    impl TryFrom<u8> for $name {
                        type Error = String;

                        fn try_from(value: u8) -> Result<Self, Self::Error> {
                            (value <= $last)
                                .then_some(Self(value))
                                .ok_or_else(|| format!("{value} is not {} (0 to {})", $noun, $last))
                        }
                    }
                };
            }

            clock_unit!(Hour, "an hour", 23);
            clock_unit!(Minute, "a minute", 59);

            #[derive(Debug, PartialEq, Deserialize)]
            pub struct Skill {
                pub id: SkillId,
                pub name: String,
                pub description: String,
                pub digest: String,
                pub size: u64,
                pub files: u32,
            }
        }
    }

    #[test]
    fn a_save_says_which_settings_it_keeps_and_one_that_says_nothing_keeps_none() {
        let saves = |keeps| Edit::SetProjectFactory {
            project: ProjectId::random(),
            factory: project_factory(),
            fields: Vec::new(),
            keeps,
        };
        let plain = saves(KeptFactory::default());
        let written = serde_json::to_value(&plain).unwrap();
        assert!(written.get("keeps").is_none(), "{written}");
        assert_eq!(serde_json::from_value::<Edit>(written).unwrap(), plain);
        for (keeps, said) in [
            (
                KeptFactory {
                    model: true,
                    ..KeptFactory::default()
                },
                serde_json::json!({"model": true}),
            ),
            (
                KeptFactory {
                    effort: true,
                    ..KeptFactory::default()
                },
                serde_json::json!({"effort": true}),
            ),
            (
                KeptFactory {
                    machines: true,
                    ..KeptFactory::default()
                },
                serde_json::json!({"machines": true}),
            ),
            (
                KeptFactory {
                    director: true,
                    ..KeptFactory::default()
                },
                serde_json::json!({"director": true}),
            ),
            (
                KeptFactory {
                    priority: true,
                    ..KeptFactory::default()
                },
                serde_json::json!({"priority": true}),
            ),
            (
                KeptFactory {
                    logins: true,
                    ..KeptFactory::default()
                },
                serde_json::json!({"logins": true}),
            ),
            (
                KeptFactory {
                    follows: Follows {
                        login: true,
                        on: false,
                        priority: true,
                    },
                    ..KeptFactory::default()
                },
                serde_json::json!({"follows": {"login": true, "on": false, "priority": true}}),
            ),
        ] {
            let edit = saves(keeps);
            let written = serde_json::to_value(&edit).unwrap();
            assert_eq!(written["keeps"], said);
            assert_eq!(serde_json::from_value::<Edit>(written).unwrap(), edit);
        }
    }
}
