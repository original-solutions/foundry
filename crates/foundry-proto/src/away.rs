use serde::{Deserialize, Serialize};

use crate::ids::{MachineId, ScheduleId, SessionId, WorkspaceId};
use crate::settings::OnLimit;
use crate::units::EpochMs;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleEvent {
    pub schedule: ScheduleId,
    pub slot: EpochMs,
    pub at: EpochMs,
    pub event: TrailEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TrailEvent {
    Fired {
        name: String,
    },
    Placed {
        machine: MachineId,
        workspace: WorkspaceId,
    },
    PlaceFailed {
        reason: String,
    },
    Started {
        session: SessionId,
        limit_minutes: u32,
        on_limit: OnLimit,
    },
    FirstPrompt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        transcript: Option<String>,
    },
    Prompted,
    State {
        to: TrailState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        waiting_for: Option<String>,
    },
    OverLimit {
        action: OnLimit,
        limit_minutes: u32,
    },
    LimitDone {
        action: OnLimit,
    },
    StopFailed,
    Ended {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        code: Option<i32>,
    },
    Archived,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TrailState {
    Working,
    Idle,
    WaitingForYou,
    Stuck,
    Failed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwayPost {
    pub at: EpochMs,
    pub post: Posted,
    pub delivered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<EpochMs>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Posted {
    Digest {
        slot: EpochMs,
    },
    Item {
        item: String,
        raised_at: EpochMs,
    },
    #[serde(other)]
    Unknown,
}
