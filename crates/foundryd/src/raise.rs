use std::collections::BTreeSet;
use std::fmt;

use foundry_proto::factory::AccountRecord;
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
    CleanupFailed,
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
    AppLacksActions,
    GatewayRefusesKeys,
    StaticKeyInUse,
    RemovedMachineNotRevoked,
    ScheduledOverLimit,
    WebhookFailing,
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
        Kind::CleanupFailed => "Cleanup failed",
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
        Kind::AppLacksActions => "GitHub App cannot stop CI runs",
        Kind::GatewayRefusesKeys => "Gateway refuses session keys",
        Kind::StaticKeyInUse => "Sessions use the static gateway key",
        Kind::RemovedMachineNotRevoked => "Removed machine not revoked at the gateway",
        Kind::ScheduledOverLimit => "Scheduled session over its limit",
        Kind::WebhookFailing => "Webhook not delivering",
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
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub card: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    pub no_account: bool,
    #[serde(skip)]
    pub approved_at: Option<String>,
    #[serde(skip)]
    pub raised_at: Option<EpochMs>,
    #[serde(skip)]
    pub sentence: Option<String>,
}

pub fn item_id(kind: Kind, about: impl fmt::Display) -> String {
    format!("{kind}:{about}")
}

pub fn occurrence(id: &str, at: EpochMs) -> String {
    format!("{id}@{}", at.0)
}

impl Item {
    pub fn card(&self) -> &str {
        self.card.as_deref().unwrap_or(&self.id)
    }
}

pub struct Fleet {
    pub me: MachineId,
    pub accounts: Vec<AccountRecord>,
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
            id: item_id(kind, about),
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
            card: None,
            no_account: false,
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

    fn pending(&self) -> bool {
        false
    }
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
            accounts: Vec::new(),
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

#[cfg(test)]
mod app_lacks_actions {
    use super::*;

    #[test]
    fn its_title_says_the_app_cannot_stop_ci_runs() {
        assert_eq!(
            title(Kind::AppLacksActions),
            "GitHub App cannot stop CI runs"
        );
    }
}

#[cfg(test)]
mod notify_webhook {
    use super::*;

    const TITLES: [(Kind, &str); 22] = [
        (Kind::MachineOffline, "Machine offline"),
        (Kind::SessionStuck, "Session stuck"),
        (Kind::SessionWaiting, "Session waiting for you"),
        (Kind::SessionFailed, "Session failed"),
        (Kind::SetupFailed, "Setup failed"),
        (Kind::GatewayUnhealthy, "Gateway unhealthy"),
        (Kind::DiskLow, "Disk low"),
        (Kind::CleanupFailed, "Cleanup failed"),
        (Kind::PlacementWaiting, "Waiting for a machine"),
        (Kind::SettingOverwritten, "Setting overwritten"),
        (Kind::UpdateRefused, "Update rolled back"),
        (Kind::RunStuck, "Run stuck"),
        (Kind::RunNeedsInfo, "Run needs info"),
        (Kind::FactoryIdle, "Factory idle"),
        (Kind::ForeignClaim, "Claimed outside Foundry"),
        (Kind::GateInfra, "Gate could not run"),
        (Kind::ClaudeLoggedOut, "Claude Code logged out"),
        (Kind::KeyboardHeld, "Keyboard held"),
        (Kind::DirectorTokenMissing, "Director's token is missing"),
        (Kind::GatewayRefusesKeys, "Gateway refuses session keys"),
        (Kind::StaticKeyInUse, "Sessions use the static gateway key"),
        (
            Kind::RemovedMachineNotRevoked,
            "Removed machine not revoked at the gateway",
        ),
    ];

    fn fleet() -> Fleet {
        let me = MachineId::random();
        Fleet {
            me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: SharedSettings::default(),
            online: BTreeSet::from([me]),
        }
    }

    #[test]
    fn title_gives_each_kinds_words() {
        for (kind, words) in TITLES {
            assert_eq!(title(kind), words, "{kind}");
        }
    }

    #[test]
    fn an_item_has_no_raise_time_and_no_sentence_until_its_source_gives_them() {
        let fleet = fleet();
        for (kind, _) in TITLES {
            let plain = fleet.item(kind, "x", fleet.me, "what".into(), "todo".into());
            assert_eq!((plain.raised_at, plain.sentence), (None, None), "{kind}");
            let detailed =
                fleet.item_detailed(kind, "x", fleet.me, "t".into(), "d".into(), "todo".into());
            assert_eq!(
                (detailed.raised_at, detailed.sentence),
                (None, None),
                "{kind}"
            );
        }
    }

    #[test]
    fn an_items_json_is_the_same_with_and_without_them() {
        let fleet = fleet();
        let bare = fleet.item(Kind::RunStuck, "x", fleet.me, "what".into(), "todo".into());
        let mut given = bare.clone();
        given.raised_at = Some(EpochMs(4_000));
        given.sentence = Some("unique-sentence-mark".into());
        let json = serde_json::to_string(&given).unwrap();
        assert_eq!(json, serde_json::to_string(&bare).unwrap());
        assert!(!json.contains("raised_at"), "{json}");
        assert!(!json.contains("sentence"), "{json}");
    }
}
