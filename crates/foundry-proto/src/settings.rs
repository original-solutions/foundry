//! Shared settings, their sequence number, and the stamps that say which edit set each one.
//!
//! A setting is one first-level entry: one machine, the priority order, one project, one
//! machine's limits, the fleet's factory settings, one project's factory setting, one host's
//! fleet settings, one project's host setting, each named by a [`SettingKey`], or the "setting
//! overwritten" item about one of those. The acting coordinator numbers every edit and stamps what it changed with a
//! [`Stamp`], kept under a [`StampKey`]; a removed setting keeps its stamp, so a merge does not
//! bring it back.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::factory::{
    FactorySettings, HostKind, HostSettings, Priority, ProjectFactory, ProjectHost,
};
use crate::ids::{MachineId, ProjectId, ScheduleId};

/// Settings every machine shares, changed only through the acting coordinator.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SharedSettings {
    /// The highest number this copy holds. A copy with a higher one replaces a held copy.
    pub seq: u64,
    pub machines: Vec<Machine>,
    /// Machines in the order they take the coordinator role, first first.
    pub priority: Vec<MachineId>,
    pub projects: Vec<Project>,
    pub limits: BTreeMap<MachineId, Limits>,
    /// The edit that last set each setting, removed ones included. A setting with no stamp has
    /// [`Stamp::NONE`].
    #[serde(default)]
    pub stamps: BTreeMap<StampKey, Stamp>,
    /// The highest number each coordinator gave an edit that this copy includes.
    #[serde(default)]
    pub seen: BTreeMap<MachineId, u64>,
    /// "Setting overwritten" items, keyed by the setting two sides of a split both edited.
    #[serde(default)]
    pub overwritten: BTreeMap<SettingKey, Overwritten>,
    /// Edits recently numbered, by the id they were sent under, so an edit sent again is not
    /// numbered twice and its sender can find its stamp in a copy.
    #[serde(default)]
    pub numbered: BTreeMap<EditId, Stamp>,
    /// The fleet's factory settings, once set. Never sent to a peer before
    /// [`FACTORY_SINCE`](crate::messages::FACTORY_SINCE), and not written when unset, so a copy
    /// without them is written as it was before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub factory: Option<FactorySettings>,
    /// Each project's factory setting, by project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<BTreeMap<ProjectId, ProjectFactory>>"))]
    pub project_factory: BTreeMap<ProjectId, ProjectFactory>,
    /// The highest number each coordinator gave a factory edit that this copy includes: the
    /// factory counterpart of `seen`. A protocol 4 machine passes `seen` on without the factory
    /// edits it counts, so this, with the factory stamps the copy holds, says which factory
    /// edits a copy includes (`foundryd`'s coordinator reads both). A copy that holds a factory
    /// stamp and has none was written by a build before it, and its `seen` is read in its
    /// place. Raised only by numbering a factory edit and by a copy from a peer on
    /// [`FACTORY_SINCE`](crate::messages::FACTORY_SINCE) or later; never sent to a peer before
    /// it, and not written when empty. Boxed so a settings message stays within the size the
    /// other peer messages are held to.
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(test, ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>"))]
    pub factory_seen: Box<BTreeMap<MachineId, u64>>,
    /// Each host's fleet settings, by host kind. Never sent to a peer before
    /// [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE), and not written when empty, so a copy
    /// without them is written as it was before them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<BTreeMap<HostKind, HostSettings>>"))]
    pub host: BTreeMap<HostKind, HostSettings>,
    /// Each project's host setting, by project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<BTreeMap<ProjectId, ProjectHost>>"))]
    pub project_host: BTreeMap<ProjectId, ProjectHost>,
    /// The highest number each coordinator gave a host edit that this copy includes: the host
    /// counterpart of `factory_seen`, for the same reason. A machine before
    /// [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE) passes `seen` and the factory `seen` on
    /// without the host edits they count, so this, with the host stamps the copy holds, says
    /// which host edits a copy includes. Raised only by numbering a host edit and by a copy from
    /// a peer on [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE) or later; never sent to a peer
    /// before it, and not written when empty. Boxed, as the factory `seen` is.
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(test, ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>"))]
    pub host_seen: Box<BTreeMap<MachineId, u64>>,
    /// Each scheduled task, by id. Never sent to a peer before
    /// [`SCHEDULES_SINCE`](crate::messages::SCHEDULES_SINCE), and not written when empty, so a
    /// copy with none is written as it was before them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<BTreeMap<ScheduleId, Schedule>>"))]
    pub schedules: BTreeMap<ScheduleId, Schedule>,
    /// The highest number each coordinator gave a schedule edit that this copy includes: the
    /// schedule counterpart of `host_seen`, for the same reason. A machine before
    /// [`SCHEDULES_SINCE`](crate::messages::SCHEDULES_SINCE) passes the other `seen` maps on
    /// without the schedule edits they count. Raised only by numbering a schedule edit and by a
    /// copy from a peer on [`SCHEDULES_SINCE`](crate::messages::SCHEDULES_SINCE) or later; never
    /// sent to a peer before it, and not written when empty. Boxed, as the other `seen` maps are.
    #[serde(default, skip_serializing_if = "is_unseen")]
    #[cfg_attr(test, ts(optional, as = "Option<Box<BTreeMap<MachineId, u64>>>"))]
    pub schedule_seen: Box<BTreeMap<MachineId, u64>>,
}

fn is_unseen(seen: &BTreeMap<MachineId, u64>) -> bool {
    seen.is_empty()
}

impl SharedSettings {
    /// The project named `name`, compared trimmed and in any case: the one rule for when two
    /// project names are the same.
    pub fn project_named(&self, name: &str) -> Option<&Project> {
        let wanted = name.trim().to_lowercase();
        self.projects
            .iter()
            .find(|p| p.name.trim().to_lowercase() == wanted)
    }

    /// `project`'s priority: its factory setting's, else Normal, the default.
    pub fn priority_of(&self, project: ProjectId) -> Priority {
        self.project_factory
            .get(&project)
            .map(|f| f.priority)
            .unwrap_or_default()
    }

    /// A copy for a peer that speaks `protocol`. A peer refuses a setting key it does not
    /// know, so a copy for one before [`FACTORY_SINCE`](crate::messages::FACTORY_SINCE) has no
    /// factory setting, no stamp of one or of its item, no "setting overwritten" item about one,
    /// and no factory `seen`; and a copy for one before
    /// [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE) has none of those of a host setting, and no
    /// host `seen`; and a copy for one before
    /// [`SCHEDULES_SINCE`](crate::messages::SCHEDULES_SINCE) has none of those of a schedule,
    /// and no schedule `seen`. Every other setting is as it is here.
    pub fn for_protocol(&self, protocol: u16) -> SharedSettings {
        let mut copy = self.clone();
        // A factory, host or schedule key's stamps and items go by the protocol that first carries it,
        // and its family's values and `seen` with them. A plain key is in every copy.
        let carried = |key: &SettingKey| {
            key.since() <= protocol || key.since() <= crate::messages::EDITS_SINCE
        };
        copy.stamps.retain(|key, _| carried(key.setting()));
        copy.overwritten.retain(|key, _| carried(key));
        if protocol < crate::messages::FACTORY_SINCE {
            copy.factory = None;
            copy.project_factory.clear();
            copy.factory_seen.clear();
        }
        if protocol < crate::messages::HOSTS_SINCE {
            copy.host.clear();
            copy.project_host.clear();
            copy.host_seen.clear();
        }
        if protocol < crate::messages::SCHEDULES_SINCE {
            copy.schedules.clear();
            copy.schedule_seen.clear();
        }
        copy
    }
}

/// The id a machine gives an edit it sends to the acting coordinator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(type = "string"))]
#[serde(transparent)]
pub struct EditId(pub uuid::Uuid);

impl EditId {
    /// A new random id.
    pub fn random() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

impl fmt::Display for EditId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What the acting coordinator did with an edit sent to it. A refusal's reason carries no
/// setting value and no secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    /// The edit was numbered; this is its stamp.
    Numbered { stamp: Stamp },
    /// The edit was not applied, and why. `conflict` says it breaks a rule of the settings as
    /// the acting machine holds them, such as a second project of one name. It is written only
    /// when true, and a machine that does not know it reads the refusal as any other.
    Refused {
        reason: String,
        #[serde(default, skip_serializing_if = "is_false")]
        conflict: bool,
        /// The key of the field of the edited setting that the refusal names, as the setting's
        /// JSON names it, when it names one. It is written only when there is one, and only on
        /// a link at [`REFUSED_FIELDS_SINCE`](crate::messages::REFUSED_FIELDS_SINCE) or later
        /// ([`Outcome::for_protocol`]); a machine that does not know it reads the refusal as
        /// one that names no field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
    },
}

impl Outcome {
    /// This outcome for a peer that speaks `protocol`: a refusal for one before
    /// [`REFUSED_FIELDS_SINCE`](crate::messages::REFUSED_FIELDS_SINCE) leaves out the field, so
    /// it is the sentence alone. Every other outcome is as it is.
    pub fn for_protocol(self, protocol: u16) -> Outcome {
        match self {
            Outcome::Refused {
                reason, conflict, ..
            } if protocol < crate::messages::REFUSED_FIELDS_SINCE => Outcome::Refused {
                reason,
                conflict,
                field: None,
            },
            other => other,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One first-level setting. Written as text: `machine:<id>`, `priority`, `project:<id>`,
/// `limits:<id>`, `factory`, `factory:<project id>`, `host:<kind>`, `host:<project id>` or `schedule:<id>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(test, derive(ts_rs::TS), ts(type = "string"))]
pub enum SettingKey {
    Machine(MachineId),
    Priority,
    Project(ProjectId),
    Limits(MachineId),
    /// The fleet's factory settings.
    Factory,
    /// One project's factory setting.
    ProjectFactory(ProjectId),
    /// One host's fleet settings.
    Host(HostKind),
    /// One project's host setting.
    ProjectHost(ProjectId),
    /// One scheduled task.
    Schedule(ScheduleId),
}

impl SettingKey {
    /// True for a factory key, which a peer before
    /// [`FACTORY_SINCE`](crate::messages::FACTORY_SINCE) cannot read.
    pub fn is_factory(&self) -> bool {
        matches!(self, Self::Factory | Self::ProjectFactory(_))
    }

    /// True for a host key, which a peer before [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE)
    /// cannot read.
    pub fn is_host(&self) -> bool {
        matches!(self, Self::Host(_) | Self::ProjectHost(_))
    }

    /// True for a schedule key, which a peer before
    /// [`SCHEDULES_SINCE`](crate::messages::SCHEDULES_SINCE) cannot read.
    pub fn is_schedule(&self) -> bool {
        matches!(self, Self::Schedule(_))
    }

    /// The first protocol whose links carry this setting.
    pub fn since(&self) -> u16 {
        if self.is_schedule() {
            crate::messages::SCHEDULES_SINCE
        } else if self.is_host() {
            crate::messages::HOSTS_SINCE
        } else if self.is_factory() {
            crate::messages::FACTORY_SINCE
        } else {
            crate::messages::EDITS_SINCE
        }
    }
}

/// What a stamp is kept for: a setting, or the "setting overwritten" item about one. Written
/// as the setting's key, or `overwritten:<key>`. An item is never about another item.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(test, derive(ts_rs::TS), ts(type = "string"))]
pub enum StampKey {
    Setting(SettingKey),
    Overwritten(SettingKey),
}

impl StampKey {
    /// The setting this stamp is for, or the one its item is about.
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
            _ => {}
        }
        let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
        match kind {
            "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
            "project" => Ok(Self::Project(ProjectId(id(rest)?))),
            "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
            "factory" => Ok(Self::ProjectFactory(ProjectId(id(rest)?))),
            "schedule" => Ok(Self::Schedule(ScheduleId(id(rest)?))),
            // A kind's name is never a UUID, so the two cannot be mistaken for each other.
            "host" => match rest.parse::<HostKind>() {
                Ok(kind) => Ok(Self::Host(kind)),
                Err(_) => Ok(Self::ProjectHost(ProjectId(id(rest)?))),
            },
            _ => Err(refused()),
        }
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

/// Serde for a key as its text, so it can key a JSON object.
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

/// The edit that set a setting: the number the acting coordinator gave it, and that
/// coordinator. Of two stamps the greater wins: the higher `seq`, then on an equal `seq` the
/// lower `by`, so every machine picks the same one whatever order copies reach it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Stamp {
    pub seq: u64,
    pub by: MachineId,
}

impl Stamp {
    /// The stamp of a setting no numbered edit has set; every numbered edit beats it.
    pub const NONE: Self = Self {
        seq: 0,
        by: MachineId(uuid::Uuid::nil()),
    };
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

/// The value of one setting that is not an overwritten item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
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

/// Two sides of a split both edited a setting: the value that holds and the one it replaced.
/// `None` is a removed setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Overwritten {
    pub kept: Option<SettingValue>,
    pub lost: Option<SettingValue>,
    /// The edit that set `lost`. When more than two sides edited the setting, the item keeps
    /// the latest edit replaced, so every machine shows the same one.
    pub lost_stamp: Stamp,
}

/// A change to one setting, made through the acting coordinator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Edit {
    SetMachine {
        machine: Machine,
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
    /// Dismisses the "setting overwritten" item about `setting`: the key of the setting both
    /// sides edited, as the item is keyed in [`SharedSettings::overwritten`].
    Dismiss {
        setting: SettingKey,
    },
    /// Sets the fleet's factory settings.
    SetFactory {
        settings: FactorySettings,
    },
    /// Sets one project's factory setting.
    SetProjectFactory {
        project: ProjectId,
        factory: ProjectFactory,
    },
    /// Sets one host's fleet settings: the host its settings name.
    SetHost {
        settings: HostSettings,
    },
    /// Sets one project's host setting.
    SetProjectHost {
        project: ProjectId,
        host: ProjectHost,
    },
    /// Creates a scheduled task. The acting coordinator sets its `armed`, `fired` and `paused`.
    CreateSchedule {
        schedule: Schedule,
    },
    /// Pauses or resumes a scheduled task.
    PauseSchedule {
        id: ScheduleId,
        paused: bool,
    },
    /// Records that the slot at `slot` (ms since the epoch) was fired.
    ScheduleFired {
        id: ScheduleId,
        slot: u64,
    },
    /// Removes a scheduled task.
    RemoveSchedule {
        id: ScheduleId,
    },
}

impl Edit {
    /// The setting, or the item, this edit changes.
    pub fn key(&self) -> StampKey {
        let setting = match self {
            Self::SetMachine { machine } => SettingKey::Machine(machine.id),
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
            | Self::RemoveSchedule { id } => SettingKey::Schedule(*id),
        };
        StampKey::Setting(setting)
    }

    /// The value the setting holds after this edit, `None` when the edit removes it.
    pub fn value(&self) -> Option<SettingValue> {
        match self {
            Self::SetMachine { machine } => Some(SettingValue::Machine(machine.clone())),
            Self::Priority { order } => Some(SettingValue::Priority(order.clone())),
            Self::SetProject { project } => Some(SettingValue::Project(project.clone())),
            Self::SetLimits { limits, .. } => Some(SettingValue::Limits(limits.clone())),
            Self::SetFactory { settings } => Some(SettingValue::Factory(settings.clone())),
            Self::SetProjectFactory { factory, .. } => {
                Some(SettingValue::ProjectFactory(factory.clone()))
            }
            Self::SetHost { settings } => Some(SettingValue::Host(settings.clone())),
            Self::SetProjectHost { host, .. } => Some(SettingValue::ProjectHost(host.clone())),
            Self::CreateSchedule { schedule } => Some(SettingValue::Schedule(schedule.clone())),
            // A pause or a fired slot has no value of its own: the coordinator turns an
            // accepted one into a `CreateSchedule` carrying the whole schedule.
            Self::PauseSchedule { .. }
            | Self::ScheduleFired { .. }
            | Self::RemoveSchedule { .. }
            | Self::RemoveMachine { .. }
            | Self::RemoveProject { .. }
            | Self::RemoveLimits { .. }
            | Self::Dismiss { .. } => None,
        }
    }
}

/// A day of the week, written `mon` to `sun`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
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

/// When a scheduled task runs, in its schedule's zone. `hour` is `0..=23` and `minute` is
/// `0..=59`; the route that takes a schedule checks the range, and a peer's copy is read as it
/// is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "every", rename_all = "lowercase")]
pub enum When {
    /// Every day.
    Day { hour: u8, minute: u8 },
    /// Monday to Friday.
    Weekday { hour: u8, minute: u8 },
    /// One day a week.
    Week { day: Day, hour: u8, minute: u8 },
}

/// A scheduled task: a prompt a project runs at set times. `armed` and `fired` feed only the
/// due rule; nothing sorts by them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Schedule {
    pub id: ScheduleId,
    pub project: ProjectId,
    /// The branch to start from, trimmed; empty means the remote's default branch.
    pub base: String,
    pub name: String,
    pub model: String,
    pub prompt: String,
    pub when: When,
    /// An IANA zone, such as `Australia/Brisbane`.
    pub zone: String,
    pub paused: bool,
    /// Milliseconds since the epoch: no slot at or before this runs.
    pub armed: u64,
    /// Milliseconds since the epoch of the last slot fired.
    pub fired: Option<u64>,
}

/// A machine in the fleet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Machine {
    pub id: MachineId,
    pub name: String,
    /// Its Tailscale address.
    pub address: String,
    /// Its Ed25519 public key, as hex, so every machine admits it. Empty in an entry from a
    /// machine before keys were listed.
    #[serde(default)]
    pub key: String,
}

/// A repo and a name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// The URL to clone.
    pub repo: String,
}

/// The limits placement keeps a machine under.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Limits {
    pub max_sessions: u32,
    /// A NaN or infinite value fails to serialize.
    #[serde(serialize_with = "crate::serialize_finite")]
    pub max_load_per_core: f64,
    /// Bytes.
    pub min_free_disk: u64,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::factory::{
        HostKind, HostOptions, HostSettings, ProjectHost, VimsOptions, VimsSettings,
    };
    use crate::{assert_round_trip, parse_error};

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
                    key: String::new(),
                },
                Machine {
                    id: vps,
                    name: "vps".into(),
                    address: "100.64.0.2".into(),
                    key: String::new(),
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
                    min_free_disk: 20 * 1024 * 1024 * 1024,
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
                        min_free_disk: 1,
                    })),
                    lost_stamp: Stamp { seq: 40, by: vps },
                },
            )]
            .into(),
            numbered: [(EditId::random(), Stamp { seq: 42, by: mac })].into(),
            factory: None,
            project_factory: BTreeMap::new(),
            factory_seen: Box::default(),
            host: BTreeMap::new(),
            project_host: BTreeMap::new(),
            host_seen: Box::default(),
            schedules: BTreeMap::new(),
            schedule_seen: Box::default(),
        }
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
                key: String::new(),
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
                    min_free_disk: 10,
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
            key: "ab".repeat(32),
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
                key: String::new(),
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
        // An item is not itself a setting: no edit can name one as its setting.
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
                },
                StampKey::Setting(SettingKey::Machine(machine.id)),
                Some(SettingValue::Machine(machine.clone())),
            ),
            (
                Edit::RemoveMachine { id: machine.id },
                StampKey::Setting(SettingKey::Machine(machine.id)),
                None,
            ),
            (
                Edit::Priority {
                    order: settings.priority.clone(),
                },
                StampKey::Setting(SettingKey::Priority),
                Some(SettingValue::Priority(settings.priority.clone())),
            ),
            (
                Edit::SetProject {
                    project: project.clone(),
                },
                StampKey::Setting(SettingKey::Project(project.id)),
                Some(SettingValue::Project(project.clone())),
            ),
            (
                Edit::RemoveProject { id: project.id },
                StampKey::Setting(SettingKey::Project(project.id)),
                None,
            ),
            (
                Edit::SetLimits {
                    machine: machine.id,
                    limits: limits.clone(),
                },
                StampKey::Setting(SettingKey::Limits(machine.id)),
                Some(SettingValue::Limits(limits)),
            ),
            (
                Edit::RemoveLimits {
                    machine: machine.id,
                },
                StampKey::Setting(SettingKey::Limits(machine.id)),
                None,
            ),
            (
                Edit::Dismiss {
                    setting: SettingKey::Priority,
                },
                StampKey::Overwritten(SettingKey::Priority),
                None,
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
                },
            ),
            (
                r#"{"kind":"refused","reason":"another has that name","conflict":true}"#.to_owned(),
                Outcome::Refused {
                    reason: "another has that name".into(),
                    conflict: true,
                    field: None,
                },
            ),
            (
                r#"{"kind":"refused","reason":"no","conflict":true,"field":"template"}"#.to_owned(),
                Outcome::Refused {
                    reason: "no".into(),
                    conflict: true,
                    field: Some("template".into()),
                },
            ),
        ];
        for (json, expected) in cases {
            assert_round_trip(&expected);
            assert_eq!(
                serde_json::from_str::<Outcome>(&json).expect(&json),
                expected
            );
            // Written as it is read, so a machine before `conflict` reads every refusal.
            assert_eq!(serde_json::to_string(&expected).unwrap(), json);
        }
    }

    #[test]
    fn a_refusal_names_its_field_only_on_a_link_at_protocol_10_or_later() {
        let refused = Outcome::Refused {
            reason: "no".into(),
            conflict: false,
            field: Some("owners".into()),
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
            }
        );
        // The older form is the sentence alone, as a machine before the field wrote it.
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
        assert_eq!(numbered.clone().for_protocol(1), numbered);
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

    // Factory settings (P2, protocol 5).

    pub(crate) fn factory_settings() -> FactorySettings {
        FactorySettings {
            paused: true,
            poll_seconds: 15,
            feedback_seconds: 300,
            max_runs: 4,
            max_gates: 1,
            model: "sonnet".into(),
            effort: "medium".into(),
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

    /// [`settings`] with both factory keys set, stamped and overwritten.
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
                paused: false,
                poll_seconds: 30,
                feedback_seconds: 600,
                max_runs: 3,
                max_gates: 2,
                model: "opus".into(),
                effort: "high".into(),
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
            json["project_factory"][project.to_string()]["login"],
            "rawphp"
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
                Some(SettingValue::Factory(factory_settings())),
            ),
            (
                Edit::SetProjectFactory {
                    project,
                    factory: project_factory(),
                },
                StampKey::Setting(SettingKey::ProjectFactory(project)),
                Some(SettingValue::ProjectFactory(project_factory())),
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
            }
        );
        parse_error::<Edit>(r#"{"kind":"set_factory","settings":{"poll_seconds":5}}"#);
    }

    #[test]
    fn a_copy_for_protocol_5_or_later_is_the_whole_copy() {
        let settings = settings_with_factory();
        assert_eq!(settings.for_protocol(5), settings);
        assert_eq!(settings.for_protocol(6), settings);
    }

    #[test]
    fn a_copy_for_protocol_4_drops_the_factory_keys_their_stamps_and_their_items() {
        let settings = settings_with_factory();
        for protocol in [1, 2, 3, 4] {
            let copy = settings.for_protocol(protocol);
            assert_eq!(copy.factory, None);
            assert!(copy.project_factory.is_empty());
            assert!(
                copy.stamps.keys().all(|key| !match key {
                    StampKey::Setting(key) | StampKey::Overwritten(key) => key.is_factory(),
                }),
                "{:?}",
                copy.stamps
            );
            assert!(copy.overwritten.keys().all(|key| !key.is_factory()));
            // Everything else is as it was.
            assert_eq!(copy, without_factory(&settings), "protocol {protocol}");
        }
        // Without factory keys a copy loses nothing.
        let plain = super::tests::settings();
        assert_eq!(plain.for_protocol(4), plain);

        fn without_factory(settings: &SharedSettings) -> SharedSettings {
            let mut settings = settings.clone();
            settings.factory = None;
            settings.project_factory.clear();
            settings.stamps.retain(|key, _| {
                !matches!(
                    key,
                    StampKey::Setting(SettingKey::Factory | SettingKey::ProjectFactory(_))
                        | StampKey::Overwritten(
                            SettingKey::Factory | SettingKey::ProjectFactory(_)
                        )
                )
            });
            settings.overwritten.retain(|key, _| {
                !matches!(key, SettingKey::Factory | SettingKey::ProjectFactory(_))
            });
            settings
        }
    }

    /// [`settings_with_factory`] with a factory `seen` that differs from `seen`.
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
        // It is a map of its own: `seen` is as it was.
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
    fn a_copy_for_protocol_4_leaves_the_factory_seen_out_and_one_for_5_keeps_it() {
        let settings = settings_with_factory_seen();
        assert_eq!(settings.for_protocol(5), settings);
        assert_eq!(settings.for_protocol(6), settings);
        for protocol in [1, 2, 3, 4] {
            let copy = settings.for_protocol(protocol);
            assert!(copy.factory_seen.is_empty(), "protocol {protocol}");
            // `seen` is every setting's, so it stays.
            assert_eq!(copy.seen, settings.seen, "protocol {protocol}");
            let json = serde_json::to_value(&copy).unwrap();
            assert!(json.get("factory_seen").is_none(), "{json}");
            let text = json.to_string();
            serde_json::from_str::<v4::SharedSettings>(&text).expect(&text);
        }
    }

    #[test]
    fn a_copy_for_protocol_4_parses_with_the_protocol_4_settings_parser() {
        let settings = settings_with_factory();
        // The whole copy does not: protocol 4 refuses a key it does not know.
        let whole = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<v4::SharedSettings>(&whole).is_err());

        let copy = serde_json::to_string(&settings.for_protocol(4)).unwrap();
        let read: v4::SharedSettings = serde_json::from_str(&copy).expect(&copy);
        assert_eq!(read.seq, settings.seq);
        assert_eq!(read.machines, settings.machines);
        assert_eq!(read.priority, settings.priority);
        assert_eq!(read.projects, settings.projects);
        assert_eq!(read.limits, settings.limits);
        assert_eq!(read.seen, settings.seen);
        assert_eq!(read.numbered, settings.numbered);
        assert_eq!(read.stamps.len(), 3);
        assert_eq!(read.overwritten.len(), 1);
    }

    // Host settings (P2c, protocol 8).

    pub(crate) fn vims_settings() -> HostSettings {
        HostSettings::Vims(VimsSettings {
            owners: vec!["Trilogy-Care".into(), "original-solutions".into()],
            login: "rawphp".into(),
            vcpu_limit: 12,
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

    /// [`settings_with_factory`] with both host keys set, stamped and overwritten, and a host
    /// `seen` of their own.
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
                owners: vec!["Trilogy-Care".into()],
                login: "tomkaczocha".into(),
                vcpu_limit: 8,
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
        // A project's host setting needs its kind; everything else reads as off and blank.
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
        // A host this build does not know is refused, not read as another.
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
                "owners": ["Trilogy-Care", "original-solutions"],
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
        use crate::messages::{EDITS_SINCE, FACTORY_SINCE, HOSTS_SINCE};
        let project = ProjectId::random();
        let machine = MachineId::random();
        for key in [
            SettingKey::Machine(machine),
            SettingKey::Priority,
            SettingKey::Project(project),
            SettingKey::Limits(machine),
        ] {
            assert_eq!(key.since(), EDITS_SINCE, "{key}");
        }
        for key in [SettingKey::Factory, SettingKey::ProjectFactory(project)] {
            assert_eq!(key.since(), FACTORY_SINCE, "{key}");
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
                Some(SettingValue::Host(vims_settings())),
            ),
            (
                Edit::SetProjectHost {
                    project,
                    host: project_host(),
                },
                StampKey::Setting(SettingKey::ProjectHost(project)),
                Some(SettingValue::ProjectHost(project_host())),
            ),
            (
                Edit::Dismiss {
                    setting: SettingKey::ProjectHost(project),
                },
                StampKey::Overwritten(SettingKey::ProjectHost(project)),
                None,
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
        // The factory `seen` is a map of its own, as is `seen`.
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
        for protocol in [5, 6, 7] {
            let copy = settings.for_protocol(protocol);
            assert!(copy.host.is_empty(), "protocol {protocol}");
            assert!(copy.project_host.is_empty(), "protocol {protocol}");
            assert!(copy.host_seen.is_empty(), "protocol {protocol}");
            assert!(copy.stamps.keys().all(|key| !key.setting().is_host()));
            assert!(copy.overwritten.keys().all(|key| !key.is_host()));
            // The factory keys and everything else are as they were.
            assert_eq!(
                copy,
                settings_with_factory_and(&settings),
                "protocol {protocol}"
            );
        }
        for protocol in [1, 2, 3, 4] {
            let copy = settings.for_protocol(protocol);
            assert!(copy.host.is_empty() && copy.project_host.is_empty());
            assert!(copy.host_seen.is_empty());
            assert_eq!(copy.factory, None);
            assert!(
                copy.stamps
                    .keys()
                    .all(|key| { !key.setting().is_host() && !key.setting().is_factory() })
            );
        }

        /// `settings` with none of its host keys.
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
        // The whole copy does not: protocol 7 refuses a key it does not know.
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

    // Schedules (P4, protocol 9).

    pub(crate) fn schedule(project: ProjectId) -> Schedule {
        Schedule {
            id: ScheduleId::random(),
            project,
            base: "main".into(),
            name: "morning-triage".into(),
            model: "opus".into(),
            prompt: "Triage the new issues.".into(),
            when: When::Weekday { hour: 9, minute: 0 },
            zone: "Australia/Brisbane".into(),
            paused: false,
            armed: 1_700_000_000_000,
            fired: Some(1_700_086_400_000),
        }
    }

    /// [`settings_with_hosts`] with one schedule held, stamped and overwritten, and a schedule
    /// `seen` of its own.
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
                When::Day { hour: 9, minute: 0 },
                r#"{"every":"day","hour":9,"minute":0}"#,
            ),
            (
                When::Weekday {
                    hour: 9,
                    minute: 30,
                },
                r#"{"every":"weekday","hour":9,"minute":30}"#,
            ),
            (
                When::Week {
                    day: Day::Mon,
                    hour: 23,
                    minute: 59,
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
                    hour: 1,
                    minute: 2
                }
            );
        }
        for bad in ["Mon", "monday", "mo", "", "7", "weekday"] {
            parse_error::<When>(&format!(
                r#"{{"every":"week","day":"{bad}","hour":1,"minute":2}}"#
            ));
        }
        // A week needs its day, and the other shapes carry none.
        parse_error::<When>(r#"{"every":"week","hour":1,"minute":2}"#);
        parse_error::<When>(r#"{"every":"month","hour":1,"minute":2}"#);
        parse_error::<When>(r#"{"every":"day","hour":-1,"minute":2}"#);
        parse_error::<When>(r#"{"every":"day","hour":1}"#);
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
                Some(SettingValue::Schedule(held.clone())),
            ),
            (Edit::PauseSchedule { id, paused: true }, None),
            (
                Edit::ScheduleFired {
                    id,
                    slot: 1_700_172_800_000,
                },
                None,
            ),
            (Edit::RemoveSchedule { id }, None),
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
            Edit::ScheduleFired { id, slot: 5 }
        );
        assert_eq!(
            serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_schedule","id":"{id}"}}"#))
                .unwrap(),
            Edit::RemoveSchedule { id }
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
        assert_eq!(held.when, When::Weekday { hour: 9, minute: 0 });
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
        for protocol in [1, 2, 3, 4, 5, 6, 7, 8] {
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
        // Everything else is as it was, host keys included, on protocol 8.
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
        // The whole copy does not: protocol 8 refuses a key it does not know.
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

    /// The shared settings parser as it stood at `PROTOCOL = 8`, copied, so a copy made for a
    /// peer on protocol 8 is checked against what that peer runs.
    mod v8 {
        // Copied as it stood: the test reads only some of what it parses.
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::str::FromStr;

        use serde::{Deserialize, Deserializer};

        use crate::factory::{
            FactorySettings, HostKind, HostSettings, ProjectFactory, ProjectHost,
        };
        use crate::ids::{MachineId, ProjectId};
        use crate::settings::{EditId, Limits, Machine, Project, Stamp};

        #[derive(Debug, Deserialize)]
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
            #[serde(default)]
            pub factory: Option<FactorySettings>,
            #[serde(default)]
            pub project_factory: BTreeMap<ProjectId, ProjectFactory>,
            #[serde(default)]
            pub factory_seen: BTreeMap<MachineId, u64>,
            #[serde(default)]
            pub host: BTreeMap<HostKind, HostSettings>,
            #[serde(default)]
            pub project_host: BTreeMap<ProjectId, ProjectHost>,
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
    }

    /// The shared settings parser as it stood at `PROTOCOL = 7`, copied, so a copy made for a
    /// peer on protocol 7 is checked against what that peer runs.
    mod v7 {
        // Copied as it stood: the test reads only some of what it parses.
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::str::FromStr;

        use serde::{Deserialize, Deserializer};

        use crate::factory::{FactorySettings, ProjectFactory};
        use crate::ids::{MachineId, ProjectId};
        use crate::settings::{EditId, Limits, Machine, Project, Stamp};

        #[derive(Debug, Deserialize)]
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
            #[serde(default)]
            pub factory: Option<FactorySettings>,
            #[serde(default)]
            pub project_factory: BTreeMap<ProjectId, ProjectFactory>,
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
    }

    /// The shared settings parser as it stood at `PROTOCOL = 4`, copied, so a copy made for a
    /// peer on protocol 4 is checked against what that peer runs.
    mod v4 {
        // Copied as it stood: the test reads only some of what it parses.
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::str::FromStr;

        use serde::{Deserialize, Deserializer};

        use crate::ids::{MachineId, ProjectId};
        use crate::settings::{EditId, Limits, Machine, Project, Stamp};

        #[derive(Debug, Deserialize)]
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
        }

        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum SettingKey {
            Machine(MachineId),
            Priority,
            Project(ProjectId),
            Limits(MachineId),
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
                if text == "priority" {
                    return Ok(Self::Priority);
                }
                let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
                match kind {
                    "machine" => Ok(Self::Machine(MachineId(id(rest)?))),
                    "project" => Ok(Self::Project(ProjectId(id(rest)?))),
                    "limits" => Ok(Self::Limits(MachineId(id(rest)?))),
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
        }

        #[derive(Debug, Deserialize)]
        pub struct Overwritten {
            pub kept: Option<SettingValue>,
            pub lost: Option<SettingValue>,
            pub lost_stamp: Stamp,
        }
    }
}
