use std::collections::BTreeMap;

use foundry_proto::away::TrailState;
use foundry_proto::factory::{FactoryStatus, IssueKey, RunId, StuckCode};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, SessionId, TerminalId};
use foundry_proto::units::EpochMs;
use serde::Serialize;

use crate::raise::Item;
use crate::store::{Store, StoreError};

pub type Since = fn(
    &Store,
    &[Item],
    &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
    EpochMs,
) -> Result<Digest, StoreError>;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Digest {
    pub from: EpochMs,
    pub needs_you: Vec<DigestNeed>,
    pub wedged_runs: Vec<DigestRun>,
    pub wedged_slots: Vec<DigestWedgedSlot>,
    pub ready: Vec<DigestRun>,
    pub merged: Vec<DigestRun>,
    pub merged_by_factory: Vec<DigestRun>,
    pub held: Vec<DigestHeld>,
    pub ended: Vec<DigestRun>,
    pub scheduled: Vec<DigestSlot>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DigestNeed {
    pub item: Item,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub waiting_for: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DigestRun {
    pub project: ProjectId,
    pub project_name: String,
    pub run: RunId,
    pub issue: IssueKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub issue_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub pr_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, as = "Option<String>"))]
    pub code: Option<StuckCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub squash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DigestHeld {
    pub project: ProjectId,
    pub project_name: String,
    pub issue: IssueKey,
    pub title: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DigestSlot {
    pub schedule: ScheduleId,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub project: Option<ProjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub project_name: Option<String>,
    pub slot: EpochMs,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub machine: Option<MachineId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub machine_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub session: Option<SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub terminal: Option<TerminalId>,
    pub end: SlotEnd,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub last_state: Option<TrailState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub waiting_for: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub place_failed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub limit: Option<SlotLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub fired_at: Option<EpochMs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub started_at: Option<EpochMs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub ended_at: Option<EpochMs>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SlotEnd {
    NotStarted,
    PlaceFailed,
    Running,
    Ended,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SlotLimit {
    Over,
    Stopped,
    StopFailed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DigestWedgedSlot {
    pub slot: DigestSlot,
    pub why: SlotWedged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SlotWedged {
    Stuck,
    Failed,
    OverLimit,
}
