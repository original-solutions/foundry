use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use foundry_proto::messages::{PROTOCOL, PeerMessage};
use foundry_proto::record::{MachineSample, Record, Session, Workspace};
use foundry_proto::settings::{Limits, Machine, Outcome, Overwritten, Project, Stamp, StampKey};
use futures::future::BoxFuture;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::factory::github::OtherKind;
use foundry_proto::factory::{
    FactoryBody, FactoryRecord, FactoryStatus, ForeignClaim, HeldUp, HeldUpKind, HostKind, LiveRun,
    NotHolding, ProjectFactory, RunId, Target,
};

fn setting_of(item: &Item) -> &str {
    item.id.rsplit_once('@').unwrap().0
}

#[test]
fn only_a_timeout_or_no_answer_from_github_is_a_no_answer() {
    let timeout = TrackerError::Timeout {
        command: "gh api".to_owned(),
        seconds: 30,
    };
    let silent = TrackerError::Other {
        kind: OtherKind::NoAnswer,
        message: "no answer".to_owned(),
    };
    let refused = TrackerError::Other {
        kind: OtherKind::Failed,
        message: "refused".to_owned(),
    };
    let auth = TrackerError::Auth {
        command: "gh api".to_owned(),
        stderr: "bad credentials".to_owned(),
    };
    assert!(no_answer(&timeout));
    assert!(no_answer(&silent));
    assert!(!no_answer(&refused));
    assert!(!no_answer(&auth));
}

#[test]
fn a_request_runs_here_carries_once_or_is_refused_once_carried() {
    let (me, other) = (MachineId::random(), MachineId::random());
    assert_eq!(acting_for(me, me, false), Acting::Here);
    assert_eq!(acting_for(me, me, true), Acting::Here);
    assert_eq!(acting_for(other, me, false), Acting::Carry(other));
    assert_eq!(acting_for(other, me, true), Acting::NoLonger);
}

use super::*;
use crate::clock::{Clock, FakeClock};
use crate::coordinator::CoordinatorError;
use crate::factory::github::fake::TextChecked;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::status::{Freshness, PassResults, build, not_holding};
use crate::sync::{Conn, Dialer};
use foundry_proto::hex::Hex;
use foundry_proto::units::{Bytes, EpochMs};

const GB: u64 = 1_000_000_000;

#[derive(Default)]
struct Marked {
    sessions: BTreeMap<SessionId, ProjectId>,
    workspaces: BTreeMap<WorkspaceId, ProjectId>,
}

impl Marks for Marked {
    fn factory_session(&self, session: SessionId) -> Option<ProjectId> {
        self.sessions.get(&session).copied()
    }

    fn factory_workspace(&self, workspace: WorkspaceId) -> Option<ProjectId> {
        self.workspaces.get(&workspace).copied()
    }
}

struct World {
    me: MachineId,
    peer: MachineId,
    records: Vec<AnyRecord>,
    settings: SharedSettings,
    online: BTreeSet<MachineId>,
    version: u64,
    statuses: BTreeMap<ProjectId, Vec<(MachineId, FactoryStatus)>>,
    quiet: Option<(Arc<Freshness>, Quiet)>,
    marked: Marked,
}

impl World {
    fn new() -> Self {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let machine = |id, name: &str| Machine {
            id,
            name: name.into(),
            address: "100.64.0.1".into(),
            key: Hex::default(),
        };
        Self {
            me,
            peer,
            records: Vec::new(),
            settings: SharedSettings {
                machines: vec![machine(me, "this-mac"), machine(peer, "trilogy-mac")],
                ..SharedSettings::default()
            },
            online: [me, peer].into(),
            version: 0,
            statuses: BTreeMap::new(),
            quiet: None,
            marked: Marked::default(),
        }
    }

    fn factory_project(&mut self, on: bool) -> ProjectId {
        let id = with_factory_on(self.me, &mut self.settings);
        self.turn(id, on);
        self.settings.priority = vec![self.me, self.peer];
        id
    }

    fn turn(&mut self, project: ProjectId, on: bool) {
        self.settings
            .project_factory
            .get_mut(&project)
            .expect("a factory project")
            .on = on;
        self.settings.seq += 1;
        self.settings.stamps.insert(
            StampKey::Setting(SettingKey::ProjectFactory(project)),
            Stamp {
                seq: self.settings.seq,
                by: self.me,
            },
        );
    }

    fn status(&mut self, writer: MachineId, status: FactoryStatus) {
        let held = self.statuses.entry(status.project).or_default();
        held.retain(|(w, _)| *w != writer);
        held.push((writer, status));
    }

    fn keep_freshness(&mut self) -> Arc<FakeClock> {
        let (clock, freshness, quiet) = fake_quiet();
        self.quiet = Some((freshness, quiet));
        clock
    }

    fn freshness(&self) -> &Freshness {
        &self.quiet.as_ref().expect("keep_freshness was called").0
    }

    fn record<T>(&mut self, owner: MachineId, deleted: bool, body: T) -> Record<T> {
        self.version += 1;
        Record {
            owner,
            version: self.version,
            deleted,
            body,
        }
    }

    fn put(&mut self, record: AnyRecord) {
        let same = |a: &AnyRecord, b: &AnyRecord| match (a, b) {
            (AnyRecord::Workspace(a), AnyRecord::Workspace(b)) => a.body.id == b.body.id,
            (AnyRecord::Terminal(a), AnyRecord::Terminal(b)) => a.body.id == b.body.id,
            (AnyRecord::Session(a), AnyRecord::Session(b)) => a.body.id == b.body.id,
            (AnyRecord::MachineSample(a), AnyRecord::MachineSample(b)) => a.owner == b.owner,
            _ => false,
        };
        self.records.retain(|held| !same(held, &record));
        self.records.push(record);
    }

    fn workspace(&mut self, owner: MachineId, setup: Option<TerminalId>) -> WorkspaceId {
        let id = WorkspaceId::random();
        self.put_workspace(owner, id, setup, false);
        id
    }

    fn put_workspace(
        &mut self,
        owner: MachineId,
        id: WorkspaceId,
        setup: Option<TerminalId>,
        deleted: bool,
    ) {
        let body = Workspace {
            id,
            project: ProjectId::random(),
            name: "fix login".into(),
            branch: "fix-login".into(),
            base: "main".into(),
            setup,
        };
        let record = self.record(owner, deleted, body);
        self.put(AnyRecord::Workspace(record));
    }

    fn terminal(
        &mut self,
        owner: MachineId,
        id: TerminalId,
        workspace: WorkspaceId,
        exited: Option<Option<i32>>,
        deleted: bool,
    ) {
        let body = Terminal {
            id,
            workspace,
            state: if exited.is_some() {
                TerminalState::Exited
            } else {
                TerminalState::Running
            },
            exit_code: exited.flatten(),
        };
        let record = self.record(owner, deleted, body);
        self.put(AnyRecord::Terminal(record));
    }

    fn session(&mut self, owner: MachineId, state: SessionState) -> Session {
        let workspace = self.workspace(owner, None);
        let terminal = TerminalId::random();
        self.terminal(owner, terminal, workspace, None, false);
        let body = Session {
            id: SessionId::random(),
            workspace,
            terminal,
            model: "opus".into(),
            state,
            ..Session::fixture()
        };
        self.put_session(owner, body.clone(), false);
        body
    }

    fn put_session(&mut self, owner: MachineId, body: Session, deleted: bool) {
        let record = self.record(owner, deleted, body);
        self.put(AnyRecord::Session(record));
    }

    fn sample(&mut self, owner: MachineId, free_disk: u64, refused: Option<&str>) {
        let body = MachineSample {
            load_per_core: 0.1,
            free_memory: Bytes(8 * GB),
            free_data_volume: Bytes(free_disk),
            update_refused: refused.map(str::to_owned),
            ..MachineSample::fixture()
        };
        let record = self.record(owner, false, body);
        self.put(AnyRecord::MachineSample(record));
    }

    fn items(&self) -> Vec<Item> {
        let fleet = Fleet {
            me: self.me,
            accounts: Vec::new(),
            records: self.records.clone(),
            settings: self.settings.clone(),
            online: self.online.clone(),
        };
        let factory = FactoryFleet {
            statuses: &self.statuses,
            quiet: self.quiet.as_ref().map(|(_, q)| q),
            marks: Some(&self.marked),
        };
        fleet_items(&fleet, &factory)
    }

    fn of(&self, kind: Kind) -> Vec<Item> {
        self.items()
            .into_iter()
            .filter(|i| i.kind == kind)
            .collect()
    }
}

#[test]
fn a_machine_not_heard_from_raises_machine_offline() {
    let mut world = World::new();
    world.online.remove(&world.peer);
    let items = world.of(Kind::MachineOffline);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("machine_offline:{}", world.peer));
    assert_eq!(item.machine, world.peer);
    assert_eq!(item.machine_name, "trilogy-mac");
    assert!(item.what.contains("trilogy-mac"), "{}", item.what);
    assert!(item.what.contains("15 seconds"), "{}", item.what);
    assert!(!item.todo.is_empty());
}

#[test]
fn a_machine_heard_from_again_clears_machine_offline() {
    let mut world = World::new();
    world.online.remove(&world.peer);
    assert_eq!(world.of(Kind::MachineOffline).len(), 1);
    world.online.insert(world.peer);
    assert!(world.of(Kind::MachineOffline).is_empty());
}

#[test]
fn a_stuck_session_raises_session_stuck() {
    let mut world = World::new();
    let session = world.session(world.peer, SessionState::Stuck);
    let items = world.of(Kind::SessionStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("session_stuck:{}", session.id));
    assert_eq!(items[0].machine, world.peer);
    assert_eq!(items[0].terminal, Some(session.terminal));
    assert!(items[0].what.contains("10 minutes"), "{}", items[0].what);
}

#[test]
fn output_or_an_event_or_the_end_of_the_session_clears_session_stuck() {
    for (state, deleted) in [
        (SessionState::Working, false),
        (SessionState::Idle, false),
        (SessionState::Finished, false),
        (SessionState::Stuck, true),
    ] {
        let mut world = World::new();
        let mut session = world.session(world.me, SessionState::Stuck);
        assert_eq!(world.of(Kind::SessionStuck).len(), 1);
        session.state = state;
        world.put_session(world.me, session, deleted);
        assert!(world.of(Kind::SessionStuck).is_empty(), "{state:?}");
    }
}

#[test]
fn a_session_waiting_for_you_raises_session_waiting() {
    let mut world = World::new();
    let session = world.session(world.me, SessionState::WaitingForYou);
    let items = world.of(Kind::SessionWaiting);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("session_waiting:{}", session.id));
    assert_eq!(item.machine_name, "this-mac");
    assert_eq!(item.terminal, Some(session.terminal));
    assert_eq!(
        item.what,
        "A session in fix login on this-mac is waiting for you"
    );
}

#[test]
fn an_answer_clears_session_waiting() {
    let mut world = World::new();
    let mut session = world.session(world.me, SessionState::WaitingForYou);
    assert_eq!(world.of(Kind::SessionWaiting).len(), 1);
    session.state = SessionState::Working;
    world.put_session(world.me, session, false);
    assert!(world.of(Kind::SessionWaiting).is_empty());
}

#[test]
fn a_failed_session_raises_session_failed_with_its_exit_code() {
    let mut world = World::new();
    let peer = world.peer;
    let session = world.session(peer, SessionState::Failed);
    world.terminal(
        peer,
        session.terminal,
        session.workspace,
        Some(Some(2)),
        false,
    );
    let items = world.of(Kind::SessionFailed);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("session_failed:{}", session.id));
    assert_eq!(items[0].terminal, Some(session.terminal));
    assert!(
        items[0].what.ends_with("failed (exit code 2)"),
        "{}",
        items[0].what
    );
}

#[test]
fn closing_its_terminal_clears_session_failed() {
    let mut world = World::new();
    let peer = world.peer;
    let session = world.session(peer, SessionState::Failed);
    assert_eq!(world.of(Kind::SessionFailed).len(), 1);
    world.terminal(
        peer,
        session.terminal,
        session.workspace,
        Some(Some(2)),
        true,
    );
    assert!(world.of(Kind::SessionFailed).is_empty());
}

mod offline_failed_session {
    use super::*;

    #[test]
    fn an_offline_owners_settled_failed_session_raises_no_session_failed() {
        let mut world = World::new();
        let peer = world.peer;
        let mut session = world.session(peer, SessionState::Failed);
        session.conversation = Some("4a7c1e2f-conversation".into());
        world.put_session(peer, session.clone(), false);
        assert_eq!(world.of(Kind::SessionFailed).len(), 1);

        world.online.remove(&peer);
        let held = world.records.clone();
        world.records = held
            .iter()
            .cloned()
            .map(|record| as_seen(record, &world.online))
            .collect();
        let kept = world.records.iter().any(|record| {
            matches!(record, AnyRecord::Session(r)
                    if r.body.id == session.id && r.body.state == SessionState::Failed)
        });
        assert!(kept, "{:?}", world.records);
        let items = world.of(Kind::SessionFailed);
        assert!(items.is_empty(), "{items:?}");

        world.online.insert(peer);
        world.records = held;
        let items = world.of(Kind::SessionFailed);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("session_failed:{}", session.id));
    }
}

#[test]
fn a_session_in_any_other_state_raises_nothing() {
    let mut world = World::new();
    for state in [
        SessionState::Starting,
        SessionState::Working,
        SessionState::Idle,
        SessionState::Finished,
        SessionState::Unreachable,
    ] {
        world.session(world.me, state);
    }
    assert!(world.items().is_empty(), "{:?}", world.items());
}

fn setup_exited(world: &mut World, code: Option<i32>) -> (WorkspaceId, TerminalId) {
    let terminal = TerminalId::random();
    let workspace = world.workspace(world.peer, Some(terminal));
    world.terminal(world.peer, terminal, workspace, Some(code), false);
    (workspace, terminal)
}

#[test]
fn a_setup_terminal_that_exits_non_zero_raises_setup_failed() {
    for code in [Some(3), None] {
        let mut world = World::new();
        let (workspace, terminal) = setup_exited(&mut world, code);
        let items = world.of(Kind::SetupFailed);
        assert_eq!(items.len(), 1, "{code:?}: {items:?}");
        assert_eq!(items[0].id, format!("setup_failed:{workspace}"));
        assert_eq!(items[0].machine, world.peer);
        assert_eq!(items[0].terminal, Some(terminal));
        assert!(items[0].what.contains("fix login"), "{}", items[0].what);
    }
}

#[test]
fn a_setup_that_runs_or_passes_raises_nothing() {
    let mut world = World::new();
    setup_exited(&mut world, Some(0));
    let running = TerminalId::random();
    let workspace = world.workspace(world.peer, Some(running));
    world.terminal(world.peer, running, workspace, None, false);
    assert!(world.of(Kind::SetupFailed).is_empty());
}

#[test]
fn archiving_the_workspace_clears_setup_failed() {
    let mut world = World::new();
    let (workspace, terminal) = setup_exited(&mut world, Some(3));
    assert_eq!(world.of(Kind::SetupFailed).len(), 1);
    world.put_workspace(world.peer, workspace, Some(terminal), true);
    assert!(world.of(Kind::SetupFailed).is_empty());
}

#[test]
fn closing_the_setup_terminal_clears_setup_failed() {
    let mut world = World::new();
    let (workspace, terminal) = setup_exited(&mut world, Some(3));
    assert_eq!(world.of(Kind::SetupFailed).len(), 1);
    world.terminal(world.peer, terminal, workspace, Some(Some(3)), true);
    assert!(world.of(Kind::SetupFailed).is_empty());
}

fn limit_disk(world: &mut World, machine: MachineId, min_free_disk: u64) {
    world.settings.limits.insert(
        machine,
        Limits {
            max_sessions: 4,
            max_load_per_core: 1.0,
            min_free_disk: Bytes(min_free_disk),
        },
    );
}

#[test]
fn free_disk_under_the_limit_raises_disk_low() {
    let mut world = World::new();
    let peer = world.peer;
    limit_disk(&mut world, peer, 10 * GB);
    world.sample(world.peer, 8 * GB, None);
    let items = world.of(Kind::DiskLow);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("disk_low:{}", world.peer));
    assert_eq!(
        items[0].what,
        "trilogy-mac: free disk 8.0 GB under limit 10.0 GB"
    );
}

#[test]
fn free_disk_under_the_fleets_limit_raises_disk_low_on_a_machine_with_none_of_its_own() {
    let mut world = World::new();
    world.settings.fleet_limits = Some(Limits {
        min_free_disk: Bytes(50 * GB),
        ..Limits::NONE
    });
    world.sample(world.peer, 10 * GB, None);
    let items = world.of(Kind::DiskLow);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].what,
        "trilogy-mac: free disk 10.0 GB under limit 50.0 GB"
    );
}

#[test]
fn free_disk_back_over_the_limit_clears_disk_low() {
    let mut world = World::new();
    let peer = world.peer;
    limit_disk(&mut world, peer, 10 * GB);
    world.sample(world.peer, 8 * GB, None);
    assert_eq!(world.of(Kind::DiskLow).len(), 1);
    world.sample(world.peer, 12 * GB, None);
    assert!(world.of(Kind::DiskLow).is_empty());
}

#[test]
fn a_machine_over_its_session_or_load_limit_is_not_low_on_disk() {
    let mut world = World::new();
    let peer = world.peer;
    limit_disk(&mut world, peer, 10 * GB);
    let body = MachineSample {
        load_per_core: 3.0,
        free_memory: Bytes(8 * GB),
        free_data_volume: Bytes(100 * GB),
        sessions: 9,
        ..MachineSample::fixture()
    };
    let record = world.record(peer, false, body);
    world.put(AnyRecord::MachineSample(record));
    assert!(world.of(Kind::DiskLow).is_empty(), "{:?}", world.items());
}

#[test]
fn a_machine_with_no_limits_is_never_low_on_disk() {
    let mut world = World::new();
    world.sample(world.peer, 1, None);
    assert!(world.of(Kind::DiskLow).is_empty());
}

mod cleanup_failed {
    use super::*;

    fn failing(world: &mut World, machine: MachineId, cleanup_failed: u32) {
        let body = MachineSample {
            cleanup_failed,
            ..MachineSample::fixture()
        };
        let record = world.record(machine, false, body);
        world.put(AnyRecord::MachineSample(record));
    }

    #[test]
    fn a_machine_whose_cleanups_keep_failing_raises_cleanup_failed() {
        let mut world = World::new();
        let peer = world.peer;
        failing(&mut world, peer, 3);
        let items = world.of(Kind::CleanupFailed);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("cleanup_failed:{peer}"));
        assert_eq!(items[0].machine, peer);
        assert_eq!(
            items[0].title.as_deref(),
            Some("Cleanup failed on trilogy-mac")
        );
        assert_eq!(
            items[0].detail.as_deref(),
            Some("Foundry could not delete 3 folders and keeps trying.")
        );
    }

    #[test]
    fn one_folder_is_named_in_the_singular() {
        let mut world = World::new();
        let peer = world.peer;
        failing(&mut world, peer, 1);
        assert_eq!(
            world.of(Kind::CleanupFailed)[0].detail.as_deref(),
            Some("Foundry could not delete 1 folder and keeps trying.")
        );
    }

    #[test]
    fn the_item_goes_when_a_newer_sample_counts_none() {
        let mut world = World::new();
        let peer = world.peer;
        failing(&mut world, peer, 2);
        assert_eq!(world.of(Kind::CleanupFailed).len(), 1);
        failing(&mut world, peer, 0);
        assert!(world.of(Kind::CleanupFailed).is_empty());
    }

    #[test]
    fn a_removed_sample_raises_nothing() {
        let mut world = World::new();
        let peer = world.peer;
        let body = MachineSample {
            cleanup_failed: 2,
            ..MachineSample::fixture()
        };
        let record = world.record(peer, true, body);
        world.put(AnyRecord::MachineSample(record));
        assert!(world.of(Kind::CleanupFailed).is_empty());
    }
}

fn overwrite_project(world: &mut World) -> (SettingKey, Project) {
    let project = Project {
        id: ProjectId::random(),
        name: "foundry".into(),
        repo: "https://tom:hunter2@github.com/o/foundry.git".into(),
        login: None,
    };
    let key = SettingKey::Project(project.id);
    world.settings.overwritten.insert(
        key.clone(),
        Overwritten {
            kept: Some(SettingValue::Project(project.clone())),
            lost: None,
            lost_stamp: Stamp {
                seq: 3,
                by: world.peer,
            },
        },
    );
    (key, project)
}

#[test]
fn an_overwritten_setting_raises_setting_overwritten_with_both_values_and_no_password() {
    let mut world = World::new();
    let (key, project) = overwrite_project(&mut world);
    let lost = Project {
        name: "foundry-old".into(),
        repo: "https://github.com/o/old.git".into(),
        ..project
    };
    world.settings.overwritten.get_mut(&key).unwrap().lost = Some(SettingValue::Project(lost));
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    let Stamp { seq, by } = world.settings.overwritten[&key].lost_stamp;
    assert_eq!(item.id, format!("setting_overwritten:{key}@{seq}.{by}"));
    assert_eq!(item.machine, world.peer);
    assert!(item.what.contains("the project foundry"), "{}", item.what);
    assert!(
        item.what
            .contains("kept foundry (https://***@github.com/o/foundry.git)"),
        "{}",
        item.what
    );
    assert!(
        item.what
            .contains("replaced foundry-old (https://github.com/o/old.git)"),
        "{}",
        item.what
    );
    let text = serde_json::to_string(item).unwrap();
    assert!(!text.contains("hunter2"), "{text}");
}

#[test]
fn an_overwritten_value_that_was_removed_or_is_limits_or_an_order_reads_plainly() {
    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let limits = Limits {
        max_sessions: 4,
        max_load_per_core: 1.5,
        min_free_disk: Bytes(10 * GB),
    };
    world.settings.overwritten.insert(
        SettingKey::Limits(peer),
        Overwritten {
            kept: Some(SettingValue::Limits(limits)),
            lost: None,
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    world.settings.overwritten.insert(
        SettingKey::Priority,
        Overwritten {
            kept: Some(SettingValue::Priority(vec![me, peer])),
            lost: Some(SettingValue::Priority(vec![peer, me])),
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    let limits = items.iter().find(|i| i.id.contains("limits")).unwrap();
    assert!(
        limits.what.contains(
            "kept at most 4 sessions, load per core under 1.5, 10.0 GB free disk; \
                 replaced removed"
        ),
        "{}",
        limits.what
    );
    let order = items
        .iter()
        .find(|i| setting_of(i).ends_with("priority"))
        .unwrap();
    assert!(
        order
            .what
            .contains("kept this-mac, trilogy-mac; replaced trilogy-mac, this-mac"),
        "{}",
        order.what
    );
}

mod overwritten_allowed_machines {
    use foundry_proto::factory::ProjectFactory;

    use super::*;

    #[test]
    fn a_lost_list_is_read_by_the_machines_names() {
        let world = World::new();
        let fleet = Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        };
        let listed = |machines: BTreeSet<MachineId>| {
            value_text(
                &fleet,
                Some(&SettingValue::ProjectFactory(ProjectFactory {
                    on: true,
                    machines,
                    ..Default::default()
                })),
            )
        };
        assert_eq!(listed(BTreeSet::new()), "on");
        let name = fleet.name(world.peer);
        assert_eq!(
            listed([world.peer].into()),
            format!("on, allowed machines {name}")
        );
        assert!(!name.contains(&world.peer.to_string()), "{name}");
    }

    #[test]
    fn two_values_that_differ_only_in_a_project_s_own_director_words_read_differently() {
        use foundry_proto::settings::{
            DirectorResponses, DisputedFindingMode, ProjectNeedsInfo, StuckRetryMode,
        };

        let world = World::new();
        let fleet = Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        };
        let own = |director_responses| {
            let factory = ProjectFactory {
                director_responses,
                ..Default::default()
            };
            value_text(&fleet, Some(&SettingValue::ProjectFactory(factory)))
        };
        assert_eq!(own(DirectorResponses::default()), "off");
        assert_eq!(
            own(DirectorResponses {
                needs_info: Some(ProjectNeedsInfo::Off),
                ..Default::default()
            }),
            "off, own needs info off"
        );
        assert_eq!(
            own(DirectorResponses {
                needs_info: Some(ProjectNeedsInfo::Draft),
                stuck_retry: Some(StuckRetryMode::Send),
                disputed_finding: Some(DisputedFindingMode::Rule),
            }),
            "off, own needs info draft, own retry send, own disputed finding rule"
        );
    }

    #[test]
    fn two_values_that_differ_only_in_what_a_project_owns_or_follows_read_differently() {
        use foundry_proto::factory::{FactorySettings, Follows, Priority, ProjectDefaults};

        let world = World::new();
        let fleet = Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        };
        let own = |factory: ProjectFactory| {
            value_text(&fleet, Some(&SettingValue::ProjectFactory(factory)))
        };
        assert_eq!(
            own(ProjectFactory {
                model: "sonnet".into(),
                ..Default::default()
            }),
            "off, own model sonnet"
        );
        assert_eq!(
            own(ProjectFactory {
                effort: "low".into(),
                priority: Priority::High,
                ..Default::default()
            }),
            "off, high priority, own effort low"
        );
        assert_eq!(
            own(ProjectFactory {
                follows: Follows::ALL,
                ..Default::default()
            }),
            "off, follows the default login, factory, priority"
        );
        assert_eq!(
            own(ProjectFactory {
                follows: Follows {
                    priority: true,
                    ..Follows::default()
                },
                ..Default::default()
            }),
            "off, follows the default priority"
        );
        let fleets = |defaults: Option<ProjectDefaults>| {
            value_text(
                &fleet,
                Some(&SettingValue::Factory(FactorySettings {
                    project_defaults: defaults,
                    ..FactorySettings::default()
                })),
            )
        };
        let without = fleets(None);
        for (defaults, said) in [
            (
                ProjectDefaults {
                    login: "ops".into(),
                    on: true,
                    priority: Priority::Low,
                },
                "projects default to login ops, enabled, low priority",
            ),
            (
                ProjectDefaults::default(),
                "projects default to no login, disabled, normal priority",
            ),
        ] {
            assert_eq!(fleets(Some(defaults)), format!("{without}, {said}"));
        }
    }
}

#[test]
fn an_overwritten_merge_queue_shows_what_was_kept_and_what_was_replaced() {
    use foundry_proto::factory::{MergeQueue, ProjectQueue};

    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let fleet = Fleet {
        me,
        accounts: Vec::new(),
        records: Vec::new(),
        settings: world.settings.clone(),
        online: BTreeSet::new(),
    };
    let queued = |merge_queue, release_manager| {
        value_text(
            &fleet,
            Some(&SettingValue::ProjectQueue(ProjectQueue {
                merge_queue,
                release_manager,
            })),
        )
    };
    assert_eq!(queued(MergeQueue::Off, true), "off, Release Manager on");
    assert_eq!(
        queued(MergeQueue::Press, true),
        "on press, Release Manager on"
    );
    assert_eq!(
        queued(MergeQueue::Auto, false),
        "automatic, Release Manager off"
    );

    let project = Project {
        id: ProjectId::random(),
        name: "foundry".into(),
        repo: "https://github.com/o/foundry.git".into(),
        login: None,
    };
    world.settings.projects.push(project.clone());
    let key = SettingKey::ProjectQueue(project.id);
    world.settings.overwritten.insert(
        key.clone(),
        Overwritten {
            kept: Some(SettingValue::ProjectQueue(ProjectQueue {
                merge_queue: MergeQueue::Press,
                release_manager: true,
            })),
            lost: Some(SettingValue::ProjectQueue(ProjectQueue {
                merge_queue: MergeQueue::Auto,
                release_manager: false,
            })),
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        setting_of(&items[0]).ends_with(&format!(":{key}")),
        "{items:?}"
    );
    let what = &items[0].what;
    assert!(
        what.contains(
            "edited the merge queue of the project foundry: kept on press, Release Manager \
                 on; replaced automatic, Release Manager off"
        ),
        "{what}"
    );

    world.settings.projects.clear();
    let what = &world.of(Kind::SettingOverwritten)[0].what;
    assert!(
        what.contains("edited the merge queue of a project: kept"),
        "{what}"
    );
}

#[test]
fn an_overwritten_factory_setting_reads_plainly() {
    use foundry_proto::factory::{FactorySettings, ProjectFactory};

    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let project = Project {
        id: ProjectId::random(),
        name: "foundry".into(),
        repo: "https://github.com/o/foundry.git".into(),
        login: None,
    };
    world.settings.projects.push(project.clone());
    world.settings.overwritten.insert(
        SettingKey::Factory,
        Overwritten {
            kept: Some(SettingValue::Factory(FactorySettings {
                paused: true,
                ..FactorySettings::default()
            })),
            lost: Some(SettingValue::Factory(FactorySettings::default())),
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    world.settings.overwritten.insert(
        SettingKey::ProjectFactory(project.id),
        Overwritten {
            kept: Some(SettingValue::ProjectFactory(ProjectFactory {
                on: true,
                logins: vec!["rawphp".into(), "octocat".into()],
                paused: false,
                ..Default::default()
            })),
            lost: Some(SettingValue::ProjectFactory(ProjectFactory {
                on: false,
                logins: vec![],
                paused: true,
                ..Default::default()
            })),
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    let gone = ProjectId::random();
    world.settings.overwritten.insert(
        SettingKey::ProjectFactory(gone),
        Overwritten {
            kept: None,
            lost: Some(SettingValue::ProjectFactory(ProjectFactory::default())),
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 3, "{items:?}");
    let fleet = items
        .iter()
        .find(|i| setting_of(i).ends_with(":factory"))
        .unwrap();
    assert!(
        fleet.what.contains(
            "edited the factory settings: kept claims paused, 3 runs, 2 gates, a pass \
                 every 30 s, feedback every 600 s, opus at high effort; replaced 3 runs, 2 \
                 gates, a pass every 30 s, feedback every 600 s, opus at high effort"
        ),
        "{}",
        fleet.what
    );
    let one = items
        .iter()
        .find(|i| setting_of(i).ends_with(&format!("factory:{}", project.id)))
        .unwrap();
    assert!(
        one.what.contains(
            "edited the factory of the project foundry: kept on as rawphp, octocat; replaced off, \
                 claims paused"
        ),
        "{}",
        one.what
    );
    let unknown = items
        .iter()
        .find(|i| setting_of(i).ends_with(&format!("factory:{gone}")))
        .unwrap();
    assert!(
        unknown
            .what
            .contains("edited the factory of a project: kept removed; replaced off"),
        "{}",
        unknown.what
    );
}

#[test]
fn an_overwritten_host_setting_reads_plainly() {
    use foundry_proto::factory::{
        HostKind, HostOptions, HostSettings, ProjectHost, VimsOptions, VimsSettings,
    };

    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let project = Project {
        id: ProjectId::random(),
        name: "portal".into(),
        repo: "https://github.com/o/portal.git".into(),
        login: None,
    };
    world.settings.projects.push(project.clone());
    world.settings.overwritten.insert(
        SettingKey::ProjectHost(project.id),
        Overwritten {
            kept: Some(SettingValue::ProjectHost(ProjectHost {
                on: true,
                paused: false,
                login: "tomkaczocha".into(),
                options: HostOptions::Vims(VimsOptions {
                    template: "portal".into(),
                    gate_template: "portal-gate".into(),
                }),
            })),
            lost: Some(SettingValue::ProjectHost(ProjectHost {
                on: false,
                paused: true,
                login: String::new(),
                options: HostOptions::Vims(VimsOptions::default()),
            })),
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    let gone = ProjectId::random();
    world.settings.overwritten.insert(
        SettingKey::ProjectHost(gone),
        Overwritten {
            kept: None,
            lost: Some(SettingValue::ProjectHost(ProjectHost {
                on: false,
                paused: false,
                login: String::new(),
                options: HostOptions::Vims(VimsOptions::default()),
            })),
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    world.settings.overwritten.insert(
        SettingKey::Host(HostKind::Vims),
        Overwritten {
            kept: Some(SettingValue::Host(HostSettings::Vims(VimsSettings {
                login: "tomkaczocha".into(),
                ..VimsSettings::default()
            }))),
            lost: Some(SettingValue::Host(HostSettings::Vims(VimsSettings {
                login: String::new(),
                vcpu_limit: 8,
                relay: false,
            }))),
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 3, "{items:?}");
    let unknown = items
        .iter()
        .find(|i| setting_of(i).ends_with(&format!("host:{gone}")))
        .unwrap();
    assert!(
        unknown
            .what
            .contains("edited the host of a project: kept removed; replaced vims off"),
        "{}",
        unknown.what
    );
    let fleet = items
        .iter()
        .find(|i| setting_of(i).ends_with(":host:vims"))
        .unwrap();
    assert!(
        fleet.what.contains(
            "edited the vims host settings: kept as tomkaczocha, 8 vCPU; replaced 8 vCPU"
        ),
        "{}",
        fleet.what
    );
    let one = items
        .iter()
        .find(|i| setting_of(i).ends_with(&format!("host:{}", project.id)))
        .unwrap();
    assert!(
        one.what.contains(
            "edited the host of the project portal: kept vims on as tomkaczocha, template \
                 portal, gate template portal-gate; replaced vims off, claims paused"
        ),
        "{}",
        one.what
    );
}

#[test]
fn an_overwritten_schedule_is_labelled_by_its_name_and_shows_when_and_where() {
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::settings::{Day, Hour, Minute, Schedule, When};

    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let schedule = |name: &str, when: When, paused: bool| Schedule {
        id: ScheduleId::random(),
        project: ProjectId::random(),
        base: None,
        name: name.into(),
        model: "opus".into(),
        prompt: "a prompt that must not be shown".into(),
        when,
        zone: "Australia/Brisbane".into(),
        paused,
        armed: EpochMs(1),
        fired: None,
        effort: None,
        limit_minutes: None,
        on_limit: None,
        limit_stamp: Stamp::NONE,
    };
    let held = schedule(
        "triage",
        When::Weekday {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(0).unwrap(),
        },
        false,
    );
    world.settings.schedules.insert(held.id, held.clone());
    world.settings.overwritten.insert(
        SettingKey::Schedule(held.id),
        Overwritten {
            kept: Some(SettingValue::Schedule(Schedule {
                name: "kept name".into(),
                ..held.clone()
            })),
            lost: Some(SettingValue::Schedule(Schedule {
                name: "lost name".into(),
                when: When::Week {
                    day: Day::Mon,
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(5).unwrap(),
                },
                paused: true,
                ..held.clone()
            })),
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    let removed = schedule(
        "nightly",
        When::Day {
            hour: Hour::new(23).unwrap(),
            minute: Minute::new(30).unwrap(),
        },
        false,
    );
    world.settings.overwritten.insert(
        SettingKey::Schedule(removed.id),
        Overwritten {
            kept: None,
            lost: Some(SettingValue::Schedule(removed.clone())),
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let unknown = ScheduleId::random();
    world.settings.overwritten.insert(
        SettingKey::Schedule(unknown),
        Overwritten {
            kept: None,
            lost: None,
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 3, "{items:?}");
    let find = |id: ScheduleId| {
        items
            .iter()
            .find(|i| setting_of(i).ends_with(&format!("schedule:{id}")))
            .unwrap()
    };
    assert!(
        find(held.id).what.contains(
            "edited the schedule triage: kept kept name \u{b7} Weekdays at 09:00 \u{b7} \
                 Australia/Brisbane; replaced lost name \u{b7} Every Monday at 09:05 \u{b7} \
                 Australia/Brisbane \u{b7} paused"
        ),
        "{}",
        find(held.id).what
    );
    assert!(
        find(removed.id).what.contains(
            "edited the schedule nightly: kept removed; replaced nightly \u{b7} Every day \
                 at 23:30 \u{b7} Australia/Brisbane"
        ),
        "{}",
        find(removed.id).what
    );
    assert!(
        find(unknown)
            .what
            .contains("edited a schedule: kept removed; replaced removed"),
        "{}",
        find(unknown).what
    );
    for item in &items {
        assert!(!item.what.contains("must not be shown"), "{}", item.what);
    }
}

#[test]
fn an_overwritten_skill_is_labelled_by_its_name_and_shows_size_and_the_start_of_its_digest() {
    use foundry_proto::ids::SkillId;
    use foundry_proto::settings::Skill;

    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let skill = |name: &str, digest: &str, size: u64| Skill {
        id: SkillId::random(),
        name: name.into(),
        description: "a description that must not be shown".into(),
        digest: digest.repeat(64),
        size,
        files: 3,
    };
    let held = skill("weekly-deps", "a", 4096);
    world.settings.skills.insert(held.id, held.clone());
    world.settings.overwritten.insert(
        SettingKey::Skill(held.id),
        Overwritten {
            kept: Some(SettingValue::Skill(Skill {
                name: "kept-name".into(),
                ..held.clone()
            })),
            lost: Some(SettingValue::Skill(Skill {
                name: "lost-name".into(),
                digest: "b".repeat(64),
                size: 10,
                ..held.clone()
            })),
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    let removed = skill("nightly", "c", 7);
    world.settings.overwritten.insert(
        SettingKey::Skill(removed.id),
        Overwritten {
            kept: None,
            lost: Some(SettingValue::Skill(removed.clone())),
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let unknown = SkillId::random();
    world.settings.overwritten.insert(
        SettingKey::Skill(unknown),
        Overwritten {
            kept: None,
            lost: None,
            lost_stamp: Stamp { seq: 2, by: peer },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 3, "{items:?}");
    let find = |id: SkillId| {
        items
            .iter()
            .find(|i| setting_of(i).ends_with(&format!("skill:{id}")))
            .unwrap()
    };
    assert!(
        find(held.id).what.contains(
            "edited the skill weekly-deps: kept kept-name \u{b7} 4096 \u{b7} aaaaaaaa; \
                 replaced lost-name \u{b7} 10 \u{b7} bbbbbbbb"
        ),
        "{}",
        find(held.id).what
    );
    assert!(
        find(removed.id).what.contains(
            "edited the skill nightly: kept removed; replaced nightly \u{b7} 7 \u{b7} cccccccc"
        ),
        "{}",
        find(removed.id).what
    );
    assert!(
        find(unknown)
            .what
            .contains("edited a skill: kept removed; replaced removed"),
        "{}",
        find(unknown).what
    );
    for item in &items {
        assert!(!item.what.contains("must not be shown"), "{}", item.what);
        assert!(!item.what.contains("aaaaaaaaa"), "{}", item.what);
    }
}

#[test]
fn a_skill_digest_with_a_multibyte_character_across_byte_eight_prints_its_first_eight_characters() {
    use foundry_proto::ids::SkillId;
    use foundry_proto::settings::Skill;

    let world = World::new();
    let fleet = Fleet {
        me: world.me,
        accounts: Vec::new(),
        records: Vec::new(),
        settings: world.settings.clone(),
        online: BTreeSet::new(),
    };
    let skill = Skill {
        id: SkillId::random(),
        name: "odd".into(),
        description: "d".into(),
        digest: format!("abcdefg\u{e9}{}", "z".repeat(10)),
        size: 5,
        files: 1,
    };
    let text = value_text(&fleet, Some(&SettingValue::Skill(skill)));
    assert_eq!(text, "odd \u{b7} 5 \u{b7} abcdefg\u{e9}");
}

#[test]
fn an_overwritten_limit_left_blank_follows_the_fleet_on_a_machine_and_is_none_for_the_fleet() {
    let mut world = World::new();
    let (me, peer) = (world.me, world.peer);
    let limits = Limits {
        max_sessions: 3,
        ..Limits::NONE
    };
    for key in [SettingKey::Limits(peer), SettingKey::FleetLimits] {
        world.settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Limits(limits.clone())),
                lost: None,
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
    }
    let items = world.of(Kind::SettingOverwritten);
    let said = |key: &str| {
        let item = items
            .iter()
            .find(|item| setting_of(item).ends_with(key))
            .unwrap();
        item.what.clone()
    };
    let own = said(&SettingKey::Limits(peer).to_string());
    assert!(
        own.contains("kept at most 3 sessions, the fleet's load limit, the fleet's disk limit"),
        "{own}"
    );
    let fleet = said(&SettingKey::FleetLimits.to_string());
    assert!(
        fleet.contains("kept at most 3 sessions, no load limit, no disk limit"),
        "{fleet}"
    );
}

mod detailed_sessions {
    use super::*;

    #[test]
    fn an_overwritten_switch_says_which_way_was_kept_and_which_was_replaced() {
        let on = Some(SettingValue::DetailedSessions);
        for (kept, lost, said) in [
            (on.clone(), None, "kept on; replaced off"),
            (None, on.clone(), "kept off; replaced on"),
        ] {
            let mut world = World::new();
            let by = world.me;
            let lost_stamp = Stamp { seq: 2, by };
            world.settings.overwritten.insert(
                SettingKey::DetailedSessions,
                Overwritten {
                    kept,
                    lost,
                    lost_stamp,
                },
            );
            let items = world.of(Kind::SettingOverwritten);
            let [item] = &items[..] else {
                panic!("{items:?}")
            };
            assert!(item.what.contains(said), "{}", item.what);
            assert!(
                item.what.contains("the detailed sessions setting"),
                "{}",
                item.what
            );
        }
    }
}

mod limit_left_blank {
    use super::*;
    use foundry_proto::settings::Limits;
    use foundry_proto::units::Bytes;

    fn text(limits: Limits) -> String {
        let world = World::new();
        let fleet = Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        };
        value_text(&fleet, Some(&SettingValue::Limits(limits)))
    }

    #[test]
    fn a_limit_at_its_no_limit_value_reads_as_no_limit_in_its_place() {
        assert_eq!(
            text(Limits {
                max_sessions: 0,
                max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                min_free_disk: Limits::NO_MIN_FREE_DISK,
            }),
            "at most 0 sessions, no load limit, no disk limit"
        );
        assert_eq!(
            text(Limits {
                max_sessions: Limits::NO_MAX_SESSIONS,
                max_load_per_core: 2.0,
                min_free_disk: Limits::NO_MIN_FREE_DISK,
            }),
            "no session limit, load per core under 2, no disk limit"
        );
        assert_eq!(
            text(Limits {
                max_sessions: Limits::NO_MAX_SESSIONS,
                max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                min_free_disk: Bytes(5_000_000_000),
            }),
            "no session limit, no load limit, 5.0 GB free disk"
        );
    }

    #[test]
    fn limits_that_are_all_set_read_as_before() {
        assert_eq!(
            text(Limits {
                max_sessions: 4,
                max_load_per_core: 1.5,
                min_free_disk: Bytes(10_000_000_000),
            }),
            "at most 4 sessions, load per core under 1.5, 10.0 GB free disk"
        );
    }
}

mod kind_names {
    use super::*;

    #[test]
    fn a_kind_is_named_as_serde_names_it() {
        for (kind, name) in [
            (Kind::ClaudeLoggedOut, "claude_logged_out"),
            (Kind::RunNeedsInfo, "run_needs_info"),
        ] {
            assert_eq!(kind.to_string(), name);
            assert_eq!(serde_json::to_value(kind).unwrap(), name);
        }
    }
}

mod claude_logged_out;

mod review_gate {
    use foundry_proto::settings::{PersonaEdit, PromptText, ReviewGateSettings};

    use super::*;

    #[test]
    fn overwritten_review_personas_are_counted_and_no_prompt_is_shown() {
        let mut world = World::new();
        let by = world.me;
        let edit = PersonaEdit {
            on: Some(false),
            prompt: Some(PromptText("Look for hunter2.".into())),
        };
        let kept = ReviewGateSettings {
            personas: [("security".to_owned(), edit)].into(),
            shared: Some(PromptText("Say hunter2.".into())),
            ..ReviewGateSettings::default()
        };
        let lost = ReviewGateSettings {
            checker: Some(PromptText("Doubt hunter2.".into())),
            ..ReviewGateSettings::default()
        };
        world.settings.overwritten.insert(
            SettingKey::ReviewGate,
            Overwritten {
                kept: Some(SettingValue::ReviewGate(kept)),
                lost: Some(SettingValue::ReviewGate(lost)),
                lost_stamp: Stamp { seq: 2, by },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        let what = &items[0].what;
        assert!(what.contains("the review personas"), "{what}");
        assert!(
            what.contains(
                "kept 9 personas on \u{b7} 2 edited prompts; replaced 10 personas on \u{b7} 1 \
                 edited prompt"
            ),
            "{what}"
        );
        assert!(!format!("{items:?}").contains("hunter2"));
    }
}

mod lesson_setting {
    use foundry_proto::ids::{LessonId, SessionId};
    use foundry_proto::settings::Lesson;

    use super::*;

    const SECRET: &str = "- never quote this lesson text";

    fn lesson(n: u8, skill: &str) -> Lesson {
        Lesson {
            id: LessonId([n; 16]),
            skill: skill.into(),
            text: SECRET.into(),
            session: SessionId::random(),
            project: None,
            at: 1,
            exported: false,
        }
    }

    fn fleet_of(world: &World) -> Fleet {
        Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        }
    }

    #[test]
    fn an_overwritten_lesson_is_labelled_by_its_skill_and_never_quotes_the_lesson() {
        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let held = lesson(1, "weekly-deps");
        world.settings.lessons.insert(held.id, held.clone());
        world.settings.overwritten.insert(
            SettingKey::Lesson(held.id),
            Overwritten {
                kept: Some(SettingValue::Lesson(lesson(1, "kept-skill"))),
                lost: Some(SettingValue::Lesson(lesson(1, "lost-skill"))),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let removed = lesson(2, "nightly");
        world.settings.overwritten.insert(
            SettingKey::Lesson(removed.id),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::Lesson(removed.clone())),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let unknown = LessonId([3; 16]);
        world.settings.overwritten.insert(
            SettingKey::Lesson(unknown),
            Overwritten {
                kept: None,
                lost: None,
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 3, "{items:?}");
        let find = |id: LessonId| {
            items
                .iter()
                .find(|i| setting_of(i).ends_with(&format!("lesson:{id}")))
                .unwrap()
        };
        assert!(
            find(held.id).what.contains(
                "edited a lesson for weekly-deps: kept a lesson for kept-skill; \
                     replaced a lesson for lost-skill"
            ),
            "{}",
            find(held.id).what
        );
        assert!(
            find(removed.id).what.contains(
                "edited a lesson for nightly: kept removed; replaced a lesson for nightly"
            ),
            "{}",
            find(removed.id).what
        );
        assert!(
            find(unknown)
                .what
                .contains("edited a skill lesson: kept removed; replaced removed"),
            "{}",
            find(unknown).what
        );
        for item in &items {
            assert!(!item.what.contains(SECRET), "{}", item.what);
            assert!(!item.what.contains("never quote"), "{}", item.what);
        }
    }

    #[test]
    fn an_overwritten_lesson_not_held_is_labelled_by_the_skill_of_its_kept_value() {
        let mut world = World::new();
        let id = LessonId([4; 16]);
        world.settings.overwritten.insert(
            SettingKey::Lesson(id),
            Overwritten {
                kept: Some(SettingValue::Lesson(lesson(4, "kept-skill"))),
                lost: Some(SettingValue::Lesson(lesson(4, "lost-skill"))),
                lost_stamp: Stamp {
                    seq: 2,
                    by: world.peer,
                },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            items[0].what.contains("edited a lesson for kept-skill:"),
            "{}",
            items[0].what
        );
    }

    #[test]
    fn a_lesson_value_reads_as_a_lesson_for_its_skill_and_never_as_its_text() {
        let world = World::new();
        let fleet = fleet_of(&world);
        let text = value_text(
            &fleet,
            Some(&SettingValue::Lesson(lesson(1, "weekly-deps"))),
        );
        assert_eq!(text, "a lesson for weekly-deps");
        let exported = Lesson {
            exported: true,
            ..lesson(1, "weekly-deps")
        };
        assert_eq!(
            value_text(&fleet, Some(&SettingValue::Lesson(exported))),
            "a lesson for weekly-deps"
        );
    }
}

mod account_setting {
    use foundry_proto::factory::{IdentityKey, Provider};
    use foundry_proto::settings::SessionDefaults;

    use super::*;

    fn who(n: u8) -> IdentityKey {
        IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
    }

    fn overwritten(world: &mut World, key: SettingKey, kept: SettingValue, lost: SettingValue) {
        let by = world.peer;
        world.settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(kept),
                lost: Some(lost),
                lost_stamp: Stamp { seq: 2, by },
            },
        );
    }

    #[test]
    fn each_overwritten_account_setting_is_named_with_both_of_its_values() {
        let mut world = World::new();
        let claude = Provider::Claude;
        overwritten(
            &mut world,
            SettingKey::AccountOrder(claude),
            SettingValue::AccountOrder(vec![who(2), who(1)]),
            SettingValue::AccountOrder(Vec::new()),
        );
        overwritten(
            &mut world,
            SettingKey::AccountDisabled(claude),
            SettingValue::AccountDisabled([who(1)].into()),
            SettingValue::AccountDisabled([who(1), who(2)].into()),
        );
        overwritten(
            &mut world,
            SettingKey::AccountRemoved(claude),
            SettingValue::AccountRemoved([who(3)].into()),
            SettingValue::AccountRemoved(BTreeSet::new()),
        );
        overwritten(
            &mut world,
            SettingKey::AccountDefaults,
            SettingValue::AccountDefaults(SessionDefaults {
                provider: claude.as_str().into(),
                model: "sonnet".into(),
                effort: "max".into(),
            }),
            SettingValue::AccountDefaults(SessionDefaults {
                provider: claude.as_str().into(),
                model: "opus".into(),
                effort: "high".into(),
            }),
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 4, "{items:?}");
        let find = |key: &str| {
            items
                .iter()
                .find(|item| setting_of(item).ends_with(key))
                .unwrap_or_else(|| panic!("{key} in {items:?}"))
                .what
                .clone()
        };
        for (key, text) in [
            (
                "account_order:claude",
                "edited the claude account order: kept acme/dev2@acme.dev, \
                     acme/dev1@acme.dev; replaced none",
            ),
            (
                "account_disabled:claude",
                "edited the disabled claude accounts: kept acme/dev1@acme.dev; replaced \
                     acme/dev1@acme.dev, acme/dev2@acme.dev",
            ),
            (
                "account_removed:claude",
                "edited the removed claude accounts: kept acme/dev3@acme.dev; replaced none",
            ),
            (
                "account_defaults",
                "edited the session defaults: kept claude sonnet at max effort; replaced \
                     claude opus at high effort",
            ),
        ] {
            let what = find(key);
            assert!(what.contains(text), "{what}");
        }
    }
}

mod council_list {
    use foundry_proto::settings::{CouncilLens, CouncilSeat, CouncilSettings, LensSeat};

    #[test]
    fn seats_that_share_a_lens_are_numbered() {
        let of = |lenses: &[CouncilLens]| {
            super::super::council_line(&CouncilSettings::of(
                lenses
                    .iter()
                    .map(|lens| LensSeat {
                        lens: *lens,
                        seat: CouncilSeat {
                            model: Some("opus".into()),
                            effort: Some("high".into()),
                            ..CouncilSeat::default()
                        },
                    })
                    .collect(),
            ))
        };
        assert_eq!(
            of(&[
                CouncilLens::ShippingRisk,
                CouncilLens::Intent,
                CouncilLens::ShippingRisk
            ]),
            "shipping risk 1: opus at high \u{b7} intent: opus at high \u{b7} \
                 shipping risk 2: opus at high"
        );
    }
}

mod council {
    use super::*;
    use foundry_proto::settings::CouncilSeat;

    #[test]
    fn an_overwritten_council_setting_is_named_with_both_of_its_values() {
        let mut world = World::new();
        let by = world.peer;
        let seat = |model: Option<&str>, effort: Option<&str>| CouncilSeat {
            agent: None,
            codex: None,
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
            account: None,
        };
        world.settings.overwritten.insert(
            SettingKey::Council,
            Overwritten {
                kept: Some(SettingValue::Council(
                    CouncilSettings::default()
                        .with(
                            foundry_proto::settings::CouncilLens::Correctness,
                            seat(Some("opus"), Some("high")),
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::ShippingRisk,
                            seat(None, None),
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::Intent,
                            seat(None, Some("low")),
                        ),
                )),
                lost: Some(SettingValue::Council(
                    CouncilSettings::default()
                        .with(
                            foundry_proto::settings::CouncilLens::Correctness,
                            seat(None, None),
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::ShippingRisk,
                            seat(Some("sonnet"), None),
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::Intent,
                            seat(None, None),
                        ),
                )),
                lost_stamp: Stamp { seq: 2, by },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(setting_of(&items[0]).ends_with("council"), "{items:?}");
        let what = &items[0].what;
        assert!(
            what.contains(
                "edited the council setting: kept correctness: opus at high \u{b7} \
                     shipping risk: Factory's model at Factory's effort \u{b7} intent: \
                     Factory's model at low; replaced correctness: Factory's model at \
                     Factory's effort \u{b7} shipping risk: sonnet at Factory's effort \u{b7} \
                     intent: Factory's model at Factory's effort"
            ),
            "{what}"
        );
    }

    mod multi_provider_seats {
        use super::*;
        use foundry_proto::factory::{AgentModel, Provider};
        use foundry_proto::settings::SeatAgent;

        fn on(provider: Provider, model: &str, effort: Option<&str>) -> CouncilSeat {
            CouncilSeat {
                agent: Some(SeatAgent {
                    provider,
                    model: model.to_owned(),
                    effort: effort.map(str::to_owned),
                }),
                codex: None,
                model: Some("opus".to_owned()),
                effort: Some("max".to_owned()),
                account: None,
            }
        }

        #[test]
        fn a_seat_is_named_by_the_agent_it_runs_on_with_its_stored_claude_model_beside_it() {
            let codex = CouncilSeat {
                agent: None,
                codex: Some(AgentModel {
                    model: "gpt-5.6-codex".to_owned(),
                    effort: "xhigh".to_owned(),
                }),
                model: Some("opus".to_owned()),
                effort: Some("max".to_owned()),
                account: None,
            };
            assert_eq!(
                council_line(
                    &CouncilSettings::default()
                        .with(
                            foundry_proto::settings::CouncilLens::Correctness,
                            on(Provider::Grok, "grok-4.5", Some("high"))
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::ShippingRisk,
                            on(Provider::Antigravity, "gemini-3.6-pro", None)
                        )
                        .with(foundry_proto::settings::CouncilLens::Intent, codex)
                ),
                "correctness: Grok grok-4.5 at high (Claude: opus at max) \u{b7} shipping \
                     risk: Antigravity gemini-3.6-pro (Claude: opus at max) \u{b7} intent: Codex \
                     gpt-5.6-codex at xhigh (Claude: opus at max)"
            );
        }

        #[test]
        fn a_seat_with_part_of_a_claude_choice_names_factorys_for_the_rest_and_none_adds_nothing() {
            let holding = |model: Option<&str>, effort: Option<&str>| CouncilSeat {
                model: model.map(str::to_owned),
                effort: effort.map(str::to_owned),
                ..on(Provider::Grok, "grok-4.5", Some("high"))
            };
            assert_eq!(
                council_line(
                    &CouncilSettings::default()
                        .with(
                            foundry_proto::settings::CouncilLens::Correctness,
                            holding(Some("opus"), None)
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::ShippingRisk,
                            holding(None, Some("max"))
                        )
                        .with(
                            foundry_proto::settings::CouncilLens::Intent,
                            holding(None, None)
                        )
                ),
                "correctness: Grok grok-4.5 at high (Claude: opus at Factory's effort) \u{b7} \
                     shipping risk: Grok grok-4.5 at high (Claude: Factory's model at max) \u{b7} \
                     intent: Grok grok-4.5 at high"
            );
        }

        #[test]
        fn two_values_that_differ_only_in_a_stored_claude_model_read_differently() {
            let line = |model: &str| {
                council_line(&CouncilSettings::default().with(
                    foundry_proto::settings::CouncilLens::Intent,
                    CouncilSeat {
                        model: Some(model.to_owned()),
                        ..on(Provider::Grok, "grok-4.5", Some("high"))
                    },
                ))
            };
            assert_ne!(line("opus"), line("sonnet"));
        }

        #[test]
        fn two_values_that_differ_only_in_a_seats_agent_read_differently() {
            let line = |provider| {
                council_line(&CouncilSettings::default().with(
                    foundry_proto::settings::CouncilLens::Intent,
                    on(provider, "shared-model", Some("high")),
                ))
            };
            assert_ne!(line(Provider::Grok), line(Provider::Antigravity));
        }
    }
}

mod release_manager {
    use super::*;

    fn asks_in(name: &str) -> Vec<String> {
        asks_on(name, "")
    }

    fn asks_on(name: &str, branch: &str) -> Vec<String> {
        let mut world = World::new();
        let session = world.session(world.me, SessionState::WaitingForYou);
        let body = Workspace {
            id: session.workspace,
            project: ProjectId::random(),
            name: name.to_owned(),
            branch: branch.to_owned(),
            base: "main".into(),
            setup: None,
        };
        let record = world.record(world.me, false, body);
        world.put(AnyRecord::Workspace(record));
        world
            .of(Kind::SessionWaiting)
            .into_iter()
            .map(|item| item.what)
            .collect()
    }

    #[test]
    fn a_waiting_session_reads_as_release_manager() {
        let name = crate::factory::runs::progress::release_manager_name();
        assert_eq!(
            asks_in(&name),
            ["A session in Release Manager on this-mac is waiting for you"]
        );
    }

    #[test]
    fn a_person_s_workspace_of_that_name_keeps_it() {
        let name = crate::factory::runs::progress::release_manager_name();
        assert_eq!(
            asks_on(&name, "release-manager"),
            [format!(
                "A session in {name} on this-mac is waiting for you"
            )]
        );
    }

    #[test]
    fn another_workspace_keeps_its_own_name() {
        for name in ["fac/12-1", "release-manager"] {
            assert_eq!(
                asks_in(name),
                [format!(
                    "A session in {name} on this-mac is waiting for you"
                )]
            );
        }
    }
}

mod director;

#[test]
fn every_stored_schedule_item_is_shown_even_when_its_two_values_read_the_same() {
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::settings::{Hour, Minute, Schedule, When};

    let mut world = World::new();
    let me = world.me;
    let schedule = Schedule {
        id: ScheduleId::random(),
        project: ProjectId::random(),
        base: None,
        name: "triage".into(),
        model: "opus".into(),
        prompt: "a prompt".into(),
        when: When::Weekday {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(0).unwrap(),
        },
        zone: "Australia/Brisbane".into(),
        paused: false,
        armed: EpochMs(0),
        fired: None,
        effort: None,
        limit_minutes: None,
        on_limit: None,
        limit_stamp: Stamp::NONE,
    };
    world
        .settings
        .schedules
        .insert(schedule.id, schedule.clone());
    let item = |kept: Option<Schedule>, lost: Option<Schedule>| Overwritten {
        kept: kept.map(SettingValue::Schedule),
        lost: lost.map(SettingValue::Schedule),
        lost_stamp: Stamp { seq: 2, by: me },
    };
    let shown = |world: &World| {
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        items[0].what.clone()
    };
    for lost in [
        schedule.clone(),
        Schedule {
            fired: Some(EpochMs(500)),
            armed: EpochMs(700),
            ..schedule.clone()
        },
    ] {
        world.settings.overwritten.insert(
            SettingKey::Schedule(schedule.id),
            item(Some(schedule.clone()), Some(lost)),
        );
        assert!(shown(&world).contains("the schedule triage"));
    }
    let paused = Schedule {
        paused: true,
        ..schedule.clone()
    };
    world.settings.overwritten.insert(
        SettingKey::Schedule(schedule.id),
        item(Some(schedule.clone()), Some(paused.clone())),
    );
    assert!(
            shown(&world).contains(
                "edited the schedule triage: kept triage \u{b7} Weekdays at 09:00 \u{b7} \
                 Australia/Brisbane; replaced triage \u{b7} Weekdays at 09:00 \u{b7} Australia/Brisbane \u{b7} paused"
            ),
            "{}",
            shown(&world)
        );
    world.settings.overwritten.insert(
        SettingKey::Schedule(schedule.id),
        item(None, Some(schedule.clone())),
    );
    assert_eq!(world.of(Kind::SettingOverwritten).len(), 1);
    world.settings.overwritten.insert(
        SettingKey::Schedule(schedule.id),
        item(Some(schedule.clone()), None),
    );
    assert_eq!(world.of(Kind::SettingOverwritten).len(), 1);
}

#[test]
fn a_schedule_in_words_reads_each_shape() {
    use foundry_proto::settings::{Day, Hour, Minute, When};
    for (when, words) in [
        (
            When::Day {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            "Every day at 09:00",
        ),
        (
            When::Weekday {
                hour: Hour::new(0).unwrap(),
                minute: Minute::new(5).unwrap(),
            },
            "Weekdays at 00:05",
        ),
        (
            When::Week {
                day: Day::Mon,
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            "Every Monday at 09:00",
        ),
        (
            When::Week {
                day: Day::Sun,
                hour: Hour::new(23).unwrap(),
                minute: Minute::new(59).unwrap(),
            },
            "Every Sunday at 23:59",
        ),
    ] {
        assert_eq!(when_in_words(&when), words);
    }
    for (day, name) in [
        (Day::Tue, "Tuesday"),
        (Day::Wed, "Wednesday"),
        (Day::Thu, "Thursday"),
        (Day::Fri, "Friday"),
        (Day::Sat, "Saturday"),
    ] {
        let when = When::Week {
            day,
            hour: Hour::new(1).unwrap(),
            minute: Minute::new(2).unwrap(),
        };
        assert_eq!(when_in_words(&when), format!("Every {name} at 01:02"));
    }
}

#[test]
fn a_dismissed_setting_clears_setting_overwritten() {
    let mut world = World::new();
    let (key, _) = overwrite_project(&mut world);
    assert_eq!(world.of(Kind::SettingOverwritten).len(), 1);
    world.settings.overwritten.remove(&key);
    assert!(world.of(Kind::SettingOverwritten).is_empty());
}

#[test]
fn a_refused_tag_raises_update_refused_for_every_machine() {
    let mut world = World::new();
    world.sample(world.me, 100 * GB, Some("v0.2.0"));
    world.sample(world.peer, 100 * GB, Some("v0.3.0"));
    let items = world.of(Kind::UpdateRefused);
    assert_eq!(items.len(), 2, "{items:?}");
    let peer = items.iter().find(|i| i.machine == world.peer).unwrap();
    assert_eq!(peer.id, format!("update_refused:{}", world.peer));
    assert!(peer.what.contains("v0.3.0"), "{}", peer.what);
}

#[test]
fn a_sample_without_a_refused_tag_clears_update_refused() {
    let mut world = World::new();
    world.sample(world.peer, 100 * GB, Some("v0.2.0"));
    assert_eq!(world.of(Kind::UpdateRefused).len(), 1);
    world.sample(world.peer, 100 * GB, None);
    assert!(world.of(Kind::UpdateRefused).is_empty());
}

const MINUTE: Duration = Duration::from_secs(60);

fn fake_quiet() -> (Arc<FakeClock>, Arc<Freshness>, Quiet) {
    let clock = Arc::new(FakeClock::new());
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let freshness = Arc::new(Freshness::new(dyn_clock.clone()));
    let quiet = Quiet::new(dyn_clock, freshness.clone());
    (clock, freshness, quiet)
}

fn run(issue: u64) -> RunId {
    RunId::new("o/foundry", issue, 1).unwrap()
}

fn holding(project: ProjectId, generation: u64, pass: u64) -> FactoryStatus {
    build(PassResults {
        generation,
        pass,
        ..PassResults::new(project)
    })
}

fn held_up(issue: u64, kind: HeldUpKind, reason: &str) -> HeldUp {
    HeldUp {
        draft: None,
        code: None,
        run: run(issue),
        kind,
        reason: reason.into(),
        workspaces: vec![],
        pr_url: None,
        session: None,
        retryable: true,
        approved_at: Some(APPROVED.into()),
        machine: None,
        held_since: None,
        title: None,
        resume: None,
        decision: None,
    }
}

fn not_retryable(issue: u64, kind: HeldUpKind) -> HeldUp {
    HeldUp {
        retryable: false,
        ..held_up(issue, kind, "the issue text was changed during the build")
    }
}

#[test]
fn a_stuck_run_in_the_believed_status_raises_run_stuck() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status
        .held_up
        .push(held_up(12, HeldUpKind::Stuck, "the gate failed 3 times"));
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("run_stuck:{}", run(12)));
    assert_eq!(item.machine, world.peer);
    assert_eq!(item.machine_name, "trilogy-mac");
    assert!(item.what.contains("o/foundry#12"), "{}", item.what);
    assert!(
        item.what.contains("the gate failed 3 times"),
        "{}",
        item.what
    );
    assert!(!item.todo.is_empty());
    assert!(world.of(Kind::RunNeedsInfo).is_empty());
}

#[test]
fn a_stuck_run_names_the_machine_its_last_session_ran_on() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.held_up.push(HeldUp {
        machine: Some(Target::Machine(world.peer)),
        ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
    });
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0]
            .what
            .contains("The factory's run of o/foundry#12 on trilogy-mac is stuck: "),
        "{}",
        items[0].what
    );
}

#[test]
fn a_stuck_run_names_the_machine_it_ran_on_not_the_peer_that_reports_it() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.held_up.push(HeldUp {
        machine: Some(Target::Machine(world.me)),
        ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
    });
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0].what.contains("on this-mac is stuck"),
        "{}",
        items[0].what
    );
    assert!(!items[0].what.contains("trilogy-mac"), "{}", items[0].what);
}

#[test]
fn a_stuck_run_on_a_machine_the_settings_do_not_name_names_its_id() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    let gone = MachineId(uuid::Uuid::from_u128(
        0xa1b2_c3d4_e5f6_4718_a93a_4b5c_6d7e_8f90,
    ));
    assert!(world.settings.machines.iter().all(|m| m.id != gone));
    status.held_up.push(HeldUp {
        machine: Some(Target::Machine(gone)),
        ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
    });
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0].what.contains(&format!("on {gone} is stuck: ")),
        "{}",
        items[0].what
    );
}

#[test]
fn a_stuck_run_on_a_host_names_the_host_as_the_ledger_writes_it() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.held_up.push(HeldUp {
        machine: Some(Target::Host(HostKind::Vims)),
        ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
    });
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert!(
        items[0].what.contains("on vims is stuck"),
        "{}",
        items[0].what
    );
}

#[test]
fn a_stuck_run_from_a_peer_that_names_no_machine_raises_the_item_as_before() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status
        .held_up
        .push(held_up(12, HeldUpKind::Stuck, "the gate failed 3 times"));
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert!(
        items[0]
            .what
            .starts_with("The factory's run of o/foundry#12 is stuck: "),
        "{}",
        items[0].what
    );
}

fn stuck_todo(reason: &str) -> String {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.held_up.push(held_up(12, HeldUpKind::Stuck, reason));
    world.status(world.peer, status);
    let items = world.of(Kind::RunStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    items[0].todo.clone()
}

#[test]
fn a_run_stuck_at_its_time_limit_says_to_continue_from_its_branch() {
    let todo = "Check how far the run's branch got. To continue from it, move the issue to \
                    factory:ready without editing the issue text";
    assert_eq!(stuck_todo(crate::factory::messages::TIME_LIMIT), todo);
    assert_eq!(
        stuck_todo(
            "the run passed its time limit (180 min worked; last session activity 2 min \
                 before the stop)"
        ),
        todo
    );
}

#[test]
fn a_run_stuck_on_a_waiting_session_says_to_read_the_last_comment_and_answer_it() {
    use crate::factory::runs::{Stop, building::SESSION_WAITING, recorded_reason};
    let todo = "Read the factory's last comment on the issue, answer it there or fix the \
                    cause, then move the issue out of factory:stuck";
    assert_eq!(stuck_todo(SESSION_WAITING), todo);
    let asked = recorded_reason(&Stop {
        reason: SESSION_WAITING.into(),
        session_text: Some("Which login should I use?".into()),
        ..Stop::default()
    });
    assert_eq!(stuck_todo(&asked), todo);
}

#[test]
fn a_run_stuck_on_a_failed_model_request_says_to_clear_its_cause_and_continue_its_branch() {
    use crate::factory::messages::{MODEL_REQUEST_FAILED, output_reason};
    let todo = "Read the API error in the factory's last comment on the issue. Once its cause \
                    has cleared, move the issue to factory:ready without editing the issue text \
                    to continue from the run's branch";
    assert_eq!(stuck_todo(MODEL_REQUEST_FAILED), todo);
    assert_eq!(
        stuck_todo(&output_reason(
            MODEL_REQUEST_FAILED,
            "API Error: Request rejected (429)"
        )),
        todo
    );
}

#[test]
fn a_run_stuck_for_any_other_reason_says_to_read_the_last_comment() {
    let todo = "Read the factory's last comment on the issue, fix the cause, then move the \
                    issue out of factory:stuck";
    assert_eq!(stuck_todo("the gate failed 3 times"), todo);
    assert_eq!(
        stuck_todo("the gate failed: the run passed its time limit"),
        todo
    );
}

mod stuck_code {
    use foundry_proto::factory::StuckCode;

    use super::*;
    use crate::factory::messages::{MODEL_REQUEST_FAILED, TIME_LIMIT};
    use crate::factory::runs::building::SESSION_WAITING;

    const TIME_LIMIT_TODO: &str = "Check how far the run's branch got. To continue from it, \
                                       move the issue to factory:ready without editing the issue \
                                       text";
    const WAITING_TODO: &str = "Read the factory's last comment on the issue, answer it there \
                                    or fix the cause, then move the issue out of factory:stuck";
    const MODEL_REQUEST_TODO: &str = "Read the API error in the factory's last comment on the \
                                          issue. Once its cause has cleared, move the issue to \
                                          factory:ready without editing the issue text to \
                                          continue from the run's branch";
    const OTHER_TODO: &str = "Read the factory's last comment on the issue, fix the cause, \
                                  then move the issue out of factory:stuck";

    const UNSURE_TODO: &str = "Answer the Director's question on the run's card on the Flow \
                                   board, or as the factory's last comment on the issue says";

    fn coded_todo(code: Option<StuckCode>, reason: &str) -> String {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(HeldUp {
            code,
            ..held_up(12, HeldUpKind::Stuck, reason)
        });
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        items[0].todo.clone()
    }

    #[test]
    fn the_time_limit_code_says_to_continue_from_the_branch_whatever_the_reason_says() {
        for reason in ["the run was stopped", SESSION_WAITING, MODEL_REQUEST_FAILED] {
            assert_eq!(
                coded_todo(Some(StuckCode::TimeLimit), reason),
                TIME_LIMIT_TODO,
                "{reason}"
            );
        }
    }

    #[test]
    fn a_run_that_waits_for_an_answer_says_to_answer_its_question_whatever_the_reason_says() {
        for reason in [TIME_LIMIT, SESSION_WAITING, MODEL_REQUEST_FAILED, "unsure"] {
            assert_eq!(
                coded_todo(Some(StuckCode::ArbiterUnsure), reason),
                UNSURE_TODO,
                "{reason}"
            );
        }
    }

    #[test]
    fn the_waiting_code_says_to_read_the_last_comment_and_answer_it_whatever_the_reason_says() {
        for reason in [
            "the session asked a question",
            TIME_LIMIT,
            MODEL_REQUEST_FAILED,
        ] {
            assert_eq!(
                coded_todo(Some(StuckCode::SessionWaiting), reason),
                WAITING_TODO,
                "{reason}"
            );
        }
    }

    #[test]
    fn the_model_request_code_says_to_clear_its_cause_and_continue_whatever_the_reason_says() {
        for reason in ["the model said no", TIME_LIMIT, SESSION_WAITING] {
            assert_eq!(
                coded_todo(Some(StuckCode::SessionApiError), reason),
                MODEL_REQUEST_TODO,
                "{reason}"
            );
        }
    }

    #[test]
    fn any_other_code_says_to_read_the_last_comment_whatever_the_reason_says() {
        for code in [
            StuckCode::SessionGone,
            StuckCode::GateSessionWaited,
            StuckCode::Other("time-limit-ish".into()),
        ] {
            for reason in [TIME_LIMIT, SESSION_WAITING, MODEL_REQUEST_FAILED] {
                assert_eq!(
                    coded_todo(Some(code.clone()), reason),
                    OTHER_TODO,
                    "{code} {reason}"
                );
            }
        }
    }

    #[test]
    fn a_status_without_a_code_falls_back_to_the_opening_words_of_the_reason() {
        assert_eq!(coded_todo(None, TIME_LIMIT), TIME_LIMIT_TODO);
        assert_eq!(coded_todo(None, SESSION_WAITING), WAITING_TODO);
        assert_eq!(coded_todo(None, MODEL_REQUEST_FAILED), MODEL_REQUEST_TODO);
        assert_eq!(coded_todo(None, "the gate failed 3 times"), OTHER_TODO);
    }
}

#[test]
fn a_run_stuck_item_is_retryable_only_when_the_factory_says_its_run_is_and_recorded_its_approval() {
    let unapproved = HeldUp {
        approved_at: None,
        machine: None,
        ..held_up(12, HeldUpKind::Stuck, "no")
    };
    for (held, retryable) in [
        (held_up(12, HeldUpKind::Stuck, "no"), true),
        (not_retryable(12, HeldUpKind::Stuck), false),
        (unapproved, false),
    ] {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(held);
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].retryable, retryable);
    }
}

#[test]
fn a_run_needs_info_item_is_never_retryable() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status
        .held_up
        .push(held_up(13, HeldUpKind::NeedsInfo, "asked"));
    world.status(world.peer, status);
    let items = world.of(Kind::RunNeedsInfo);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(!items[0].retryable);
}

#[test]
fn an_issue_that_leaves_stuck_clears_run_stuck() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.held_up.push(held_up(12, HeldUpKind::Stuck, "no"));
    world.status(world.peer, status);
    assert_eq!(world.of(Kind::RunStuck).len(), 1);
    world.status(world.peer, holding(project, 3, 8));
    assert!(world.of(Kind::RunStuck).is_empty());
}

#[test]
fn a_run_that_posts_questions_raises_run_needs_info() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status
        .held_up
        .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
    world.status(world.peer, status);
    let items = world.of(Kind::RunNeedsInfo);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("run_needs_info:{}", run(14)));
    assert_eq!(item.machine, world.peer);
    assert!(item.what.contains("o/foundry#14"), "{}", item.what);
    assert!(item.what.contains("which login"), "{}", item.what);
    assert!(world.of(Kind::RunStuck).is_empty());
}

#[test]
fn an_issue_that_leaves_needs_info_clears_run_needs_info() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status
        .held_up
        .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
    world.status(world.peer, status);
    assert_eq!(world.of(Kind::RunNeedsInfo).len(), 1);
    world.status(world.peer, holding(project, 3, 8));
    assert!(world.of(Kind::RunNeedsInfo).is_empty());
}

fn stuck_with(world: &mut World, pr_url: Option<&str>, session: Option<SessionId>) {
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    let mut held = held_up(12, HeldUpKind::Stuck, "no");
    held.pr_url = pr_url.map(str::to_owned);
    held.session = session;
    status.held_up.push(held);
    world.status(world.peer, status);
}

#[test]
fn a_run_stuck_or_needing_info_links_its_issue() {
    let mut world = World::new();
    stuck_with(&mut world, None, None);
    let items = world.of(Kind::RunStuck);
    assert_eq!(
        items[0].issue_url.as_deref(),
        Some("https://github.com/o/foundry/issues/12")
    );
    assert_eq!(items[0].pr_url, None);
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status
        .held_up
        .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
    world.status(world.peer, status);
    assert_eq!(
        world.of(Kind::RunNeedsInfo)[0].issue_url.as_deref(),
        Some("https://github.com/o/foundry/issues/14")
    );
}

#[test]
fn a_run_stuck_links_the_pull_request_it_reported() {
    let mut world = World::new();
    let url = "https://github.com/o/foundry/pull/40";
    stuck_with(&mut world, Some(url), None);
    assert_eq!(world.of(Kind::RunStuck)[0].pr_url.as_deref(), Some(url));
}

#[test]
fn a_run_stuck_with_no_pull_request_links_none() {
    let mut world = World::new();
    stuck_with(&mut world, None, None);
    assert_eq!(world.of(Kind::RunStuck)[0].pr_url, None);
}

#[test]
fn a_pull_request_url_not_on_github_is_not_linked() {
    for url in [
        "https://evil.example/pull/1",
        "javascript:alert(1)",
        "http://github.com/o/r/pull/1",
    ] {
        let mut world = World::new();
        stuck_with(&mut world, Some(url), None);
        assert_eq!(world.of(Kind::RunStuck)[0].pr_url, None, "{url}");
    }
}

#[test]
fn a_run_stuck_opens_the_terminal_of_its_session_while_it_is_open() {
    let mut world = World::new();
    let peer = world.peer;
    let session = world.session(peer, SessionState::Working);
    stuck_with(&mut world, None, Some(session.id));
    assert_eq!(world.of(Kind::RunStuck)[0].terminal, Some(session.terminal));
}

#[test]
fn a_run_stuck_has_no_terminal_when_its_session_record_is_missing_or_deleted_or_closed() {
    let mut world = World::new();
    stuck_with(&mut world, None, Some(SessionId::random()));
    assert_eq!(world.of(Kind::RunStuck)[0].terminal, None);

    let mut world = World::new();
    let peer = world.peer;
    let session = world.session(peer, SessionState::Working);
    world.terminal(peer, session.terminal, session.workspace, None, true);
    stuck_with(&mut world, None, Some(session.id));
    assert_eq!(world.of(Kind::RunStuck)[0].terminal, None);

    let mut world = World::new();
    let peer = world.peer;
    let session = world.session(peer, SessionState::Working);
    world.put_session(peer, session.clone(), true);
    stuck_with(&mut world, None, Some(session.id));
    assert_eq!(world.of(Kind::RunStuck)[0].terminal, None);
}

#[test]
fn a_run_needing_info_opens_its_terminal_and_links_its_pull_request() {
    let mut world = World::new();
    let peer = world.peer;
    let session = world.session(peer, SessionState::Working);
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    let mut held = held_up(14, HeldUpKind::NeedsInfo, "which login");
    held.pr_url = Some("https://github.com/o/foundry/pull/9".into());
    held.session = Some(session.id);
    status.held_up.push(held);
    world.status(peer, status);
    let item = &world.of(Kind::RunNeedsInfo)[0];
    assert_eq!(item.terminal, Some(session.terminal));
    assert_eq!(
        item.pr_url.as_deref(),
        Some("https://github.com/o/foundry/pull/9")
    );
}

#[test]
fn a_gate_infra_item_links_its_issue_and_other_kinds_link_nothing() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.gate_infra.push(run(30));
    world.status(world.peer, status);
    let item = &world.of(Kind::GateInfra)[0];
    assert_eq!(
        item.issue_url.as_deref(),
        Some("https://github.com/o/foundry/issues/30")
    );
    assert_eq!(item.pr_url, None);
    let mut world = World::new();
    world.online.remove(&world.peer);
    let item = &world.of(Kind::MachineOffline)[0];
    assert_eq!((&item.issue_url, &item.pr_url), (&None, &None));
    let json = serde_json::to_value(item).unwrap();
    assert!(
        json["issue_url"].is_null() && json["pr_url"].is_null(),
        "{json}"
    );
}

#[test]
fn a_reason_in_the_holders_status_raises_factory_idle() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.idle = Some("gh failed three passes running".into());
    world.status(world.peer, status);
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("factory_idle:{project}"));
    assert_eq!(item.project, Some(project));
    let json = serde_json::to_value(item).unwrap();
    assert_eq!(json["project"], serde_json::json!(project.to_string()));
    assert_eq!(item.machine, world.peer);
    assert!(item.what.contains("foundry"), "{}", item.what);
    assert!(
        item.what.contains("gh failed three passes running"),
        "{}",
        item.what
    );
}

#[test]
fn a_project_with_both_switches_on_raises_no_factory_idle_of_its_own() {
    let mut world = World::new();
    let project = world.factory_project(true);
    world.settings.project_host.insert(
        project,
        foundry_proto::factory::ProjectHost {
            on: true,
            paused: false,
            login: String::new(),
            options: foundry_proto::factory::HostOptions::Vims(
                foundry_proto::factory::VimsOptions::default(),
            ),
        },
    );
    assert!(world.of(Kind::FactoryIdle).is_empty());
}

mod why_a_ready_issue_waits_on_both_hosts {
    use super::*;

    #[test]
    fn a_project_with_both_switches_on_raises_factory_idle_naming_vims_from_its_status() {
        let mut world = World::new();
        let project = world.factory_project(true);
        world.settings.project_host.insert(
            project,
            foundry_proto::factory::ProjectHost {
                on: true,
                paused: false,
                login: String::new(),
                options: foundry_proto::factory::HostOptions::Vims(
                    foundry_proto::factory::VimsOptions::default(),
                ),
            },
        );
        let mut status = holding(project, 3, 7);
        status.idle = Some("Vims has not answered for 3 passes".into());
        world.status(world.peer, status);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            items[0].what.contains("Vims has not answered for 3 passes"),
            "{}",
            items[0].what
        );
    }
}

#[test]
fn the_reason_going_clears_factory_idle() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.idle = Some(".dw/config.yml does not load".into());
    world.status(world.peer, status);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
    world.status(world.peer, holding(project, 3, 8));
    assert!(world.of(Kind::FactoryIdle).is_empty());
}

#[test]
fn a_coordinator_with_no_token_raises_factory_idle_naming_the_login() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let status = not_holding(
        project,
        NotHolding::NoToken {
            login: "octocat".into(),
        },
    );
    world.status(world.me, status);
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.machine, world.me);
    assert!(item.what.contains("octocat"), "{}", item.what);
    assert!(item.todo.contains("github:octocat"), "{}", item.todo);

    world.status(world.peer, holding(project, 1, 1));
    assert!(world.of(Kind::FactoryIdle).is_empty());
}

#[test]
fn ten_minutes_with_no_holding_status_raises_factory_idle_for_a_project_whose_factory_is_on() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    clock.advance(10 * MINUTE - Duration::from_secs(1));
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(Duration::from_secs(1));
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("factory_idle:{project}"));
    assert!(items[0].what.contains("10 minutes"), "{}", items[0].what);
}

#[test]
fn a_status_that_does_not_hold_the_lease_for_ten_minutes_raises_factory_idle() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    let peer = world.peer;
    let status = not_holding(
        project,
        NotHolding::HeldBy {
            machine: peer,
            generation: 4,
        },
    );
    world.status(world.me, status);
    world.freshness().received(&world.statuses[&project][0].1);
    clock.advance(9 * MINUTE);
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(MINUTE);
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].machine, world.peer);
    assert!(items[0].what.contains("trilogy-mac"), "{}", items[0].what);
}

#[test]
fn a_project_whose_factory_is_off_raises_no_factory_idle_after_ten_minutes() {
    let mut world = World::new();
    world.factory_project(false);
    let clock = world.keep_freshness();
    clock.advance(60 * MINUTE);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
}

#[test]
fn holding_the_lease_or_hearing_from_its_holder_clears_factory_idle() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    clock.advance(10 * MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
    world.freshness().held(project);
    assert!(world.of(Kind::FactoryIdle).is_empty());

    clock.advance(10 * MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
    let status = holding(project, 2, 9);
    world.freshness().received(&status);
    world.status(world.peer, status);
    assert!(world.of(Kind::FactoryIdle).is_empty());
}

#[test]
fn a_first_read_long_after_the_start_raises_factory_idle_at_once() {
    let mut world = World::new();
    world.factory_project(true);
    let clock = world.keep_freshness();
    clock.advance(30 * MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1, "{:?}", world.items());
}

#[test]
fn a_factory_turned_off_and_on_between_two_reads_counts_from_the_second() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    assert!(world.of(Kind::FactoryIdle).is_empty());
    clock.advance(60 * MINUTE);
    world.turn(project, false);
    world.turn(project, true);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(10 * MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
}

#[test]
fn a_factory_setting_first_seen_after_a_read_counts_from_that_read() {
    let mut world = World::new();
    let first = world.factory_project(true);
    let clock = world.keep_freshness();
    let idle = |world: &World| {
        let mut ids: Vec<String> = world
            .of(Kind::FactoryIdle)
            .into_iter()
            .map(|i| i.id)
            .collect();
        ids.sort();
        ids
    };
    assert!(idle(&world).is_empty());
    clock.advance(30 * MINUTE);
    let second = world.factory_project(true);
    assert_eq!(idle(&world), [format!("factory_idle:{first}")]);
    clock.advance(9 * MINUTE);
    assert_eq!(idle(&world), [format!("factory_idle:{first}")]);
    clock.advance(MINUTE);
    let mut both = vec![
        format!("factory_idle:{first}"),
        format!("factory_idle:{second}"),
    ];
    both.sort();
    assert_eq!(idle(&world), both);
}

#[test]
fn a_holder_that_is_believed_but_sends_nothing_new_for_ten_minutes_raises_factory_idle() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let clock = world.keep_freshness();
    let status = holding(project, 2, 9);
    world.freshness().received(&status);
    world.status(world.peer, status);
    clock.advance(10 * MINUTE);
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].machine, world.me);
    assert!(items[0].what.contains("10 minutes"), "{}", items[0].what);

    let status = holding(project, 2, 10);
    world.freshness().received(&status);
    world.status(world.peer, status);
    assert!(world.of(Kind::FactoryIdle).is_empty());
}

#[test]
fn the_ten_minutes_count_from_when_the_factory_is_seen_on() {
    let mut world = World::new();
    let project = world.factory_project(false);
    let clock = world.keep_freshness();
    clock.advance(60 * MINUTE);
    assert!(world.of(Kind::FactoryIdle).is_empty());
    world.turn(project, true);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(9 * MINUTE);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
    clock.advance(MINUTE);
    assert_eq!(world.of(Kind::FactoryIdle).len(), 1);

    world.turn(project, false);
    assert!(world.of(Kind::FactoryIdle).is_empty());
    world.turn(project, true);
    assert!(
        world.of(Kind::FactoryIdle).is_empty(),
        "{:?}",
        world.items()
    );
}

#[test]
fn no_token_names_the_acting_coordinator_when_another_writer_says_the_same() {
    let mut world = World::new();
    let project = world.factory_project(true);
    for writer in [world.peer, world.me] {
        let status = not_holding(
            project,
            NotHolding::NoToken {
                login: "octocat".into(),
            },
        );
        world.status(writer, status);
    }
    world.settings.priority = vec![world.me, world.peer];
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].machine, world.me);
    assert!(items[0].todo.contains("this-mac"), "{}", items[0].todo);

    world.settings.priority = vec![world.peer, world.me];
    let items = world.of(Kind::FactoryIdle);
    assert_eq!(items[0].machine, world.peer);
    assert!(items[0].todo.contains("trilogy-mac"), "{}", items[0].todo);
}

#[test]
fn a_password_in_a_statuses_text_is_hidden_from_every_factory_item() {
    let secret = "git fetch https://tom:hunter2@github.com/o/foundry.git failed";
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.idle = Some(secret.into());
    status.held_up.push(held_up(12, HeldUpKind::Stuck, secret));
    status
        .held_up
        .push(held_up(14, HeldUpKind::NeedsInfo, secret));
    status.foreign.push(ForeignClaim {
        issue: 21.into(),
        title: secret.into(),
        state: "building".into(),
    });
    world.status(world.peer, status);
    let items = factory_items_of(&world);
    assert_eq!(items.len(), 4, "{items:?}");
    for item in &items {
        let text = serde_json::to_string(item).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(item.what.contains("***@github.com"), "{}", item.what);
    }
}

#[test]
fn a_machine_that_keeps_no_freshness_raises_factory_idle_only_for_a_reason() {
    let mut world = World::new();
    let project = world.factory_project(true);
    assert!(world.of(Kind::FactoryIdle).is_empty());
    world.status(world.peer, holding(project, 1, 1));
    assert!(world.of(Kind::FactoryIdle).is_empty());
}

#[test]
fn a_foreign_claim_in_the_status_raises_foreign_claim() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.foreign.push(ForeignClaim {
        issue: 21.into(),
        title: "port the gate".into(),
        state: "building".into(),
    });
    world.status(world.peer, status);
    let items = world.of(Kind::ForeignClaim);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("foreign_claim:{project}__21"));
    assert_eq!(item.machine, world.peer);
    assert!(item.what.contains("#21"), "{}", item.what);
    assert!(item.what.contains("port the gate"), "{}", item.what);
    assert!(item.what.contains("factory:building"), "{}", item.what);
}

#[test]
fn a_foreign_claim_the_status_no_longer_lists_clears() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.foreign.push(ForeignClaim {
        issue: 21.into(),
        title: "port the gate".into(),
        state: "triage".into(),
    });
    world.status(world.peer, status);
    assert_eq!(world.of(Kind::ForeignClaim).len(), 1);
    world.status(world.peer, holding(project, 3, 8));
    assert!(world.of(Kind::ForeignClaim).is_empty());
}

#[test]
fn a_gate_that_could_not_run_raises_gate_infra() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.gate_infra.push(run(30));
    world.status(world.peer, status);
    let items = world.of(Kind::GateInfra);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("gate_infra:{}", run(30)));
    assert_eq!(item.machine, world.peer);
    assert!(item.what.contains("o/foundry#30"), "{}", item.what);
    assert_eq!(
        item.todo,
        "Check that a machine that holds the project's GitHub login, and review-gate when the \
             project gates with review_gate, is online with free disk and can fetch the repo; the \
             factory tries the gate again after 1, 2, 4 and 8 passes"
    );
}

#[test]
fn a_gate_that_starts_or_a_run_that_ends_clears_gate_infra() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let mut status = holding(project, 3, 7);
    status.gate_infra.push(run(30));
    world.status(world.peer, status);
    assert_eq!(world.of(Kind::GateInfra).len(), 1);
    world.status(world.peer, holding(project, 3, 8));
    assert!(world.of(Kind::GateInfra).is_empty());
}

mod director_token_missing {
    use super::*;

    #[test]
    fn a_run_waiting_long_for_the_directors_token_raises_an_item_naming_the_writer() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.director_token_missing.push(run(30));
        world.status(world.peer, status);
        let items = world.of(Kind::DirectorTokenMissing);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("director_token_missing:{}", run(30)));
        assert_eq!(item.kind.to_string(), "director_token_missing");
        assert_eq!(item.machine, world.peer);
        assert_eq!(item.title.as_deref(), Some("Director's token is missing"));
        assert_eq!(
            item.detail.as_deref(),
            Some("Waiting: the Director's token is not set on trilogy-mac")
        );
        assert_eq!(
            item.issue_url.as_deref(),
            Some("https://github.com/o/foundry/issues/30")
        );
        assert_eq!(item.project, Some(project));
        assert!(item.todo.contains("Settings"), "{}", item.todo);
        assert!(!item.retryable);
    }

    #[test]
    fn the_item_goes_when_the_wait_ends() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.director_token_missing.push(run(30));
        world.status(world.peer, status);
        assert_eq!(world.of(Kind::DirectorTokenMissing).len(), 1);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::DirectorTokenMissing).is_empty());
    }

    #[test]
    fn a_project_whose_factory_is_off_raises_no_item() {
        let mut world = World::new();
        let project = world.factory_project(false);
        let mut status = holding(project, 3, 7);
        status.director_token_missing.push(run(30));
        world.status(world.peer, status);
        assert!(world.of(Kind::DirectorTokenMissing).is_empty());
    }
}

mod app_lacks_actions {
    use foundry_proto::factory::ActingAs;

    use super::*;

    fn lacking(project: ProjectId) -> FactoryStatus {
        FactoryStatus {
            app_lacks_actions: true,
            credential: Some(ActingAs::App {
                slug: "original-solutions-foundry".into(),
            }),
            ..holding(project, 3, 7)
        }
    }

    #[test]
    fn an_app_that_may_not_write_actions_raises_one_item_naming_the_app_and_the_repo() {
        let mut world = World::new();
        let project = world.factory_project(true);
        world.status(world.peer, lacking(project));
        let items = world.of(Kind::AppLacksActions);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("app_lacks_actions:{project}"));
        assert_eq!(item.kind.to_string(), "app_lacks_actions");
        assert_eq!(item.machine, world.peer);
        assert_eq!(item.project, Some(project));
        assert_eq!(
            item.title.as_deref(),
            Some("GitHub App cannot stop CI runs")
        );
        assert_eq!(
            item.detail.as_deref(),
            Some("original-solutions-foundry may not write to Actions on o/foundry")
        );
        assert_eq!(
            item.todo,
            "Set the App's repository permission Actions to Read and write on GitHub, then have \
             the owner of the installation accept the change"
        );
        assert!(!item.retryable);
    }

    #[test]
    fn the_item_goes_when_the_field_does() {
        let mut world = World::new();
        let project = world.factory_project(true);
        world.status(world.peer, lacking(project));
        assert_eq!(world.of(Kind::AppLacksActions).len(), 1);
        world.status(
            world.peer,
            FactoryStatus {
                app_lacks_actions: false,
                pass: 8,
                ..lacking(project)
            },
        );
        assert!(world.of(Kind::AppLacksActions).is_empty());
    }

    #[test]
    fn two_projects_raise_two_items_with_different_ids() {
        let mut world = World::new();
        let (first, second) = (world.factory_project(true), world.factory_project(true));
        world.status(world.peer, lacking(first));
        world.status(world.peer, lacking(second));
        let mut ids: Vec<String> = world
            .of(Kind::AppLacksActions)
            .into_iter()
            .map(|item| item.id)
            .collect();
        ids.sort();
        let mut both = vec![
            format!("app_lacks_actions:{first}"),
            format!("app_lacks_actions:{second}"),
        ];
        both.sort();
        assert_eq!(ids, both);
    }

    #[test]
    fn a_project_whose_factory_is_off_raises_no_item() {
        let mut world = World::new();
        let project = world.factory_project(false);
        world.status(world.peer, lacking(project));
        assert!(world.of(Kind::AppLacksActions).is_empty());
    }
}

mod run_notes_and_gate_detail {
    use foundry_proto::factory::GateInfraDetail;

    use super::*;

    #[test]
    fn a_run_this_build_cannot_read_raises_an_item_that_says_it_holds_a_slot() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.unreadable.push(run(41));
        world.status(world.peer, status);
        let items: Vec<Item> = world
            .of(Kind::RunStuck)
            .into_iter()
            .filter(|i| i.what.contains("o/foundry#41"))
            .collect();
        assert_eq!(items.len(), 1, "{:?}", world.items());
        let item = &items[0];
        assert_eq!(item.machine, world.peer);
        assert!(item.what.contains("cannot be read"), "{}", item.what);
        assert!(item.what.contains("holds a slot"), "{}", item.what);
        assert_eq!(
            item.issue_url.as_deref(),
            Some("https://github.com/o/foundry/issues/41")
        );
        assert!(!item.retryable);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::RunStuck).is_empty());
    }

    #[test]
    fn a_gate_infra_item_names_the_reason_the_failures_and_the_passes_left() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        status.gate_infra_detail.push(GateInfraDetail {
            run: run(30),
            reason: "no machine holds review-gate".into(),
            failures: 3,
            passes_left: 4,
        });
        world.status(world.peer, status);
        let items = world.of(Kind::GateInfra);
        assert_eq!(items.len(), 1, "{items:?}");
        let what = &items[0].what;
        assert!(what.contains("o/foundry#30"), "{what}");
        assert!(what.contains("no machine holds review-gate"), "{what}");
        assert!(what.contains("3 times"), "{what}");
        assert!(what.contains("tries again in 4 passes"), "{what}");
    }

    #[test]
    fn a_gate_infra_item_with_no_detail_reads_as_before() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        world.status(world.peer, status);
        let items = world.of(Kind::GateInfra);
        assert_eq!(
            items[0].what,
            "A gate of the factory's run of o/foundry#30 could not run at all"
        );
    }

    #[test]
    fn a_spent_github_limit_tells_the_user_to_wait_until_it_resets() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 1);
        status.idle =
            Some("GitHub's rest limit for bot is spent until 2026-11-28T12:00:00.000Z".into());
        world.status(world.peer, status);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(
            items[0].todo,
            "Wait until 2026-11-28T12:00:00.000Z: GitHub's limit is spent, and the factory \
                 starts again on its first pass after it"
        );
    }

    #[test]
    fn a_peers_gate_and_review_terminals_named_in_its_status_raise_no_setup_failed() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let peer = world.peer;
        let failed = |world: &mut World| {
            let setup = TerminalId::random();
            let workspace = world.workspace(peer, Some(setup));
            world.terminal(peer, setup, workspace, Some(Some(1)), false);
            workspace
        };
        let (gate, review) = (failed(&mut world), failed(&mut world));
        assert_eq!(world.of(Kind::SetupFailed).len(), 2);
        name_in_status(&mut world, project, vec![gate, review], Vec::new());
        assert!(
            world.of(Kind::SetupFailed).is_empty(),
            "{:?}",
            world.items()
        );
    }
}

mod gate_infra_counts {
    use foundry_proto::factory::GateInfraDetail;

    use super::*;

    fn what(failures: u32, passes_left: u32) -> String {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        status.gate_infra_detail.push(GateInfraDetail {
            run: run(30),
            reason: "no machine holds review-gate".into(),
            failures,
            passes_left,
        });
        world.status(world.peer, status);
        let items = world.of(Kind::GateInfra);
        assert_eq!(items.len(), 1, "{items:?}");
        items[0].what.clone()
    }

    #[test]
    fn one_failure_reads_once() {
        let what = what(1, 4);
        assert!(
                what.ends_with(
                    "the gate could not run because no machine holds review-gate; it failed once and tries \
                     again in 4 passes"
                ),
                "{what}"
            );
    }

    #[test]
    fn three_failures_read_three_times() {
        let what = what(3, 4);
        assert!(
                what.ends_with(
                    "the gate could not run because no machine holds review-gate; it failed 3 times and \
                     tries again in 4 passes"
                ),
                "{what}"
            );
    }

    #[test]
    fn no_passes_left_reads_on_the_next_pass() {
        let what = what(1, 0);
        assert!(
            what.ends_with("; it failed once and tries again on the next pass"),
            "{what}"
        );
    }

    #[test]
    fn one_pass_left_reads_in_1_pass() {
        let what = what(3, 1);
        assert!(
            what.ends_with("; it failed 3 times and tries again in 1 pass"),
            "{what}"
        );
    }
}

fn busy_status(project: ProjectId, generation: u64) -> FactoryStatus {
    let mut status = holding(project, generation, 7);
    status.idle = Some("gh failed three passes running".into());
    status.held_up.push(held_up(12, HeldUpKind::Stuck, "no"));
    status
        .held_up
        .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
    status.gate_infra.push(run(30));
    status.foreign.push(ForeignClaim {
        issue: 21.into(),
        title: "port the gate".into(),
        state: "building".into(),
    });
    status
}

const FACTORY_KINDS: [Kind; 5] = [
    Kind::RunStuck,
    Kind::RunNeedsInfo,
    Kind::FactoryIdle,
    Kind::ForeignClaim,
    Kind::GateInfra,
];

fn factory_items_of(world: &World) -> Vec<Item> {
    world
        .items()
        .into_iter()
        .filter(|i| FACTORY_KINDS.contains(&i.kind))
        .collect()
}

#[test]
fn a_project_whose_factory_is_off_raises_no_factory_item() {
    let mut world = World::new();
    let project = world.factory_project(false);
    world.status(world.peer, busy_status(project, 3));
    assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
}

#[test]
fn a_status_from_a_holder_that_is_offline_raises_nothing() {
    let mut world = World::new();
    let project = world.factory_project(true);
    world.status(world.peer, busy_status(project, 3));
    assert_eq!(factory_items_of(&world).len(), 5, "{:?}", world.items());
    world.online.remove(&world.peer);
    assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
}

#[test]
fn the_holder_at_the_highest_generation_is_believed() {
    let mut world = World::new();
    let project = world.factory_project(true);
    world.status(world.me, busy_status(project, 2));
    world.status(world.peer, holding(project, 3, 1));
    assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
}

fn name_in_status(
    world: &mut World,
    project: ProjectId,
    workspaces: Vec<WorkspaceId>,
    sessions: Vec<SessionId>,
) {
    let status = naming(project, 3, world.peer, workspaces, sessions);
    world.status(world.peer, status);
}

fn naming(
    project: ProjectId,
    generation: u64,
    machine: MachineId,
    workspaces: Vec<WorkspaceId>,
    sessions: Vec<SessionId>,
) -> FactoryStatus {
    let mut status = holding(project, generation, 7);
    status.runs.push(LiveRun {
        run: run(12),
        title: "fix login".into(),
        step: "building".into(),
        machine,
        gate_retries_used: 0,
        minutes_used: 4,
        workspaces,
        sessions,
        holds_slot: false,
        holds_gate: false,
        relaunching: false,
        host: None,
        gating: false,
        pr_url: None,
        built_at: None,
        claimed_at: None,
        gate_at: None,
        activity: None,
        activity_since: None,
        ruling: None,
        note: None,
        limits_minutes: None,
        stop_requested: false,
        gate_machine: None,
        conflict: false,
        merge_note: None,
        merge_blocked: None,
        gate_attempt: None,
        decision: None,
        queue: None,
    });
    status
}

#[test]
fn a_factory_session_that_p1_marks_stuck_raises_nothing_and_a_p1_session_still_does() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let peer = world.peer;
    let factory = world.session(peer, SessionState::Stuck);
    let p1 = world.session(peer, SessionState::Stuck);
    name_in_status(&mut world, project, Vec::new(), vec![factory.id]);
    let items = world.of(Kind::SessionStuck);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("session_stuck:{}", p1.id));
}

#[test]
fn a_session_or_setup_a_status_names_raises_no_p1_item() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let peer = world.peer;
    let waiting = world.session(peer, SessionState::WaitingForYou);
    let failed = world.session(peer, SessionState::Failed);
    let (setup_workspace, _) = setup_exited(&mut world, Some(1));
    assert_eq!(world.items().len(), 3, "{:?}", world.items());
    name_in_status(
        &mut world,
        project,
        vec![setup_workspace],
        vec![waiting.id, failed.id],
    );
    assert!(world.items().is_empty(), "{:?}", world.items());
}

#[test]
fn a_p1_session_in_a_factory_workspace_still_raises_its_item() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let (me, peer) = (world.me, world.peer);
    let named = world.session(peer, SessionState::WaitingForYou);
    name_in_status(&mut world, project, vec![named.workspace], Vec::new());
    let marked = world.session(me, SessionState::Stuck);
    world.marked.workspaces.insert(marked.workspace, project);
    let mut kinds: Vec<(Kind, String)> =
        world.items().into_iter().map(|i| (i.kind, i.id)).collect();
    kinds.sort();
    assert_eq!(
        kinds,
        [
            (Kind::SessionStuck, format!("session_stuck:{}", marked.id)),
            (
                Kind::SessionWaiting,
                format!("session_waiting:{}", named.id)
            ),
        ]
    );
}

#[test]
fn a_status_of_a_holder_that_is_offline_still_names_factory_work() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let me = world.me;
    let session = world.session(me, SessionState::Stuck);
    name_in_status(&mut world, project, Vec::new(), vec![session.id]);
    world.online.remove(&world.peer);
    let status = not_holding(
        project,
        NotHolding::HeldBy {
            machine: world.peer,
            generation: 3,
        },
    );
    world.status(me, status);
    assert!(
        world.of(Kind::SessionStuck).is_empty(),
        "{:?}",
        world.items()
    );
}

#[test]
fn a_superseded_holder_that_stays_online_names_no_factory_work() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let (me, peer) = (world.me, world.peer);
    let session = world.session(peer, SessionState::Stuck);
    let (setup_workspace, _) = setup_exited(&mut world, Some(1));
    let old = naming(project, 2, peer, vec![setup_workspace], vec![session.id]);
    world.status(peer, old);
    world.status(me, holding(project, 3, 1));
    let mut kinds: Vec<Kind> = world.items().into_iter().map(|i| i.kind).collect();
    kinds.sort();
    assert_eq!(
        kinds,
        [Kind::SessionStuck, Kind::SetupFailed],
        "{:?}",
        world.items()
    );
}

#[test]
fn an_offline_holder_names_its_runs_until_a_newer_holder_takes_over() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let (me, peer) = (world.me, world.peer);
    let session = world.session(me, SessionState::Stuck);
    world.status(peer, naming(project, 3, me, Vec::new(), vec![session.id]));
    world.online.remove(&peer);
    let waiting = not_holding(
        project,
        NotHolding::HeldBy {
            machine: peer,
            generation: 3,
        },
    );
    world.status(me, waiting);
    assert!(
        world.of(Kind::SessionStuck).is_empty(),
        "{:?}",
        world.items()
    );
    world.status(me, holding(project, 4, 1));
    assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
}

#[test]
fn a_believed_status_below_the_top_generation_names_no_factory_work() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let peer = world.peer;
    let session = world.session(peer, SessionState::Stuck);
    world.status(peer, naming(project, 2, peer, Vec::new(), vec![session.id]));
    world.status(MachineId::random(), holding(project, 3, 1));
    assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
}

#[test]
fn a_newer_holder_the_acting_coordinator_sees_ends_an_offline_holders_cover() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let (me, peer) = (world.me, world.peer);
    let session = world.session(me, SessionState::Stuck);
    world.status(peer, naming(project, 3, me, Vec::new(), vec![session.id]));
    world.online.remove(&peer);
    let held_by = |machine, generation| {
        not_holding(
            project,
            NotHolding::HeldBy {
                machine,
                generation,
            },
        )
    };
    world.status(me, held_by(peer, 3));
    assert!(
        world.of(Kind::SessionStuck).is_empty(),
        "{:?}",
        world.items()
    );
    world.status(me, held_by(MachineId::random(), 4));
    assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
}

#[test]
fn a_status_of_a_project_whose_factory_is_off_names_no_factory_work() {
    let mut world = World::new();
    let project = world.factory_project(false);
    let peer = world.peer;
    let session = world.session(peer, SessionState::Stuck);
    name_in_status(&mut world, project, Vec::new(), vec![session.id]);
    assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
}

#[test]
fn sessions_and_workspaces_this_machine_marks_as_factory_raise_no_p1_item() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let me = world.me;
    let stuck = world.session(me, SessionState::Stuck);
    let waiting = world.session(me, SessionState::WaitingForYou);
    let setup = TerminalId::random();
    let workspace = world.workspace(me, Some(setup));
    world.terminal(me, setup, workspace, Some(Some(1)), false);
    assert_eq!(world.items().len(), 3, "{:?}", world.items());

    world.marked.sessions.insert(stuck.id, project);
    world.marked.sessions.insert(waiting.id, project);
    world.marked.workspaces.insert(workspace, project);
    assert!(world.items().is_empty(), "{:?}", world.items());
}

#[test]
fn factory_work_this_machine_marks_for_a_project_whose_factory_is_off_still_raises_p1_items() {
    let mut world = World::new();
    let project = world.factory_project(false);
    let me = world.me;
    let stuck = world.session(me, SessionState::Stuck);
    let setup = TerminalId::random();
    let workspace = world.workspace(me, Some(setup));
    world.terminal(me, setup, workspace, Some(Some(1)), false);
    world.marked.sessions.insert(stuck.id, project);
    world.marked.workspaces.insert(workspace, project);
    assert_eq!(world.items().len(), 2, "{:?}", world.items());
}

#[test]
fn the_setup_of_a_workspace_with_a_marked_factory_session_raises_nothing() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let me = world.me;
    let setup = TerminalId::random();
    let workspace = world.workspace(me, Some(setup));
    world.terminal(me, setup, workspace, Some(Some(1)), false);
    let session = Session {
        id: SessionId::random(),
        workspace,
        terminal: TerminalId::random(),
        model: "opus".into(),
        state: SessionState::Working,
        ..Session::fixture()
    };
    world.put_session(me, session.clone(), false);
    assert_eq!(world.of(Kind::SetupFailed).len(), 1);
    world.marked.sessions.insert(session.id, project);
    assert!(world.items().is_empty(), "{:?}", world.items());
}

#[test]
fn this_machines_marks_say_nothing_of_a_peers_records() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let peer = world.peer;
    let session = world.session(peer, SessionState::Stuck);
    world.marked.sessions.insert(session.id, project);
    world.marked.workspaces.insert(session.workspace, project);
    assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
}

#[test]
fn a_director_session_with_no_project_raises_no_item_on_its_machine_or_another() {
    let mut world = World::new();
    for owner in [world.me, world.peer] {
        for state in [
            SessionState::Stuck,
            SessionState::WaitingForYou,
            SessionState::Failed,
        ] {
            let mut session = world.session(owner, state);
            session.workspace = WorkspaceId::random();
            world.put_session(owner, session.clone(), false);
            let id = session.id.to_string();
            let named = |world: &World| world.items().iter().any(|i| i.id.ends_with(&id));
            assert!(named(&world), "{state:?}");

            session.director_thread = true;
            world.put_session(owner, session, false);

            assert!(!named(&world), "{state:?}: {:?}", world.items());
        }
    }
}

#[cfg(test)]
mod a_gates_session {
    use super::*;
    use foundry_proto::record::{GatePart, GateSession};

    fn gate() -> GateSession {
        GateSession {
            run: "acme__web__8__1".parse().unwrap(),
            k: 1,
            part: GatePart::Criteria,
            head: "0".repeat(40),
        }
    }

    #[test]
    fn raises_no_item_on_its_machine_or_another() {
        let mut world = World::new();
        for owner in [world.me, world.peer] {
            for state in [
                SessionState::Stuck,
                SessionState::WaitingForYou,
                SessionState::Failed,
            ] {
                let mut session = world.session(owner, state);
                assert_eq!(world.items().len(), 1, "{state:?}");

                session.gate = Some(gate());
                world.put_session(owner, session, false);

                assert!(world.items().is_empty(), "{state:?}: {:?}", world.items());
            }
        }
    }

    #[test]
    fn keeps_the_failed_setup_of_its_workspace_made_again_out_of_need_you() {
        let mut world = World::new();
        let me = world.me;
        let setup = TerminalId::random();
        let workspace = world.workspace(me, Some(setup));
        world.terminal(me, setup, workspace, Some(Some(1)), false);
        let mut session = Session {
            id: SessionId::random(),
            workspace,
            terminal: TerminalId::random(),
            model: "opus".into(),
            state: SessionState::Finished,
            ..Session::fixture()
        };
        world.put_session(me, session.clone(), false);
        assert_eq!(world.of(Kind::SetupFailed).len(), 1);

        session.gate = Some(gate());
        world.put_session(me, session, false);

        assert!(world.items().is_empty(), "{:?}", world.items());
    }
}

#[test]
fn marks_and_statuses_count_only_for_their_own_projects_factory() {
    let mut world = World::new();
    let on = world.factory_project(true);
    let off = world.factory_project(false);
    let (me, peer) = (world.me, world.peer);
    let failed_setup = |world: &mut World| {
        let setup = TerminalId::random();
        let workspace = world.workspace(me, Some(setup));
        world.terminal(me, setup, workspace, Some(Some(1)), false);
        workspace
    };
    let (marked_on, marked_off) = (
        world.session(me, SessionState::Stuck),
        world.session(me, SessionState::Stuck),
    );
    let (setup_on, setup_off) = (failed_setup(&mut world), failed_setup(&mut world));
    world.marked.sessions.insert(marked_on.id, on);
    world.marked.sessions.insert(marked_off.id, off);
    world.marked.workspaces.insert(setup_on, on);
    world.marked.workspaces.insert(setup_off, off);
    let (named_on, named_off) = (
        world.session(peer, SessionState::WaitingForYou),
        world.session(peer, SessionState::WaitingForYou),
    );
    name_in_status(&mut world, on, Vec::new(), vec![named_on.id]);
    name_in_status(&mut world, off, Vec::new(), vec![named_off.id]);

    let mut p1: Vec<String> = world
        .items()
        .into_iter()
        .filter(|i| [Kind::SessionStuck, Kind::SessionWaiting, Kind::SetupFailed].contains(&i.kind))
        .map(|i| i.id)
        .collect();
    p1.sort();
    let mut want = vec![
        format!("session_stuck:{}", marked_off.id),
        format!("setup_failed:{setup_off}"),
        format!("session_waiting:{}", named_off.id),
    ];
    want.sort();
    assert_eq!(p1, want, "{:?}", world.items());
}

struct NoDial;

impl Dialer for NoDial {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
    }
}

#[derive(Default)]
struct Fixed(AtomicUsize);

impl Source for Fixed {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        self.0.fetch_add(1, Ordering::SeqCst);
        vec![fleet.item(
            Kind::GatewayUnhealthy,
            fleet.me,
            fleet.me,
            "from a source".into(),
            "nothing".into(),
        )]
    }
}

struct Served {
    _data: tempfile::TempDir,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    attention: Arc<Attention>,
    source: Arc<Fixed>,
    addr: std::net::SocketAddr,
    _server: tokio::task::JoinHandle<()>,
}

impl Served {
    async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
        Self::retrying(None, settings).await
    }

    async fn retrying(
        retrier: Option<Arc<dyn Retrier>>,
        settings: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> Self {
        Self::dialing(retrier, Arc::new(NoDial), settings).await
    }

    async fn dialing(
        retrier: Option<Arc<dyn Retrier>>,
        dialer: Arc<dyn Dialer>,
        settings: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> Self {
        Self::desking(retrier, None, dialer, settings).await
    }

    async fn desking(
        retrier: Option<Arc<dyn Retrier>>,
        desk: Option<Arc<dyn Desking>>,
        dialer: Arc<dyn Dialer>,
        settings: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> Self {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        settings(me, &mut held);
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), dialer);
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        peers.coordinate(coordinator.clone());
        let source = Arc::new(Fixed::default());
        let mut attention = Attention::new(me, store.clone(), peers.clone(), coordinator)
            .with_source(source.clone());
        if let Some(retrier) = retrier {
            attention = attention.with_retrier(retrier);
        }
        if let Some(desk) = desk {
            attention = attention.with_desk(desk);
        }
        let attention = Arc::new(attention);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = crate::api::attention::router(attention.clone(), peers.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self {
            _data: data,
            me,
            store,
            peers,
            attention,
            source,
            addr,
            _server: server,
        }
    }

    async fn call(&self, method: &str, path: &str) -> (u16, String) {
        self.send(method, path, "").await
    }

    async fn call_carried(&self, method: &str, path: &str) -> (u16, String) {
        let marked = format!("{}: 1\r\n", crate::sync::call::CARRIED);
        self.send(method, path, &marked).await
    }

    async fn send(&self, method: &str, path: &str, headers: &str) -> (u16, String) {
        self.request(method, path, headers, "").await
    }

    async fn request(&self, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
            .await
            .expect("the routes answer in time")
            .unwrap();
        let response = String::from_utf8(response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (
            head.split(' ').nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    }

    async fn hear(&self, peer: MachineId) {
        crate::test_peer::hear(&self.peers, peer).await;
    }

    async fn answering(&self, peer: MachineId, outcome: Outcome) {
        self.answering_at(peer, outcome, PROTOCOL).await;
    }

    async fn answering_at(&self, peer: MachineId, outcome: Outcome, speaks: u16) {
        let (ours, theirs) = Conn::pair();
        tokio::spawn({
            let peers = self.peers.clone();
            async move { peers.accept(ours).await }
        });
        let Conn { send, mut recv } = theirs;
        let hello = PeerMessage::Hello {
            protocol: speaks,
            machine: peer,
            versions: BTreeMap::new(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        };
        let nothing = PeerMessage::Records {
            protocol: speaks,
            records: Vec::new(),
        };
        let copy = PeerMessage::Settings {
            protocol: speaks,
            settings: Box::new(
                self.store
                    .lock()
                    .unwrap()
                    .settings()
                    .unwrap()
                    .for_protocol(speaks),
            ),
        };
        for message in [hello, nothing, copy] {
            send.send(serde_json::to_string(&message).unwrap())
                .await
                .unwrap();
        }
        tokio::spawn(async move {
            while let Some(text) = recv.recv().await {
                let Ok(PeerMessage::Edit { id: Some(id), .. }) = serde_json::from_str(&text) else {
                    continue;
                };
                let answer = PeerMessage::Answer {
                    protocol: speaks,
                    id,
                    outcome: outcome.clone(),
                };
                let text = serde_json::to_string(&answer).unwrap();
                if send.send(text).await.is_err() {
                    return;
                }
            }
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let copied = || {
            self.store
                .lock()
                .unwrap()
                .factory_catch_up(peer)
                .unwrap()
                .spoke
                == Some(speaks)
        };
        while !(self.peers.online().contains(&peer) && copied()) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the peer was not heard"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn hold(&self, world: &World) {
        let mut store = self.store.lock().unwrap();
        for record in &world.records {
            store.apply(record, record.owner()).unwrap();
        }
    }

    async fn kinds(&self) -> Vec<(String, String)> {
        let (status, body) = self.call("GET", "/api/attention").await;
        assert_eq!(status, 200, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["kind"].as_str().unwrap().to_owned(),
                    i["machine"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    fn reads(&self) -> usize {
        self.source.0.load(Ordering::SeqCst)
    }

    fn overwritten_id(&self) -> String {
        let (key, overwritten) = self.overwritten().into_iter().next().unwrap();
        let Stamp { seq, by } = overwritten.lost_stamp;
        format!("setting_overwritten:{key}@{seq}.{by}")
    }

    fn dismissed(&self) -> BTreeSet<String> {
        self.store.lock().unwrap().settings().unwrap().dismissed
    }

    fn overwritten(&self) -> BTreeMap<SettingKey, Overwritten> {
        self.store.lock().unwrap().settings().unwrap().overwritten
    }
}

fn with_overwritten(me: MachineId, settings: &mut SharedSettings) {
    let project = Project {
        id: ProjectId::random(),
        name: "secret-name".into(),
        repo: "https://tom:hunter2@github.com/o/foundry.git".into(),
        login: None,
    };
    settings.overwritten.insert(
        SettingKey::Project(project.id),
        Overwritten {
            kept: Some(SettingValue::Project(project.clone())),
            lost: Some(SettingValue::Project(Project {
                name: "other-name".into(),
                ..project
            })),
            lost_stamp: Stamp { seq: 1, by: me },
        },
    );
}

#[tokio::test]
async fn the_list_holds_the_fleets_items_and_each_sources() {
    let served = Served::new(with_overwritten).await;
    let (status, body) = served.call("GET", "/api/attention").await;
    assert_eq!(status, 200, "{body}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    let items = json["items"].as_array().unwrap();
    let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["gateway_unhealthy", "setting_overwritten"]);
    for item in items {
        for field in ["id", "what", "todo", "machine", "machine_name"] {
            assert!(item[field].is_string(), "{field}: {item}");
        }
        assert_eq!(item["machine"], served.me.to_string());
    }
    assert!(!body.contains("hunter2"), "{body}");
}

fn with_factory_on(me: MachineId, settings: &mut SharedSettings) -> ProjectId {
    let project = Project {
        id: ProjectId::random(),
        name: "foundry".into(),
        repo: "https://github.com/o/foundry.git".into(),
        login: None,
    };
    let id = project.id;
    settings.projects.push(project);
    settings.project_factory.insert(
        id,
        ProjectFactory {
            on: true,
            logins: vec!["octocat".into()],
            paused: false,
            ..Default::default()
        },
    );
    settings.priority = vec![me];
    id
}

#[tokio::test]
async fn the_list_raises_the_factory_items_of_the_statuses_the_store_holds() {
    let project = Arc::new(Mutex::new(None));
    let served = Served::new({
        let project = project.clone();
        move |me, settings| *project.lock().unwrap() = Some(with_factory_on(me, settings))
    })
    .await;
    let project = project.lock().unwrap().unwrap();
    let mut status = holding(project, 1, 1);
    status.held_up.push(held_up(12, HeldUpKind::Stuck, "no"));
    let session = SessionId::random();
    status.runs.push(LiveRun {
        run: run(13),
        title: "fix login".into(),
        step: "building".into(),
        machine: served.me,
        gate_retries_used: 0,
        minutes_used: 1,
        workspaces: Vec::new(),
        sessions: vec![session],
        holds_slot: false,
        holds_gate: false,
        relaunching: false,
        host: None,
        gating: false,
        pr_url: None,
        built_at: None,
        claimed_at: None,
        gate_at: None,
        activity: None,
        activity_since: None,
        ruling: None,
        note: None,
        limits_minutes: None,
        stop_requested: false,
        gate_machine: None,
        conflict: false,
        merge_note: None,
        merge_blocked: None,
        gate_attempt: None,
        decision: None,
        queue: None,
    });
    let record = FactoryRecord {
        owner: served.me,
        version: 1,
        body: FactoryBody::Status(status),
    };
    let stuck = AnyRecord::Session(Record {
        owner: served.me,
        version: 1,
        deleted: false,
        body: Session {
            id: session,
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "opus".into(),
            state: SessionState::Stuck,
            ..Session::fixture()
        },
    });
    {
        let mut store = served.store.lock().unwrap();
        store.apply_factory(&record, served.me).unwrap();
        store.apply(&stuck, served.me).unwrap();
    }
    let kinds = served.kinds().await;
    let me = served.me.to_string();
    assert!(
        kinds.contains(&("run_stuck".to_owned(), me.clone())),
        "{kinds:?}"
    );
    assert!(
        !kinds.contains(&("session_stuck".to_owned(), me)),
        "{kinds:?}"
    );
}

#[tokio::test]
async fn freshness_and_marks_given_to_the_list_are_read() {
    let data = tempfile::tempdir().unwrap();
    let me = MachineId::random();
    let mut store = Store::open(data.path().join("foundry.db")).unwrap();
    let mut held = store.settings().unwrap();
    held.seq += 1;
    let project = with_factory_on(me, &mut held);
    store.apply_settings(held).unwrap();
    let session = Session {
        id: SessionId::random(),
        workspace: WorkspaceId::random(),
        terminal: TerminalId::random(),
        model: "opus".into(),
        state: SessionState::Stuck,
        ..Session::fixture()
    };
    let record = AnyRecord::Session(Record {
        owner: me,
        version: 1,
        deleted: false,
        body: session.clone(),
    });
    store.apply(&record, me).unwrap();
    let mut marked = Marked::default();
    marked.sessions.insert(session.id, project);
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
    let clock = Arc::new(FakeClock::new());
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let freshness = Arc::new(Freshness::new(dyn_clock.clone()));
    let attention = Attention::new(me, store.clone(), peers, coordinator).with_factory(
        dyn_clock,
        freshness.clone(),
        Arc::new(marked),
    );
    let kinds = |items: Vec<Item>| items.into_iter().map(|i| i.kind).collect::<Vec<_>>();

    assert_eq!(kinds(attention.items().await.unwrap()), []);
    let read_at = store.lock().unwrap().revision().unwrap();
    clock.advance(10 * MINUTE);
    assert_eq!(kinds(attention.items().await.unwrap()), [Kind::FactoryIdle]);
    assert_eq!(store.lock().unwrap().revision().unwrap(), read_at);
    assert!(
        lock(&attention.held)
            .snap
            .as_ref()
            .is_some_and(|snap| snap.revision == read_at)
    );
    freshness.held(project);
    assert_eq!(kinds(attention.items().await.unwrap()), []);
}

fn busy_peer(world: &mut World) {
    let peer = world.peer;
    world.session(peer, SessionState::WaitingForYou);
    let setup = TerminalId::random();
    let workspace = world.workspace(peer, Some(setup));
    world.terminal(peer, setup, workspace, Some(Some(1)), false);
    world.sample(peer, 100 * GB, Some("v0.2.0"));
}

#[tokio::test]
async fn a_peers_records_raise_its_items_on_this_machine() {
    let mut world = World::new();
    busy_peer(&mut world);
    let (peer, machines) = (world.peer, world.settings.machines.clone());
    let served = Served::new(|_, settings| settings.machines = machines).await;
    served.hold(&world);
    served.hear(peer).await;

    let peer = peer.to_string();
    let kinds = served.kinds().await;
    for kind in ["session_waiting", "setup_failed", "update_refused"] {
        assert!(
            kinds.contains(&(kind.to_owned(), peer.clone())),
            "{kind}: {kinds:?}"
        );
    }
    assert!(
        !kinds.contains(&("machine_offline".to_owned(), peer)),
        "{kinds:?}"
    );
}

#[tokio::test]
async fn a_peer_heard_with_no_store_write_drops_its_offline_item_and_keeps_the_sources() {
    let world = World::new();
    let (peer, machines) = (world.peer, world.settings.machines.clone());
    let served = Served::new(|_, settings| settings.machines = machines).await;
    let offline = ("machine_offline".to_owned(), peer.to_string());
    let sourced = ("gateway_unhealthy".to_owned(), served.me.to_string());
    for _ in 0..2 {
        let kinds = served.kinds().await;
        assert!(kinds.contains(&offline), "{kinds:?}");
        assert!(kinds.contains(&sourced), "{kinds:?}");
    }
    served.hear(peer).await;
    for _ in 0..2 {
        let kinds = served.kinds().await;
        assert!(!kinds.contains(&offline), "{kinds:?}");
        assert!(kinds.contains(&sourced), "{kinds:?}");
    }
}

#[test]
fn a_read_takes_in_only_the_records_written_since_the_last_read() {
    let mut world = World::new();
    busy_peer(&mut world);
    let (me, peer) = (world.me, world.peer);
    let waiting = world.session(me, SessionState::WaitingForYou);
    let data = tempfile::tempdir().unwrap();
    let mut store = Store::open(data.path().join("foundry.db")).unwrap();
    for record in &world.records {
        store.apply(record, record.owner()).unwrap();
    }
    let mut held = Held::default();
    assert_eq!(held.load(&store).unwrap(), world.records.len());
    assert_eq!(held.load(&store).unwrap(), 0);

    world.put_session(
        me,
        Session {
            state: SessionState::Working,
            ..waiting.clone()
        },
        false,
    );
    let changed = world.records.last().unwrap();
    store.apply(changed, me).unwrap();
    assert_eq!(held.load(&store).unwrap(), 1);
    assert_eq!(held.load(&store).unwrap(), 0);
    let mut seen = held.as_seen(&[me, peer].into());
    let by_version = |records: &mut Vec<AnyRecord>| records.sort_by_key(AnyRecord::version);
    by_version(&mut seen);
    by_version(&mut world.records);
    assert_eq!(seen, world.records);
}

#[tokio::test]
async fn the_list_follows_a_record_from_one_read_to_the_next() {
    let mut world = World::new();
    let (peer, machines) = (world.peer, world.settings.machines.clone());
    let waiting = world.session(peer, SessionState::WaitingForYou);
    let served = Served::new(|_, settings| settings.machines = machines).await;
    served.hold(&world);
    served.hear(peer).await;
    let raised = ("session_waiting".to_owned(), peer.to_string());
    assert!(served.kinds().await.contains(&raised));

    for (state, stands) in [
        (SessionState::Working, false),
        (SessionState::WaitingForYou, true),
    ] {
        let session = Session {
            state,
            ..waiting.clone()
        };
        world.put_session(peer, session, false);
        served.hold(&world);
        let kinds = served.kinds().await;
        assert_eq!(kinds.contains(&raised), stands, "{state:?}: {kinds:?}");
    }
}

#[tokio::test]
async fn a_record_this_build_cannot_read_hides_its_owners_items_and_no_other_owners() {
    let mut world = World::new();
    let (other, peer, machines) = (world.me, world.peer, world.settings.machines.clone());
    world.sample(other, 100 * GB, Some("v0.2.0"));
    world.sample(peer, 100 * GB, Some("v0.2.0"));
    let served = Served::new(|_, settings| settings.machines = machines).await;
    served.hold(&world);
    let refused = |machine: MachineId| ("update_refused".to_owned(), machine.to_string());
    let kinds = served.kinds().await;
    assert!(kinds.contains(&refused(other)), "{kinds:?}");
    assert!(kinds.contains(&refused(peer)), "{kinds:?}");

    let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
    conn.execute(
        "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            "printer",
            "unreadable",
            peer.to_string(),
            1000,
            r#"{"kind":"printer"}"#
        ],
    )
    .unwrap();
    let kinds = served.kinds().await;
    assert!(kinds.contains(&refused(other)), "{kinds:?}");
    assert!(!kinds.contains(&refused(peer)), "{kinds:?}");
}

#[tokio::test]
async fn an_offline_machines_sessions_and_setup_raise_nothing_but_machine_offline() {
    let mut world = World::new();
    busy_peer(&mut world);
    let (peer, machines) = (world.peer, world.settings.machines.clone());
    let served = Served::new(|_, settings| settings.machines = machines).await;
    served.hold(&world);

    let peer = peer.to_string();
    let mut kinds: Vec<&str> = Vec::new();
    let held = served.kinds().await;
    for (kind, machine) in &held {
        if *machine == peer {
            kinds.push(kind);
        }
    }
    kinds.sort_unstable();
    assert_eq!(kinds, ["machine_offline", "update_refused"], "{held:?}");
}

mod dismissed {
    use foundry_proto::messages::DISMISSED_SINCE;

    use super::*;

    async fn listed(served: &Served, list: &str) -> Vec<String> {
        let (status, body) = served.call("GET", "/api/attention").await;
        assert_eq!(status, 200, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let Some(items) = json[list].as_array() else {
            panic!("no {list} in {body}");
        };
        items
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn kinds(served: &Served) -> Vec<String> {
        listed(served, "items")
            .await
            .iter()
            .map(|id| id.split(':').next().unwrap().to_owned())
            .collect()
    }

    async fn post(served: &Served, id: &str, does: &str) -> (u16, String) {
        served
            .call("POST", &format!("/api/attention/{id}/{does}"))
            .await
    }

    #[tokio::test]
    async fn a_dismissed_card_leaves_the_items_and_is_listed_as_dismissed() {
        let served = Served::new(with_overwritten).await;
        let (gateway, overwritten) = (
            format!("gateway_unhealthy:{}", served.me),
            served.overwritten_id(),
        );
        assert_eq!(
            listed(&served, "items").await,
            [gateway.clone(), overwritten.clone()]
        );
        assert!(listed(&served, "dismissed").await.is_empty());

        let (status, body) = post(&served, &gateway, "dismiss").await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(listed(&served, "items").await, [overwritten]);
        assert_eq!(listed(&served, "dismissed").await, [gateway]);
        assert_eq!(kinds(&served).await, ["setting_overwritten"]);
    }

    #[tokio::test]
    async fn a_dismissed_card_stays_gone_on_later_passes_and_after_a_restart() {
        let served = Served::new(with_overwritten).await;
        let gateway = format!("gateway_unhealthy:{}", served.me);
        let (status, body) = post(&served, &gateway, "dismiss").await;
        assert_eq!(status, 204, "{body}");
        for _ in 0..3 {
            assert_eq!(kinds(&served).await, ["setting_overwritten"]);
        }

        let store = Arc::new(Mutex::new(
            Store::open(served._data.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(served.me, store.clone(), Arc::new(NoDial));
        let coordinator = Arc::new(Coordinator::new(served.me, store.clone(), peers.clone()));
        let restarted =
            Attention::new(served.me, store, peers, coordinator).with_source(served.source.clone());
        let ids: Vec<String> = restarted
            .items()
            .await
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(ids, [served.overwritten_id()]);
    }

    #[tokio::test]
    async fn a_card_of_another_kind_or_about_something_else_still_shows() {
        let served = Served::new(with_overwritten).await;
        let gateway = format!("gateway_unhealthy:{}", served.me);
        for other in [
            format!("gateway_unhealthy:{}", MachineId::random()),
            format!("factory_idle:{}", served.me),
        ] {
            let (status, body) = post(&served, &other, "dismiss").await;
            assert_eq!(status, 204, "{body}");
        }
        assert_eq!(
            listed(&served, "items").await,
            [gateway, served.overwritten_id()]
        );
        assert!(listed(&served, "dismissed").await.is_empty());
    }

    #[tokio::test]
    async fn an_item_s_bare_id_dismisses_and_restores_the_card_that_stands_for_it() {
        let (served, id) = served_holding(None, stopped_at(7), |_, _| {}).await;
        let card = format!("{id}@7");
        for (does, from, to) in [
            ("dismiss", "items", "dismissed"),
            ("restore", "dismissed", "items"),
        ] {
            assert!(cards_of(&served, from).await.contains(&card), "{does}");
            let (status, body) = post(&served, &id, does).await;
            assert_eq!(status, 204, "{body}");
            assert!(!cards_of(&served, from).await.contains(&card), "{does}");
            assert!(cards_of(&served, to).await.contains(&card), "{does}");
        }
    }

    #[tokio::test]
    async fn a_restored_card_shows_again() {
        let served = Served::new(with_overwritten).await;
        let gateway = format!("gateway_unhealthy:{}", served.me);
        for (does, left) in [
            ("dismiss", vec!["setting_overwritten"]),
            ("restore", vec!["gateway_unhealthy", "setting_overwritten"]),
        ] {
            let (status, body) = post(&served, &gateway, does).await;
            assert_eq!(status, 204, "{does}: {body}");
            assert_eq!(kinds(&served).await, left, "{does}");
        }
        assert!(listed(&served, "dismissed").await.is_empty());
    }

    #[tokio::test]
    async fn a_dismissed_overwritten_setting_can_be_restored_and_a_later_overwrite_shows() {
        let served = Served::new(with_overwritten).await;
        let first = served.overwritten_id();
        let (status, body) = post(&served, &first, "dismiss").await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(kinds(&served).await, ["gateway_unhealthy"]);
        assert_eq!(
            listed(&served, "dismissed").await,
            std::slice::from_ref(&first)
        );
        assert_eq!(served.overwritten().len(), 1);

        {
            let mut store = served.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            for overwritten in settings.overwritten.values_mut() {
                overwritten.lost_stamp.seq += 1;
            }
            store.apply_settings(settings).unwrap();
        }
        let second = served.overwritten_id();
        assert_ne!(first, second);
        assert!(listed(&served, "items").await.contains(&second));
    }

    fn stopped_at(at: u64) -> HeldUp {
        HeldUp {
            held_since: Some(at),
            ..held_up(12, HeldUpKind::Stuck, "no")
        }
    }

    async fn cards_of(served: &Served, list: &str) -> Vec<String> {
        let (status, body) = served.call("GET", "/api/attention").await;
        assert_eq!(status, 200, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let named = json[list].as_array().unwrap().iter();
        named
            .map(|item| item["card"].as_str().unwrap_or("none").to_owned())
            .collect()
    }

    #[tokio::test]
    async fn a_dismissed_stop_stays_gone_and_a_later_stop_of_the_same_run_shows() {
        let (served, id) = served_holding(None, stopped_at(7), |_, _| {}).await;
        let first = format!("{id}@7");
        assert!(cards_of(&served, "items").await.contains(&first));
        let (status, body) = post(&served, &first, "dismiss").await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(cards_of(&served, "dismissed").await, [first]);
        assert!(!listed(&served, "items").await.contains(&id));

        let project = served.store.lock().unwrap().settings().unwrap().projects[0].id;
        let mut status = holding(project, 1, 1);
        status.held_up.push(stopped_at(8));
        let record = FactoryRecord {
            owner: served.me,
            version: 2,
            body: FactoryBody::Status(status),
        };
        let applied = served
            .store
            .lock()
            .unwrap()
            .apply_factory(&record, served.me);
        applied.unwrap();
        assert!(
            cards_of(&served, "items")
                .await
                .contains(&format!("{id}@8"))
        );
        assert!(listed(&served, "dismissed").await.is_empty());
    }

    #[tokio::test]
    async fn a_card_with_no_time_is_named_by_its_id() {
        let served = Served::new(with_overwritten).await;
        assert_eq!(cards_of(&served, "items").await, ["none", "none"]);
    }

    #[tokio::test]
    async fn a_dismissed_stuck_run_can_still_be_retried() {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::ok(""),
        ]));
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let (served, id) = served_holding(Some(retrier), stopped_at(7), |_, _| {}).await;
        let (status, body) = post(&served, &format!("{id}@7"), "dismiss").await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(
            listed(&served, "dismissed").await,
            std::slice::from_ref(&id)
        );
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(tracker.fake.calls().len(), 2);
    }

    #[tokio::test]
    async fn dismissing_and_restoring_read_the_settings_and_no_records() {
        let served = Served::new(with_overwritten).await;
        for does in ["dismiss", "restore"] {
            let (status, body) = post(&served, &served.overwritten_id(), does).await;
            assert_eq!(status, 204, "{does}: {body}");
        }
        assert_eq!(served.reads(), 0);
    }

    #[tokio::test]
    async fn what_names_no_card_is_refused_and_changes_nothing() {
        let served = Served::new(with_overwritten).await;
        for does in ["dismiss", "restore"] {
            for id in ["nonsense", "factory_idle:", "Factory:x"] {
                let (status, body) = post(&served, id, does).await;
                assert_eq!(status, 409, "{does} {id}: {body}");
            }
        }
        assert!(served.dismissed().is_empty());
    }

    #[tokio::test]
    async fn an_older_acting_coordinator_is_sent_no_dismissal() {
        let peer = MachineId::random();
        let served = Served::new(|me, settings| {
            with_overwritten(me, settings);
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
        })
        .await;
        served
            .answering_at(
                peer,
                Outcome::Numbered {
                    stamp: Stamp { seq: 99, by: peer },
                },
                DISMISSED_SINCE - 1,
            )
            .await;
        let (status, body) = post(&served, &served.overwritten_id(), "dismiss").await;
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("dismissed card"), "{body}");
        assert!(served.dismissed().is_empty());
    }
}

struct FakeRetrier {
    tracker: Option<Arc<TextChecked>>,
    only: Option<&'static str>,
    asked: Mutex<Vec<String>>,
}

impl FakeRetrier {
    fn new(tracker: Option<Arc<TextChecked>>) -> Arc<Self> {
        Arc::new(Self {
            tracker,
            only: None,
            asked: Mutex::default(),
        })
    }

    fn holding_only(login: &'static str, tracker: Arc<TextChecked>) -> Arc<Self> {
        Arc::new(Self {
            tracker: Some(tracker),
            only: Some(login),
            asked: Mutex::default(),
        })
    }
}

impl Retrier for FakeRetrier {
    fn tracker(&self, login: &str) -> Option<crate::factory::github::Hosts> {
        self.asked.lock().unwrap().push(login.to_owned());
        if self.only.is_some_and(|only| only != login) {
            return None;
        }
        let tracker = self.tracker.clone()?;
        Some(tracker.into())
    }

    fn hide(&self, text: &str) -> String {
        text.replace("s3cret", "[hidden]")
    }
}

fn approving(fake: crate::factory::github::FakeTracker) -> Arc<TextChecked> {
    Arc::new(TextChecked::new(
        fake,
        Some(OCTOCAT_CONFIG),
        TextCheck::Unchanged,
    ))
}

const OCTOCAT_CONFIG: &str = "tracker:\n  backend: do-work-io\nfactory:\n  instructors: [octocat]\n  base: main\n  provision: []\n  gate: [make check]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

const APPROVED: &str = "2026-11-20T10:00:00Z";

fn labels(names: &[&str]) -> crate::factory::github::Answer {
    let labels: Vec<String> = names
        .iter()
        .map(|name| format!("{{\"name\":\"{name}\"}}"))
        .collect();
    crate::factory::github::Answer::ok(format!("{{\"labels\":[{}]}}", labels.join(",")))
}

async fn served_holding(
    retrier: Option<Arc<dyn Retrier>>,
    held: HeldUp,
    more: impl FnOnce(MachineId, &mut SharedSettings),
) -> (Served, String) {
    served_dialing(retrier, Arc::new(NoDial), held, more).await
}

async fn served_dialing(
    retrier: Option<Arc<dyn Retrier>>,
    dialer: Arc<dyn Dialer>,
    held: HeldUp,
    more: impl FnOnce(MachineId, &mut SharedSettings),
) -> (Served, String) {
    served_desking(retrier, None, dialer, held, more).await
}

async fn served_desking(
    retrier: Option<Arc<dyn Retrier>>,
    desk: Option<Arc<dyn Desking>>,
    dialer: Arc<dyn Dialer>,
    held: HeldUp,
    more: impl FnOnce(MachineId, &mut SharedSettings),
) -> (Served, String) {
    let project = Arc::new(Mutex::new(None));
    let served = Served::desking(retrier, desk, dialer, {
        let project = project.clone();
        move |me, settings| {
            *project.lock().unwrap() = Some(with_factory_on(me, settings));
            more(me, settings);
        }
    })
    .await;
    let project = project.lock().unwrap().unwrap();
    let id = match held.kind {
        HeldUpKind::NeedsInfo => format!("run_needs_info:{}", held.run),
        _ => format!("run_stuck:{}", held.run),
    };
    let mut status = holding(project, 1, 1);
    status.held_up.push(held);
    let record = FactoryRecord {
        owner: served.me,
        version: 1,
        body: FactoryBody::Status(status),
    };
    served
        .store
        .lock()
        .unwrap()
        .apply_factory(&record, served.me)
        .unwrap();
    (served, id)
}

async fn served_with_a_stuck_run(retrier: Arc<FakeRetrier>) -> (Served, String) {
    served_holding(
        Some(retrier),
        held_up(12, HeldUpKind::Stuck, "no"),
        |_, _| {},
    )
    .await
}

fn acting_peer(peer: MachineId) -> impl FnOnce(MachineId, &mut SharedSettings) {
    move |me, settings| {
        settings.machines = vec![Machine {
            id: peer,
            name: "trilogy-mac".into(),
            address: "100.64.0.2".into(),
            key: Hex::default(),
        }];
        settings.priority = vec![peer, me];
    }
}

fn retry_path(id: &str) -> String {
    format!("/api/attention/{id}/retry")
}

#[tokio::test]
async fn retrying_a_stuck_run_swaps_its_label_as_the_projects_login_and_answers_204() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let (served, id) = served_with_a_stuck_run(retrier.clone()).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
    let calls = tracker.fake.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0][..3], ["issue", "view", "12"]);
    assert!(calls[0].contains(&"o/foundry".to_owned()), "{calls:?}");
    assert_eq!(calls[1][..3], ["issue", "edit", "12"]);
    assert_eq!(
        calls[1][5..],
        [
            "--add-label",
            "factory:ready",
            "--remove-label",
            "factory:stuck"
        ]
    );
}

#[tokio::test]
async fn a_retry_is_made_as_the_first_login_of_the_project_this_machine_holds_a_token_for() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let retrier = FakeRetrier::holding_only("hubot", tracker.clone());
    let two = |_: MachineId, settings: &mut SharedSettings| {
        for factory in settings.project_factory.values_mut() {
            factory.logins = vec!["octocat".into(), "hubot".into()];
        }
    };
    let (served, id) = served_holding(
        Some(retrier.clone()),
        held_up(12, HeldUpKind::Stuck, "no"),
        two,
    )
    .await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(tracker.fake.calls().len(), 2);

    let neither = FakeRetrier::holding_only("someone-else", tracker);
    let (served, id) =
        served_holding(Some(neither), held_up(12, HeldUpKind::Stuck, "no"), two).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("github:octocat"), "{body}");
}

#[tokio::test]
async fn retrying_a_run_whose_issue_is_no_longer_stuck_is_a_conflict_and_writes_nothing() {
    let tracker = approving(crate::factory::github::FakeTracker::answering([labels(&[
        "factory:ready",
    ])]));
    let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("factory:stuck"), "{body}");
    assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
}

#[tokio::test]
async fn retrying_a_run_the_factory_says_is_not_retryable_is_a_conflict_and_never_reaches_github() {
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let (served, id) = served_holding(
        Some(retrier.clone()),
        not_retryable(12, HeldUpKind::Stuck),
        |_, _| {},
    )
    .await;
    let (status, list) = served.call("GET", "/api/attention").await;
    assert_eq!(status, 200, "{list}");
    assert!(list.contains(r#""retryable":false"#), "{list}");
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("does not mark the run"), "{body}");
    assert!(body.contains("apply factory:ready"), "{body}");
    assert!(retrier.asked.lock().unwrap().is_empty());
    assert!(tracker.fake.calls().is_empty());
}

#[tokio::test]
async fn retrying_checks_the_issue_text_against_the_runs_approval_and_the_configs_instructors() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(
        tracker.checked(),
        vec![(APPROVED.to_owned(), vec!["octocat".to_owned()])]
    );
}

#[tokio::test]
async fn retrying_a_run_whose_issue_text_is_not_as_approved_is_a_conflict_and_writes_nothing() {
    for check in [TextCheck::Changed, TextCheck::Unjudged] {
        let tracker = Arc::new(TextChecked::new(
            crate::factory::github::FakeTracker::answering([labels(&["factory:stuck"])]),
            Some(OCTOCAT_CONFIG),
            check,
        ));
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{check:?}: {body}");
        assert!(body.contains("not as an instructor approved it"), "{body}");
        assert!(body.contains("apply factory:ready on GitHub"), "{body}");
        assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
    }
}

#[tokio::test]
async fn a_retry_whose_text_check_or_config_read_fails_edits_nothing_and_says_so() {
    use crate::factory::github::{OtherKind, TrackerError};
    let stuck = || crate::factory::github::FakeTracker::answering([labels(&["factory:stuck"])]);
    let timeout = TrackerError::Timeout {
        command: "gh api graphql".into(),
        seconds: 60,
    };
    let refused = TrackerError::Other {
        kind: OtherKind::Failed,
        message: "HTTP 500".into(),
    };
    let cases = [
        (
            TextChecked::new(stuck(), Some(OCTOCAT_CONFIG), TextCheck::Unchanged)
                .failing_check(timeout),
            504,
        ),
        (
            TextChecked::new(stuck(), Some(OCTOCAT_CONFIG), TextCheck::Unchanged)
                .failing_tip(refused),
            502,
        ),
    ];
    for (tracker, want) in cases {
        let tracker = Arc::new(tracker);
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, want, "{body}");
        assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
    }
}

#[tokio::test]
async fn retrying_with_no_config_to_name_the_instructors_is_a_conflict_and_writes_nothing() {
    let tracker = Arc::new(TextChecked::new(
        crate::factory::github::FakeTracker::answering([labels(&["factory:stuck"])]),
        None,
        TextCheck::Unchanged,
    ));
    let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains(".dw/config.yml on main is missing"), "{body}");
    assert!(tracker.checked().is_empty());
    assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
}

#[tokio::test]
async fn retrying_a_run_with_no_recorded_approval_is_a_conflict_and_never_reaches_github() {
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let unapproved = HeldUp {
        approved_at: None,
        machine: None,
        ..held_up(12, HeldUpKind::Stuck, "no")
    };
    let (served, id) = served_holding(Some(retrier.clone()), unapproved, |_, _| {}).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("no recorded approval"), "{body}");
    assert!(retrier.asked.lock().unwrap().is_empty());
    assert!(tracker.fake.calls().is_empty());
}

#[tokio::test]
async fn retrying_any_other_kind_of_item_is_a_conflict_and_never_reaches_github() {
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let (served, _) = served_with_a_stuck_run(retrier.clone()).await;
    let id = format!("gateway_unhealthy:{}", served.me);
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 409, "{body}");
    assert!(tracker.fake.calls().is_empty());
    assert!(retrier.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn retrying_an_item_that_does_not_stand_is_not_found() {
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let (served, _) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
    for id in [format!("run_stuck:{}", run(99)), "nonsense".to_owned()] {
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 404, "{id}: {body}");
    }
    assert!(tracker.fake.calls().is_empty());
}

#[tokio::test]
async fn retrying_without_a_token_for_the_login_is_503_naming_the_login() {
    let (served, id) = served_with_a_stuck_run(FakeRetrier::new(None)).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("octocat"), "{body}");
    assert!(
        body.contains("foundryd secret set github:octocat"),
        "{body}"
    );
    assert!(!body.contains("s3cret"), "{body}");
}

#[tokio::test]
async fn retrying_without_a_retrier_is_503() {
    let (served, id) = served_holding(None, held_up(12, HeldUpKind::Stuck, "no"), |_, _| {}).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 503, "{body}");
}

#[tokio::test]
async fn a_github_failure_on_a_retry_is_502_and_hides_the_secrets_in_its_message() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::fail(1, "HTTP 422 for token s3cret"),
    ]));
    let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker))).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 502, "{body}");
    assert!(body.contains("[hidden]"), "{body}");
    assert!(!body.contains("s3cret"), "{body}");
}

#[tokio::test]
async fn a_retry_gh_does_not_answer_in_time_is_504() {
    use crate::factory::github::Answer;
    for answer in [Answer::TimedOut, Answer::signal_killed()] {
        let tracker = approving(crate::factory::github::FakeTracker::answering([answer]));
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 504, "{body}");
    }
}

#[tokio::test]
async fn a_retry_for_an_acting_peer_whose_link_is_down_is_503_and_reaches_no_github() {
    let peer = MachineId::random();
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let (served, id) = served_holding(
        Some(retrier),
        held_up(12, HeldUpKind::Stuck, "no"),
        acting_peer(peer),
    )
    .await;
    served.hear(peer).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("trilogy-mac"), "{body}");
    assert!(tracker.fake.calls().is_empty());
}

struct Answers {
    status: u16,
    body: &'static str,
    paths: Arc<Mutex<Vec<String>>>,
}

impl Dialer for Answers {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        let (near, far) = Conn::pair();
        let (status, body, paths) = (self.status, self.body, self.paths.clone());
        tokio::spawn(async move {
            let Conn { send, mut recv } = far;
            let Some(text) = recv.recv().await else {
                return;
            };
            if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                paths.lock().unwrap().push(call.path);
            }
            let hex: String = body.bytes().map(|b| format!("{b:02x}")).collect();
            let answer = serde_json::json!({
                "type": "answer",
                "status": status,
                "body": hex,
                "version": 0,
            });
            let _ = send.send(answer.to_string()).await;
        });
        Box::pin(async { Ok(near) })
    }
}

#[tokio::test]
async fn a_retry_for_an_acting_peer_is_answered_as_the_peer_answers_and_runs_nothing_here() {
    let refused = r#"{"error":"issue #12 of o/foundry no longer carries factory:stuck, so nothing was changed"}"#;
    let older =
        r#"{"error":"the other machine does not take this request","reason":"not_carried"}"#;
    for (status, body) in [(204, ""), (409, refused), (400, older)] {
        let peer = MachineId::random();
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let dialer = Arc::new(Answers {
            status,
            body,
            paths: paths.clone(),
        });
        let (served, id) = served_dialing(
            Some(retrier.clone()),
            dialer,
            held_up(12, HeldUpKind::Stuck, "no"),
            acting_peer(peer),
        )
        .await;
        let numbered = Outcome::Numbered {
            stamp: Stamp { seq: 2, by: peer },
        };
        served.answering(peer, numbered).await;
        let (got, text) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(got, status, "{text}");
        assert_eq!(text, body);
        assert_eq!(*paths.lock().unwrap(), [retry_path(&id)]);
        assert!(retrier.asked.lock().unwrap().is_empty(), "{status}");
        assert!(tracker.fake.calls().is_empty(), "{status}");
    }
}

#[tokio::test]
async fn a_carried_retry_on_a_machine_that_no_longer_acts_is_503_and_not_carried_on() {
    let peer = MachineId::random();
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let (served, id) = served_holding(
        Some(FakeRetrier::new(Some(tracker.clone()))),
        held_up(12, HeldUpKind::Stuck, "no"),
        acting_peer(peer),
    )
    .await;
    served.hear(peer).await;
    let (status, body) = served.call_carried("POST", &retry_path(&id)).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("no longer acts"), "{body}");
    assert!(tracker.fake.calls().is_empty());
}

#[tokio::test]
async fn a_retry_writes_as_the_login_of_the_project_whose_factory_is_on_not_another_on_the_repo() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let (served, id) = served_holding(
        Some(retrier.clone()),
        held_up(12, HeldUpKind::Stuck, "no"),
        |_, settings| {
            let off = Project {
                id: ProjectId::random(),
                name: "foundry-old".into(),
                repo: "https://github.com/o/foundry".into(),
                login: None,
            };
            settings.project_factory.insert(
                off.id,
                ProjectFactory {
                    on: false,
                    logins: vec!["alice".into()],
                    paused: false,
                    ..ProjectFactory::default()
                },
            );
            settings.projects.insert(0, off);
        },
    )
    .await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
    assert_eq!(tracker.fake.calls().len(), 2);
}

#[tokio::test]
async fn a_retry_finds_the_project_whose_url_names_the_runs_repo_in_another_case() {
    use crate::factory::github::Answer;
    let tracker = approving(crate::factory::github::FakeTracker::answering([
        labels(&["factory:stuck"]),
        Answer::ok(""),
    ]));
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let (served, id) = served_holding(
        Some(retrier.clone()),
        held_up(12, HeldUpKind::Stuck, "no"),
        |_, settings| settings.projects[0].repo = "https://github.com/O/Foundry.git".into(),
    )
    .await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
}

#[tokio::test]
async fn a_retry_of_a_run_whose_repo_no_project_with_its_factory_on_works_is_409_and_asks_no_login()
{
    let tracker = approving(crate::factory::github::FakeTracker::new());
    let retrier = FakeRetrier::new(Some(tracker.clone()));
    let mut held = held_up(12, HeldUpKind::Stuck, "no");
    held.run = RunId::new("o/elsewhere", 12, 1).unwrap();
    let (served, id) = served_holding(Some(retrier.clone()), held, |_, _| {}).await;
    let (status, body) = served.call("POST", &retry_path(&id)).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("o/elsewhere"), "{body}");
    assert!(retrier.asked.lock().unwrap().is_empty());
    assert!(tracker.fake.calls().is_empty());
}

#[test]
fn only_an_edit_that_may_have_been_numbered_is_504_and_a_refusal_is_502() {
    let id = MachineId::random();
    let cases = [
        (CoordinatorError::NotLinked(id), 503),
        (
            CoordinatorError::Older {
                acting: id,
                speaks: 3,
            },
            503,
        ),
        (
            CoordinatorError::Unsettled {
                from: id,
                acting: id,
            },
            503,
        ),
        (
            CoordinatorError::Refused {
                reason: "no".into(),
                field: None,
            },
            502,
        ),
        (
            CoordinatorError::RefusedInFull {
                sentence: "no".into(),
                conflict: false,
            },
            502,
        ),
        (
            CoordinatorError::RefusedInFull {
                sentence: "no".into(),
                conflict: true,
            },
            409,
        ),
        (CoordinatorError::NoAnswer { acting: id }, 504),
        (
            CoordinatorError::Unwritable(serde_json::from_str::<u8>("x").unwrap_err()),
            500,
        ),
        (
            CoordinatorError::Store(StoreError::TooLarge {
                what: "x",
                value: 1,
            }),
            500,
        ),
    ];
    for (error, status) in cases {
        assert_eq!(crate::api::edit_status(&error).as_u16(), status, "{error}");
    }
}

#[tokio::test]
async fn a_dismissal_the_coordinator_cannot_send_answers_its_error_without_the_value() {
    let peer = MachineId::random();
    let served = Served::new(|me, settings| {
        with_overwritten(me, settings);
        settings.machines = vec![Machine {
            id: peer,
            name: "trilogy-mac".into(),
            address: "100.64.0.2".into(),
            key: Hex::default(),
        }];
        settings.priority = vec![peer, me];
    })
    .await;
    served.hear(peer).await;

    let id = served.overwritten_id();
    let (status, body) = served
        .call("POST", &format!("/api/attention/{id}/dismiss"))
        .await;
    assert_eq!(status, 503, "{body}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    let error = json["error"].as_str().unwrap();
    assert!(error.contains(&peer.to_string()), "{error}");
    for value in ["hunter2", "github.com", "secret-name", "other-name"] {
        assert!(!body.contains(value), "{value} in {body}");
    }
    assert!(served.dismissed().is_empty());
}

#[tokio::test]
async fn a_dismissal_the_acting_coordinator_refuses_answers_the_refusal_without_the_value() {
    let peer = MachineId::random();
    let served = Served::new(|me, settings| {
        with_overwritten(me, settings);
        settings.machines = vec![Machine {
            id: peer,
            name: "trilogy-mac".into(),
            address: "100.64.0.2".into(),
            key: Hex::default(),
        }];
        settings.priority = vec![peer, me];
    })
    .await;
    let reason = format!("{peer} could not store it");
    served
        .answering(
            peer,
            Outcome::Refused {
                reason: reason.clone(),
                conflict: false,
                field: None,
                runs: Vec::new(),
            },
        )
        .await;

    let id = served.overwritten_id();
    let (status, body) = served
        .call("POST", &format!("/api/attention/{id}/dismiss"))
        .await;
    assert_eq!(status, 502, "{body}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    let error = json["error"].as_str().unwrap();
    assert!(error.contains(&reason), "{error}");
    for value in ["hunter2", "github.com", "secret-name", "other-name"] {
        assert!(!body.contains(value), "{value} in {body}");
    }
    assert!(served.dismissed().is_empty());
}

#[tokio::test]
async fn a_dismissal_the_acting_coordinator_numbers_answers_204() {
    let peer = MachineId::random();
    let served = Served::new(|me, settings| {
        with_overwritten(me, settings);
        settings.machines = vec![Machine {
            id: peer,
            name: "trilogy-mac".into(),
            address: "100.64.0.2".into(),
            key: Hex::default(),
        }];
        settings.priority = vec![peer, me];
    })
    .await;
    served
        .answering(
            peer,
            Outcome::Numbered {
                stamp: Stamp { seq: 99, by: peer },
            },
        )
        .await;

    let id = served.overwritten_id();
    let (status, body) = served
        .call("POST", &format!("/api/attention/{id}/dismiss"))
        .await;
    assert_eq!(status, 204, "{body}");
}

mod factory_attention_visibility;

mod relay;

mod title_and_detail {
    use foundry_proto::factory::GateInfraDetail;

    use super::*;

    #[test]
    fn a_foreign_claim_has_its_whole_what_as_its_title_and_no_detail() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.foreign.push(ForeignClaim {
            issue: 21.into(),
            title: "feat: add login".into(),
            state: "building".into(),
        });
        world.status(world.peer, status);
        let items = world.of(Kind::ForeignClaim);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].title.as_deref(), Some(items[0].what.as_str()));
        assert_eq!(items[0].detail, None);
    }

    #[test]
    fn a_disk_low_item_splits_the_machine_name_from_its_free_disk() {
        let mut world = World::new();
        let peer = world.peer;
        limit_disk(&mut world, peer, 10 * GB);
        world.sample(world.peer, 8 * GB, None);
        let items = world.of(Kind::DiskLow);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].title.as_deref(), Some("trilogy-mac"));
        assert_eq!(
            items[0].detail.as_deref(),
            Some("free disk 8.0 GB under limit 10.0 GB")
        );
        assert_eq!(
            items[0].what,
            "trilogy-mac: free disk 8.0 GB under limit 10.0 GB"
        );
    }

    #[test]
    fn an_update_refused_item_splits_its_title_from_why_it_rolled_back() {
        let mut world = World::new();
        world.sample(world.peer, 100 * GB, Some("v0.3.0"));
        let items = world.of(Kind::UpdateRefused);
        assert_eq!(items.len(), 1, "{items:?}");
        let name = &items[0].machine_name;
        assert_eq!(
            items[0].title.as_deref(),
            Some(format!("{name} rolled back v0.3.0").as_str())
        );
        assert_eq!(
            items[0].detail.as_deref(),
            Some("it did not become healthy")
        );
        assert_eq!(
            items[0].what,
            format!("{name} rolled back v0.3.0: it did not become healthy")
        );
    }

    #[test]
    fn the_quiet_factory_item_has_its_what_as_its_title_and_no_detail() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        let status = holding(project, 2, 9);
        world.freshness().received(&status);
        world.status(world.peer, status);
        clock.advance(10 * MINUTE);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].title.as_deref(), Some(items[0].what.as_str()));
        assert_eq!(items[0].detail, None);
    }

    #[test]
    fn the_quiet_factory_item_splits_its_title_from_the_holders_redacted_status_reason() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        let mut status = not_holding(
            project,
            NotHolding::HeldBy {
                machine: world.peer,
                generation: 4,
            },
        );
        status.idle = Some("git fetch https://tom:hunter2@github.com/o/foundry.git failed".into());
        world.status(world.me, status);
        world.freshness().received(&world.statuses[&project][0].1);
        clock.advance(10 * MINUTE);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        let title = "The factory of foundry has had no word for 10 minutes from trilogy-mac, \
                         which holds its lease at generation 4";
        let detail = "its status says: git fetch https://***@github.com/o/foundry.git failed";
        assert_eq!(items[0].title.as_deref(), Some(title));
        assert_eq!(items[0].detail.as_deref(), Some(detail));
        assert_eq!(items[0].what, format!("{title}: {detail}"));
        assert_eq!(items[0].machine, world.peer);
        assert_eq!(items[0].project, Some(project));
    }

    #[test]
    fn a_held_up_stuck_run_splits_its_title_from_its_redacted_reason() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(held_up(
            12,
            HeldUpKind::Stuck,
            "pushed to https://bot:hunter2@github.com/o/foundry",
        ));
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(
            item.title.as_deref(),
            Some("The factory's run of o/foundry#12 is stuck")
        );
        let detail = item.detail.clone().unwrap();
        assert!(!detail.contains("hunter2"), "{detail}");
        assert!(detail.contains("***@github.com"), "{detail}");
        assert_eq!(
            item.what,
            format!("{}: {detail}", item.title.clone().unwrap())
        );
    }

    #[test]
    fn a_gate_infra_item_with_a_detail_names_the_gate_in_its_detail() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        status.gate_infra_detail.push(GateInfraDetail {
            run: run(30),
            reason: "no machine holds review-gate".into(),
            failures: 1,
            passes_left: 4,
        });
        world.status(world.peer, status);
        let items = world.of(Kind::GateInfra);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(
            items[0].title.as_deref(),
            Some("A gate of the factory's run of o/foundry#30 could not run at all")
        );
        assert_eq!(
            items[0].detail.as_deref(),
            Some(
                "the gate could not run because no machine holds review-gate; it failed \
                     once and tries again in 4 passes"
            )
        );
    }

    #[test]
    fn a_gate_infra_item_with_no_detail_has_only_a_title() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        world.status(world.peer, status);
        let items = world.of(Kind::GateInfra);
        assert_eq!(items[0].title.as_deref(), Some(items[0].what.as_str()));
        assert_eq!(items[0].detail, None);
    }

    #[test]
    fn the_json_of_an_item_has_no_detail_key_when_it_has_none() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.foreign.push(ForeignClaim {
            issue: 21.into(),
            title: "port the gate".into(),
            state: "building".into(),
        });
        world.status(world.peer, status);
        let items = world.of(Kind::ForeignClaim);
        let json = serde_json::to_value(&items[0]).unwrap();
        assert!(json.get("detail").is_none(), "{json}");
        assert!(json.get("title").is_some(), "{json}");
    }
}

mod machine_pause {
    use super::*;

    fn overwritten_pause(kept: Option<SettingValue>, lost: Option<SettingValue>) -> Item {
        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        world.settings.overwritten.insert(
            SettingKey::Paused(peer),
            Overwritten {
                kept,
                lost,
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = items.into_iter().next().unwrap();
        assert_eq!(
            item.id,
            format!("setting_overwritten:{}@2.{me}", SettingKey::Paused(peer))
        );
        assert_eq!(item.machine, me);
        assert_eq!(
            item.title.as_deref(),
            Some("Two sides of a split both edited the pause of trilogy-mac")
        );
        item
    }

    #[test]
    fn a_kept_pause_over_a_lost_unpause_reads_paused_and_unpaused() {
        let item = overwritten_pause(Some(SettingValue::Paused), None);
        assert_eq!(
            item.detail.as_deref(),
            Some("kept paused; replaced unpaused, the edit made on this-mac")
        );
    }

    #[test]
    fn a_kept_unpause_over_a_lost_pause_reads_unpaused_and_paused() {
        let item = overwritten_pause(None, Some(SettingValue::Paused));
        assert_eq!(
            item.detail.as_deref(),
            Some("kept unpaused; replaced paused, the edit made on this-mac")
        );
    }
}

#[test]
fn an_overwritten_dismissal_reads_dismissed_and_restored() {
    let mut world = World::new();
    let me = world.me;
    world.settings.overwritten.insert(
        SettingKey::Dismissed("factory_idle:one".into()),
        Overwritten {
            kept: Some(SettingValue::Dismissed),
            lost: None,
            lost_stamp: Stamp { seq: 2, by: me },
        },
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(
        items[0].title.as_deref(),
        Some("Two sides of a split both edited a dismissed card")
    );
    assert_eq!(
        items[0].detail.as_deref(),
        Some("kept dismissed; replaced restored, the edit made on this-mac")
    );
}

mod away {
    use foundry_proto::settings::{AwayKind, AwaySettings};

    use super::*;

    fn away(digest_at: &str, zone: &str, notify: &[AwayKind]) -> Option<SettingValue> {
        Some(SettingValue::Away(AwaySettings {
            digest_at: digest_at.into(),
            zone: zone.into(),
            notify: notify.iter().copied().collect(),
        }))
    }

    fn overwritten_away(kept: Option<SettingValue>, lost: Option<SettingValue>) -> Item {
        let mut world = World::new();
        let me = world.me;
        world.settings.overwritten.insert(
            SettingKey::Away,
            Overwritten {
                kept,
                lost,
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = items.into_iter().next().unwrap();
        assert_eq!(item.id, format!("setting_overwritten:away@2.{me}"));
        assert_eq!(
            item.title.as_deref(),
            Some("Two sides of a split both edited the notification settings")
        );
        item
    }

    #[test]
    fn an_overwritten_away_setting_is_named_with_both_of_its_values() {
        let item = overwritten_away(
            away(
                "07:30",
                "Australia/Brisbane",
                &[AwayKind::SessionStuck, AwayKind::RunStuck],
            ),
            away("18:00", "Europe/London", &[AwayKind::SessionFailed]),
        );
        assert_eq!(
            item.detail.as_deref(),
            Some(
                "kept digest at 07:30 Australia/Brisbane \u{b7} 2 kinds to the webhook; \
                     replaced digest at 18:00 Europe/London \u{b7} 1 kind to the webhook, the \
                     edit made on this-mac"
            )
        );
    }

    #[test]
    fn an_away_setting_that_sends_no_kind_reads_nothing_to_the_webhook() {
        let item = overwritten_away(away("07:30", "UTC", &[]), None);
        assert_eq!(
            item.detail.as_deref(),
            Some(
                "kept digest at 07:30 UTC \u{b7} nothing to the webhook; replaced removed, \
                     the edit made on this-mac"
            )
        );
    }
}

mod limit;

mod notify_webhook {
    use foundry_proto::factory::GateInfraDetail;
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::record::Origin;
    use foundry_proto::settings::{Hour, Minute, Schedule, When};

    use super::*;
    use crate::placement::{Queue, Want};

    const SINCE: u64 = 1_790_000_000_000;
    const MARK: &str = "planted-by-the-run";

    fn sentence(item: &Item) -> Option<&str> {
        item.sentence.as_deref()
    }

    fn schedule(world: &mut World, name: &str) -> ScheduleId {
        let id = ScheduleId::random();
        world.settings.schedules.insert(
            id,
            Schedule {
                id,
                project: ProjectId::random(),
                base: None,
                name: name.into(),
                model: "opus".into(),
                prompt: MARK.into(),
                when: When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(100),
                fired: None,
                effort: None,
                limit_minutes: None,
                on_limit: None,
                limit_stamp: Stamp::default(),
            },
        );
        id
    }

    fn scheduled(schedule: ScheduleId) -> Origin {
        Origin::Scheduled {
            schedule,
            slot: EpochMs(SINCE - 60_000),
        }
    }

    fn raised(world: &mut World, state: SessionState, origin: Option<Origin>) -> Item {
        let mut body = world.session(world.peer, state);
        body.since = Some(SINCE);
        body.origin = origin;
        body.name = Some(MARK.into());
        let id = body.id;
        world.put_session(world.peer, body, false);
        let items = world.items();
        let mut found = items
            .into_iter()
            .filter(|item| item.id.ends_with(&id.to_string()));
        let item = found.next().unwrap();
        assert_eq!(found.next(), None);
        item
    }

    const STATES: [(SessionState, Kind, &str); 3] = [
        (
            SessionState::WaitingForYou,
            Kind::SessionWaiting,
            "is waiting for you",
        ),
        (SessionState::Stuck, Kind::SessionStuck, "is stuck"),
        (SessionState::Failed, Kind::SessionFailed, "failed"),
    ];

    #[test]
    fn a_scheduled_sessions_items_carry_since_and_a_sentence_of_its_schedule_and_machine() {
        for (state, kind, ending) in STATES {
            let mut world = World::new();
            let nightly = schedule(&mut world, "nightly triage");
            let item = raised(&mut world, state, Some(scheduled(nightly)));
            assert_eq!(item.kind, kind);
            assert_eq!(item.raised_at, Some(EpochMs(SINCE)), "{kind}");
            assert_eq!(
                item.sentence,
                Some(format!(
                    "The scheduled session of nightly triage on trilogy-mac {ending}"
                ))
            );
        }
    }

    #[test]
    fn a_schedule_no_longer_in_the_settings_reads_a_removed_schedule() {
        for origin in [scheduled(ScheduleId::random()), Origin::Unknown] {
            let mut world = World::new();
            schedule(&mut world, "another schedule");
            let item = raised(&mut world, SessionState::Stuck, Some(origin));
            assert_eq!(
                sentence(&item),
                Some("The scheduled session of a removed schedule on trilogy-mac is stuck")
            );
        }
    }

    #[test]
    fn a_session_with_no_origin_has_a_raise_time_and_no_sentence() {
        for (state, kind, _) in STATES {
            let mut world = World::new();
            schedule(&mut world, "nightly triage");
            let item = raised(&mut world, state, None);
            assert_eq!(item.kind, kind);
            assert_eq!(item.raised_at, Some(EpochMs(SINCE)), "{kind}");
            assert_eq!(item.sentence, None, "{kind}");
        }
    }

    #[test]
    fn a_session_record_with_no_since_raises_with_no_raise_time() {
        let mut world = World::new();
        world.session(world.peer, SessionState::Stuck);
        let items = world.of(Kind::SessionStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].raised_at, None);
    }

    #[test]
    fn a_held_up_run_carries_held_since_and_a_sentence_with_nothing_the_run_wrote() {
        for (kind, raises, ending) in [
            (HeldUpKind::Stuck, Kind::RunStuck, "is stuck"),
            (HeldUpKind::NeedsInfo, Kind::RunNeedsInfo, "asked questions"),
        ] {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.held_up.push(HeldUp {
                held_since: Some(SINCE),
                title: Some(MARK.into()),
                machine: Some(Target::Machine(world.me)),
                ..held_up(12, kind, MARK)
            });
            world.status(world.peer, status);
            let items = world.of(raises);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(items[0].what.contains(MARK), "{}", items[0].what);
            assert_eq!(items[0].raised_at, Some(EpochMs(SINCE)));
            assert_eq!(
                items[0].sentence,
                Some(format!(
                    "The factory's run of o/foundry#12 in foundry {ending}"
                ))
            );
        }
    }

    #[test]
    fn a_held_up_run_an_older_daemon_wrote_has_a_sentence_and_no_raise_time() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(held_up(12, HeldUpKind::Stuck, MARK));
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items[0].raised_at, None);
        assert_eq!(
            sentence(&items[0]),
            Some("The factory's run of o/foundry#12 in foundry is stuck")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_of_any_other_source_has_neither() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        status.gate_infra_detail.push(GateInfraDetail {
            run: run(30),
            reason: MARK.into(),
            failures: 1,
            passes_left: 4,
        });
        status.director_token_missing.push(run(31));
        status.unreadable.push(run(32));
        world.status(world.peer, status);
        let queue = Queue::new(world.me);
        queue.wait(
            Want {
                project,
                base: "main".into(),
                name: "fix login".into(),
                model: "opus".into(),
                prompt: None,
                effort: None,
                origin: None,
                limit_minutes: None,
                on_limit: None,
            },
            vec![],
        );
        tokio::time::advance(Duration::from_secs(301)).await;
        let mut items = world.items();
        let fleet = Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: world.records.clone(),
            settings: world.settings.clone(),
            online: world.online.clone(),
        };
        items.extend(queue.items(&fleet));
        for kind in [
            Kind::GateInfra,
            Kind::DirectorTokenMissing,
            Kind::RunStuck,
            Kind::PlacementWaiting,
        ] {
            let of: Vec<&Item> = items.iter().filter(|item| item.kind == kind).collect();
            assert_eq!(of.len(), 1, "{kind}: {items:?}");
            assert_eq!((of[0].raised_at, sentence(of[0])), (None, None), "{kind}");
        }
    }
}
