use std::collections::BTreeSet;
use std::fmt;

use foundry_proto::ids::{MachineId, ProjectId, TerminalId};
use foundry_proto::record::AnyRecord;
use foundry_proto::settings::SharedSettings;
use foundry_proto::units::EpochMs;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "AttentionKind"))]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    MachineOffline,
    SessionStuck,
    SessionWaiting,
    SessionFailed,
    SetupFailed,
    GatewayUnhealthy,
    DiskLow,
    PlacementWaiting,
    SettingOverwritten,
    UpdateRefused,
    RunStuck,
    RunNeedsInfo,
    FactoryIdle,
    ForeignClaim,
    GateInfra,
    ClaudeLoggedOut,
    KeyboardHeld,
    DirectorTokenMissing,
    GatewayRefusesKeys,
    StaticKeyInUse,
    RemovedMachineNotRevoked,
    ScheduledOverLimit,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(name)) => f.write_str(&name),
            _ => Err(fmt::Error),
        }
    }
}

pub fn title(kind: Kind) -> &'static str {
    match kind {
        Kind::MachineOffline => "Machine offline",
        Kind::SessionStuck => "Session stuck",
        Kind::SessionWaiting => "Session waiting for you",
        Kind::SessionFailed => "Session failed",
        Kind::SetupFailed => "Setup failed",
        Kind::GatewayUnhealthy => "Gateway unhealthy",
        Kind::DiskLow => "Disk low",
        Kind::PlacementWaiting => "Waiting for a machine",
        Kind::SettingOverwritten => "Setting overwritten",
        Kind::UpdateRefused => "Update rolled back",
        Kind::RunStuck => "Run stuck",
        Kind::RunNeedsInfo => "Run needs info",
        Kind::FactoryIdle => "Factory idle",
        Kind::ForeignClaim => "Claimed outside Foundry",
        Kind::GateInfra => "Gate could not run",
        Kind::ClaudeLoggedOut => "Claude Code logged out",
        Kind::KeyboardHeld => "Keyboard held",
        Kind::DirectorTokenMissing => "Director's token is missing",
        Kind::GatewayRefusesKeys => "Gateway refuses session keys",
        Kind::StaticKeyInUse => "Sessions use the static gateway key",
        Kind::RemovedMachineNotRevoked => "Removed machine not revoked at the gateway",
        Kind::ScheduledOverLimit => "Scheduled session over its limit",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "AttentionItem"))]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub project: Option<ProjectId>,
    pub machine: MachineId,
    pub machine_name: String,
    pub what: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub detail: Option<String>,
    pub todo: String,
    pub terminal: Option<TerminalId>,
    pub issue_url: Option<String>,
    pub pr_url: Option<String>,
    pub retryable: bool,
    #[serde(skip)]
    pub approved_at: Option<String>,
    #[serde(skip)]
    pub raised_at: Option<EpochMs>,
    #[serde(skip)]
    pub sentence: Option<String>,
}

pub struct Fleet {
    pub me: MachineId,
    pub records: Vec<AnyRecord>,
    pub settings: SharedSettings,
    pub online: BTreeSet<MachineId>,
}

impl Fleet {
    pub fn name(&self, machine: MachineId) -> String {
        self.settings.machine_name(machine)
    }

    pub fn item(
        &self,
        kind: Kind,
        about: impl fmt::Display,
        machine: MachineId,
        what: String,
        todo: String,
    ) -> Item {
        Item {
            id: format!("{kind}:{about}"),
            kind,
            project: None,
            machine,
            machine_name: self.name(machine),
            title: Some(what.clone()),
            detail: None,
            what,
            todo,
            terminal: None,
            issue_url: None,
            pr_url: None,
            retryable: false,
            approved_at: None,
            raised_at: None,
            sentence: None,
        }
    }

    pub fn item_detailed(
        &self,
        kind: Kind,
        about: impl fmt::Display,
        machine: MachineId,
        title: String,
        detail: String,
        todo: String,
    ) -> Item {
        Item {
            what: format!("{title}: {detail}"),
            title: Some(title),
            detail: Some(detail),
            ..self.item(kind, about, machine, String::new(), todo)
        }
    }
}

pub trait Source: Send + Sync {
    fn items(&self, fleet: &Fleet) -> Vec<Item>;
}

#[cfg(test)]
mod limit {
    use foundry_proto::settings::AwayKind;

    use super::*;

    #[test]
    fn the_over_limit_kind_is_written_as_its_away_kind_is_and_has_its_title() {
        assert_eq!(
            serde_json::to_value(Kind::ScheduledOverLimit).unwrap(),
            serde_json::to_value(AwayKind::ScheduledOverLimit).unwrap()
        );
        assert_eq!(
            serde_json::to_value(Kind::ScheduledOverLimit).unwrap(),
            serde_json::json!("scheduled_over_limit")
        );
        assert_eq!(
            title(Kind::ScheduledOverLimit),
            "Scheduled session over its limit"
        );
        assert_eq!(
            title(Kind::DirectorTokenMissing),
            "Director's token is missing"
        );
    }

    #[test]
    fn an_item_keeps_its_raise_time_and_sentence_off_the_wire() {
        let fleet = Fleet {
            me: MachineId::random(),
            records: Vec::new(),
            settings: SharedSettings::default(),
            online: BTreeSet::new(),
        };
        let mut item = fleet.item(
            Kind::ScheduledOverLimit,
            "s",
            fleet.me,
            "what".into(),
            "todo".into(),
        );
        assert_eq!((item.raised_at, item.sentence.clone()), (None, None));
        item.raised_at = Some(EpochMs(5));
        item.sentence = Some("said".into());
        let json = serde_json::to_value(&item).unwrap();
        assert!(
            json.get("raised_at").is_none() && json.get("sentence").is_none(),
            "{json}"
        );
    }
}
