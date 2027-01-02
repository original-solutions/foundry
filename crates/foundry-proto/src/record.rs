use serde::{Deserialize, Serialize};

use crate::factory::{IdentityKey, Provider, RunId};
use crate::ids::{MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId};
use crate::state::{SessionState, TerminalState};
use crate::units::{Bytes, EpochMs};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(rename = "Rec"))]
pub struct Record<T> {
    pub owner: MachineId,
    pub version: u64,
    pub deleted: bool,
    pub body: T,
}

pub trait Identity {
    type Id: PartialEq;

    fn identity(&self) -> Self::Id;
}

impl<T: Identity> Record<T> {
    pub fn supersedes(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.body.identity() == other.body.identity()
            && self.version > other.version
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Workspace {
    pub id: WorkspaceId,
    pub project: ProjectId,
    pub name: String,
    pub branch: String,
    pub base: String,
    #[serde(default)]
    pub setup: Option<TerminalId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Terminal {
    pub id: TerminalId,
    pub workspace: WorkspaceId,
    pub state: TerminalState,
    pub exit_code: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Session {
    pub id: SessionId,
    pub workspace: WorkspaceId,
    pub terminal: TerminalId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub ran_model: Option<String>,
    pub state: SessionState,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub transcript: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub resumed_from: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub account: Option<SessionAccount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub run: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub origin: Option<Origin>,
    #[serde(default, skip_serializing_if = "Provider::is_claude")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Provider>"))]
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub director_thread: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub cut_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub review: Option<ReviewSession>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ReviewSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub pull_request: Option<u64>,
    pub round: u32,
    pub persona: String,
    pub head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub outcome: Option<ReviewOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub pr_round: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<ReviewPersona>>")
    )]
    pub panel: Vec<ReviewPersona>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub findings: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub checked: Option<ReviewChecked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub end: Option<ReviewEnd>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ReviewPersona {
    pub id: String,
    pub name: String,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ReviewChecked {
    pub kept: u32,
    pub joined: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<u32>"))]
    pub dropped: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ReviewEnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub score: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub open: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub why: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ReviewOutcome {
    Finished,
    Incomplete,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    Scheduled {
        schedule: ScheduleId,
        slot: EpochMs,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct SessionAccount {
    pub identity: IdentityKey,
    pub directory: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub past_gateway: bool,
}

impl Session {
    pub fn is_review_seat(&self) -> bool {
        self.review.is_some() && self.resumed_from.is_none()
    }
}

impl Record<Session> {
    pub fn is_live(&self) -> bool {
        !self.deleted && !self.body.state.is_ended()
    }

    pub fn counts_toward_session_limit(&self) -> bool {
        self.is_live() && !self.body.is_review_seat()
    }

    pub fn runs_on(&self, me: MachineId) -> bool {
        self.owner == me && self.is_live()
    }

    pub fn runs_in(&self, me: MachineId, workspace: WorkspaceId) -> bool {
        self.body.workspace == workspace && self.runs_on(me)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct MachineSample {
    #[serde(serialize_with = "crate::serialize_finite")]
    pub load_per_core: f64,
    pub free_memory: Bytes,
    #[serde(rename = "free_disk")]
    pub free_data_volume: Bytes,
    pub sessions: u32,
    #[serde(default)]
    pub update_refused: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub update_ready: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<ArchiveRefused>>")
    )]
    pub archive_refused: Vec<ArchiveRefused>,
    #[serde(default, skip_serializing_if = "none_failed")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<u32>"))]
    pub cleanup_failed: u32,
    #[serde(default, skip_serializing_if = "none_waiting")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<u32>"))]
    pub compiles_waiting: u32,
    #[serde(default, skip_serializing_if = "no_wait")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, type = "number"))]
    pub longest_wait_secs: u64,
}

fn none_failed(cleanups: &u32) -> bool {
    *cleanups == 0
}

fn none_waiting(compiles: &u32) -> bool {
    *compiles == 0
}

fn no_wait(secs: &u64) -> bool {
    *secs == 0
}

#[cfg(any(test, feature = "fixtures"))]
impl Session {
    pub fn fixture() -> Self {
        Self {
            id: SessionId(uuid::Uuid::nil()),
            workspace: WorkspaceId(uuid::Uuid::nil()),
            terminal: TerminalId(uuid::Uuid::nil()),
            model: String::new(),
            ran_model: None,
            state: SessionState::Starting,
            name: None,
            since: None,
            folder: None,
            conversation: None,
            transcript: None,
            resumed_from: None,
            account: None,
            run: None,
            origin: None,
            provider: Provider::Claude,
            director_thread: false,
            cut_off: false,
            review: None,
        }
    }
}

#[cfg(any(test, feature = "fixtures"))]
impl MachineSample {
    pub fn fixture() -> Self {
        Self {
            load_per_core: 0.0,
            free_memory: Bytes(0),
            free_data_volume: Bytes(0),
            sessions: 0,
            update_refused: None,
            version: None,
            update_ready: None,
            archive_refused: vec![],
            cleanup_failed: 0,
            compiles_waiting: 0,
            longest_wait_secs: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ArchiveRefused {
    pub workspace: WorkspaceId,
    pub reason: String,
}

impl Identity for Workspace {
    type Id = WorkspaceId;

    fn identity(&self) -> WorkspaceId {
        self.id
    }
}

impl Identity for Terminal {
    type Id = TerminalId;

    fn identity(&self) -> TerminalId {
        self.id
    }
}

impl Identity for Session {
    type Id = SessionId;

    fn identity(&self) -> SessionId {
        self.id
    }
}

impl Identity for MachineSample {
    type Id = ();

    fn identity(&self) {}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum AnyRecord {
    Workspace(Record<Workspace>),
    Terminal(Record<Terminal>),
    Session(Record<Session>),
    MachineSample(Record<MachineSample>),
}

impl AnyRecord {
    pub fn owner(&self) -> MachineId {
        match self {
            Self::Workspace(r) => r.owner,
            Self::Terminal(r) => r.owner,
            Self::Session(r) => r.owner,
            Self::MachineSample(r) => r.owner,
        }
    }

    pub fn version(&self) -> u64 {
        match self {
            Self::Workspace(r) => r.version,
            Self::Terminal(r) => r.version,
            Self::Session(r) => r.version,
            Self::MachineSample(r) => r.version,
        }
    }

    pub fn supersedes(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Workspace(a), Self::Workspace(b)) => a.supersedes(b),
            (Self::Terminal(a), Self::Terminal(b)) => a.supersedes(b),
            (Self::Session(a), Self::Session(b)) => a.supersedes(b),
            (Self::MachineSample(a), Self::MachineSample(b)) => a.supersedes(b),
            _ => false,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{assert_round_trip, parse_error};

    impl Identity for () {
        type Id = ();

        fn identity(&self) {}
    }

    #[derive(Deserialize)]
    struct SupersedeCase {
        about: String,
        next: Copy,
        held: Copy,
        supersedes: bool,
    }

    #[derive(Deserialize)]
    struct Copy {
        owner: MachineId,
        version: u64,
    }

    #[derive(Deserialize)]
    struct SupersedeCases {
        cases: Vec<SupersedeCase>,
    }

    #[test]
    fn every_shared_supersede_case_is_decided_as_it_says() {
        let SupersedeCases { cases } =
            serde_json::from_str(include_str!("../../../web/src/supersede_cases.json")).unwrap();
        assert!(!cases.is_empty());
        let copy = |c: &Copy| Record {
            owner: c.owner,
            version: c.version,
            deleted: false,
            body: (),
        };
        for case in cases {
            assert_eq!(
                copy(&case.next).supersedes(&copy(&case.held)),
                case.supersedes,
                "{}",
                case.about
            );
        }
    }

    pub(crate) fn workspace() -> Record<Workspace> {
        Record {
            owner: MachineId::random(),
            version: 7,
            deleted: false,
            body: Workspace {
                id: WorkspaceId::random(),
                project: ProjectId::random(),
                name: "fix login".into(),
                branch: "fix-login".into(),
                base: "main".into(),
                setup: Some(TerminalId::random()),
            },
        }
    }

    pub(crate) fn terminal() -> Record<Terminal> {
        Record {
            owner: MachineId::random(),
            version: 3,
            deleted: false,
            body: Terminal {
                id: TerminalId::random(),
                workspace: WorkspaceId::random(),
                state: TerminalState::Exited,
                exit_code: Some(1),
            },
        }
    }

    pub(crate) fn session() -> Record<Session> {
        Record {
            owner: MachineId::random(),
            version: 12,
            deleted: true,
            body: Session {
                id: SessionId::random(),
                workspace: WorkspaceId::random(),
                terminal: TerminalId::random(),
                model: "claude-opus-5-5".into(),
                state: SessionState::WaitingForYou,
                name: Some("tidy the cart".into()),
                since: Some(1_764_547_200_000),
                ..Session::fixture()
            },
        }
    }

    pub(crate) fn machine_sample() -> Record<MachineSample> {
        Record {
            owner: MachineId::random(),
            version: u64::MAX,
            deleted: false,
            body: MachineSample {
                load_per_core: 1.25,
                free_memory: Bytes(8 * 1024 * 1024 * 1024),
                free_data_volume: Bytes(512 * 1024 * 1024 * 1024),
                sessions: 4,
                update_refused: Some("v0.2.0".into()),
                ..MachineSample::fixture()
            },
        }
    }

    #[test]
    fn a_machine_sample_fixture_is_zero_and_empty() {
        let fixture = MachineSample::fixture();
        assert_eq!(fixture.load_per_core, 0.0);
        assert_eq!(fixture.free_memory, Bytes(0));
        assert_eq!(fixture.free_data_volume, Bytes(0));
        assert_eq!(fixture.sessions, 0);
        assert_eq!(fixture.update_refused, None);
        assert_eq!(fixture.version, None);
        assert_eq!(fixture.update_ready, None);
        assert!(fixture.archive_refused.is_empty());
    }

    #[test]
    fn a_session_fixture_is_empty() {
        let fixture = Session::fixture();
        assert_eq!(fixture.id, SessionId(uuid::Uuid::nil()));
        assert_eq!(fixture.workspace, WorkspaceId(uuid::Uuid::nil()));
        assert_eq!(fixture.terminal, TerminalId(uuid::Uuid::nil()));
        assert_eq!(fixture.model, "");
        assert_eq!(fixture.ran_model, None);
        assert_eq!(fixture.state, SessionState::Starting);
        assert_eq!(fixture.name, None);
        assert_eq!(fixture.since, None);
        assert_eq!(fixture.folder, None);
        assert_eq!(fixture.conversation, None);
        assert_eq!(fixture.transcript, None);
        assert_eq!(fixture.resumed_from, None);
        assert_eq!(fixture.account, None);
        assert_eq!(fixture.run, None);
        assert_eq!(fixture.origin, None);
        assert_eq!(fixture.provider, Provider::Claude);
        assert!(!fixture.director_thread);
        assert!(!fixture.cut_off);
    }

    #[test]
    fn a_session_is_live_unless_it_is_deleted_finished_or_failed() {
        let with = |state, deleted| {
            let mut record = session();
            record.body.state = state;
            record.deleted = deleted;
            record
        };
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::WaitingForYou,
            SessionState::Idle,
            SessionState::Stuck,
            SessionState::Unreachable,
        ] {
            assert!(with(state, false).is_live(), "{state:?}");
            assert!(!with(state, true).is_live(), "deleted {state:?}");
        }
        for state in [SessionState::Finished, SessionState::Failed] {
            assert!(!with(state, false).is_live(), "{state:?}");
            assert!(!with(state, true).is_live(), "deleted {state:?}");
        }
    }

    #[test]
    fn every_record_round_trips() {
        assert_round_trip(&workspace());
        assert_round_trip(&terminal());
        assert_round_trip(&session());
        assert_round_trip(&machine_sample());
    }

    #[test]
    fn every_kind_of_record_round_trips_as_any_record() {
        assert_round_trip(&AnyRecord::Workspace(workspace()));
        assert_round_trip(&AnyRecord::Terminal(terminal()));
        assert_round_trip(&AnyRecord::Session(session()));
        assert_round_trip(&AnyRecord::MachineSample(machine_sample()));
    }

    #[test]
    fn a_workspace_with_no_setup_and_a_sample_with_no_refused_tag_round_trip() {
        let mut workspace = workspace();
        workspace.body.setup = None;
        assert_round_trip(&workspace);
        let mut sample = machine_sample();
        sample.body.update_refused = None;
        assert_round_trip(&sample);
    }

    #[test]
    fn a_setup_terminal_and_a_refused_tag_are_written_under_their_names() {
        let workspace = workspace();
        let json = serde_json::to_value(&workspace).unwrap();
        assert_eq!(
            json["body"]["setup"],
            serde_json::json!(workspace.body.setup.unwrap())
        );
        let json = serde_json::to_value(machine_sample()).unwrap();
        assert_eq!(json["body"]["update_refused"], "v0.2.0");
    }

    #[test]
    fn a_session_with_no_since_reads_as_not_known_and_one_with_it_writes_it_under_its_name() {
        let mut json = serde_json::to_value(session().body).unwrap();
        assert_eq!(json["since"], 1_764_547_200_000_u64);
        json.as_object_mut().unwrap().remove("since");
        let older: Session = serde_json::from_value(json).unwrap();
        assert_eq!(older.since, None);
        let mut record = session();
        record.body.since = None;
        assert_round_trip(&record);
    }

    #[test]
    fn a_session_with_no_name_reads_as_unnamed_and_one_with_a_name_writes_it_under_its_name() {
        let mut json = serde_json::to_value(session().body).unwrap();
        assert_eq!(json["name"], "tidy the cart");
        json.as_object_mut().unwrap().remove("name");
        let unnamed: Session = serde_json::from_value(json).unwrap();
        assert_eq!(unnamed.name, None);
        let mut record = session();
        record.body.name = None;
        assert_round_trip(&record);
    }

    mod cleanup_failed {
        use super::*;

        const BEFORE: &str = r#"{"load_per_core":0.5,"free_memory":1,"free_disk":2,"sessions":3,"update_refused":null,"version":null,"update_ready":null}"#;

        #[test]
        fn a_sample_from_before_cleanup_failures_reads_with_none_and_writes_none() {
            let sample: MachineSample = serde_json::from_str(BEFORE).unwrap();
            assert_eq!(sample.cleanup_failed, 0);
            assert_eq!(serde_json::to_string(&sample).unwrap(), BEFORE);
        }

        #[test]
        fn a_sample_with_failing_cleanups_carries_their_number() {
            let mut sample: MachineSample = serde_json::from_str(BEFORE).unwrap();
            sample.cleanup_failed = 2;
            let sent = serde_json::to_value(&sample).unwrap();
            assert_eq!(sent["cleanup_failed"], serde_json::json!(2), "{sent}");
            let read: MachineSample = serde_json::from_value(sent).unwrap();
            assert_eq!(read, sample);
        }
    }

    mod compiles_waiting {
        use super::*;

        const BEFORE: &str = r#"{"load_per_core":0.5,"free_memory":1,"free_disk":2,"sessions":3,"update_refused":null,"version":null,"update_ready":null}"#;

        #[test]
        fn a_sample_from_before_the_compile_queue_reads_with_none_waiting_and_writes_neither_field()
        {
            let sample: MachineSample = serde_json::from_str(BEFORE).unwrap();
            assert_eq!((sample.compiles_waiting, sample.longest_wait_secs), (0, 0));
            assert_eq!(serde_json::to_string(&sample).unwrap(), BEFORE);
        }

        #[test]
        fn a_sample_with_compiles_waiting_carries_their_number_and_the_longest_wait() {
            let mut sample: MachineSample = serde_json::from_str(BEFORE).unwrap();
            sample.compiles_waiting = 2;
            sample.longest_wait_secs = 75;
            let sent = serde_json::to_value(&sample).unwrap();
            assert_eq!(sent["compiles_waiting"], serde_json::json!(2), "{sent}");
            assert_eq!(sent["longest_wait_secs"], serde_json::json!(75), "{sent}");
            let read: MachineSample = serde_json::from_value(sent).unwrap();
            assert_eq!(read, sample);
        }
    }

    mod settled_sessions {
        use super::*;

        fn resumable() -> Record<Session> {
            let mut record = session();
            record.body.folder = Some("/home/tom/.local/share/foundry/worktrees/p/w".into());
            record.body.conversation = Some("2f1c9a4e-7b3d-4e8f-9a21-5c6d7e8f9a0b".into());
            record.body.transcript = Some(
                "/home/tom/.claude/projects/p/2f1c9a4e-7b3d-4e8f-9a21-5c6d7e8f9a0b.jsonl".into(),
            );
            record.body.resumed_from = Some(SessionId::random());
            record
        }

        #[test]
        fn a_session_with_a_folder_a_conversation_a_transcript_and_the_session_it_resumed_round_trips()
         {
            let record = resumable();
            assert_round_trip(&record);
            let json = serde_json::to_value(&record.body).unwrap();
            assert_eq!(
                json["folder"],
                "/home/tom/.local/share/foundry/worktrees/p/w"
            );
            assert_eq!(json["conversation"], "2f1c9a4e-7b3d-4e8f-9a21-5c6d7e8f9a0b");
            assert_eq!(
                json["transcript"],
                "/home/tom/.claude/projects/p/2f1c9a4e-7b3d-4e8f-9a21-5c6d7e8f9a0b.jsonl"
            );
            assert_eq!(
                json["resumed_from"],
                serde_json::json!(record.body.resumed_from.unwrap())
            );
        }

        #[test]
        fn a_session_written_before_the_fields_reads_with_none_of_them() {
            let json = serde_json::json!({
                "id": SessionId::random(),
                "workspace": WorkspaceId::random(),
                "terminal": TerminalId::random(),
                "model": "claude-opus-5-5",
                "state": "working",
                "name": null,
                "since": null,
            });
            let older: Session = serde_json::from_value(json).unwrap();
            assert_eq!(older.folder, None);
            assert_eq!(older.conversation, None);
            assert_eq!(older.transcript, None);
            assert_eq!(older.resumed_from, None);
        }

        #[test]
        fn a_session_without_the_fields_writes_none_of_their_keys() {
            let json = serde_json::to_value(session().body).unwrap();
            for key in ["folder", "conversation", "transcript", "resumed_from"] {
                assert!(json.get(key).is_none(), "{key}");
            }
        }
    }

    mod factory_build_session {
        use super::*;
        use crate::factory::RunId;

        fn built() -> Record<Session> {
            let mut record = session();
            record.body.run = Some(RunId::new("acme/widgets", 2056, 1).unwrap());
            record
        }

        #[test]
        fn a_session_with_its_run_round_trips_with_the_run_id() {
            let record = built();
            assert_round_trip(&record);
            let json = serde_json::to_value(&record.body).unwrap();
            assert_eq!(json["run"], "acme__widgets__2056__1");
        }

        #[test]
        fn a_session_written_before_the_run_reads_with_none() {
            let json = serde_json::json!({
                "id": SessionId::random(),
                "workspace": WorkspaceId::random(),
                "terminal": TerminalId::random(),
                "model": "claude-opus-5-5",
                "state": "working",
                "name": null,
                "since": null,
            });
            let older: Session = serde_json::from_value(json).unwrap();
            assert_eq!(older.run, None);
        }

        #[test]
        fn a_session_with_no_run_writes_no_run_key() {
            let json = serde_json::to_value(session().body).unwrap();
            assert!(json.get("run").is_none());
        }
    }

    mod ran_model {
        use super::*;

        #[test]
        fn a_session_with_its_ran_model_round_trips_with_the_version() {
            let mut record = session();
            record.body.ran_model = Some("claude-opus-5-6".into());
            assert_round_trip(&record);
            let json = serde_json::to_value(&record.body).unwrap();
            assert_eq!(json["ran_model"], "claude-opus-5-6");
        }

        #[test]
        fn a_session_written_before_the_ran_model_reads_with_none() {
            let json = serde_json::json!({
                "id": SessionId::random(),
                "workspace": WorkspaceId::random(),
                "terminal": TerminalId::random(),
                "model": "opus",
                "state": "working",
                "name": null,
                "since": null,
            });
            let older: Session = serde_json::from_value(json).unwrap();
            assert_eq!(older.ran_model, None);
            assert_eq!(older.model, "opus");
        }

        #[test]
        fn a_session_with_no_ran_model_writes_no_ran_model_key() {
            let json = serde_json::to_value(session().body).unwrap();
            assert!(json.get("ran_model").is_none());
        }
    }

    mod away {
        use super::*;
        use crate::ids::ScheduleId;
        use crate::units::EpochMs;

        #[test]
        fn a_session_with_an_origin_round_trips_with_its_kind_schedule_and_slot() {
            let schedule = ScheduleId::random();
            let mut record = session();
            record.body.origin = Some(Origin::Scheduled {
                schedule,
                slot: EpochMs(1_700_172_800_000),
            });
            assert_round_trip(&record);
            assert_eq!(
                serde_json::to_value(&record.body).unwrap()["origin"],
                serde_json::json!({
                    "kind": "scheduled",
                    "schedule": schedule,
                    "slot": 1_700_172_800_000_u64,
                })
            );
        }

        #[test]
        fn a_session_record_says_it_is_a_director_threads_only_when_it_is() {
            let mut record = session();
            let json = serde_json::to_value(&record.body).unwrap();
            assert!(json.get("director_thread").is_none(), "{json}");
            let read: Session = serde_json::from_value(json).unwrap();
            assert!(!read.director_thread);

            record.body.director_thread = true;
            let json = serde_json::to_value(&record.body).unwrap();
            assert_eq!(json["director_thread"], true);
            let read: Session = serde_json::from_value(json).unwrap();
            assert_eq!(read, record.body);
        }

        #[test]
        fn a_session_record_says_its_worker_cut_it_off_only_when_it_did() {
            let mut record = session();
            let json = serde_json::to_value(&record.body).unwrap();
            assert!(json.get("cut_off").is_none(), "{json}");
            let read: Session = serde_json::from_value(json).unwrap();
            assert!(!read.cut_off);

            record.body.cut_off = true;
            let json = serde_json::to_value(&record.body).unwrap();
            assert_eq!(json["cut_off"], true);
            let read: Session = serde_json::from_value(json).unwrap();
            assert_eq!(read, record.body);
        }

        #[test]
        fn a_session_without_an_origin_round_trips_and_writes_no_origin_key() {
            let record = session();
            assert_eq!(record.body.origin, None);
            assert_round_trip(&record);
            let json = serde_json::to_value(&record.body).unwrap();
            assert!(json.get("origin").is_none(), "{json}");
        }

        #[test]
        fn an_origin_this_build_does_not_know_parses_as_unknown() {
            let mut json = serde_json::to_value(session().body).unwrap();
            json["origin"] = serde_json::json!({ "kind": "webhook", "from": "ci" });
            let read: Session = serde_json::from_value(json).unwrap();
            assert_eq!(read.origin, Some(Origin::Unknown));
        }
    }

    mod review_session {
        use super::*;

        fn of(persona: &str) -> Record<Session> {
            let mut record = session();
            record.body.review = Some(ReviewSession {
                pull_request: Some(12),
                round: 3,
                persona: persona.into(),
                head: "a".repeat(40),
                ..ReviewSession::default()
            });
            record
        }

        #[test]
        fn the_record_says_the_pull_request_the_round_and_the_persona_the_checker_included() {
            for who in ["security", "checker"] {
                let record = of(who);
                let wire = serde_json::to_value(&record).unwrap();
                let review = &wire["body"]["review"];
                assert_eq!(review["pull_request"], 12);
                assert_eq!(review["round"], 3);
                assert_eq!(review["persona"], who);
                assert!(review.get("outcome").is_none());
                assert_round_trip(&record);
            }
        }

        #[test]
        fn a_record_from_before_still_parses_and_says_nothing_new() {
            let wire = serde_json::to_value(session()).unwrap();
            assert!(wire["body"].get("review").is_none());
            let read: Record<Session> = serde_json::from_value(wire).unwrap();
            assert_eq!(read.body.review, None);
        }

        #[test]
        fn how_a_review_ended_round_trips_and_a_later_builds_word_for_it_still_parses() {
            let mut record = of("security");
            for outcome in [ReviewOutcome::Finished, ReviewOutcome::Incomplete] {
                record.body.review.as_mut().unwrap().outcome = Some(outcome);
                assert_round_trip(&record);
            }
            let mut wire = serde_json::to_value(&record).unwrap();
            wire["body"]["review"]["outcome"] = "set aside".into();
            let read: Record<Session> = serde_json::from_value(wire).unwrap();
            assert_eq!(
                read.body.review.unwrap().outcome,
                Some(ReviewOutcome::Unknown)
            );
        }

        #[test]
        fn what_a_review_found_and_how_it_went_round_trip_and_are_left_out_while_unknown() {
            let quiet = serde_json::to_value(of("security").body.review).unwrap();
            for field in ["pr_round", "panel", "findings", "checked", "end"] {
                assert!(quiet.get(field).is_none(), "{field}");
            }
            let mut record = of("checker");
            record.body.review = Some(ReviewSession {
                pr_round: Some(2),
                panel: vec![ReviewPersona {
                    id: "security".into(),
                    name: "Security".into(),
                }],
                findings: Some(0),
                checked: Some(ReviewChecked {
                    kept: 2,
                    joined: 1,
                    dropped: 0,
                }),
                end: Some(ReviewEnd {
                    score: Some(4),
                    open: Some(2),
                    why: None,
                }),
                ..record.body.review.unwrap()
            });
            assert_round_trip(&record);
            let wire = serde_json::to_value(record.body.review).unwrap();
            assert_eq!(wire["findings"], 0);
            assert_eq!(
                wire["checked"],
                serde_json::json!({ "kept": 2, "joined": 1 })
            );
            assert_eq!(wire["end"], serde_json::json!({ "score": 4, "open": 2 }));
        }
    }

    mod session_account {
        use super::*;
        use crate::factory::IdentityKey;

        fn bound() -> Record<Session> {
            let mut record = session();
            record.body.account = Some(SessionAccount {
                identity: IdentityKey::new("4c1f0e1a-0000-4000-8000-000000000004", "a@example.com"),
                directory: "/home/tom/.local/share/foundry/accounts/7".into(),
                past_gateway: false,
            });
            record
        }

        #[test]
        fn an_account_past_the_gateway_round_trips_and_one_that_does_not_say_is_not() {
            let mut record = bound();
            let account = record.body.account.as_mut().unwrap();
            account.past_gateway = true;
            assert_eq!(
                serde_json::to_value(&*account).unwrap()["past_gateway"],
                true
            );
            assert_round_trip(&record);
            let read: SessionAccount =
                serde_json::from_str(r#"{"identity":"org/a@example.com","directory":"/a"}"#)
                    .unwrap();
            assert!(!read.past_gateway);
        }

        #[test]
        fn a_session_with_its_account_round_trips_with_the_identity_key_and_directory() {
            let record = bound();
            assert_round_trip(&record);
            let json = serde_json::to_value(&record.body).unwrap();
            assert_eq!(
                json["account"],
                serde_json::json!({
                    "identity": "4c1f0e1a-0000-4000-8000-000000000004/a@example.com",
                    "directory": "/home/tom/.local/share/foundry/accounts/7",
                })
            );
        }

        #[test]
        fn a_session_written_before_the_account_reads_with_none() {
            let json = serde_json::json!({
                "id": SessionId::random(),
                "workspace": WorkspaceId::random(),
                "terminal": TerminalId::random(),
                "model": "claude-opus-5-5",
                "state": "working",
                "name": null,
                "since": null,
            });
            let older: Session = serde_json::from_value(json).unwrap();
            assert_eq!(older.account, None);
        }

        #[test]
        fn a_session_with_no_account_writes_no_account_key() {
            let json = serde_json::to_value(session().body).unwrap();
            assert!(json.get("account").is_none());
        }

        #[test]
        fn a_session_from_a_later_build_with_more_account_fields_still_reads() {
            let mut json = serde_json::to_value(bound().body).unwrap();
            json["account"]["later"] = serde_json::json!(true);
            let read: Session = serde_json::from_value(json).unwrap();
            assert_eq!(read.account, bound().body.account);
        }
    }

    #[test]
    fn a_samples_byte_counts_are_bare_numbers_on_the_wire() {
        let text = r#"{"load_per_core":0.5,"free_memory":1,"free_disk":2,"sessions":3,"update_refused":null,"version":null,"update_ready":null}"#;
        let sample: MachineSample = serde_json::from_str(text).unwrap();
        assert_eq!(sample.free_memory, Bytes(1));
        assert_eq!(sample.free_data_volume, Bytes(2));
        assert_eq!(serde_json::to_string(&sample).unwrap(), text);
        assert_round_trip(&sample);
    }

    #[test]
    fn a_sample_with_no_version_and_no_ready_tag_reads_with_neither() {
        let json = serde_json::json!({
            "load_per_core": 0.5,
            "free_memory": 1,
            "free_disk": 2,
            "sessions": 3,
        });
        let sample: MachineSample = serde_json::from_value(json).unwrap();
        assert_eq!(sample.version, None);
        assert_eq!(sample.update_ready, None);
    }

    #[test]
    fn a_sample_with_a_version_and_a_ready_tag_round_trips_under_their_names() {
        let mut record = machine_sample();
        record.body.version = Some("0.9.0".into());
        record.body.update_ready = Some("v0.9.1".into());
        assert_round_trip(&record);
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["body"]["version"], "0.9.0");
        assert_eq!(json["body"]["update_ready"], "v0.9.1");
        assert_eq!(json["version"], u64::MAX);
        let back: Record<MachineSample> = serde_json::from_value(json).unwrap();
        assert_eq!(back.body.version.as_deref(), Some("0.9.0"));
        assert_eq!(back.body.update_ready.as_deref(), Some("v0.9.1"));
    }

    #[test]
    fn a_sample_with_archive_refusals_round_trips_under_their_names() {
        let mut record = machine_sample();
        let workspace = WorkspaceId::random();
        record.body.archive_refused = vec![ArchiveRefused {
            workspace,
            reason: "unpushed commits abc1234 more".into(),
        }];
        assert_round_trip(&record);
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(
            json["body"]["archive_refused"],
            serde_json::json!([{
                "workspace": workspace.to_string(),
                "reason": "unpushed commits abc1234 more",
            }])
        );
    }

    #[test]
    fn a_sample_from_before_archive_refusals_reads_with_none_and_writes_none() {
        let text = r#"{"load_per_core":0.5,"free_memory":1,"free_disk":2,"sessions":3,"update_refused":null,"version":null,"update_ready":null}"#;
        let sample: MachineSample = serde_json::from_str(text).unwrap();
        assert_eq!(sample.archive_refused, Vec::new());
        assert_eq!(serde_json::to_string(&sample).unwrap(), text);
    }

    #[test]
    fn a_terminal_with_an_unknown_exit_code_round_trips() {
        let mut record = terminal();
        record.body.exit_code = None;
        assert_round_trip(&record);
    }

    fn every_kind() -> Vec<AnyRecord> {
        vec![
            AnyRecord::Workspace(workspace()),
            AnyRecord::Terminal(terminal()),
            AnyRecord::Session(session()),
            AnyRecord::MachineSample(machine_sample()),
        ]
    }

    #[test]
    fn an_unknown_field_is_ignored() {
        let record = workspace();
        let mut json = serde_json::to_value(&record).unwrap();
        json["added_later"] = serde_json::json!(true);
        json["body"]["also_added_later"] = serde_json::json!("x");
        let back: Record<Workspace> = serde_json::from_value(json).unwrap();
        assert_eq!(back, record);
    }

    #[test]
    fn an_unknown_field_in_any_kind_of_record_or_its_body_is_ignored() {
        for record in every_kind() {
            let mut json = serde_json::to_value(&record).unwrap();
            json["added_later"] = serde_json::json!(1);
            json["body"]["also_added_later"] = serde_json::json!({ "x": [1, 2] });
            let back: AnyRecord = serde_json::from_value(json).unwrap();
            assert_eq!(back, record);
        }
    }

    #[test]
    fn every_kind_of_record_reads_from_its_wire_form() {
        let owner = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let a = "11111111-1111-4111-8111-111111111111";
        let b = "22222222-2222-4222-8222-222222222222";
        let c = "33333333-3333-4333-8333-333333333333";
        let id = |s: &str| s.parse::<uuid::Uuid>().unwrap();
        let wire = |kind: &str, body: String| {
            format!(
                r#"{{"kind":"{kind}","owner":"{owner}","version":5,"deleted":false,"body":{body}}}"#
            )
        };
        let cases = [
            (
                wire(
                    "workspace",
                    format!(
                        r#"{{"id":"{a}","project":"{b}","name":"n","branch":"b","base":"main"}}"#
                    ),
                ),
                AnyRecord::Workspace(Record {
                    owner: MachineId(id(owner)),
                    version: 5,
                    deleted: false,
                    body: Workspace {
                        id: WorkspaceId(id(a)),
                        project: ProjectId(id(b)),
                        name: "n".into(),
                        branch: "b".into(),
                        base: "main".into(),
                        setup: None,
                    },
                }),
            ),
            (
                wire(
                    "terminal",
                    format!(r#"{{"id":"{a}","workspace":"{b}","state":"exited","exit_code":-1}}"#),
                ),
                AnyRecord::Terminal(Record {
                    owner: MachineId(id(owner)),
                    version: 5,
                    deleted: false,
                    body: Terminal {
                        id: TerminalId(id(a)),
                        workspace: WorkspaceId(id(b)),
                        state: TerminalState::Exited,
                        exit_code: Some(-1),
                    },
                }),
            ),
            (
                wire(
                    "session",
                    format!(
                        r#"{{"id":"{a}","workspace":"{b}","terminal":"{c}","model":"m","state":"waiting_for_you"}}"#
                    ),
                ),
                AnyRecord::Session(Record {
                    owner: MachineId(id(owner)),
                    version: 5,
                    deleted: false,
                    body: Session {
                        id: SessionId(id(a)),
                        workspace: WorkspaceId(id(b)),
                        terminal: TerminalId(id(c)),
                        model: "m".into(),
                        state: SessionState::WaitingForYou,
                        ..Session::fixture()
                    },
                }),
            ),
            (
                wire(
                    "machine_sample",
                    r#"{"load_per_core":0.5,"free_memory":1,"free_disk":2,"sessions":3}"#
                        .to_string(),
                ),
                AnyRecord::MachineSample(Record {
                    owner: MachineId(id(owner)),
                    version: 5,
                    deleted: false,
                    body: MachineSample {
                        load_per_core: 0.5,
                        free_memory: Bytes(1),
                        free_data_volume: Bytes(2),
                        sessions: 3,
                        ..MachineSample::fixture()
                    },
                }),
            ),
        ];
        for (json, expected) in cases {
            let parsed: AnyRecord = serde_json::from_str(&json).expect(&json);
            assert_eq!(parsed, expected, "{json}");
        }
    }

    #[test]
    fn any_record_gives_its_owner_and_version() {
        for record in every_kind() {
            let json = serde_json::to_value(&record).unwrap();
            assert_eq!(record.owner().to_string(), json["owner"].as_str().unwrap());
            assert_eq!(record.version(), json["version"].as_u64().unwrap());
        }
    }

    fn with_version(record: &AnyRecord, owner: MachineId, version: u64) -> AnyRecord {
        let mut json = serde_json::to_value(record).unwrap();
        json["owner"] = serde_json::json!(owner);
        json["version"] = serde_json::json!(version);
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn any_record_supersedes_by_the_same_rule_as_record_for_every_kind() {
        for older in every_kind() {
            let owner = older.owner();
            let older = with_version(&older, owner, 7);
            let newer = with_version(&older, owner, 8);
            let other_owner = with_version(&older, MachineId::random(), 9);
            assert!(newer.supersedes(&older), "{newer:?}");
            assert!(!older.supersedes(&newer), "{older:?}");
            assert!(!older.supersedes(&older.clone()), "{older:?}");
            assert!(!other_owner.supersedes(&older), "{other_owner:?}");
            assert!(!older.supersedes(&other_owner), "{older:?}");
        }
    }

    #[test]
    fn a_sample_with_a_non_finite_load_cannot_be_written() {
        for load in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut record = machine_sample();
            record.body.load_per_core = load;
            assert!(serde_json::to_string(&record).is_err(), "{load}");
            assert!(
                serde_json::to_string(&AnyRecord::MachineSample(record)).is_err(),
                "{load}"
            );
        }
    }

    #[test]
    fn a_record_of_another_kind_never_supersedes() {
        let workspace = workspace();
        let mut session = session();
        session.owner = workspace.owner;
        session.version = workspace.version + 1;
        let workspace = AnyRecord::Workspace(workspace);
        let session = AnyRecord::Session(session);
        assert!(!session.supersedes(&workspace));
        assert!(!workspace.supersedes(&session));
    }

    #[test]
    fn an_unknown_kind_of_record_is_an_error_that_names_it() {
        let mut json = serde_json::to_value(AnyRecord::Workspace(workspace())).unwrap();
        json["kind"] = serde_json::json!("printer");
        assert!(parse_error::<AnyRecord>(&json.to_string()).contains("printer"));
    }

    #[test]
    fn an_unknown_state_inside_a_record_is_an_error_that_names_it() {
        let mut json = serde_json::to_value(session()).unwrap();
        json["body"]["state"] = serde_json::json!("dreaming");
        assert!(parse_error::<Record<Session>>(&json.to_string()).contains("dreaming"));
    }

    #[test]
    fn a_higher_version_from_the_same_owner_supersedes() {
        let older = workspace();
        let newer = Record {
            version: older.version + 1,
            ..older.clone()
        };
        assert!(newer.supersedes(&older));
        assert!(!older.supersedes(&newer));
    }

    #[test]
    fn an_equal_version_does_not_supersede() {
        let record = workspace();
        assert!(!record.supersedes(&record.clone()));
    }

    #[test]
    fn a_higher_version_from_another_owner_does_not_supersede() {
        let mine = workspace();
        let theirs = Record {
            owner: MachineId::random(),
            version: mine.version + 100,
            ..mine.clone()
        };
        assert!(!theirs.supersedes(&mine));
        assert!(!mine.supersedes(&theirs));
    }

    #[test]
    fn a_deleted_record_with_a_higher_version_supersedes_a_live_one() {
        let live = workspace();
        let deleted = Record {
            version: live.version + 1,
            deleted: true,
            ..live.clone()
        };
        assert!(deleted.supersedes(&live));
        assert!(!live.supersedes(&deleted));
    }

    #[test]
    fn records_with_different_ids_never_supersede_each_other() {
        let older = workspace();
        let newer = Record {
            version: older.version + 1,
            body: Workspace {
                id: WorkspaceId::random(),
                ..older.body.clone()
            },
            ..older.clone()
        };
        assert!(!newer.supersedes(&older));
        assert!(!older.supersedes(&newer));

        let older = terminal();
        let newer = Record {
            version: older.version + 1,
            body: Terminal {
                id: TerminalId::random(),
                ..older.body.clone()
            },
            ..older.clone()
        };
        assert!(!newer.supersedes(&older));

        let older = session();
        let newer = Record {
            version: older.version + 1,
            body: Session {
                id: SessionId::random(),
                ..older.body.clone()
            },
            ..older.clone()
        };
        assert!(!newer.supersedes(&older));
        assert!(
            !AnyRecord::Session(newer).supersedes(&AnyRecord::Session(older)),
            "any record"
        );
    }

    #[test]
    fn two_samples_from_one_owner_are_the_same_record() {
        let older = machine_sample();
        let newer = Record {
            version: older.version.saturating_sub(1),
            ..older.clone()
        };
        assert!(older.supersedes(&newer));
    }

    mod runs {
        use super::*;
        use crate::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
        use crate::state::SessionState;

        fn record(
            owner: MachineId,
            deleted: bool,
            workspace: WorkspaceId,
            state: SessionState,
        ) -> Record<Session> {
            Record {
                owner,
                version: 1,
                deleted,
                body: Session {
                    id: SessionId::random(),
                    workspace,
                    terminal: TerminalId::random(),
                    model: "sonnet".into(),
                    state,
                    ..Session::fixture()
                },
            }
        }

        #[test]
        fn a_session_runs_in_a_workspace_only_while_its_live_record_is_this_machines_and_there() {
            let (me, workspace) = (MachineId::random(), WorkspaceId::random());
            for state in [
                SessionState::Starting,
                SessionState::Working,
                SessionState::WaitingForYou,
                SessionState::Idle,
                SessionState::Stuck,
                SessionState::Unreachable,
            ] {
                assert!(
                    record(me, false, workspace, state).runs_in(me, workspace),
                    "{state:?}"
                );
            }
            for state in [SessionState::Finished, SessionState::Failed] {
                let ended = record(me, false, workspace, state);
                assert!(!ended.runs_on(me), "{state:?}");
                assert!(!ended.runs_in(me, workspace), "{state:?}");
            }
            let idle = SessionState::Idle;
            assert!(!record(MachineId::random(), false, workspace, idle).runs_in(me, workspace));
            assert!(!record(me, true, workspace, idle).runs_in(me, workspace));
            let elsewhere = record(me, false, WorkspaceId::random(), idle);
            assert!(elsewhere.runs_on(me));
            assert!(!elsewhere.runs_in(me, workspace));
        }
    }
}

#[cfg(test)]
mod agent_providers_tests {
    use super::tests::session;
    use super::*;
    use crate::assert_round_trip;

    #[test]
    fn a_session_with_no_provider_is_claude_s_and_a_claude_session_writes_none() {
        let session = session();
        assert_eq!(session.body.provider, Provider::Claude);
        let json = serde_json::to_value(&session).unwrap();
        assert!(json["body"].get("provider").is_none(), "{json}");
        assert_eq!(
            serde_json::from_value::<Record<Session>>(json).unwrap(),
            session
        );
    }

    #[test]
    fn a_codex_session_round_trips_and_a_later_provider_reads_as_unknown() {
        let mut codex = session();
        codex.body.provider = Provider::Codex;
        assert_round_trip(&codex);
        let mut json = serde_json::to_value(&codex).unwrap();
        assert_eq!(json["body"]["provider"], "codex", "{json}");
        json["body"]["provider"] = "gemini".into();
        let read: Record<Session> = serde_json::from_value(json).unwrap();
        assert_eq!(read.body.provider, Provider::Unknown);
    }
}
