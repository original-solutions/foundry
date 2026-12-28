use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use foundry_proto::factory::{FactoryBody, FactoryRecord, ManualWorkspace, Power, SessionTask};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::state::SessionState;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::clock::FakeClock;
use crate::factory::vims::admission::{AskKind, Asker, Carry, RoomAsk};
use crate::factory::vims::fake::real;
use crate::factory::vims::relay::keys::{self, SessionStep, WorkspaceStep};
use crate::factory::vims::relay::owner::Plan;
use crate::factory::vims::relay::schedule::READ_EVERY;
use crate::factory::vims::relay::scripts::{Kind, Launch};
use crate::factory::vims::{Call, FakeVims, PRECONDITION_FAILED, Reply, Vims};
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const WS: &str = "wsp_ending";
const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;

fn machine(n: u128) -> MachineId {
    MachineId(Uuid::from_u128(
        0x3ac0_0000_0000_4000_8000_0000_0000_0000 + n,
    ))
}

fn a() -> MachineId {
    machine(1)
}

fn b() -> MachineId {
    machine(2)
}

struct Room {
    granted: Mutex<bool>,
    asked: Mutex<Vec<RoomAsk>>,
}

impl Carry for Room {
    fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
        self.asked
            .lock()
            .unwrap()
            .push(serde_json::from_slice(body).unwrap());
        let reply = if *self.granted.lock().unwrap() {
            json!({"granted": true})
        } else {
            json!({"granted": false, "reason": "Vims is full: 8 of 8 vCPU in use"})
        };
        Ok(Answer {
            status: 200,
            body: Bytes::from(reply.to_string()),
        })
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    vims: Arc<FakeVims>,
    store: Arc<Mutex<Store>>,
    clock: Arc<FakeClock>,
    room: Arc<Room>,
    disk: PathBuf,
    hide: crate::factory::ledger::Hide,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::open(dir.path().join("a.db")).unwrap()));
        let vims = Arc::new(FakeVims::new());
        vims.workspace(WS);
        let disk = dir.path().join("relay");
        Self {
            _dir: dir,
            vims,
            store,
            clock: Arc::new(FakeClock::new()),
            room: Arc::new(Room {
                granted: Mutex::new(true),
                asked: Mutex::default(),
            }),
            disk,
            hide: Arc::new(|text: &str| text.to_owned()),
        }
    }

    fn hiding(self, secret: &'static str) -> Self {
        Self {
            hide: Arc::new(move |text: &str| text.replace(secret, "***")),
            ..self
        }
    }

    fn relay(&self) -> Arc<Relay> {
        let vims: Arc<dyn Vims> = self.vims.clone();
        Arc::new(Relay::new(
            a(),
            self.store.clone(),
            self.disk.clone(),
            self.clock.clone(),
            Box::new(move || Some(vims.clone())),
            Some(Asker::new(self.room.clone())),
            self.hide.clone(),
        ))
    }

    fn ticks(&self, relay: &Arc<Relay>, n: usize) {
        for _ in 0..n {
            self.clock.advance(READ_EVERY);
            relay.tick();
        }
    }

    fn put(&self, owner: MachineId, body: FactoryBody) {
        let mut store = self.store.lock().unwrap();
        let version = if owner == a() {
            store.own_next_factory_version().unwrap()
        } else {
            store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
        };
        store
            .apply_factory(
                &FactoryRecord {
                    owner,
                    version,
                    body,
                },
                owner,
            )
            .unwrap();
    }

    fn workspace(&self, workspace: WorkspaceId) -> ManualWorkspace {
        self.store
            .lock()
            .unwrap()
            .manual_workspace(workspace)
            .unwrap()
            .unwrap()
    }

    fn record(&self, session: SessionId) -> foundry_proto::factory::HostSession {
        self.store
            .lock()
            .unwrap()
            .newest_host_session(session)
            .unwrap()
            .unwrap()
    }

    fn kept(&self, session: SessionId) -> crate::factory::vims::fake::KeptSession {
        self.vims.kept_session(WS, session).unwrap_or_default()
    }

    fn calls_of(&self, command: &str) -> Vec<Call> {
        self.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == command)
            .collect()
    }

    fn execs(&self, step: &str) -> Vec<Call> {
        let name = format!("foundry-relay-{step}");
        self.calls_of("exec")
            .into_iter()
            .filter(|call| call.argv().contains(&name))
            .collect()
    }

    fn asks(&self) -> Vec<RoomAsk> {
        self.room.asked.lock().unwrap().clone()
    }
}

fn plan(session: SessionId) -> Plan {
    Plan {
        session,
        workspace: WorkspaceId(Uuid::from_u128(78)),
        vims: WS.into(),
        project: ProjectId(Uuid::from_u128(5)),
        task: SessionTask::Manual,
        generation: 1,
        vcpu: 4,
        power: Power::Running,
        launch: Some(Launch {
            checkout: "/workspace/foundry".into(),
            model: "claude-opus-5-5".into(),
            resume: None,
            kind: Kind::Manual,
            hooks: "{}".into(),
        }),
        prompt: None,
    }
}

fn manual_workspace(plan: &Plan, owner: MachineId) -> ManualWorkspace {
    ManualWorkspace {
        workspace: plan.workspace,
        owner,
        vims_id: Some(plan.vims.clone()),
        name: "foundry-manual-1".into(),
        project: plan.project,
        branch: "tom/x".into(),
        source: "golden:aa".into(),
        vcpu: Some(4),
        power: Power::Running,
        created: None,
        setup_failed: false,
        removal_asked: false,
        removed: false,
    }
}

fn launched(rig: &Rig) -> (Arc<Relay>, Plan) {
    let plan = plan(SessionId::random());
    rig.put(
        a(),
        FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
    );
    let relay = rig.relay();
    relay.own(plan.clone());
    rig.ticks(&relay, 2);
    assert_eq!(rig.kept(plan.session).launches, 1);
    rig.vims.append(WS, plan.session, START);
    rig.ticks(&relay, 3);
    (relay, plan)
}

fn removed() -> Reply {
    Reply::ok("{}")
}

fn keyed(calls: &[Call]) -> Vec<String> {
    calls
        .iter()
        .map(|call| call.key().unwrap_or_default().to_owned())
        .collect()
}

mod archive {
    use super::*;

    #[test]
    fn archive_on_a_sleeping_workspace_with_no_room_asks_a_wake_and_offers_archive_anyway() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { reason, found }) = refused else {
            panic!("{refused:?}");
        };
        assert!(reason.contains("Vims is full"), "{reason}");
        assert_eq!(found, Found::default());
        assert_eq!(rig.asks().len(), 1);
        assert_eq!(rig.asks()[0].kind, AskKind::Wake);
        assert!(rig.calls_of("start").is_empty());
        assert!(rig.execs("check").is_empty());
        assert!(rig.calls_of("remove").is_empty());
        assert!(!rig.workspace(plan.workspace).removal_asked);
        assert_eq!(
            rig.record(plan.session).power,
            Power::Asleep,
            "Vims's paused with AUTO_SLEEP is asleep, as the listing reads it"
        );
    }

    #[test]
    fn a_resume_that_lands_while_the_check_runs_is_not_archived_and_archive_anyway_is_offered() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        relay.stop(plan.session).unwrap();
        rig.ticks(&relay, 6);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "running"}).to_string()),
        );
        for _ in 0..400 {
            rig.vims.on(
                "operation show",
                Reply::ok(json!({"id": "op_check", "status": "running"}).to_string()),
            );
        }
        rig.vims.on("remove", removed());
        let resumer = relay.clone();
        let vims = rig.vims.clone();
        let session = plan.session;
        let resuming = std::thread::spawn(move || {
            let checking = || {
                vims.calls()
                    .iter()
                    .any(|call| call.argv().iter().any(|arg| arg == "foundry-relay-check"))
            };
            while !checking() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            resumer.resume(session).unwrap();
            vims.when(
                "operation show",
                "op_check",
                Reply::ok(
                    json!({"id": "op_check", "status": "succeeded", "exitCode": 0}).to_string(),
                ),
            );
        });

        let refused = relay.archive(plan.workspace, false);
        resuming.join().unwrap();

        let Err(Refusal::Anyway { reason, found }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(reason, AT_WORK);
        assert_eq!(found, Found::default());
        assert!(!rig.workspace(plan.workspace).removal_asked);
        assert!(rig.calls_of("remove").is_empty());
        assert_eq!(rig.record(plan.session).state, SessionState::Starting);
        rig.ticks(&relay, 3);
        assert_eq!(rig.execs("launch").len(), 2, "the resume goes on");
    }

    #[test]
    fn archive_refuses_on_work_found_and_lists_it_for_archive_anyway() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "succeeded", "exitCode": 6}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok("uncommitted src/a.rs\nsubmodule vendor/lib\nunpushed abc123 wip\nstash 0\n"),
        );

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { found, .. }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            found,
            Found {
                uncommitted: vec!["src/a.rs".into(), "stash@{0}".into()],
                unpushed: vec!["abc123 wip".into()],
                submodules: vec!["vendor/lib".into()],
            }
        );
        let checks = rig.execs("check");
        assert_eq!(checks.len(), 1);
        assert_eq!(
            keyed(&checks),
            [keys::workspace_key(
                plan.workspace,
                &WorkspaceStep::Check(1),
                1
            )]
        );
        assert!(
            checks[0].argv().iter().any(|arg| arg == "tom/x"),
            "{:?}",
            checks[0].argv()
        );
        assert!(rig.calls_of("remove").is_empty());
        assert!(!rig.workspace(plan.workspace).removal_asked);
        assert!(relay.owns(plan.session));
    }

    #[test]
    fn archive_with_room_wakes_a_sleeping_workspace_for_its_check_then_marks_and_removes_with_no_kill()
     {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.sleep(WS);
        rig.vims.on("remove", removed());

        relay.archive(plan.workspace, false).unwrap();

        assert_eq!(rig.asks().len(), 1);
        assert_eq!(rig.asks()[0].kind, AskKind::Wake);
        let starts = rig.calls_of("start");
        assert_eq!(starts.len(), 1);
        assert_eq!(
            keyed(&starts),
            [keys::session_key(plan.session, &SessionStep::Wake(1), 1)]
        );
        assert_eq!(rig.execs("check").len(), 1);
        let removes = rig.calls_of("remove");
        assert_eq!(
            keyed(&removes),
            [keys::workspace_key(
                plan.workspace,
                &WorkspaceStep::Remove,
                1
            )]
        );
        assert_eq!(removes[0].argv()[..3], ["remove", WS, "--in-use"]);
        let calls = rig.vims.calls();
        let at = |command: &str, name: &str| {
            calls
                .iter()
                .position(|call| {
                    call.command() == command && call.argv().iter().any(|arg| arg.contains(name))
                })
                .unwrap()
        };
        assert!(at("start", WS) < at("exec", "foundry-relay-check"));
        assert!(at("exec", "foundry-relay-check") < at("remove", WS));
        assert!(rig.execs("kill").is_empty(), "the removal ends the session");
        let workspace = rig.workspace(plan.workspace);
        assert!(workspace.removal_asked);
        assert!(workspace.removed);
        assert!(!relay.owns(plan.session));
    }

    #[test]
    fn archive_anyway_removes_a_sleeping_workspace_with_no_wake_and_no_check() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.sleep(WS);
        rig.vims.on("remove", removed());

        relay.archive(plan.workspace, true).unwrap();

        assert!(rig.asks().is_empty());
        assert!(rig.calls_of("start").is_empty());
        assert!(rig.execs("check").is_empty());
        assert!(rig.execs("kill").is_empty());
        assert_eq!(rig.calls_of("remove").len(), 1);
        let workspace = rig.workspace(plan.workspace);
        assert!(workspace.removal_asked && workspace.removed);
    }

    #[test]
    fn a_launch_sent_just_before_the_mark_is_ended_by_the_removal_and_nothing_follows_it() {
        let rig = Rig::new();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
        );
        let relay = rig.relay();
        relay.own(plan.clone());
        rig.vims.lose("foundry-relay-launch");
        rig.ticks(&relay, 2);
        assert_eq!(rig.execs("launch").len(), 1);
        assert!(rig.kept(plan.session).running, "the launch ran");
        rig.vims.on("remove", removed());

        relay.archive(plan.workspace, true).unwrap();
        let execs = rig.calls_of("exec").len();
        rig.ticks(&relay, 6);

        assert_eq!(rig.calls_of("exec").len(), execs, "{:?}", rig.vims.calls());
        assert!(rig.calls_of("start").is_empty());
        assert_eq!(rig.execs("launch").len(), 1);
        assert!(rig.execs("kill").is_empty());
        assert_eq!(rig.calls_of("remove").len(), 1);
        assert!(rig.workspace(plan.workspace).removed);
        assert!(!relay.owns(plan.session));
    }

    #[test]
    fn while_the_mark_stands_no_wake_read_resume_or_stop_touches_the_workspace() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.on("remove", Reply::timeout());

        relay.archive(plan.workspace, true).unwrap();
        let workspace = rig.workspace(plan.workspace);
        assert!(workspace.removal_asked);
        assert!(!workspace.removed);
        let execs = rig.calls_of("exec").len();
        rig.vims.sleep(WS);
        rig.vims.append(
            WS,
            plan.session,
            r#"{"hook_event_name":"UserPromptSubmit"}"#,
        );

        assert!(matches!(
            relay.resume(plan.session),
            Err(Refusal::Refused(_))
        ));
        assert!(relay.stop(plan.session).is_err());
        rig.ticks(&relay, 6);
        relay.adopt();

        assert!(!relay.owns(plan.session));
        assert_eq!(rig.calls_of("exec").len(), execs, "{:?}", rig.vims.calls());
        assert!(rig.calls_of("start").is_empty());
        assert!(rig.asks().is_empty());
        assert_ne!(rig.record(plan.session).state, SessionState::Working);
    }

    #[test]
    fn a_restarted_relay_that_finds_the_mark_finishes_the_removal_first() {
        let rig = Rig::new();
        let (first, plan) = launched(&rig);
        drop(first);
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(ManualWorkspace {
                removal_asked: true,
                ..manual_workspace(&plan, a())
            }),
        );
        rig.vims.on("remove", removed());
        let execs = rig.calls_of("exec").len();

        let second = rig.relay();
        second.adopt();

        assert_eq!(
            keyed(&rig.calls_of("remove")),
            [keys::workspace_key(
                plan.workspace,
                &WorkspaceStep::Remove,
                1
            )]
        );
        assert!(rig.workspace(plan.workspace).removed);
        assert!(!second.owns(plan.session));
        rig.ticks(&second, 4);
        assert_eq!(rig.calls_of("exec").len(), execs);
    }

    #[test]
    fn a_refused_removal_is_tried_again_under_the_next_attempt_no_sooner_than_thirty_seconds_later()
    {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims
            .on("remove", Reply::refused(PRECONDITION_FAILED, "in use"))
            .on("remove", removed());

        relay.archive(plan.workspace, true).unwrap();
        assert!(!rig.workspace(plan.workspace).removed);
        relay.adopt();
        rig.clock.advance(std::time::Duration::from_secs(29));
        relay.adopt();
        assert_eq!(
            rig.calls_of("remove").len(),
            1,
            "no second remove within 30 s"
        );
        assert!(!rig.workspace(plan.workspace).removed);
        rig.clock.advance(std::time::Duration::from_secs(1));
        relay.adopt();

        assert_eq!(
            keyed(&rig.calls_of("remove")),
            [
                keys::workspace_key(plan.workspace, &WorkspaceStep::Remove, 1),
                keys::workspace_key(plan.workspace, &WorkspaceStep::Remove, 2),
            ]
        );
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn a_removal_operation_vims_refused_or_rejected_is_sent_again() {
        for word in ["refused", "rejected"] {
            let operation = Operation {
                id: "op_rm".to_owned(),
                state: OpState::read(word),
                exit_code: None,
                error: None,
                error_message: None,
                workspace: None,
            };

            assert_eq!(Removal::of(&operation), Removal::Again, "{word}");
        }
    }

    #[test]
    fn a_removal_answered_rejected_is_sent_again_under_the_next_attempt_as_a_refused_one_is() {
        for word in ["refused", "rejected"] {
            let rig = Rig::new();
            let (relay, plan) = launched(&rig);
            rig.vims
                .on(
                    "remove",
                    Reply::ok(json!({"id": "op_rm", "status": word}).to_string()),
                )
                .on("remove", removed());

            relay.archive(plan.workspace, true).unwrap();
            assert!(!rig.workspace(plan.workspace).removed, "{word}");
            rig.clock.advance(std::time::Duration::from_secs(30));
            relay.adopt();

            assert_eq!(
                keyed(&rig.calls_of("remove")),
                [remove_key(&plan, 1), remove_key(&plan, 2)],
                "{word}"
            );
            assert!(rig.workspace(plan.workspace).removed, "{word}");
        }
    }

    fn remove_key(plan: &Plan, attempt: u32) -> String {
        keys::workspace_key(plan.workspace, &WorkspaceStep::Remove, attempt)
    }

    #[test]
    fn a_removal_still_running_keeps_the_mark_until_its_operation_finishes() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.on(
            "remove",
            Reply::ok(json!({"id": "op_rm", "status": "running"}).to_string()),
        );

        relay.archive(plan.workspace, true).unwrap();
        let workspace = rig.workspace(plan.workspace);
        assert!(workspace.removal_asked && !workspace.removed);
        relay.adopt();
        assert!(!rig.workspace(plan.workspace).removed);
        rig.vims.when(
            "operation list",
            &remove_key(&plan, 1),
            Reply::ok(json!([{"id": "op_rm", "status": "succeeded"}]).to_string()),
        );
        relay.adopt();

        assert_eq!(keyed(&rig.calls_of("remove")), [remove_key(&plan, 1)]);
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn a_failed_removal_operation_is_tried_again_under_the_next_attempt() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims
            .on(
                "remove",
                Reply::ok(json!({"id": "op_rm", "status": "failed"}).to_string()),
            )
            .on("remove", removed());

        relay.archive(plan.workspace, true).unwrap();
        assert!(!rig.workspace(plan.workspace).removed);
        relay.adopt();
        assert_eq!(
            rig.calls_of("remove").len(),
            1,
            "no second remove within 30 s"
        );
        rig.clock.advance(std::time::Duration::from_secs(30));
        relay.adopt();

        assert_eq!(
            keyed(&rig.calls_of("remove")),
            [remove_key(&plan, 1), remove_key(&plan, 2)]
        );
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn a_removal_answered_with_the_workspace_waits_until_vims_no_longer_has_it() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.on(
            "remove",
            Reply::ok(json!({"id": WS, "status": {"state": "removing"}}).to_string()),
        );

        relay.archive(plan.workspace, true).unwrap();
        assert!(!rig.workspace(plan.workspace).removed);
        relay.adopt();
        assert!(!rig.workspace(plan.workspace).removed);
        rig.vims
            .when("show", WS, Reply::refused("NOT_FOUND", "no such workspace"));
        relay.adopt();

        assert_eq!(rig.calls_of("remove").len(), 1);
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn a_workspace_vims_no_longer_has_is_removed_with_no_remove_call() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims
            .when("show", WS, Reply::refused("NOT_FOUND", "no such workspace"));

        relay.archive(plan.workspace, true).unwrap();

        assert!(rig.calls_of("remove").is_empty());
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn archive_is_refused_while_the_workspace_s_start_is_under_way() {
        let rig = Rig::new();
        let relay = rig.relay();
        let plan = plan(SessionId::random());
        for vims_id in [None, Some(WS.to_owned())] {
            rig.put(
                a(),
                FactoryBody::ManualWorkspace(ManualWorkspace {
                    vims_id,
                    ..manual_workspace(&plan, a())
                }),
            );
            for force in [true, false] {
                let refused = relay.archive(plan.workspace, force);
                let Err(Refusal::Refused(reason)) = refused else {
                    panic!("{refused:?}");
                };
                assert!(reason.contains("still being set up"), "{reason}");
            }
            assert!(!rig.workspace(plan.workspace).removal_asked);
        }
        assert!(rig.calls_of("remove").is_empty());
        assert!(rig.execs("check").is_empty());
    }

    #[test]
    fn a_workspace_whose_start_failed_before_vims_made_it_is_archived_with_no_call() {
        let rig = Rig::new();
        let relay = rig.relay();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(ManualWorkspace {
                vims_id: None,
                setup_failed: true,
                ..manual_workspace(&plan, a())
            }),
        );

        relay.archive(plan.workspace, true).unwrap();

        assert!(rig.vims.calls().is_empty(), "{:?}", rig.vims.calls());
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn archive_is_refused_for_a_workspace_unknown_or_owned_by_another_machine() {
        let rig = Rig::new();
        let relay = rig.relay();
        assert!(matches!(
            relay.archive(WorkspaceId::random(), true),
            Err(Refusal::Unknown(_))
        ));

        let plan = plan(SessionId::random());
        rig.put(
            b(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, b())),
        );
        assert!(matches!(
            relay.archive(plan.workspace, true),
            Err(Refusal::Refused(_))
        ));
        assert!(rig.calls_of("remove").is_empty());
    }

    #[test]
    fn archive_without_force_offers_archive_anyway_while_the_session_is_at_work() {
        let rig = Rig::new();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
        );
        let relay = rig.relay();
        relay.own(plan.clone());
        rig.ticks(&relay, 2);
        rig.vims.append(WS, plan.session, START);
        rig.vims.append(
            WS,
            plan.session,
            r#"{"hook_event_name":"UserPromptSubmit"}"#,
        );
        rig.ticks(&relay, 3);
        assert_eq!(rig.record(plan.session).state, SessionState::Working);
        rig.vims.on("remove", removed());

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { reason, found }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            reason,
            "the workspace's session is still at work; stop it first, or archive anyway"
        );
        assert_eq!(found, Found::default());
        assert!(rig.execs("check").is_empty());
        assert!(rig.calls_of("remove").is_empty());
        assert!(!rig.workspace(plan.workspace).removal_asked);

        relay.archive(plan.workspace, true).unwrap();
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn a_check_still_running_two_minutes_on_the_relay_s_clock_offers_archive_anyway() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "running"}).to_string()),
        );
        for _ in 0..400 {
            rig.vims.on(
                "operation show",
                Reply::ok(json!({"id": "op_check", "status": "running"}).to_string()),
            );
        }
        let clock = rig.clock.clone();
        let advancing = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            clock.advance(std::time::Duration::from_secs(121));
        });

        let refused = relay.archive(plan.workspace, false);
        advancing.join().unwrap();

        let Err(Refusal::Anyway { reason, .. }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(reason, "the check of the workspace did not end in time");
        assert!(rig.calls_of("remove").is_empty());
        assert!(!rig.workspace(plan.workspace).removal_asked);
    }

    fn stopped_and_restarted(rig: &Rig) -> (Arc<Relay>, Plan) {
        let (first, plan) = launched(rig);
        first.stop(plan.session).unwrap();
        rig.ticks(&first, 6);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
        drop(first);
        (rig.relay(), plan)
    }

    #[test]
    fn a_second_archive_after_work_was_found_checks_again_under_the_next_check_key_then_removes() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "succeeded", "exitCode": 6}).to_string()),
        );
        rig.vims
            .on("operation logs", Reply::ok("uncommitted src/a.rs\n"));
        rig.vims.on("remove", removed());

        let refused = relay.archive(plan.workspace, false);
        assert!(
            matches!(refused, Err(Refusal::Anyway { .. })),
            "{refused:?}"
        );
        assert!(!rig.workspace(plan.workspace).removal_asked);

        relay.archive(plan.workspace, false).unwrap();

        let checks = rig.execs("check");
        assert_eq!(checks.len(), 2);
        assert_eq!(
            keyed(&checks),
            [
                keys::workspace_key(plan.workspace, &WorkspaceStep::Check(1), 1),
                keys::workspace_key(plan.workspace, &WorkspaceStep::Check(2), 1),
            ]
        );
        assert_eq!(rig.calls_of("remove").len(), 1);
        let workspace = rig.workspace(plan.workspace);
        assert!(workspace.removal_asked && workspace.removed);
    }

    #[test]
    fn a_mark_on_a_workspace_another_machine_owns_is_not_removed_by_this_machine() {
        let rig = Rig::new();
        let plan = plan(SessionId::random());
        let theirs = ManualWorkspace {
            removal_asked: true,
            ..manual_workspace(&plan, b())
        };
        rig.put(b(), FactoryBody::ManualWorkspace(theirs.clone()));
        rig.vims.on("remove", removed());
        let relay = rig.relay();

        relay.adopt();

        assert!(rig.calls_of("remove").is_empty(), "{:?}", rig.vims.calls());
        assert_eq!(rig.workspace(plan.workspace), theirs);
        assert!(!rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn archive_through_a_restarted_relay_checks_the_finished_session_s_checkout_and_branch_then_removes()
     {
        let rig = Rig::new();
        let (relay, plan) = stopped_and_restarted(&rig);
        rig.vims.on("remove", removed());

        relay.archive(plan.workspace, false).unwrap();

        let checks = rig.execs("check");
        assert_eq!(checks.len(), 1, "{:?}", rig.vims.calls());
        let argv = checks[0].argv();
        assert!(
            argv.iter().any(|arg| arg == "/workspace/foundry"),
            "{argv:?}"
        );
        assert!(argv.iter().any(|arg| arg == "tom/x"), "{argv:?}");
        assert_eq!(rig.calls_of("remove").len(), 1);
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn archive_without_force_of_a_workspace_no_session_ran_on_offers_archive_anyway() {
        let rig = Rig::new();
        let relay = rig.relay();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(ManualWorkspace {
                setup_failed: true,
                ..manual_workspace(&plan, a())
            }),
        );
        rig.vims.on("remove", removed());

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { reason, found }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            reason,
            "no session has run on this workspace, so its work cannot be checked"
        );
        assert_eq!(found, Found::default());
        assert!(rig.execs("check").is_empty());
        assert!(rig.calls_of("remove").is_empty());
        assert!(!rig.workspace(plan.workspace).removal_asked);
    }

    #[test]
    fn a_check_that_exits_with_an_error_hides_secrets_in_its_logged_reason() {
        let rig = Rig::new().hiding("SEKRET123");
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims
            .on("operation logs", Reply::ok("fatal: SEKRET123 rejected\n"));

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { reason, .. }) = refused else {
            panic!("{refused:?}");
        };
        assert!(!reason.contains("SEKRET123"), "{reason}");
        assert!(reason.contains("***"), "{reason}");
        assert!(rig.calls_of("remove").is_empty());
    }

    #[test]
    fn a_check_that_exits_with_an_error_names_what_it_printed_on_stderr() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok(real::streamed("fatal: not a git repository\n", "", 1)),
        );

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { reason, .. }) = refused else {
            panic!("{refused:?}");
        };
        assert!(reason.contains("fatal: not a git repository"), "{reason}");
    }

    #[test]
    fn work_found_is_read_only_from_what_the_check_printed_on_stdout() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "succeeded", "exitCode": 6}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok(real::streamed(
                "uncommitted from-stderr.rs\n",
                "unpushed abc123 wip\n",
                6,
            )),
        );

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { found, .. }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            found,
            Found {
                unpushed: vec!["abc123 wip".into()],
                ..Found::default()
            }
        );
    }

    #[test]
    fn a_check_operation_that_failed_hides_secrets_in_its_error_message() {
        let rig = Rig::new().hiding("SEKRET123");
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(
                json!({
                    "id": "op_check",
                    "status": "failed",
                    "errorMessage": "fatal: SEKRET123 rejected"
                })
                .to_string(),
            ),
        );

        let refused = relay.archive(plan.workspace, false);

        let Err(Refusal::Anyway { reason, .. }) = refused else {
            panic!("{refused:?}");
        };
        assert!(!reason.contains("SEKRET123"), "{reason}");
        assert!(reason.contains("***"), "{reason}");
        assert!(rig.calls_of("remove").is_empty());
    }

    #[test]
    fn a_removal_refused_before_this_machine_restarted_its_clock_is_tried_again_at_once() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims
            .on("remove", Reply::refused(PRECONDITION_FAILED, "in use"))
            .on("remove", removed());
        relay.archive(plan.workspace, true).unwrap();
        std::fs::write(
            rig.disk
                .join("workspaces")
                .join(plan.workspace.to_string())
                .join("remove-refused"),
            u64::MAX.to_string(),
        )
        .unwrap();

        relay.adopt();

        assert_eq!(
            keyed(&rig.calls_of("remove")),
            [remove_key(&plan, 1), remove_key(&plan, 2)]
        );
        assert!(rig.workspace(plan.workspace).removed);
    }

    #[test]
    fn a_removal_vims_answers_not_found_marks_the_workspace_removed_and_drops_its_attempt_file() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims
            .on("remove", Reply::refused(PRECONDITION_FAILED, "in use"))
            .on("remove", Reply::refused("NOT_FOUND", "no such workspace"));
        let kept = rig.disk.join("workspaces").join(plan.workspace.to_string());
        let attempt = kept.join("remove-attempt");
        let refused = kept.join("remove-refused");

        relay.archive(plan.workspace, true).unwrap();
        assert!(!rig.workspace(plan.workspace).removed);
        assert!(attempt.exists());
        assert!(refused.exists());
        rig.clock.advance(std::time::Duration::from_secs(30));
        relay.adopt();

        assert_eq!(
            keyed(&rig.calls_of("remove")),
            [remove_key(&plan, 1), remove_key(&plan, 2)]
        );
        assert!(rig.workspace(plan.workspace).removed);
        assert!(!attempt.exists(), "{attempt:?}");
        assert!(!refused.exists(), "{refused:?}");
    }

    #[test]
    fn archive_of_a_workspace_already_removed_is_ok_with_no_call() {
        let rig = Rig::new();
        let relay = rig.relay();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(ManualWorkspace {
                removal_asked: true,
                removed: true,
                ..manual_workspace(&plan, a())
            }),
        );

        relay.archive(plan.workspace, false).unwrap();
        relay.archive(plan.workspace, true).unwrap();

        assert!(rig.calls_of("remove").is_empty());
        assert!(rig.vims.calls().is_empty(), "{:?}", rig.vims.calls());
    }
}

mod session {
    use super::*;

    #[test]
    fn a_stop_through_the_relay_marks_it_pending_then_captures_and_kills() {
        let rig = Rig::new();
        let relay = rig.relay();
        assert!(matches!(
            relay.stop(SessionId::random()),
            Err(Refusal::Unknown(_))
        ));
        let (relay, plan) = launched(&rig);

        relay.stop(plan.session).unwrap();
        assert!(rig.record(plan.session).stop_pending);
        rig.ticks(&relay, 6);

        assert_eq!(rig.execs("capture").len(), 1);
        assert_eq!(rig.execs("kill").len(), 1);
        let record = rig.record(plan.session);
        assert!(!record.stop_pending);
        assert_eq!(record.state, SessionState::Finished);
        assert!(rig.calls_of("remove").is_empty());
    }

    #[test]
    fn resume_through_a_restarted_relay_takes_up_the_finished_session_and_launches_it_with_its_id()
    {
        let rig = Rig::new();
        let (first, plan) = launched(&rig);
        first.stop(plan.session).unwrap();
        rig.ticks(&first, 6);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
        drop(first);

        let second = rig.relay();
        second.adopt();
        assert!(
            !second.owns(plan.session),
            "a finished session is not taken up"
        );
        assert!(matches!(
            second.resume(SessionId::random()),
            Err(Refusal::Unknown(_))
        ));
        second.resume(plan.session).unwrap();
        rig.ticks(&second, 4);

        assert!(second.owns(plan.session));
        let kept = rig.kept(plan.session);
        assert_eq!(kept.launches, 2);
        assert!(
            kept.command
                .windows(2)
                .any(|pair| pair[0] == "--resume" && pair[1] == "cc-1"),
            "{:?}",
            kept.command
        );
        assert_eq!(rig.record(plan.session).steps.launch, 2);
    }

    #[test]
    fn resume_of_a_finished_session_whose_launch_this_machine_never_kept_says_to_start_a_new_task()
    {
        let rig = Rig::new();
        let (first, plan) = launched(&rig);
        first.stop(plan.session).unwrap();
        rig.ticks(&first, 6);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
        drop(first);
        let kept = rig
            .disk
            .join(plan.session.to_string())
            .join(format!("launch-{}.json", plan.generation));
        std::fs::remove_file(&kept).unwrap();

        let second = rig.relay();
        let refused = second.resume(plan.session);
        rig.ticks(&second, 4);

        let Err(Refusal::Refused(reason)) = refused else {
            panic!("{refused:?}");
        };
        assert!(reason.contains("start a new task"), "{reason}");
        assert_eq!(rig.execs("launch").len(), 1);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
    }

    #[test]
    fn a_resume_kept_before_its_launch_is_launched_by_the_next_relay_after_a_restart() {
        let rig = Rig::new();
        let (first, plan) = launched(&rig);
        first.stop(plan.session).unwrap();
        rig.ticks(&first, 6);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
        drop(first);

        let second = rig.relay();
        second.resume(plan.session).unwrap();
        assert_eq!(rig.record(plan.session).state, SessionState::Starting);
        drop(second);

        let third = rig.relay();
        third.adopt();
        rig.ticks(&third, 4);

        let kept = rig.kept(plan.session);
        assert_eq!(kept.launches, 2);
        assert!(
            kept.command
                .windows(2)
                .any(|pair| pair[0] == "--resume" && pair[1] == "cc-1"),
            "{:?}",
            kept.command
        );
        assert_eq!(rig.record(plan.session).steps.launch, 2);
    }

    #[test]
    fn a_stop_before_the_session_was_ever_fenced_asks_to_try_again() {
        let rig = Rig::new();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
        );
        let relay = rig.relay();
        relay.own(plan.clone());

        let Err(Refusal::Refused(reason)) = relay.stop(plan.session) else {
            panic!("a stop of an unfenced session is refused");
        };

        assert!(reason.contains("try again"), "{reason}");
        rig.ticks(&relay, 2);
        assert_eq!(rig.kept(plan.session).launches, 1);
    }

    #[test]
    fn a_failed_kill_is_sent_again_no_sooner_than_thirty_seconds_later() {
        let rig = Rig::new();
        let (relay, plan) = launched(&rig);
        rig.vims.when(
            "exec",
            "foundry-relay-kill",
            Reply::ok(json!({"id": "op_kill", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.on("operation logs", Reply::ok("kill failed"));

        relay.stop(plan.session).unwrap();
        rig.ticks(&relay, 6);
        assert_eq!(rig.execs("kill").len(), 1);
        rig.ticks(&relay, 10);
        assert_eq!(rig.execs("kill").len(), 1);
        rig.ticks(&relay, 6);

        assert_eq!(rig.execs("kill").len(), 2);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
    }

    #[test]
    fn a_stop_before_the_launch_ran_finishes_the_session_with_no_launch_capture_or_kill() {
        let rig = Rig::new();
        let plan = plan(SessionId::random());
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
        );
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::refused("FORBIDDEN", "the member's limit is reached"),
        );
        let relay = rig.relay();
        relay.own(plan.clone());
        rig.ticks(&relay, 2);
        assert_eq!(rig.execs("launch").len(), 1);

        relay.stop(plan.session).unwrap();
        rig.ticks(&relay, 20);

        assert_eq!(rig.execs("launch").len(), 1);
        assert!(rig.execs("capture").is_empty());
        assert!(rig.execs("kill").is_empty());
        let record = rig.record(plan.session);
        assert_eq!(record.state, SessionState::Finished);
        assert!(!record.stop_pending);
    }

    fn host_session(plan: &Plan, owner: MachineId, state: SessionState) -> FactoryBody {
        FactoryBody::HostSession(foundry_proto::factory::HostSession {
            session: plan.session,
            generation: plan.generation,
            owner,
            workspace: plan.workspace,
            project: plan.project,
            task: SessionTask::Manual,
            state,
            since: None,
            offset: 0,
            prompts: 0,
            steps: Default::default(),
            sent: None,
            acted: None,
            keyboard: Default::default(),
            open: None,
            power: Power::Running,
            pane: None,
            stop_pending: false,
            prompt_unconfirmed: false,
            fresh_resume: false,
            failure: None,
            attempts: Default::default(),
        })
    }

    #[test]
    fn archive_without_force_offers_archive_anyway_while_the_session_starts_works_or_waits_for_you()
    {
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::WaitingForYou,
        ] {
            let rig = Rig::new();
            let plan = plan(SessionId::random());
            rig.put(
                a(),
                FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
            );
            rig.put(a(), host_session(&plan, a(), state));
            rig.vims.on("remove", removed());

            let refused = rig.relay().archive(plan.workspace, false);

            let Err(Refusal::Anyway { reason, found }) = refused else {
                panic!("{state:?}: {refused:?}");
            };
            assert_eq!(reason, AT_WORK, "{state:?}");
            assert_eq!(found, Found::default(), "{state:?}");
            assert!(rig.execs("check").is_empty(), "{state:?}");
            assert!(rig.calls_of("remove").is_empty(), "{state:?}");
            assert!(!rig.workspace(plan.workspace).removal_asked, "{state:?}");
        }
    }

    #[test]
    fn a_restarted_relay_that_finds_the_mark_refuses_resume_and_stop_and_touches_nothing() {
        let rig = Rig::new();
        let (first, plan) = launched(&rig);
        first.stop(plan.session).unwrap();
        rig.ticks(&first, 6);
        assert_eq!(rig.record(plan.session).state, SessionState::Finished);
        drop(first);
        let second = rig.relay();
        rig.put(
            a(),
            FactoryBody::ManualWorkspace(ManualWorkspace {
                removal_asked: true,
                ..manual_workspace(&plan, a())
            }),
        );
        rig.vims.on("remove", Reply::timeout());
        let execs = rig.calls_of("exec").len();
        let asks = rig.asks().len();

        second.adopt();

        assert!(matches!(
            second.resume(plan.session),
            Err(Refusal::Refused(_))
        ));
        assert!(matches!(
            second.stop(plan.session),
            Err(Refusal::Refused(_))
        ));
        rig.ticks(&second, 4);
        assert!(!second.owns(plan.session));
        assert_eq!(rig.calls_of("exec").len(), execs, "{:?}", rig.vims.calls());
        assert!(rig.calls_of("start").is_empty());
        assert_eq!(rig.asks().len(), asks);
    }

    #[test]
    fn resume_of_a_session_another_machine_owns_is_refused_and_not_taken_up() {
        let rig = Rig::new();
        let relay = rig.relay();
        let plan = plan(SessionId::random());
        rig.put(
            b(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, b())),
        );
        rig.put(b(), host_session(&plan, b(), SessionState::Finished));

        let refused = relay.resume(plan.session);

        assert!(matches!(refused, Err(Refusal::Refused(_))), "{refused:?}");
        assert!(!relay.owns(plan.session));
        rig.ticks(&relay, 4);
        assert!(rig.calls_of("exec").is_empty(), "{:?}", rig.vims.calls());
    }

    #[test]
    fn resume_of_this_machine_s_session_on_a_workspace_another_machine_owns_is_refused() {
        let rig = Rig::new();
        let relay = rig.relay();
        let plan = plan(SessionId::random());
        rig.put(
            b(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, b())),
        );
        rig.put(a(), host_session(&plan, a(), SessionState::Finished));

        let refused = relay.resume(plan.session);

        assert!(matches!(refused, Err(Refusal::Refused(_))), "{refused:?}");
        assert!(!relay.owns(plan.session));
        rig.ticks(&relay, 4);
        assert!(rig.calls_of("exec").is_empty(), "{:?}", rig.vims.calls());
    }
}
