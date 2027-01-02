use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::factory::{
    AccountRecord, FactoryRecord, FactoryStatus, HostSession, MachineHeld, ManualWorkspace,
};
use crate::hex::Hex;
use crate::ids::{MachineId, TerminalId};
use crate::record::AnyRecord;
use crate::settings::{Edit, EditId, Outcome, SharedSettings};

pub const PROTOCOL: u16 = RULING_COUNCIL_SINCE;

pub const MIN_PROTOCOL: u16 = LESSONS_SINCE;

pub const EDITS_SINCE: u16 = 2;

pub const CALLS_SINCE: u16 = 3;

pub const ANSWERS_SINCE: u16 = 4;

pub const FACTORY_SINCE: u16 = 5;

pub const UPDATES_SINCE: u16 = 6;

pub const MACHINE_SETTINGS_SINCE: u16 = 7;

pub const HOSTS_SINCE: u16 = 8;

pub const SCHEDULES_SINCE: u16 = 9;

pub const REFUSED_FIELDS_SINCE: u16 = 10;

pub const LOGINS_SINCE: u16 = 8;

pub const HOST_GATES_SINCE: u16 = 11;

pub const SKILLS_SINCE: u16 = 12;

pub const LESSONS_SINCE: u16 = 13;

pub const HOST_SESSIONS_SINCE: u16 = 14;

pub const RELAY_TURNS_SINCE: u16 = 15;

pub const POOL_SINCE: u16 = 16;

pub const REFUSED_RUNS_SINCE: u16 = 17;

pub const REVIEW_SETUP_SINCE: u16 = 18;

pub const GATE_SESSION_SINCE: u16 = 19;

pub const CREATE_LOGIN_SINCE: u16 = 20;

pub const FACTORY_CONFIG_SINCE: u16 = 21;

pub const REVIEW_SESSION_SINCE: u16 = 22;

pub const SETTLE_SINCE: u16 = 23;

pub const ACCOUNTS_SINCE: u16 = 24;

pub const ARBITER_SINCE: u16 = 25;

pub const RE_ADDS_SINCE: u16 = 26;

pub const ISSUE_SEARCH_SINCE: u16 = 27;

pub const RULING_RESEND_SINCE: u16 = 28;

pub const OVERFLOW_SINCE: u16 = 29;

pub const DIRECTOR_SETTINGS_SINCE: u16 = 30;

pub const DIRECTOR_SINCE: u16 = 31;

pub const FORGET_SINCE: u16 = 32;

pub const SCHEDULE_CHANGES_SINCE: u16 = 33;
pub const LEARNINGS_SINCE: u16 = 34;
pub const EDITED_SEND_SINCE: u16 = 35;
pub const RULING_STOP_SINCE: u16 = 36;
pub const MACHINE_PAUSE_SINCE: u16 = 37;
pub const SCHEDULE_EFFORT_SINCE: u16 = 38;
pub const COUNCIL_SETTINGS_SINCE: u16 = 39;
pub const FACTORY_RUN_SINCE: u16 = 40;
pub const FACTORY_RESUME_SINCE: u16 = 41;
pub const AWAY_SINCE: u16 = 42;
pub const COUNCIL_REVIEW_SINCE: u16 = 43;
pub const COUNCIL_SETTLE_SINCE: u16 = 44;
pub const DIRECTOR_THREAD_SINCE: u16 = 45;
pub const RESUME_COMMENTS_SINCE: u16 = 46;
pub const STORAGE_SINCE: u16 = 47;
pub const SANDBOX_SINCE: u16 = 48;
pub const SCHEDULED_STARTS_SINCE: u16 = 49;
pub const DIRECTOR_SAVE_SINCE: u16 = 50;
pub const DIRECTOR_CALLS_SINCE: u16 = 51;
pub const PULL_READ_SINCE: u16 = 52;
pub const AGENT_PROVIDERS_SINCE: u16 = 53;
pub const COUNCIL_MERGE_SINCE: u16 = 54;
pub const SUITE_ELSEWHERE_SINCE: u16 = 55;
pub const RULING_UNSEEN_SINCE: u16 = 56;
pub const DIRECTOR_QUESTION_SINCE: u16 = 57;
pub const RELEASE_MANAGER_SINCE: u16 = 58;
pub const ALLOWED_MACHINES_SINCE: u16 = 59;
pub const QUEUE_RECORD_SINCE: u16 = 60;
pub const RUN_ANSWER_SINCE: u16 = 61;
pub const PIECES_SINCE: u16 = 62;
pub const NEWER_KINDS_SINCE: u16 = 63;
pub const MERGE_QUEUE_SINCE: u16 = 64;
pub const ANTIGRAVITY_SINCE: u16 = 65;
pub const DISMISSED_SINCE: u16 = 66;
pub const CODEX_SEATS_SINCE: u16 = 67;
pub const GROK_SINCE: u16 = 68;
pub const INSTALL_CLI_SINCE: u16 = 69;
pub const CODEX_BUILDS_SINCE: u16 = 70;
pub const INSTALL_GROK_SINCE: u16 = 71;
pub const MULTI_PROVIDER_SEATS_SINCE: u16 = 72;
pub const REVIEW_SETTLES_SINCE: u16 = 73;
pub const CODEX_SEATS_OPEN_SINCE: u16 = 74;
pub const CLI_UPDATE_SINCE: u16 = 75;
pub const GROK_SEATS_OPEN_SINCE: u16 = 76;
pub const RULING_UNNAMED_SINCE: u16 = 77;
pub const COUNCIL_REOPENS_SINCE: u16 = 78;
pub const COUNCIL_LIST_SINCE: u16 = 79;
pub const CODEX_BUILDS_OPEN_SINCE: u16 = 80;
pub const PROJECT_MODEL_SINCE: u16 = 81;
pub const PROJECT_DEFAULTS_SINCE: u16 = 82;
pub const FLEET_LIMITS_SINCE: u16 = 83;
pub const BUILDER_SINCE: u16 = 85;
pub const COUNCIL_MEMBERS_SINCE: u16 = 86;
pub const DIRECTOR_SIGHT_SINCE: u16 = 87;
pub const DIRECTOR_ACTS_SINCE: u16 = 88;
pub const ISSUE_KEYS_SINCE: u16 = 89;
pub const QUEUE_NOTE_SINCE: u16 = 90;
pub const DIRECTOR_COMMENTS_SINCE: u16 = 91;
pub const LOGIN_CASE_SINCE: u16 = 92;
pub const REVIEW_PERSONAS_SINCE: u16 = 93;
pub const DIRECTOR_RESPONSES_SINCE: u16 = 94;
pub const COUNCIL_GATE_SINCE: u16 = 95;
pub const PROJECT_LOGIN_SINCE: u16 = 96;
pub const DIRECTOR_MESSAGE_SINCE: u16 = 97;
pub const ANTIGRAVITY_ACCOUNTS_SINCE: u16 = 98;
pub const SCHEDULED_CREATE_SINCE: u16 = 99;
pub const CODEX_PLANS_SINCE: u16 = 100;
pub const COUNCIL_ASK_SINCE: u16 = 101;
pub const DETAILED_SESSIONS_SINCE: u16 = 102;
pub const BUILT_IN_REVIEW_SINCE: u16 = 103;
pub const RULING_COUNCIL_SINCE: u16 = 104;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewerKinds {
    pub done: u16,
    pub held: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum PeerMessageOf<R> {
    Hello {
        protocol: u16,
        machine: MachineId,
        versions: BTreeMap<MachineId, u64>,
        #[serde(default)]
        factory_versions: BTreeMap<MachineId, u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        newer_kinds: Option<NewerKinds>,
    },
    Records {
        protocol: u16,
        records: Vec<AnyRecord>,
    },
    Settings {
        protocol: u16,
        settings: Box<SharedSettings>,
    },
    Relay {
        protocol: u16,
        machine: MachineId,
        terminal: TerminalId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<TerminalSize>,
    },
    Edit {
        protocol: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<EditId>,
        edit: Edit,
    },
    Answer {
        protocol: u16,
        id: EditId,
        outcome: Outcome,
    },
    Call {
        protocol: u16,
        machine: MachineId,
        call: Call,
    },
    FactoryRecords {
        protocol: u16,
        records: Vec<R>,
    },
    Piece {
        protocol: u16,
        bytes: Hex,
        last: bool,
    },
}

pub type PeerMessage = PeerMessageOf<FactoryRecord>;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub path: String,
    pub content_type: Option<String>,
    pub body: Hex,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Call")
            .field("path", &self.path)
            .field("content_type", &self.content_type)
            .finish_non_exhaustive()
    }
}

impl<R> PeerMessageOf<R> {
    pub fn protocol(&self) -> u16 {
        match self {
            Self::Hello { protocol, .. }
            | Self::Records { protocol, .. }
            | Self::Settings { protocol, .. }
            | Self::Relay { protocol, .. }
            | Self::Edit { protocol, .. }
            | Self::Answer { protocol, .. }
            | Self::Call { protocol, .. }
            | Self::FactoryRecords { protocol, .. }
            | Self::Piece { protocol, .. } => *protocol,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Capabilities {
    #[serde(default)]
    pub machine_settings: bool,
    #[serde(default)]
    pub hosts: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub start_choices: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub council_settle: bool,
}

impl Capabilities {
    pub fn of(protocol: u16) -> Self {
        Self {
            machine_settings: true,
            hosts: true,
            start_choices: protocol >= ACCOUNTS_SINCE,
            council_settle: protocol >= COUNCIL_SETTLE_SINCE,
        }
    }
}

fn as_plain<S: serde::Serializer>(
    settings: &SharedSettings,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    settings.plain().serialize(serializer)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiMessage {
    State {
        protocol: u16,
        records: Vec<AnyRecord>,
        #[serde(serialize_with = "as_plain")]
        settings: SharedSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        online: Option<Vec<MachineId>>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(optional, as = "Option<BTreeMap<MachineId, MachineHeld>>")
        )]
        held: BTreeMap<MachineId, MachineHeld>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(optional, as = "Option<BTreeMap<MachineId, u16>>")
        )]
        protocols: BTreeMap<MachineId, u16>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(optional, as = "Option<BTreeMap<MachineId, MachineStatus>>")
        )]
        status: BTreeMap<MachineId, MachineStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        acting: Option<MachineId>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(optional, as = "Option<BTreeMap<MachineId, Capabilities>>")
        )]
        capabilities: BTreeMap<MachineId, Capabilities>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(optional, as = "Option<Vec<AccountRecord>>")
        )]
        accounts: Vec<AccountRecord>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
        hosts_withheld: bool,
    },
    Record {
        protocol: u16,
        record: AnyRecord,
    },
    Settings {
        protocol: u16,
        #[serde(serialize_with = "as_plain")]
        settings: SharedSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        acting: Option<MachineId>,
    },
    FactoryStatus {
        protocol: u16,
        status: FactoryStatus,
    },
    Held {
        protocol: u16,
        machine: MachineId,
        held: MachineHeld,
    },
    HostRecords {
        protocol: u16,
        sessions: Vec<HostSession>,
        workspaces: Vec<ManualWorkspace>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum MachineStatus {
    Online,
    Offline,
    Unknown,
}

impl MachineStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
            Self::Unknown => "unknown",
        }
    }
}

impl UiMessage {
    pub fn protocol(&self) -> u16 {
        match self {
            Self::State { protocol, .. }
            | Self::Record { protocol, .. }
            | Self::Settings { protocol, .. }
            | Self::FactoryStatus { protocol, .. }
            | Self::Held { protocol, .. }
            | Self::HostRecords { protocol, .. } => *protocol,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::tests::{records as factory_records, status};
    use crate::factory::{FactoryBody, FactoryRecord, GatewayKeys, GatewayUrlSource, MachineHeld};
    use crate::record::tests::{machine_sample, session, terminal, workspace};
    use crate::settings::tests::settings;
    use crate::settings::{EditId, Outcome, SettingKey, Stamp};
    use crate::{assert_round_trip, parse_error};

    fn records() -> Vec<AnyRecord> {
        vec![
            AnyRecord::Workspace(workspace()),
            AnyRecord::Terminal(terminal()),
            AnyRecord::Session(session()),
            AnyRecord::MachineSample(machine_sample()),
        ]
    }

    fn peer_messages() -> Vec<PeerMessage> {
        vec![
            PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: MachineId::random(),
                versions: [(MachineId::random(), 9), (MachineId::random(), 0)].into(),
                factory_versions: [(MachineId::random(), 3)].into(),
                newer_kinds: None,
            },
            PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: MachineId::random(),
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            },
            PeerMessage::FactoryRecords {
                protocol: PROTOCOL,
                records: factory_records(),
            },
            PeerMessage::Records {
                protocol: PROTOCOL,
                records: records(),
            },
            PeerMessage::Settings {
                protocol: PROTOCOL,
                settings: Box::new(settings()),
            },
            PeerMessage::Relay {
                protocol: PROTOCOL,
                machine: MachineId::random(),
                terminal: TerminalId::random(),
                size: Some(TerminalSize {
                    cols: 120,
                    rows: 40,
                }),
            },
            PeerMessage::Edit {
                protocol: PROTOCOL,
                id: Some(EditId::random()),
                edit: Edit::SetProject {
                    project: settings().projects[0].clone(),
                },
            },
            PeerMessage::Edit {
                protocol: PROTOCOL,
                id: None,
                edit: Edit::Dismiss {
                    setting: SettingKey::Priority,
                },
            },
            PeerMessage::Answer {
                protocol: PROTOCOL,
                id: EditId::random(),
                outcome: Outcome::Numbered {
                    stamp: Stamp {
                        seq: 9,
                        by: MachineId::random(),
                    },
                },
            },
            PeerMessage::Answer {
                protocol: PROTOCOL,
                id: EditId::random(),
                outcome: Outcome::Refused {
                    reason: "it could not be stored".into(),
                    conflict: false,
                    field: None,
                    runs: Vec::new(),
                },
            },
            PeerMessage::Answer {
                protocol: PROTOCOL,
                id: EditId::random(),
                outcome: Outcome::Refused {
                    reason: "the template is retired".into(),
                    conflict: true,
                    field: Some("template".into()),
                    runs: Vec::new(),
                },
            },
            PeerMessage::Call {
                protocol: PROTOCOL,
                machine: MachineId::random(),
                call: Call {
                    path: "/api/workspaces".into(),
                    content_type: Some("application/json".into()),
                    body: Hex::of(b"{}"),
                },
            },
        ]
    }

    #[test]
    fn calls_are_carried_from_the_protocol_after_edits() {
        assert_eq!(CALLS_SINCE, EDITS_SINCE + 1);
        const { assert!(EDITS_SINCE <= MIN_PROTOCOL && MIN_PROTOCOL <= PROTOCOL) };
    }

    #[test]
    fn answers_are_carried_from_the_protocol_after_calls() {
        assert_eq!(ANSWERS_SINCE, CALLS_SINCE + 1);
    }

    #[test]
    fn factory_records_are_carried_from_protocol_5_and_this_build_speaks_the_newest_protocol() {
        assert_eq!(FACTORY_SINCE, ANSWERS_SINCE + 1);
        assert_eq!(FACTORY_SINCE, 5);
        const { assert!(PROTOCOL >= RELAY_TURNS_SINCE) };
    }

    #[test]
    fn update_calls_are_carried_from_protocol_6_the_protocol_after_factory_records() {
        assert_eq!(UPDATES_SINCE, FACTORY_SINCE + 1);
        assert_eq!(UPDATES_SINCE, 6);
    }

    #[test]
    fn machine_settings_calls_are_carried_from_protocol_7_the_protocol_after_updates() {
        assert_eq!(MACHINE_SETTINGS_SINCE, UPDATES_SINCE + 1);
        assert_eq!(MACHINE_SETTINGS_SINCE, 7);
    }

    #[test]
    fn hosts_are_carried_from_protocol_8_the_protocol_after_machine_settings() {
        assert_eq!(HOSTS_SINCE, MACHINE_SETTINGS_SINCE + 1);
        assert_eq!(HOSTS_SINCE, 8);
    }

    #[test]
    fn schedules_are_carried_from_protocol_9_the_protocol_after_hosts() {
        assert_eq!(SCHEDULES_SINCE, HOSTS_SINCE + 1);
        assert_eq!(SCHEDULES_SINCE, 9);
    }

    #[test]
    fn refused_fields_are_carried_from_protocol_10_the_protocol_after_schedules() {
        assert_eq!(REFUSED_FIELDS_SINCE, SCHEDULES_SINCE + 1);
        assert_eq!(REFUSED_FIELDS_SINCE, 10);
    }

    #[test]
    fn host_gates_are_known_from_protocol_11_the_protocol_after_refused_fields() {
        assert_eq!(HOST_GATES_SINCE, REFUSED_FIELDS_SINCE + 1);
        assert_eq!(HOST_GATES_SINCE, 11);
    }

    #[test]
    fn skills_are_carried_from_protocol_12_the_protocol_after_host_gates() {
        assert_eq!(SKILLS_SINCE, HOST_GATES_SINCE + 1);
        assert_eq!(SKILLS_SINCE, 12);
    }

    mod lesson_setting {
        use super::*;

        #[test]
        fn lessons_are_carried_from_protocol_13_the_protocol_after_skills() {
            assert_eq!(LESSONS_SINCE, SKILLS_SINCE + 1);
            assert_eq!(LESSONS_SINCE, 13);
        }
    }

    mod host_sessions {
        use super::*;
        use crate::factory::tests::host_sessions::{host_session, manual_workspace};

        fn host_records() -> UiMessage {
            let (mine, theirs) = (MachineId::random(), MachineId::random());
            UiMessage::HostRecords {
                protocol: PROTOCOL,
                sessions: vec![host_session(mine), host_session(theirs)],
                workspaces: vec![manual_workspace(mine)],
            }
        }

        #[test]
        fn host_sessions_come_with_the_protocol_after_lessons_and_this_build_speaks_it() {
            assert_eq!(HOST_SESSIONS_SINCE, LESSONS_SINCE + 1);
            const { assert!(PROTOCOL >= HOST_SESSIONS_SINCE) };
        }

        #[test]
        fn host_records_are_written_under_their_name_with_their_sessions_and_workspaces() {
            let message = host_records();
            assert_round_trip(&message);
            assert_eq!(message.protocol(), PROTOCOL);
            let json = serde_json::to_value(&message).unwrap();
            assert_eq!(json["type"], "host_records", "{json}");
            assert_eq!(json["protocol"], PROTOCOL);
            assert_eq!(json["sessions"].as_array().unwrap().len(), 2, "{json}");
            assert_eq!(json["sessions"][0]["generation"], 3, "{json}");
            assert_eq!(json["workspaces"][0]["name"], "foundry-manual-ab12");
            let empty = UiMessage::HostRecords {
                protocol: HOST_SESSIONS_SINCE,
                sessions: vec![],
                workspaces: vec![],
            };
            assert_round_trip(&empty);
            assert_eq!(empty.protocol(), HOST_SESSIONS_SINCE);
        }
    }

    mod relay_turns {
        use super::*;

        #[test]
        fn relay_turns_come_with_the_protocol_after_host_sessions_and_this_build_speaks_it() {
            assert_eq!(RELAY_TURNS_SINCE, HOST_SESSIONS_SINCE + 1);
            const { assert!(PROTOCOL >= RELAY_TURNS_SINCE) };
        }
    }

    mod pool_setting {
        use super::*;

        #[test]
        fn the_pool_setting_comes_with_the_protocol_after_relay_turns() {
            assert_eq!(POOL_SINCE, RELAY_TURNS_SINCE + 1);
            const { assert!(PROTOCOL >= POOL_SINCE) };
        }
    }

    #[test]
    fn refused_runs_are_carried_from_the_protocol_after_the_pool_and_this_build_speaks_it() {
        assert_eq!(REFUSED_RUNS_SINCE, POOL_SINCE + 1);
        const { assert!(PROTOCOL >= REFUSED_RUNS_SINCE) };
    }

    #[test]
    fn the_review_setup_comes_with_the_protocol_after_refused_runs_and_this_build_speaks_it() {
        assert_eq!(REVIEW_SETUP_SINCE, REFUSED_RUNS_SINCE + 1);
        const { assert!(PROTOCOL >= REVIEW_SETUP_SINCE) };
    }

    mod gate_session {
        use super::super::*;

        #[test]
        fn the_gate_session_comes_with_the_protocol_after_the_review_setup_and_this_build_speaks_it()
         {
            assert_eq!(GATE_SESSION_SINCE, REVIEW_SETUP_SINCE + 1);
            const { assert!(PROTOCOL >= GATE_SESSION_SINCE) };
        }
    }

    mod create_login {
        use super::super::*;

        #[test]
        fn a_create_carries_its_login_from_the_protocol_after_the_gate_session_and_this_build_speaks_it()
         {
            assert_eq!(CREATE_LOGIN_SINCE, GATE_SESSION_SINCE + 1);
            const { assert!(PROTOCOL >= CREATE_LOGIN_SINCE) };
        }
    }

    mod factory_config {
        use super::super::*;

        #[test]
        fn a_carried_factory_config_call_needs_the_protocol_after_the_create_login_and_this_build_speaks_it()
         {
            assert_eq!(FACTORY_CONFIG_SINCE, CREATE_LOGIN_SINCE + 1);
            const { assert!(PROTOCOL >= FACTORY_CONFIG_SINCE) };
        }
    }

    mod review_session {
        use super::super::*;

        #[test]
        fn a_review_session_in_the_gate_workspace_needs_the_protocol_after_the_factory_config_and_this_build_speaks_it()
         {
            assert_eq!(REVIEW_SESSION_SINCE, FACTORY_CONFIG_SINCE + 1);
            const { assert!(PROTOCOL >= REVIEW_SESSION_SINCE) };
        }
    }

    mod settle {
        use super::super::*;

        #[test]
        fn a_carried_unsettle_call_needs_the_protocol_after_the_review_session_and_this_build_speaks_it()
         {
            assert_eq!(SETTLE_SINCE, REVIEW_SESSION_SINCE + 1);
            const { assert!(PROTOCOL >= SETTLE_SINCE) };
        }
    }

    mod hosts_withheld {
        use super::super::*;

        fn state(hosts_withheld: bool) -> UiMessage {
            UiMessage::State {
                protocol: PROTOCOL,
                records: Vec::new(),
                settings: SharedSettings::default(),
                online: None,
                held: BTreeMap::new(),
                protocols: BTreeMap::new(),
                status: BTreeMap::new(),
                acting: None,
                capabilities: BTreeMap::new(),
                accounts: Vec::new(),
                hosts_withheld,
            }
        }

        #[test]
        fn a_state_says_when_relay_records_are_withheld_and_leaves_the_key_out_when_they_are_not() {
            let json = serde_json::to_value(state(true)).unwrap();
            assert_eq!(json["hosts_withheld"], true, "{json}");
            let read: UiMessage = serde_json::from_value(json).unwrap();
            assert_eq!(read, state(true));
            let json = serde_json::to_value(state(false)).unwrap();
            assert!(json.get("hosts_withheld").is_none(), "{json}");
            let read: UiMessage = serde_json::from_value(json).unwrap();
            assert_eq!(read, state(false));
        }
    }

    mod accounts {
        use super::super::*;
        use crate::factory::AccountRecord;

        #[test]
        fn an_account_record_needs_the_protocol_after_settle_and_this_build_speaks_it() {
            assert_eq!(ACCOUNTS_SINCE, SETTLE_SINCE + 1);
            const { assert!(PROTOCOL >= ACCOUNTS_SINCE) };
        }

        fn state(accounts: Vec<AccountRecord>) -> UiMessage {
            UiMessage::State {
                protocol: PROTOCOL,
                records: vec![],
                settings: SharedSettings::default(),
                online: None,
                held: BTreeMap::new(),
                protocols: BTreeMap::new(),
                status: BTreeMap::new(),
                acting: None,
                capabilities: BTreeMap::new(),
                accounts,
                hosts_withheld: false,
            }
        }

        #[test]
        fn a_state_carries_every_machines_accounts_and_leaves_the_key_out_when_there_are_none() {
            let list = vec![
                crate::factory::tests::accounts::account(MachineId::random()),
                crate::factory::tests::accounts::account(MachineId::random()),
            ];
            let with = state(list.clone());
            let json = serde_json::to_value(&with).unwrap();
            assert_eq!(json["accounts"].as_array().unwrap().len(), 2, "{json}");
            assert_eq!(serde_json::from_value::<UiMessage>(json).unwrap(), with);

            let json = serde_json::to_value(state(vec![])).unwrap();
            assert!(json.get("accounts").is_none(), "{json}");
        }

        #[test]
        fn a_state_written_before_accounts_parses_with_an_empty_list() {
            let mut json = serde_json::to_value(state(vec![])).unwrap();
            json.as_object_mut().unwrap().remove("accounts");
            let UiMessage::State { accounts, .. } = serde_json::from_value(json).unwrap() else {
                panic!("not a state");
            };
            assert!(accounts.is_empty());
        }
    }

    mod arbiter {
        use super::super::*;

        #[test]
        fn an_arbiter_session_needs_the_protocol_after_accounts_and_this_build_speaks_it() {
            assert_eq!(ARBITER_SINCE, ACCOUNTS_SINCE + 1);
            const { assert!(PROTOCOL >= ARBITER_SINCE) };
        }
    }

    mod re_adds {
        use super::super::*;

        #[test]
        fn a_conditional_re_removal_needs_the_protocol_after_the_arbiter_and_this_build_speaks_it()
        {
            assert_eq!(RE_ADDS_SINCE, ARBITER_SINCE + 1);
            const { assert!(PROTOCOL >= RE_ADDS_SINCE) };
        }
    }

    mod issue_search {
        use super::super::*;

        #[test]
        fn an_issue_search_needs_the_protocol_after_re_adds_and_this_build_speaks_it() {
            assert_eq!(ISSUE_SEARCH_SINCE, RE_ADDS_SINCE + 1);
            const { assert!(PROTOCOL >= ISSUE_SEARCH_SINCE) };
        }
    }

    mod ruling_resend {
        use super::super::*;

        #[test]
        fn an_arbiter_start_sent_again_needs_the_protocol_after_issue_search_and_this_build_speaks_it()
         {
            assert_eq!(RULING_RESEND_SINCE, ISSUE_SEARCH_SINCE + 1);
            const { assert!(PROTOCOL >= RULING_RESEND_SINCE) };
        }
    }

    mod overflow {
        use super::super::*;

        #[test]
        fn a_build_that_overflows_to_vims_needs_the_protocol_after_ruling_resend_and_this_build_speaks_it()
         {
            assert_eq!(OVERFLOW_SINCE, RULING_RESEND_SINCE + 1);
            const { assert!(PROTOCOL >= OVERFLOW_SINCE) };
        }
    }

    mod director {
        use super::super::*;

        #[test]
        fn the_director_settings_need_the_protocol_after_overflow_and_this_build_speaks_it() {
            assert_eq!(DIRECTOR_SETTINGS_SINCE, OVERFLOW_SINCE + 1);
            const { assert!(PROTOCOL >= DIRECTOR_SETTINGS_SINCE) };
        }
    }

    mod director_records {
        use super::super::*;

        #[test]
        fn the_director_record_needs_the_protocol_after_the_director_settings_and_this_build_speaks_it()
         {
            assert_eq!(DIRECTOR_SINCE, DIRECTOR_SETTINGS_SINCE + 1);
            const { assert!(PROTOCOL >= DIRECTOR_SINCE) };
        }
    }

    mod forget {
        use super::super::*;

        #[test]
        fn forgetting_a_settled_session_needs_the_protocol_after_director_and_this_build_speaks_it()
        {
            assert_eq!(FORGET_SINCE, DIRECTOR_SINCE + 1);
            const { assert!(PROTOCOL >= FORGET_SINCE) };
        }
    }

    mod schedule_changes {
        use super::super::*;

        #[test]
        fn changing_a_schedule_needs_the_protocol_after_forget_and_this_build_speaks_it() {
            assert_eq!(SCHEDULE_CHANGES_SINCE, FORGET_SINCE + 1);
        }
    }

    mod ruling_stop {
        use super::super::*;

        #[test]
        fn a_ruling_stop_needs_the_protocol_after_edited_send_and_this_build_speaks_it() {
            assert_eq!(RULING_STOP_SINCE, EDITED_SEND_SINCE + 1);
            const { assert!(PROTOCOL >= RULING_STOP_SINCE) };
        }
    }

    mod machine_pause {
        use super::super::*;

        #[test]
        fn a_machine_pause_needs_the_protocol_after_ruling_stop_and_this_build_speaks_it() {
            assert_eq!(MACHINE_PAUSE_SINCE, RULING_STOP_SINCE + 1);
            const { assert!(PROTOCOL >= MACHINE_PAUSE_SINCE) };
        }

        #[test]
        fn a_settings_message_holding_a_pause_reads_back_with_it() {
            use crate::settings::SharedSettings;
            let machine = crate::ids::MachineId::random();
            let mut settings = SharedSettings::default();
            settings.paused.insert(machine);
            let message = PeerMessage::Settings {
                protocol: PROTOCOL,
                settings: Box::new(settings.clone()),
            };
            let json = serde_json::to_string(&message).unwrap();
            let read = serde_json::from_str::<PeerMessage>(&json).unwrap();
            let PeerMessage::Settings { settings: read, .. } = read else {
                panic!("not a settings message: {read:?}");
            };
            assert_eq!(read.paused, settings.paused);
            let written = serde_json::to_value(&message).unwrap();
            assert_eq!(
                written["settings"]["paused"],
                serde_json::json!([machine.to_string()]),
                "{written}"
            );
        }
    }

    mod schedule_effort {
        use super::super::*;

        #[test]
        fn a_schedule_effort_needs_the_protocol_after_machine_pause_and_this_build_speaks_it() {
            assert_eq!(SCHEDULE_EFFORT_SINCE, MACHINE_PAUSE_SINCE + 1);
            const { assert!(PROTOCOL >= SCHEDULE_EFFORT_SINCE) };
        }
    }

    mod council {
        use super::super::*;

        #[test]
        fn the_council_settings_need_the_protocol_after_schedule_effort_and_this_build_speaks_it() {
            assert_eq!(COUNCIL_SETTINGS_SINCE, SCHEDULE_EFFORT_SINCE + 1);
            const { assert!(PROTOCOL >= COUNCIL_SETTINGS_SINCE) };
        }
    }

    mod factory_build_session {
        use super::super::*;

        #[test]
        fn a_start_naming_its_run_needs_the_protocol_after_council_settings_and_this_build_speaks_it()
         {
            assert_eq!(FACTORY_RUN_SINCE, COUNCIL_SETTINGS_SINCE + 1);
            const { assert!(PROTOCOL >= FACTORY_RUN_SINCE) };
        }
    }

    mod director_thread {
        use super::super::*;

        #[test]
        fn the_director_thread_needs_the_protocol_after_a_council_settle_and_this_build_carries_it()
        {
            assert_eq!(DIRECTOR_THREAD_SINCE, COUNCIL_SETTLE_SINCE + 1);
            const { assert!(PROTOCOL >= DIRECTOR_THREAD_SINCE) };
        }
    }

    mod factory_resume {
        use super::super::*;

        #[test]
        fn a_resume_of_a_stuck_run_needs_the_protocol_after_factory_run_and_this_build_carries_it()
        {
            assert_eq!(FACTORY_RESUME_SINCE, FACTORY_RUN_SINCE + 1);
            const { assert!(PROTOCOL >= FACTORY_RESUME_SINCE) };
        }
    }

    mod away {
        use super::super::*;

        #[test]
        fn the_away_settings_need_the_protocol_after_factory_resume_and_this_build_carries_them() {
            assert_eq!(AWAY_SINCE, FACTORY_RESUME_SINCE + 1);
            const { assert!(PROTOCOL >= AWAY_SINCE) };
        }
    }

    mod council_review {
        use super::super::*;

        #[test]
        fn a_council_review_needs_the_protocol_after_the_away_settings_and_this_build_carries_it() {
            assert_eq!(COUNCIL_REVIEW_SINCE, AWAY_SINCE + 1);
            const { assert!(PROTOCOL >= COUNCIL_REVIEW_SINCE) };
        }
    }

    mod session_sandbox {
        use super::super::*;

        #[test]
        fn a_factory_session_needs_the_protocol_after_the_storage_calls_and_this_build_speaks_it() {
            assert_eq!(SANDBOX_SINCE, STORAGE_SINCE + 1);
            const { assert!(PROTOCOL >= SANDBOX_SINCE) };
        }
    }

    mod scheduled_starts {
        use super::super::*;

        #[test]
        fn a_scheduled_start_needs_the_protocol_after_the_sandbox() {
            assert_eq!(SCHEDULED_STARTS_SINCE, SANDBOX_SINCE + 1);
            const { assert!(PROTOCOL >= SCHEDULED_STARTS_SINCE) };
        }
    }

    mod director_save {
        use super::super::*;

        #[test]
        fn a_proposal_save_needs_the_protocol_after_scheduled_starts() {
            assert_eq!(DIRECTOR_SAVE_SINCE, SCHEDULED_STARTS_SINCE + 1);
            const { assert!(PROTOCOL >= DIRECTOR_SAVE_SINCE) };
        }
    }

    mod director_calls {
        use super::super::*;

        #[test]
        fn the_director_thread_calls_need_the_protocol_after_a_proposal_save_and_this_build_speaks_it()
         {
            assert_eq!(DIRECTOR_CALLS_SINCE, DIRECTOR_SAVE_SINCE + 1);
            const { assert!(PROTOCOL >= DIRECTOR_CALLS_SINCE) };
        }
    }

    mod pull_read {
        use super::super::*;

        #[test]
        fn a_read_of_a_ready_runs_pull_request_needs_the_protocol_after_the_director_calls_and_this_build_speaks_it()
         {
            assert_eq!(PULL_READ_SINCE, DIRECTOR_CALLS_SINCE + 1);
            const { assert!(PROTOCOL >= PULL_READ_SINCE) };
        }
    }

    mod council_merge {
        use super::super::*;

        #[test]
        fn the_council_merge_needs_the_protocol_after_agent_providers_and_this_build_speaks_it() {
            assert_eq!(COUNCIL_MERGE_SINCE, AGENT_PROVIDERS_SINCE + 1);
            const { assert!(PROTOCOL >= COUNCIL_MERGE_SINCE) };
        }
    }

    mod settle_from_foundry {
        use super::super::*;

        #[test]
        fn a_council_settle_needs_the_protocol_after_the_council_review_and_this_build_carries_it()
        {
            assert_eq!(COUNCIL_SETTLE_SINCE, COUNCIL_REVIEW_SINCE + 1);
            const { assert!(PROTOCOL >= COUNCIL_SETTLE_SINCE) };
        }

        #[test]
        fn a_machine_takes_a_council_settle_from_the_council_settle_protocol() {
            assert!(!Capabilities::of(COUNCIL_SETTLE_SINCE - 1).council_settle);
            assert!(Capabilities::of(COUNCIL_SETTLE_SINCE).council_settle);
        }

        #[test]
        fn council_settle_is_sent_only_when_taken_and_parses_when_absent() {
            let older = serde_json::to_value(Capabilities::of(COUNCIL_SETTLE_SINCE - 1)).unwrap();
            assert!(older.get("council_settle").is_none(), "{older}");
            let newer = serde_json::to_value(Capabilities::of(COUNCIL_SETTLE_SINCE)).unwrap();
            assert_eq!(newer["council_settle"], serde_json::json!(true), "{newer}");
            let parsed: Capabilities = serde_json::from_value(older).unwrap();
            assert!(!parsed.council_settle);
        }
    }

    mod storage {
        use super::super::*;

        #[test]
        fn a_storage_read_needs_the_protocol_after_the_resume_comments_and_this_build_speaks_it() {
            assert_eq!(STORAGE_SINCE, RESUME_COMMENTS_SINCE + 1);
            const { assert!(PROTOCOL >= STORAGE_SINCE) };
        }
    }

    mod resume_comments {
        use super::super::*;

        #[test]
        fn a_resume_asked_by_a_comment_needs_the_protocol_after_the_director_thread_and_this_build_carries_it()
         {
            assert_eq!(RESUME_COMMENTS_SINCE, DIRECTOR_THREAD_SINCE + 1);
            const { assert!(PROTOCOL >= RESUME_COMMENTS_SINCE) };
        }
    }

    mod director_learnings {
        use super::super::*;

        #[test]
        fn learnings_need_the_protocol_after_schedule_changes_and_this_build_speaks_it() {
            assert_eq!(LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE + 1);
            const { assert!(PROTOCOL >= LEARNINGS_SINCE) };
        }

        #[test]
        fn a_settings_message_holding_learnings_reads_back_with_its_numbers() {
            use crate::settings::{Learning, SharedSettings};
            let project = crate::ids::ProjectId::random();
            let mut settings = SharedSettings::default();
            let learnings = settings.learnings.entry(project).or_default();
            for (number, text) in [(1, "Read the whole thread."), (12, "Name the file.")] {
                learnings.insert(number, Learning { text: text.into() });
            }
            let message = PeerMessage::Settings {
                protocol: PROTOCOL,
                settings: Box::new(settings.clone()),
            };
            let json = serde_json::to_string(&message).unwrap();
            let read = serde_json::from_str::<PeerMessage>(&json).unwrap();
            let PeerMessage::Settings { settings: read, .. } = read else {
                panic!("not a settings message: {read:?}");
            };
            assert_eq!(read.learnings, settings.learnings);
            let written = serde_json::to_value(&message).unwrap();
            assert_eq!(
                written["settings"]["learnings"][project.to_string()]["12"]["text"],
                "Name the file.",
                "{written}"
            );
        }
    }

    mod edited_send {
        use super::super::*;

        #[test]
        fn an_edited_send_needs_the_protocol_after_learnings_and_this_build_speaks_it() {
            assert_eq!(EDITED_SEND_SINCE, LEARNINGS_SINCE + 1);
            const { assert!(PROTOCOL >= EDITED_SEND_SINCE) };
        }
    }

    mod start_choices {
        use super::super::*;

        #[test]
        fn a_machine_takes_a_chosen_account_or_effort_from_the_accounts_protocol() {
            assert!(!Capabilities::of(ACCOUNTS_SINCE - 1).start_choices);
            assert!(Capabilities::of(ACCOUNTS_SINCE).start_choices);
            assert!(Capabilities::of(PROTOCOL).start_choices);
        }

        #[test]
        fn start_choices_is_sent_only_when_taken_and_parses_when_absent() {
            let older = serde_json::to_value(Capabilities::of(ACCOUNTS_SINCE - 1)).unwrap();
            assert!(older.get("start_choices").is_none(), "{older}");
            let newer = serde_json::to_value(Capabilities::of(ACCOUNTS_SINCE)).unwrap();
            assert_eq!(newer["start_choices"], serde_json::json!(true), "{newer}");
            let parsed: Capabilities = serde_json::from_value(
                serde_json::json!({"machine_settings": true, "hosts": true}),
            )
            .unwrap();
            assert!(!parsed.start_choices);
        }
    }

    #[test]
    fn a_calls_debug_leaves_out_its_body() {
        let call = Call {
            path: "/api/machines/x/secrets".into(),
            content_type: None,
            body: Hex::of(b"secret"),
        };
        let shown = format!("{call:?}");
        assert!(!shown.contains("736563726574"), "{shown}");
        assert!(shown.contains("/api/machines/x/secrets"), "{shown}");
    }

    #[test]
    fn a_hello_from_before_protocol_5_reads_with_no_factory_versions() {
        let machine = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let id = MachineId(machine.parse().unwrap());
        let hello: PeerMessage = serde_json::from_str(&format!(
            r#"{{"type":"hello","protocol":4,"machine":"{machine}","versions":{{"{machine}":4}}}}"#
        ))
        .unwrap();
        assert_eq!(
            hello,
            PeerMessage::Hello {
                protocol: 4,
                machine: id,
                versions: [(id, 4)].into(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            }
        );
    }

    #[test]
    fn a_hello_carries_its_factory_versions_apart_from_its_record_versions() {
        let me = MachineId::random();
        let hello = PeerMessage::Hello {
            protocol: PROTOCOL,
            machine: me,
            versions: [(me, 9)].into(),
            factory_versions: [(me, 2)].into(),
            newer_kinds: None,
        };
        let json = serde_json::to_value(&hello).unwrap();
        assert_eq!(json["versions"][me.to_string()], 9, "{json}");
        assert_eq!(json["factory_versions"][me.to_string()], 2, "{json}");
    }

    #[test]
    fn factory_messages_are_written_under_their_names() {
        let records = PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: factory_records(),
        };
        let json = serde_json::to_value(&records).unwrap();
        assert_eq!(json["type"], "factory_records", "{json}");
        assert_eq!(json["records"][0]["kind"], "run_event", "{json}");
        let status = UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: status(),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["type"], "factory_status", "{json}");
        assert_eq!(json["status"]["pass"], 41, "{json}");
    }

    #[test]
    fn an_edit_without_an_id_is_written_as_the_older_protocols_wrote_it() {
        let edit = PeerMessage::Edit {
            protocol: MIN_PROTOCOL,
            id: None,
            edit: Edit::Dismiss {
                setting: SettingKey::Priority,
            },
        };
        let json = serde_json::to_value(&edit).unwrap();
        assert!(json.get("id").is_none(), "{json}");
    }

    fn ui_messages() -> Vec<UiMessage> {
        vec![
            UiMessage::State {
                protocol: PROTOCOL,
                records: records(),
                settings: settings(),
                online: Some(vec![MachineId::random(), MachineId::random()]),
                held: BTreeMap::new(),
                protocols: BTreeMap::new(),
                status: BTreeMap::new(),
                acting: None,
                capabilities: BTreeMap::new(),
                accounts: Vec::new(),
                hosts_withheld: false,
            },
            UiMessage::State {
                protocol: PROTOCOL,
                records: records(),
                settings: settings(),
                online: None,
                held: BTreeMap::new(),
                protocols: BTreeMap::new(),
                status: BTreeMap::new(),
                acting: None,
                capabilities: BTreeMap::new(),
                accounts: Vec::new(),
                hosts_withheld: false,
            },
            UiMessage::Record {
                protocol: PROTOCOL,
                record: AnyRecord::Session(session()),
            },
            UiMessage::Settings {
                protocol: PROTOCOL,
                settings: settings(),
                acting: None,
            },
            UiMessage::FactoryStatus {
                protocol: PROTOCOL,
                status: status(),
            },
            UiMessage::Held {
                protocol: PROTOCOL,
                machine: MachineId::random(),
                held: crate::factory::tests::held(),
            },
            UiMessage::HostRecords {
                protocol: PROTOCOL,
                sessions: vec![crate::factory::tests::host_sessions::host_session(
                    MachineId::random(),
                )],
                workspaces: vec![crate::factory::tests::host_sessions::manual_workspace(
                    MachineId::random(),
                )],
            },
        ]
    }

    #[test]
    fn every_peer_message_round_trips() {
        for message in peer_messages() {
            assert_round_trip(&message);
        }
    }

    #[test]
    fn every_ui_message_round_trips() {
        for message in ui_messages() {
            assert_round_trip(&message);
        }
    }

    #[test]
    fn a_state_carries_the_online_set_and_parses_without_one() {
        let me = MachineId::random();
        let state = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: Some(vec![me]),
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            status: BTreeMap::new(),
            acting: None,
            capabilities: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["online"], serde_json::json!([me]), "{json}");

        let mut without = json.clone();
        without.as_object_mut().unwrap().remove("online");
        assert_eq!(
            serde_json::from_value::<UiMessage>(without).unwrap(),
            UiMessage::State {
                protocol: PROTOCOL,
                records: vec![],
                settings: SharedSettings::default(),
                online: None,
                held: BTreeMap::new(),
                protocols: BTreeMap::new(),
                status: BTreeMap::new(),
                acting: None,
                capabilities: BTreeMap::new(),
                accounts: Vec::new(),
                hosts_withheld: false,
            }
        );

        let none = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: None,
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            status: BTreeMap::new(),
            acting: None,
            capabilities: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
        };
        let json = serde_json::to_value(&none).unwrap();
        assert!(json.get("online").is_none(), "{json}");
    }

    #[test]
    fn a_state_carries_held_and_protocols_and_parses_without_them() {
        let (a, b) = (MachineId::random(), MachineId::random());
        let state = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: None,
            held: [(a, MachineHeld::default())].into(),
            protocols: [(a, PROTOCOL), (b, MIN_PROTOCOL)].into(),
            status: BTreeMap::new(),
            acting: None,
            capabilities: [
                (a, Capabilities::of(PROTOCOL)),
                (b, Capabilities::of(MIN_PROTOCOL)),
            ]
            .into(),
            accounts: Vec::new(),
            hosts_withheld: false,
        };
        assert_round_trip(&state);
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["protocols"][b.to_string()], MIN_PROTOCOL, "{json}");
        assert!(json["held"][a.to_string()].is_object(), "{json}");

        let mut without = json.clone();
        without.as_object_mut().unwrap().remove("held");
        without.as_object_mut().unwrap().remove("protocols");
        let UiMessage::State {
            held, protocols, ..
        } = serde_json::from_value(without).unwrap()
        else {
            panic!("not a state");
        };
        assert!(held.is_empty() && protocols.is_empty());

        let empty = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: None,
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            status: BTreeMap::new(),
            acting: None,
            capabilities: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
        };
        let json = serde_json::to_value(&empty).unwrap();
        assert!(json.get("held").is_none() && json.get("protocols").is_none());
    }

    #[test]
    fn what_a_protocol_lets_a_machine_take_is_read_from_the_protocol_it_speaks() {
        let both = |machine_settings, hosts| Capabilities {
            machine_settings,
            hosts,
            start_choices: false,
            council_settle: false,
        };
        assert_eq!(Capabilities::of(MIN_PROTOCOL), both(true, true));
        assert_eq!(
            Capabilities::of(PROTOCOL),
            Capabilities {
                start_choices: true,
                council_settle: true,
                ..both(true, true)
            }
        );
        assert_eq!(Capabilities::default(), both(false, false));
    }

    #[test]
    fn a_state_carries_capabilities_and_parses_without_them() {
        let (a, b) = (MachineId::random(), MachineId::random());
        let state = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: None,
            held: BTreeMap::new(),
            protocols: [(a, MIN_PROTOCOL), (b, MIN_PROTOCOL)].into(),
            capabilities: [
                (
                    a,
                    Capabilities {
                        hosts: false,
                        ..Capabilities::of(MIN_PROTOCOL)
                    },
                ),
                (b, Capabilities::default()),
            ]
            .into(),
            status: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
            acting: None,
        };
        assert_round_trip(&state);
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(
            json["capabilities"][a.to_string()],
            serde_json::json!({"machine_settings": true, "hosts": false}),
            "{json}"
        );

        let mut without = json.clone();
        without.as_object_mut().unwrap().remove("capabilities");
        let UiMessage::State { capabilities, .. } = serde_json::from_value(without).unwrap() else {
            panic!("not a state");
        };
        assert!(capabilities.is_empty());

        let empty = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: None,
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
            status: BTreeMap::new(),
            acting: None,
        };
        let json = serde_json::to_value(&empty).unwrap();
        assert!(json.get("capabilities").is_none(), "{json}");
    }

    #[test]
    fn a_state_and_a_settings_frame_carry_who_acts_and_each_status_and_parse_without_them() {
        let (a, b) = (MachineId::random(), MachineId::random());
        let state = UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: Some(vec![a]),
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
            status: [(a, MachineStatus::Online), (b, MachineStatus::Offline)].into(),
            acting: Some(a),
        };
        assert_round_trip(&state);
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["status"][a.to_string()], "online", "{json}");
        assert_eq!(json["status"][b.to_string()], "offline", "{json}");
        assert_eq!(json["acting"], a.to_string(), "{json}");
        let mut without = json.clone();
        without.as_object_mut().unwrap().remove("status");
        without.as_object_mut().unwrap().remove("acting");
        let UiMessage::State { status, acting, .. } = serde_json::from_value(without).unwrap()
        else {
            panic!("not a state");
        };
        assert!(status.is_empty() && acting.is_none());

        let settings = UiMessage::Settings {
            protocol: PROTOCOL,
            settings: SharedSettings::default(),
            acting: Some(b),
        };
        assert_round_trip(&settings);
        let mut json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["acting"], b.to_string(), "{json}");
        json.as_object_mut().unwrap().remove("acting");
        let UiMessage::Settings { acting, .. } = serde_json::from_value(json).unwrap() else {
            panic!("not settings");
        };
        assert!(acting.is_none());
    }

    #[test]
    fn a_held_message_is_the_wire_line_the_browser_reads() {
        let machine = MachineId::random();
        let line = format!(
            r#"{{"type":"held","protocol":6,"machine":"{machine}","held":{{"logins":["os-factory"],"skill":true,"default":"os-factory","gateway":{{"key":true,"management":false}},"vims":null}}}}"#
        );
        let message = UiMessage::Held {
            protocol: 6,
            machine,
            held: MachineHeld {
                agents: Vec::new(),
                unread_agents: Vec::new(),
                claude_unnamed: false,
                writes_lessons: false,
                sandbox: None,
                sandbox_reason: None,
                vims: None,
                logins: vec!["os-factory".into()],
                skill: true,
                default: Some("os-factory".into()),
                gateway: Some(GatewayKeys {
                    key: true,
                    management: false,
                    url: GatewayUrlSource::None,
                }),
                review: false,
                notify_webhook: None,
                service_tokens: None,
                session_keys: None,
                claude: None,
                hub: None,
                skipped: Vec::new(),
                unheard: Vec::new(),
                cli_updates: Vec::new(),
            },
        };
        assert_eq!(serde_json::from_str::<UiMessage>(&line).unwrap(), message);
        assert_eq!(
            serde_json::to_string(&message).unwrap(),
            line,
            "serialised as the line"
        );
        assert_eq!(message.protocol(), 6);
    }

    #[test]
    fn every_message_carries_its_protocol_on_the_wire() {
        for message in peer_messages() {
            assert_eq!(message.protocol(), PROTOCOL);
            assert_eq!(
                serde_json::to_value(&message).unwrap()["protocol"],
                PROTOCOL
            );
        }
        for message in ui_messages() {
            assert_eq!(message.protocol(), PROTOCOL);
            assert_eq!(
                serde_json::to_value(&message).unwrap()["protocol"],
                PROTOCOL
            );
        }
    }

    #[test]
    fn a_message_keeps_the_protocol_it_was_sent_with() {
        let peer: PeerMessage =
            serde_json::from_str(r#"{"type":"records","protocol":7,"records":[]}"#).unwrap();
        assert_eq!(peer.protocol(), 7);
        let ui: UiMessage = serde_json::from_str(
            r#"{"type":"settings","protocol":9,"settings":{"seq":0,"machines":[],"priority":[],"projects":[],"limits":{}}}"#,
        )
        .unwrap();
        assert_eq!(ui.protocol(), 9);
    }

    #[test]
    fn every_message_reads_from_its_wire_form() {
        let machine = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let settings = r#"{"seq":0,"machines":[],"priority":[],"projects":[],"limits":{}}"#;
        let sample = format!(
            r#"{{"kind":"machine_sample","owner":"{machine}","version":1,"deleted":false,"body":{{"load_per_core":0.5,"free_memory":1,"free_disk":2,"sessions":0}}}}"#
        );
        let record: AnyRecord = serde_json::from_str(&sample).unwrap();
        let id = MachineId(machine.parse().unwrap());
        let terminal = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
        let edit = "22222222-2222-4222-8222-222222222222";
        let peer = [
            (
                format!(
                    r#"{{"type":"hello","protocol":1,"machine":"{machine}","versions":{{"{machine}":4}}}}"#
                ),
                PeerMessage::Hello {
                    protocol: 1,
                    machine: id,
                    versions: [(id, 4)].into(),
                    factory_versions: BTreeMap::new(),
                    newer_kinds: None,
                },
            ),
            (
                format!(
                    r#"{{"type":"hello","protocol":5,"machine":"{machine}","versions":{{}},"factory_versions":{{"{machine}":6}}}}"#
                ),
                PeerMessage::Hello {
                    protocol: 5,
                    machine: id,
                    versions: BTreeMap::new(),
                    factory_versions: [(id, 6)].into(),
                    newer_kinds: None,
                },
            ),
            (
                format!(
                    r#"{{"type":"factory_records","protocol":5,"records":[{{"kind":"machine_held","owner":"{machine}","version":2,"body":{{"logins":[],"skill":true}}}}]}}"#
                ),
                PeerMessage::FactoryRecords {
                    protocol: 5,
                    records: vec![FactoryRecord {
                        owner: id,
                        version: 2,
                        body: FactoryBody::Held(MachineHeld {
                            logins: vec![],
                            skill: true,
                            ..Default::default()
                        }),
                    }],
                },
            ),
            (
                format!(
                    r#"{{"type":"piece","protocol":{PIECES_SINCE},"bytes":"0aff","last":true}}"#
                ),
                PeerMessage::Piece {
                    protocol: PIECES_SINCE,
                    bytes: Hex::of(&[0x0a, 0xff]),
                    last: true,
                },
            ),
            (
                format!(r#"{{"type":"records","protocol":1,"records":[{sample}]}}"#),
                PeerMessage::Records {
                    protocol: 1,
                    records: vec![record.clone()],
                },
            ),
            (
                format!(r#"{{"type":"settings","protocol":1,"settings":{settings}}}"#),
                PeerMessage::Settings {
                    protocol: 1,
                    settings: Box::default(),
                },
            ),
            (
                format!(
                    r#"{{"type":"relay","protocol":1,"machine":"{machine}","terminal":"{terminal}"}}"#
                ),
                PeerMessage::Relay {
                    protocol: 1,
                    machine: id,
                    terminal: TerminalId(terminal.parse().unwrap()),
                    size: None,
                },
            ),
            (
                format!(
                    r#"{{"type":"edit","protocol":1,"edit":{{"kind":"remove_limits","machine":"{machine}"}}}}"#
                ),
                PeerMessage::Edit {
                    protocol: 1,
                    id: None,
                    edit: Edit::RemoveLimits { machine: id },
                },
            ),
            (
                format!(
                    r#"{{"type":"edit","protocol":4,"id":"{edit}","edit":{{"kind":"remove_limits","machine":"{machine}"}}}}"#
                ),
                PeerMessage::Edit {
                    protocol: 4,
                    id: Some(EditId(edit.parse().unwrap())),
                    edit: Edit::RemoveLimits { machine: id },
                },
            ),
            (
                format!(
                    r#"{{"type":"answer","protocol":4,"id":"{edit}","outcome":{{"kind":"numbered","stamp":{{"seq":3,"by":"{machine}"}}}}}}"#
                ),
                PeerMessage::Answer {
                    protocol: 4,
                    id: EditId(edit.parse().unwrap()),
                    outcome: Outcome::Numbered {
                        stamp: Stamp { seq: 3, by: id },
                    },
                },
            ),
            (
                format!(
                    r#"{{"type":"answer","protocol":4,"id":"{edit}","outcome":{{"kind":"refused","reason":"no"}}}}"#
                ),
                PeerMessage::Answer {
                    protocol: 4,
                    id: EditId(edit.parse().unwrap()),
                    outcome: Outcome::Refused {
                        reason: "no".into(),
                        conflict: false,
                        field: None,
                        runs: Vec::new(),
                    },
                },
            ),
            (
                format!(
                    r#"{{"type":"call","protocol":3,"machine":"{machine}","call":{{"path":"/api/terminals/{terminal}/close","content_type":null,"body":""}}}}"#
                ),
                PeerMessage::Call {
                    protocol: 3,
                    machine: id,
                    call: Call {
                        path: format!("/api/terminals/{terminal}/close"),
                        content_type: None,
                        body: Hex::default(),
                    },
                },
            ),
        ];
        for (json, expected) in peer {
            assert_eq!(
                serde_json::from_str::<PeerMessage>(&json).expect(&json),
                expected
            );
        }
        let ui = [
            (
                format!(
                    r#"{{"type":"state","protocol":1,"records":[{sample}],"settings":{settings}}}"#
                ),
                UiMessage::State {
                    protocol: 1,
                    records: vec![record.clone()],
                    settings: SharedSettings::default(),
                    online: None,
                    held: BTreeMap::new(),
                    protocols: BTreeMap::new(),
                    status: BTreeMap::new(),
                    acting: None,
                    capabilities: BTreeMap::new(),
                    accounts: Vec::new(),
                    hosts_withheld: false,
                },
            ),
            (
                format!(r#"{{"type":"record","protocol":1,"record":{sample}}}"#),
                UiMessage::Record {
                    protocol: 1,
                    record: record.clone(),
                },
            ),
            (
                format!(r#"{{"type":"settings","protocol":1,"settings":{settings}}}"#),
                UiMessage::Settings {
                    protocol: 1,
                    settings: SharedSettings::default(),
                    acting: None,
                },
            ),
        ];
        for (json, expected) in ui {
            assert_eq!(
                serde_json::from_str::<UiMessage>(&json).expect(&json),
                expected
            );
        }
    }

    #[test]
    fn an_unknown_field_is_ignored() {
        for message in peer_messages() {
            let mut json = serde_json::to_value(&message).unwrap();
            json["added_later"] = serde_json::json!("x");
            let back: PeerMessage = serde_json::from_value(json).unwrap();
            assert_eq!(back, message);
        }
        for message in ui_messages() {
            let mut json = serde_json::to_value(&message).unwrap();
            json["added_later"] = serde_json::json!("x");
            let back: UiMessage = serde_json::from_value(json).unwrap();
            assert_eq!(back, message);
        }
    }

    #[test]
    fn an_unknown_message_type_is_an_error_that_names_it() {
        let peer = parse_error::<PeerMessage>(r#"{"type":"gossip","protocol":1}"#);
        assert!(peer.contains("gossip"), "{peer}");
        let ui = parse_error::<UiMessage>(r#"{"type":"confetti","protocol":1}"#);
        assert!(ui.contains("confetti"), "{ui}");
    }
}

#[cfg(test)]
mod hex_body_tests {
    use super::*;
    use crate::parse_error;

    fn call_json(body: &str) -> String {
        format!(r#"{{"path":"/p","content_type":null,"body":"{body}"}}"#)
    }

    #[test]
    fn a_calls_body_is_written_and_read_as_the_same_hex_string() {
        let call = Call {
            path: "/p".into(),
            content_type: None,
            body: Hex::of(b"\x00\xff"),
        };
        assert_eq!(serde_json::to_string(&call).unwrap(), call_json("00ff"));
        assert_eq!(
            serde_json::from_str::<Call>(&call_json("00ff")).unwrap(),
            call
        );
        crate::assert_round_trip(&call);
    }

    #[test]
    fn a_calls_body_that_is_not_hex_is_refused() {
        for body in ["zz", "abc"] {
            assert!(
                parse_error::<Call>(&call_json(body)).contains("not hex"),
                "{body}"
            );
        }
        for body in ["", "00ff", "ABCD"] {
            serde_json::from_str::<Call>(&call_json(body)).expect(body);
        }
    }
}

#[cfg(test)]
mod legacy_login_tests {
    use super::*;
    use crate::assert_round_trip;
    use crate::factory::ProjectFactory;
    use crate::ids::ProjectId;
    use crate::settings::{KeptFactory, Overwritten, SettingKey, SettingValue, Stamp};

    fn factory_of(logins: &[&str]) -> ProjectFactory {
        ProjectFactory {
            on: true,
            logins: logins.iter().map(|login| (*login).to_owned()).collect(),
            ..ProjectFactory::default()
        }
    }

    fn settings_carrying(factory: &ProjectFactory, protocol: u16) -> PeerMessage {
        let project = ProjectId::random();
        let mac = MachineId::random();
        let mut shared = SharedSettings::default();
        shared.project_factory.insert(project, factory.clone());
        shared.overwritten.insert(
            SettingKey::ProjectFactory(project),
            Overwritten {
                kept: Some(SettingValue::ProjectFactory(factory.clone())),
                lost: Some(SettingValue::ProjectFactory(factory.clone())),
                lost_stamp: Stamp { seq: 1, by: mac },
            },
        );
        PeerMessage::Settings {
            protocol,
            settings: Box::new(shared.for_protocol(protocol)),
        }
    }

    fn edit_carrying(factory: &ProjectFactory, protocol: u16) -> PeerMessage {
        PeerMessage::Edit {
            protocol,
            id: None,
            edit: Edit::SetProjectFactory {
                project: ProjectId::random(),
                factory: factory.clone(),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            },
        }
    }

    fn logins_written_by(message: &PeerMessage) -> Vec<serde_json::Value> {
        let json = serde_json::to_value(message).unwrap();
        let mut factories = Vec::new();
        match message {
            PeerMessage::Settings { .. } => {
                let settings = &json["settings"];
                factories.extend(settings["project_factory"].as_object().unwrap().values());
                for entry in settings["overwritten"].as_object().unwrap().values() {
                    factories.push(&entry["kept"]["value"]);
                    factories.push(&entry["lost"]["value"]);
                }
            }
            _ => factories.push(&json["edit"]["factory"]),
        }
        assert!(!factories.is_empty());
        factories
            .into_iter()
            .map(|factory| {
                assert!(factory["logins"].is_array(), "{factory}");
                factory.get("login").cloned().unwrap_or_default()
            })
            .collect()
    }

    #[test]
    fn a_peer_message_carries_no_login_of_a_project_factory() {
        let factory = factory_of(&["rawphp"]);
        for protocol in [MIN_PROTOCOL, PROTOCOL] {
            for message in [
                settings_carrying(&factory, protocol),
                edit_carrying(&factory, protocol),
            ] {
                let written = logins_written_by(&message);
                assert!(
                    written.iter().all(serde_json::Value::is_null),
                    "{written:?}"
                );
                assert_round_trip(&message);
            }
        }
    }

    #[test]
    fn a_project_factory_outside_a_peer_message_carries_no_login() {
        let factory = factory_of(&["rawphp"]);
        let bare = serde_json::to_value(&factory).unwrap();
        assert!(bare.get("login").is_none());
        assert_eq!(bare["logins"], serde_json::json!(["rawphp"]));

        let project = ProjectId::random();
        let mut shared = SharedSettings::default();
        shared.project_factory.insert(project, factory.clone());
        let json = serde_json::to_value(&shared).unwrap();
        assert!(
            json["project_factory"][project.to_string()]
                .get("login")
                .is_none()
        );

        let ui = UiMessage::Settings {
            protocol: MIN_PROTOCOL,
            settings: shared,
            acting: None,
        };
        let json = serde_json::to_value(&ui).unwrap();
        assert!(
            json["settings"]["project_factory"][project.to_string()]
                .get("login")
                .is_none()
        );
    }

    #[test]
    fn a_project_factory_reads_logins_else_the_login_of_an_older_peer() {
        let read = |json: &str| serde_json::from_str::<ProjectFactory>(json).unwrap().logins;
        assert_eq!(read(r#"{"on":true,"login":"old"}"#), ["old"]);
        assert_eq!(read(r#"{"on":true,"logins":["a","b"]}"#), ["a", "b"]);
        assert_eq!(read(r#"{"on":true,"login":"old","logins":["a"]}"#), ["a"]);
        assert!(read(r#"{"on":true,"login":""}"#).is_empty());
        assert!(read(r#"{"on":true}"#).is_empty());
    }
}

#[cfg(test)]
mod agent_providers_tests {
    use super::*;

    #[test]
    fn agent_providers_are_the_newest_thing_this_build_speaks() {
        assert_eq!(AGENT_PROVIDERS_SINCE, PULL_READ_SINCE + 1);
        const { assert!(PROTOCOL >= AGENT_PROVIDERS_SINCE) };
    }
}

#[cfg(test)]
mod suite_elsewhere_tests {
    use super::*;

    #[test]
    fn a_suite_that_runs_elsewhere_is_the_newest_thing_this_build_speaks() {
        assert_eq!(SUITE_ELSEWHERE_SINCE, COUNCIL_MERGE_SINCE + 1);
        const { assert!(PROTOCOL >= SUITE_ELSEWHERE_SINCE) };
    }
}

#[cfg(test)]
mod ruling_unseen_tests {
    use super::*;

    #[test]
    fn a_ruling_start_that_says_what_the_review_saw_is_the_newest_thing_this_build_speaks() {
        assert_eq!(RULING_UNSEEN_SINCE, SUITE_ELSEWHERE_SINCE + 1);
        const { assert!(PROTOCOL >= RULING_UNSEEN_SINCE) };
    }
}

#[cfg(test)]
mod director_question_tests {
    use super::*;

    #[test]
    fn a_directors_question_is_the_newest_thing_this_build_speaks() {
        assert_eq!(DIRECTOR_QUESTION_SINCE, RULING_UNSEEN_SINCE + 1);
        const { assert!(PROTOCOL >= DIRECTOR_QUESTION_SINCE) };
    }
}

#[cfg(test)]
mod release_manager_tests {
    use super::*;

    #[test]
    fn a_release_manager_session_needs_the_protocol_after_a_directors_question_and_this_build_speaks_it()
     {
        assert_eq!(RELEASE_MANAGER_SINCE, DIRECTOR_QUESTION_SINCE + 1);
        const { assert!(PROTOCOL >= RELEASE_MANAGER_SINCE) };
    }
}

#[cfg(test)]
mod allowed_machines_tests {
    use super::*;

    #[test]
    fn the_allowed_machines_of_a_project_are_the_newest_thing_this_build_speaks() {
        assert_eq!(ALLOWED_MACHINES_SINCE, RELEASE_MANAGER_SINCE + 1);
        const { assert!(PROTOCOL >= ALLOWED_MACHINES_SINCE) };
    }
}

#[cfg(test)]
mod queue_record_tests {
    use super::*;

    #[test]
    fn a_queue_record_is_the_newest_thing_this_build_speaks() {
        assert_eq!(QUEUE_RECORD_SINCE, ALLOWED_MACHINES_SINCE + 1);
        const { assert!(PROTOCOL >= QUEUE_RECORD_SINCE) };
    }
}

#[cfg(test)]
mod run_answer_tests {
    use super::*;

    #[test]
    fn an_answer_given_in_foundry_is_the_newest_thing_this_build_speaks() {
        assert_eq!(RUN_ANSWER_SINCE, QUEUE_RECORD_SINCE + 1);
        const { assert!(PROTOCOL >= RUN_ANSWER_SINCE) };
    }
}

#[cfg(test)]
mod piece_tests {
    use super::*;

    #[test]
    fn a_message_in_pieces_is_the_newest_thing_this_build_speaks() {
        assert_eq!(PIECES_SINCE, RUN_ANSWER_SINCE + 1);
        const { assert!(PROTOCOL >= PIECES_SINCE) };
    }
}

#[cfg(test)]
mod newer_kinds_tests {
    use super::*;

    fn hello(newer_kinds: Option<NewerKinds>) -> PeerMessage {
        PeerMessage::Hello {
            protocol: PROTOCOL,
            machine: MachineId::random(),
            versions: BTreeMap::new(),
            factory_versions: BTreeMap::new(),
            newer_kinds,
        }
    }

    #[test]
    fn a_catch_up_of_the_newer_kinds_alone_is_the_newest_thing_this_build_speaks() {
        assert_eq!(NEWER_KINDS_SINCE, PIECES_SINCE + 1);
        const { assert!(PROTOCOL >= NEWER_KINDS_SINCE) };
    }

    #[test]
    fn a_hello_names_its_newer_kinds_only_when_it_asks_for_them() {
        let none = serde_json::to_value(hello(None)).unwrap();
        assert_eq!(none.get("newer_kinds"), None);
        assert!(matches!(
            serde_json::from_value(none).unwrap(),
            PeerMessage::Hello {
                newer_kinds: None,
                ..
            }
        ));

        let done = RUN_ANSWER_SINCE - 1;
        let asked = NewerKinds { done, held: 9 };
        let some = serde_json::to_value(hello(Some(asked))).unwrap();
        assert_eq!(
            some["newer_kinds"],
            serde_json::json!({ "done": done, "held": 9 })
        );
        let PeerMessage::Hello { newer_kinds, .. } = serde_json::from_value(some).unwrap() else {
            panic!("a hello");
        };
        assert_eq!(newer_kinds, Some(asked));
    }
}

#[cfg(test)]
mod merge_queue_tests {
    use super::*;

    #[test]
    fn turning_the_merge_queue_on_needs_the_protocol_after_newer_kinds_and_this_build_speaks_it() {
        assert_eq!(MERGE_QUEUE_SINCE, NEWER_KINDS_SINCE + 1);
        const { assert!(PROTOCOL >= MERGE_QUEUE_SINCE) };
    }
}

#[cfg(test)]
mod antigravity_tests {
    use super::*;

    #[test]
    fn running_antigravity_is_the_newest_thing_this_build_speaks() {
        assert_eq!(ANTIGRAVITY_SINCE, MERGE_QUEUE_SINCE + 1);
        const { assert!(PROTOCOL >= ANTIGRAVITY_SINCE) };
    }
}

#[cfg(test)]
mod dismissed_tests {
    use super::*;

    #[test]
    fn a_dismissed_card_follows_antigravity() {
        assert_eq!(DISMISSED_SINCE, ANTIGRAVITY_SINCE + 1);
        const { assert!(PROTOCOL >= DISMISSED_SINCE) };
    }
}

#[cfg(test)]
mod codex_seats {
    use super::*;

    #[test]
    fn a_codex_council_seat_follows_a_dismissed_card() {
        assert_eq!(CODEX_SEATS_SINCE, DISMISSED_SINCE + 1);
        const { assert!(PROTOCOL >= CODEX_SEATS_SINCE) };
    }
}

#[cfg(test)]
mod grok_tests {
    use super::*;

    #[test]
    fn running_grok_is_newer_than_a_codex_seat() {
        assert_eq!(GROK_SINCE, CODEX_SEATS_SINCE + 1);
        const { assert!(PROTOCOL >= GROK_SINCE) };
    }
}

#[cfg(test)]
mod install_cli_tests {
    use super::*;

    #[test]
    fn installing_a_missing_cli_is_newer_than_running_grok() {
        assert_eq!(INSTALL_CLI_SINCE, GROK_SINCE + 1);
        const { assert!(PROTOCOL >= INSTALL_CLI_SINCE) };
    }
}

#[cfg(test)]
mod codex_builds {
    use super::*;

    #[test]
    fn a_build_on_codex_is_newer_than_installing_a_missing_cli() {
        assert_eq!(CODEX_BUILDS_SINCE, INSTALL_CLI_SINCE + 1);
        const { assert!(PROTOCOL >= CODEX_BUILDS_SINCE) };
    }
}

#[cfg(test)]
mod install_grok {
    use super::*;

    #[test]
    fn installing_a_missing_grok_is_newer_than_a_build_on_codex() {
        assert_eq!(INSTALL_GROK_SINCE, CODEX_BUILDS_SINCE + 1);
        const { assert!(PROTOCOL >= INSTALL_GROK_SINCE) };
    }
}

#[cfg(test)]
mod multi_provider_seats {
    use super::*;

    #[test]
    fn a_seat_on_any_provider_is_newer_than_installing_a_missing_grok() {
        assert_eq!(MULTI_PROVIDER_SEATS_SINCE, INSTALL_GROK_SINCE + 1);
        const { assert!(PROTOCOL >= MULTI_PROVIDER_SEATS_SINCE) };
    }
}

#[cfg(test)]
mod review_settles {
    use super::*;

    #[test]
    fn settles_sent_to_a_review_are_newer_than_a_seat_on_any_provider() {
        assert_eq!(REVIEW_SETTLES_SINCE, MULTI_PROVIDER_SEATS_SINCE + 1);
        const { assert!(PROTOCOL >= REVIEW_SETTLES_SINCE) };
    }
}

#[cfg(test)]
mod codex_seats_open {
    use super::*;

    #[test]
    fn a_seat_set_to_codex_is_newer_than_settles_sent_to_a_review() {
        assert_eq!(CODEX_SEATS_OPEN_SINCE, REVIEW_SETTLES_SINCE + 1);
        const { assert!(PROTOCOL >= CODEX_SEATS_OPEN_SINCE) };
    }
}

#[cfg(test)]
mod cli_update {
    use super::*;

    #[test]
    fn an_agent_cli_update_is_newer_than_a_seat_set_to_codex() {
        assert_eq!(CLI_UPDATE_SINCE, CODEX_SEATS_OPEN_SINCE + 1);
        const { assert!(PROTOCOL >= CLI_UPDATE_SINCE) };
    }
}

#[cfg(test)]
mod grok_seats_open {
    use super::*;

    #[test]
    fn a_seat_set_to_grok_is_newer_than_an_agent_cli_update() {
        assert_eq!(GROK_SEATS_OPEN_SINCE, CLI_UPDATE_SINCE + 1);
        const { assert!(PROTOCOL >= GROK_SEATS_OPEN_SINCE) };
    }
}

#[cfg(test)]
mod ruling_unnamed {
    use super::*;

    #[test]
    fn a_ruling_start_that_names_no_login_is_newer_than_a_grok_seat() {
        assert_eq!(RULING_UNNAMED_SINCE, GROK_SEATS_OPEN_SINCE + 1);
        const { assert!(PROTOCOL >= RULING_UNNAMED_SINCE) };
    }
}

#[cfg(test)]
mod council_reopens {
    use super::*;

    #[test]
    fn closed_findings_sent_to_a_council_are_newer_than_a_ruling_that_names_no_login() {
        assert_eq!(COUNCIL_REOPENS_SINCE, RULING_UNNAMED_SINCE + 1);
        const { assert!(PROTOCOL >= COUNCIL_REOPENS_SINCE) };
    }
}

#[cfg(test)]
mod council_list {
    use super::*;

    #[test]
    fn a_council_of_any_number_of_seats_is_newer_than_closed_findings_sent_to_a_council() {
        assert_eq!(COUNCIL_LIST_SINCE, COUNCIL_REOPENS_SINCE + 1);
        const { assert!(PROTOCOL >= COUNCIL_LIST_SINCE) };
    }
}

#[cfg(test)]
mod codex_builds_open {
    use super::*;

    #[test]
    fn builds_set_to_codex_are_newer_than_a_council_of_any_number_of_seats() {
        assert_eq!(CODEX_BUILDS_OPEN_SINCE, COUNCIL_LIST_SINCE + 1);
        const { assert!(PROTOCOL >= CODEX_BUILDS_OPEN_SINCE) };
    }
}

#[cfg(test)]
mod project_model {
    use super::*;

    #[test]
    fn a_projects_own_model_and_effort_are_newer_than_builds_set_to_codex() {
        assert_eq!(PROJECT_MODEL_SINCE, CODEX_BUILDS_OPEN_SINCE + 1);
        const { assert!(PROTOCOL >= PROJECT_MODEL_SINCE) };
    }
}

#[cfg(test)]
mod project_defaults {
    use super::*;

    #[test]
    fn the_projects_defaults_are_newer_than_a_projects_own_model() {
        assert_eq!(PROJECT_DEFAULTS_SINCE, PROJECT_MODEL_SINCE + 1);
        const { assert!(PROTOCOL >= PROJECT_DEFAULTS_SINCE) };
    }
}

#[cfg(test)]
mod fleet_limits {
    use super::*;

    #[test]
    fn the_fleets_limits_are_newer_than_the_projects_defaults() {
        assert_eq!(FLEET_LIMITS_SINCE, PROJECT_DEFAULTS_SINCE + 1);
        const { assert!(PROTOCOL >= FLEET_LIMITS_SINCE) };
    }
}

#[cfg(test)]
mod issue_keys {
    use super::*;

    #[test]
    fn an_issues_key_with_a_prefix_came_after_the_directors_actions() {
        assert_eq!(ISSUE_KEYS_SINCE, DIRECTOR_ACTS_SINCE + 1);
        const { assert!(PROTOCOL >= ISSUE_KEYS_SINCE) };
    }
}

#[cfg(test)]
mod director_sight {
    use super::*;

    #[test]
    fn what_the_director_sees_is_newer_than_the_councils_members() {
        assert_eq!(DIRECTOR_SIGHT_SINCE, COUNCIL_MEMBERS_SINCE + 1);
        const { assert!(PROTOCOL >= DIRECTOR_SIGHT_SINCE) };
    }
}

#[cfg(test)]
mod project_builder {
    use super::*;
    use crate::factory::{Follows, ProjectFactory};
    use crate::ids::ProjectId;
    use crate::settings::{Overwritten, SettingKey, SettingValue, Stamp};

    #[test]
    fn a_projects_builder_is_newer_than_the_fleets_limits() {
        assert_eq!(BUILDER_SINCE, FLEET_LIMITS_SINCE + 2);
        const { assert!(PROTOCOL >= BUILDER_SINCE) };
    }

    #[test]
    fn the_page_is_shown_a_project_with_a_builder_as_it_is_and_a_peer_reads_it_as_off() {
        let project = ProjectId::random();
        let factory = ProjectFactory {
            on: true,
            builder: "house-build".into(),
            follows: Follows::ALL,
            ..ProjectFactory::default()
        };
        let mut settings = SharedSettings::default();
        settings.project_factory.insert(project, factory.clone());
        settings.overwritten.insert(
            SettingKey::ProjectFactory(project),
            Overwritten {
                kept: Some(SettingValue::ProjectFactory(factory.clone())),
                lost: Some(SettingValue::ProjectFactory(factory)),
                lost_stamp: Stamp::NONE,
            },
        );
        let state = UiMessage::State {
            protocol: PROTOCOL,
            records: Vec::new(),
            settings: settings.clone(),
            online: None,
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            status: BTreeMap::new(),
            acting: None,
            capabilities: BTreeMap::new(),
            accounts: Vec::new(),
            hosts_withheld: false,
        };
        let told = UiMessage::Settings {
            protocol: PROTOCOL,
            settings: settings.clone(),
            acting: None,
        };
        let peer = PeerMessage::Settings {
            protocol: PROTOCOL,
            settings: Box::new(settings),
        };
        let factories = |json: serde_json::Value| {
            let settings = &json["settings"];
            let entry = settings["overwritten"].as_object().unwrap();
            let entry = entry.values().next().unwrap().clone();
            [
                settings["project_factory"][project.to_string()].clone(),
                entry["kept"]["value"].clone(),
                entry["lost"]["value"].clone(),
            ]
        };
        for message in [state, told] {
            for shown in factories(serde_json::to_value(&message).unwrap()) {
                assert_eq!(shown["on"], true, "{shown}");
                assert_eq!(shown["follows"]["on"], true, "{shown}");
                assert_eq!(shown["builder"], "house-build", "{shown}");
                assert!(shown.get("needs").is_none(), "{shown}");
                assert!(shown.get("login").is_none(), "{shown}");
            }
        }
        for sent in factories(serde_json::to_value(&peer).unwrap()) {
            assert_eq!(sent["on"], false, "{sent}");
            assert_eq!(sent["follows"]["on"], false, "{sent}");
        }
    }
}

#[cfg(test)]
mod council_members {
    use super::*;

    #[test]
    fn the_councils_members_are_newer_than_a_projects_builder() {
        assert_eq!(COUNCIL_MEMBERS_SINCE, BUILDER_SINCE + 1);
        const { assert!(PROTOCOL >= COUNCIL_MEMBERS_SINCE) };
    }
}

#[cfg(test)]
mod director_acts {
    use super::*;

    #[test]
    fn the_directors_actions_are_newer_than_what_it_sees() {
        assert_eq!(DIRECTOR_ACTS_SINCE, DIRECTOR_SIGHT_SINCE + 1);
        const { assert!(PROTOCOL >= DIRECTOR_ACTS_SINCE) };
    }

    #[test]
    fn the_directors_comments_follow_a_note_to_the_merge_queue() {
        assert_eq!(DIRECTOR_COMMENTS_SINCE, QUEUE_NOTE_SINCE + 1);
        const { assert!(PROTOCOL >= DIRECTOR_COMMENTS_SINCE) };
    }
}

#[cfg(test)]
mod queue_note {
    use super::*;

    #[test]
    fn a_note_to_the_merge_queue_follows_the_issue_keys() {
        assert_eq!(QUEUE_NOTE_SINCE, ISSUE_KEYS_SINCE + 1);
        const { assert!(PROTOCOL >= QUEUE_NOTE_SINCE) };
    }
}

#[cfg(test)]
mod login_case {
    use super::*;

    #[test]
    fn a_login_found_in_any_case_follows_the_directors_comments() {
        assert_eq!(LOGIN_CASE_SINCE, DIRECTOR_COMMENTS_SINCE + 1);
        const { assert!(PROTOCOL >= LOGIN_CASE_SINCE) };
    }
}

#[cfg(test)]
mod review_personas {
    use super::*;

    #[test]
    fn the_review_personas_follow_a_login_found_in_any_case() {
        assert_eq!(REVIEW_PERSONAS_SINCE, LOGIN_CASE_SINCE + 1);
        const { assert!(PROTOCOL >= REVIEW_PERSONAS_SINCE) };
    }
}

#[cfg(test)]
mod council_gate {
    use super::*;

    #[test]
    fn the_councils_gate_follows_the_director_responses() {
        assert_eq!(COUNCIL_GATE_SINCE, DIRECTOR_RESPONSES_SINCE + 1);
        const { assert!(PROTOCOL >= COUNCIL_GATE_SINCE) };
    }
}

#[cfg(test)]
mod project_login {
    use super::*;

    #[test]
    fn a_projects_github_login_follows_the_councils_gate() {
        assert_eq!(PROJECT_LOGIN_SINCE, COUNCIL_GATE_SINCE + 1);
        const { assert!(PROTOCOL >= PROJECT_LOGIN_SINCE) };
    }
}

#[cfg(test)]
mod director_message {
    use super::*;

    #[test]
    fn the_directors_message_follows_a_projects_github_login() {
        assert_eq!(DIRECTOR_MESSAGE_SINCE, PROJECT_LOGIN_SINCE + 1);
        const { assert!(PROTOCOL >= DIRECTOR_MESSAGE_SINCE) };
    }
}

#[cfg(test)]
mod antigravity_accounts {
    use super::*;

    #[test]
    fn an_added_antigravity_account_follows_the_directors_message() {
        assert_eq!(ANTIGRAVITY_ACCOUNTS_SINCE, DIRECTOR_MESSAGE_SINCE + 1);
        const { assert!(PROTOCOL >= ANTIGRAVITY_ACCOUNTS_SINCE) };
    }
}

#[cfg(test)]
mod scheduled_create {
    use super::*;

    #[test]
    fn a_create_for_a_scheduled_session_follows_an_added_antigravity_account() {
        assert_eq!(SCHEDULED_CREATE_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE + 1);
        const { assert!(PROTOCOL >= SCHEDULED_CREATE_SINCE) };
    }
}

#[cfg(test)]
mod codex_plans {
    use super::*;

    #[test]
    fn a_plan_that_pays_for_factory_work_follows_a_create_for_a_scheduled_session() {
        assert_eq!(CODEX_PLANS_SINCE, SCHEDULED_CREATE_SINCE + 1);
        const { assert!(PROTOCOL >= CODEX_PLANS_SINCE) };
    }
}

#[cfg(test)]
mod council_ask {
    use super::*;

    #[test]
    fn a_question_to_the_council_follows_a_plan_that_pays_for_factory_work() {
        assert_eq!(COUNCIL_ASK_SINCE, CODEX_PLANS_SINCE + 1);
        const { assert!(PROTOCOL >= COUNCIL_ASK_SINCE) };
    }
}

#[cfg(test)]
mod detailed_sessions {
    use super::*;

    #[test]
    fn the_detailed_sessions_setting_follows_a_question_to_the_council() {
        assert_eq!(DETAILED_SESSIONS_SINCE, COUNCIL_ASK_SINCE + 1);
        const { assert!(PROTOCOL >= DETAILED_SESSIONS_SINCE) };
    }
}

#[cfg(test)]
mod built_in_review {
    use super::*;

    #[test]
    fn the_built_in_review_follows_the_detailed_sessions_setting() {
        assert_eq!(BUILT_IN_REVIEW_SINCE, DETAILED_SESSIONS_SINCE + 1);
        const { assert!(PROTOCOL >= BUILT_IN_REVIEW_SINCE) };
    }
}

#[cfg(test)]
mod ruling_council {
    use super::*;

    #[test]
    fn a_ruling_asked_of_the_council_is_the_newest_thing_this_build_speaks() {
        assert_eq!(RULING_COUNCIL_SINCE, BUILT_IN_REVIEW_SINCE + 1);
        assert_eq!(PROTOCOL, RULING_COUNCIL_SINCE);
    }
}
