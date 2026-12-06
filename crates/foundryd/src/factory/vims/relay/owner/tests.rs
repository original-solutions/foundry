use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::factory::{
    FactoryBody, FactoryRecord, HostSession, OpenMessage, Power, RunId, SessionTask,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::state::SessionState;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::clock::{Clock, FakeClock};
use crate::factory::vims::admission::{AskKind, Asker, Carry, RoomAsk};
use crate::factory::vims::relay::schedule::{READ_EVERY, UNREADABLE_AFTER};
use crate::factory::vims::relay::scripts::{
    self, Access, Caller, Kind, Launch, attach_exec, fence_exec, kill_exec,
};
use crate::factory::vims::{Call, FakeVims, Reply, Vims};
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const WS: &str = "wsp_relay";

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

const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;
const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit"}"#;
const END: &str = r#"{"hook_event_name":"SessionEnd","reason":"other"}"#;

fn marked(n: u32) -> String {
    json!({"hook_event_name": "UserPromptSubmit", "marker": n}).to_string()
}

fn stopped(message: &str) -> String {
    json!({"hook_event_name": "Stop", "last_assistant_message": message}).to_string()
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

struct Closer(AtomicUsize);

impl Holder for Closer {
    fn close(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    vims: Arc<FakeVims>,
    store: Arc<Mutex<Store>>,
    clock: Arc<FakeClock>,
    room: Arc<Room>,
    disk: PathBuf,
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
        }
    }

    fn ctx(&self, me: MachineId) -> Ctx {
        self.ctx_on(me, self.store.clone())
    }

    fn ctx_on(&self, me: MachineId, store: Arc<Mutex<Store>>) -> Ctx {
        Ctx {
            me,
            vims: self.vims.clone(),
            asker: Some(Asker::new(self.room.clone())),
            store,
            dir: self.disk.join(me.to_string()),
            now: self.clock.now(),
        }
    }

    fn tick(&self, owner: &mut Owner, me: MachineId) {
        self.clock.advance(READ_EVERY);
        owner.tick(&self.ctx(me));
    }

    fn ticks(&self, owner: &mut Owner, me: MachineId, n: usize) {
        for _ in 0..n {
            self.tick(owner, me);
        }
    }

    fn append(&self, session: SessionId, line: &str) {
        self.vims.append(WS, session, line);
    }

    fn kept(&self, session: SessionId) -> scripts_kept::Kept {
        self.vims.kept_session(WS, session).unwrap_or_default()
    }

    fn record(&self, session: SessionId) -> Option<HostSession> {
        self.store
            .lock()
            .unwrap()
            .newest_host_session(session)
            .unwrap()
    }

    fn records_by(&self, owner: MachineId) -> Vec<HostSession> {
        self.store
            .lock()
            .unwrap()
            .host_sessions()
            .unwrap()
            .into_iter()
            .filter(|session| session.owner == owner)
            .collect()
    }

    fn writes(&self, owner: MachineId) -> u64 {
        self.store
            .lock()
            .unwrap()
            .highest_factory_version(owner)
            .unwrap()
            .unwrap_or(0)
    }

    fn execs(&self, step: &str) -> Vec<Call> {
        let name = format!("foundry-relay-{step}");
        self.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "exec" && call.argv().contains(&name))
            .collect()
    }

    fn asks(&self) -> Vec<RoomAsk> {
        self.room.asked.lock().unwrap().clone()
    }
}

mod scripts_kept {
    pub type Kept = crate::factory::vims::fake::KeptSession;
}

fn launch(kind: Kind) -> Launch {
    Launch {
        checkout: "/workspace/foundry".into(),
        model: "claude-opus-5-5".into(),
        resume: None,
        kind,
        hooks: "{}".into(),
    }
}

fn plan(session: SessionId, generation: u64) -> Plan {
    Plan {
        session,
        workspace: WorkspaceId(Uuid::from_u128(77)),
        vims: WS.into(),
        project: ProjectId(Uuid::from_u128(5)),
        task: SessionTask::Manual,
        generation,
        vcpu: 4,
        power: Power::Running,
        launch: Some(launch(Kind::Manual)),
        prompt: None,
    }
}

fn factory_plan(session: SessionId, generation: u64) -> Plan {
    Plan {
        task: SessionTask::Factory {
            run: RunId::new("original-solutions/foundry", 791, 1).unwrap(),
        },
        launch: Some(launch(Kind::Factory {
            effort: "high".into(),
            extra: Vec::new(),
        })),
        ..plan(session, generation)
    }
}

fn caller(session: SessionId, generation: u64, machine: MachineId) -> Caller {
    Caller::new(
        session,
        scripts::Owner {
            generation,
            machine,
        },
    )
}

fn started(rig: &Rig, session: SessionId, generation: u64) -> Owner {
    let mut owner = Owner::new(plan(session, generation));
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(owner.standing(), Standing::Owned);
    assert_eq!(rig.kept(session).launches, 1);
    owner
}

fn working(rig: &Rig, session: SessionId) -> Owner {
    let mut owner = started(rig, session, 1);
    rig.append(session, START);
    rig.append(session, PROMPT);
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(
        rig.record(session).unwrap().state,
        SessionState::Working,
        "{:?}",
        rig.record(session)
    );
    owner
}

mod ownership {
    use super::*;

    #[test]
    fn a_new_session_s_first_fence_passes_with_no_folder_and_its_record_is_written_only_after_it() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(plan(session, 1));
        assert!(rig.kept(session).owner.is_none());

        rig.tick(&mut owner, a());

        assert_eq!(owner.standing(), Standing::Owned);
        let fence = rig.execs("fence");
        assert_eq!(fence.len(), 1);
        assert_eq!(
            fence[0].key(),
            Some(
                keys::session_key(
                    session,
                    &SessionStep::Fence {
                        generation: 1,
                        machine: a()
                    },
                    1
                )
                .as_str()
            )
        );
        let calls = rig.vims.calls();
        let fenced_at = calls
            .iter()
            .position(|call| call.argv().iter().any(|arg| arg == "foundry-relay-fence"))
            .unwrap();
        assert!(
            !calls[..fenced_at]
                .iter()
                .any(|call| call.command() == "exec"),
            "no script runs before the fence"
        );
        let record = rig.record(session).unwrap();
        assert_eq!((record.generation, record.owner), (1, a()));
        assert_eq!(record.task, SessionTask::Manual);
    }

    #[test]
    fn the_launch_follows_the_fence_and_is_sent_once_however_many_ticks_pass() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.ticks(&mut owner, a(), 5);

        assert_eq!(rig.kept(session).launches, 1);
        assert_eq!(rig.execs("launch").len(), 1);
        assert_eq!(rig.record(session).unwrap().steps.launch, 1);
        let calls = rig.vims.calls();
        let at = |step: &str| {
            calls
                .iter()
                .position(|call| call.argv().iter().any(|arg| arg == step))
                .unwrap()
        };
        assert!(at("foundry-relay-fence") < at("foundry-relay-launch"));
    }

    #[test]
    fn two_owners_on_one_generation_the_second_fails_under_its_own_key_writes_nothing_and_is_owned_elsewhere()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = Owner::new(plan(session, 1));
        rig.tick(&mut first, a());
        assert_eq!(first.standing(), Standing::Owned);

        let mut second = Owner::new(plan(session, 1));
        rig.tick(&mut second, b());

        assert_eq!(second.standing(), Standing::Elsewhere);
        let fences = rig.execs("fence");
        assert_eq!(fences.len(), 2);
        assert_ne!(fences[0].key(), fences[1].key());
        assert!(
            rig.records_by(b()).is_empty(),
            "the second writes no record"
        );
        assert_eq!(rig.record(session).unwrap().owner, a());

        let again = rig
            .vims
            .exec(
                WS,
                &fence_exec(&caller(session, 1, a())),
                fences[0].key().unwrap(),
            )
            .unwrap();
        assert_eq!(
            again.exit_code,
            Some(0),
            "the first's key keeps its outcome"
        );

        let calls = rig.vims.calls().len();
        rig.ticks(&mut second, b(), 3);
        assert_eq!(
            rig.vims.calls().len(),
            calls,
            "owned elsewhere, it sends nothing"
        );
        assert_eq!(rig.kept(session).owner.unwrap().machine, a());
    }

    #[test]
    fn the_same_owner_fences_again_after_a_restart_detaching_every_client_while_another_machine_s_fence_on_its_generation_fails()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let _before = started(&rig, session, 1);
        let attached = rig.vims.exec(
            WS,
            &attach_exec(&caller(session, 1, a()), Access::ReadWrite),
            "test/attach",
        );
        assert!(
            attached.is_err(),
            "an attach runs attached, so it answers no operation"
        );
        assert_eq!(rig.kept(session).clients, 1);

        let mut restarted = Owner::new(plan(session, 1));
        rig.tick(&mut restarted, a());

        assert_eq!(restarted.standing(), Standing::Owned);
        assert_eq!(rig.execs("fence").len(), 2);
        assert_eq!(
            rig.kept(session).clients,
            0,
            "the fence detached the client"
        );
        rig.ticks(&mut restarted, a(), 3);
        assert_eq!(rig.kept(session).launches, 1, "a restart launches nothing");

        let mut other = Owner::new(plan(session, 1));
        rig.tick(&mut other, b());
        assert_eq!(other.standing(), Standing::Elsewhere);
    }

    #[test]
    fn an_older_owner_refused_by_a_newer_fence_closes_its_holders_and_stops_and_its_kill_is_refused()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut older = working(&rig, session);
        let closer = Arc::new(Closer(AtomicUsize::new(0)));
        older.hold(closer.clone());

        let fresh = Arc::new(Mutex::new(
            Store::open(rig._dir.path().join("b.db")).unwrap(),
        ));
        let mut newer = Owner::new(Plan {
            launch: None,
            ..plan(session, 2)
        });
        rig.clock.advance(READ_EVERY);
        newer.tick(&rig.ctx_on(b(), fresh));
        assert_eq!(newer.standing(), Standing::Owned);
        assert_eq!(rig.kept(session).owner.unwrap().generation, 2);

        rig.tick(&mut older, a());

        assert_eq!(older.standing(), Standing::Overtaken);
        assert_eq!(closer.0.load(Ordering::SeqCst), 1);
        let calls = rig.vims.calls().len();
        rig.ticks(&mut older, a(), 3);
        assert_eq!(
            rig.vims.calls().len(),
            calls,
            "a stopped owner sends nothing"
        );
        assert_eq!(closer.0.load(Ordering::SeqCst), 1, "its holders close once");

        assert_eq!(older.kill(&rig.ctx(a())), Progress::Overtaken);
        assert!(
            rig.kept(session).running,
            "the older owner's kill did nothing"
        );
        assert!(
            rig.execs("kill").is_empty(),
            "a stopped owner sends no kill"
        );
        let refused = rig
            .vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test/kill")
            .unwrap();
        assert_eq!(refused.exit_code, Some(scripts::EXIT_NOT_OWNER));
        assert!(rig.kept(session).running);
    }

    #[test]
    fn an_owner_that_hears_of_a_newer_generation_in_a_record_closes_its_holders_and_stops_with_no_call()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut older = working(&rig, session);
        let closer = Arc::new(Closer(AtomicUsize::new(0)));
        older.hold(closer.clone());
        let mut newer = rig.record(session).unwrap();
        newer.generation = 2;
        newer.owner = b();
        let applied = rig
            .store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner: b(),
                    version: 1,
                    body: FactoryBody::HostSession(newer),
                },
                b(),
            )
            .unwrap();
        assert_eq!(applied, crate::store::Applied::Stored);
        let calls = rig.vims.calls().len();

        rig.tick(&mut older, a());

        assert_eq!(older.standing(), Standing::Overtaken);
        assert_eq!(closer.0.load(Ordering::SeqCst), 1);
        assert_eq!(rig.vims.calls().len(), calls);
    }

    #[test]
    fn a_new_owner_settles_by_key_a_step_the_old_one_sent_before_its_record_synced_before_its_fence()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.lose("foundry-relay-launch");
        let mut old = Owner::new(plan(session, 1));
        rig.tick(&mut old, a());
        assert_eq!(
            rig.kept(session).launches,
            1,
            "the launch ran, its answer lost"
        );

        let blank = Arc::new(Mutex::new(
            Store::open(rig._dir.path().join("b.db")).unwrap(),
        ));
        let launch_key = keys::session_key(session, &SessionStep::Launch(1), 1);
        rig.vims.on(
            "operation list",
            Reply::ok(json!([{"id": "op_old", "status": "running"}]).to_string()),
        );
        let mut new = Owner::new(plan(session, 2));
        let before = rig.vims.calls().len();
        rig.clock.advance(READ_EVERY);
        new.tick(&rig.ctx_on(b(), blank.clone()));

        let tick: Vec<Call> = rig.vims.calls()[before..].to_vec();
        assert!(
            !tick
                .iter()
                .any(|call| call.argv().iter().any(|arg| arg == "foundry-relay-fence")),
            "a step still running is not settled, so no fence: {tick:?}"
        );
        assert_eq!(new.standing(), Standing::Settling);

        let before = rig.vims.calls().len();
        rig.clock.advance(READ_EVERY);
        new.tick(&rig.ctx_on(b(), blank.clone()));
        let tick: Vec<Call> = rig.vims.calls()[before..].to_vec();
        let looked = tick
            .iter()
            .position(|call| {
                call.command() == "operation list" && call.argv().contains(&launch_key)
            })
            .expect("the old owner's launch is looked up by its key");
        let fenced = tick
            .iter()
            .position(|call| call.argv().iter().any(|arg| arg == "foundry-relay-fence"))
            .expect("the new owner fences once every step is settled");
        assert!(looked < fenced);
        assert_eq!(new.standing(), Standing::Owned);

        rig.clock.advance(READ_EVERY);
        new.tick(&rig.ctx_on(b(), blank.clone()));
        assert_eq!(rig.kept(session).launches, 1, "no second Claude Code");
        assert_eq!(rig.execs("launch").len(), 1, "the launch is not sent again");
        let record = blank
            .lock()
            .unwrap()
            .newest_host_session(session)
            .unwrap()
            .unwrap();
        assert!(record.steps.launch >= 1, "{record:?}");
    }
}

mod launch {
    use super::*;

    #[test]
    fn a_launch_that_fails_before_it_makes_the_session_fails_a_manual_session_with_its_output_and_is_not_sent_again()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(json!({"id": "op_launch", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok("bash: claude: command not found\n"),
        );
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 6);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed);
        assert!(
            record
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("claude: command not found")),
            "{record:?}"
        );
        assert_eq!(rig.execs("launch").len(), 1, "a failed launch is a result");
        assert!(!rig.kept(session).running);
    }

    #[test]
    fn a_manual_first_prompt_goes_once_session_start_is_read_on_standard_input_only() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 4);
        assert!(
            rig.execs("prompt").is_empty(),
            "no prompt before SessionStart"
        );

        rig.append(session, START);
        rig.ticks(&mut owner, a(), 3);

        let prompts = rig.execs("prompt");
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].stdin(), b"fix the flaky test");
        assert!(
            !prompts[0]
                .argv()
                .iter()
                .any(|arg| arg.contains("fix the flaky test"))
        );
        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
        rig.append(session, PROMPT);
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.execs("prompt").len(), 1);
        let record = rig.record(session).unwrap();
        assert_eq!(record.prompts, 1);
        assert!(!record.prompt_unconfirmed);
    }
}

mod journal {
    use super::*;

    #[test]
    fn turn_texts_are_stored_before_the_offset_which_is_written_in_one_record_write_with_the_state_counts_and_open_message()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut owner, a(), 2);
        let before = rig.record(session).unwrap();
        assert_eq!(before.offset, 0);

        let turns = rig.disk.join(a().to_string()).join(session.to_string());
        std::fs::create_dir_all(&turns).unwrap();
        std::fs::write(turns.join("turns"), "in the way").unwrap();
        rig.append(session, START);
        rig.append(session, &marked(1));
        rig.append(session, &stopped("FACTORY-STOP: stuck"));
        rig.append(session, &marked(2));
        let writes = rig.writes(a());
        rig.tick(&mut owner, a());

        assert_eq!(
            rig.record(session).unwrap().offset,
            0,
            "no offset is written before its turn texts are stored"
        );
        assert_eq!(rig.writes(a()), writes);

        std::fs::remove_file(turns.join("turns")).unwrap();
        rig.tick(&mut owner, a());

        assert_eq!(
            std::fs::read_to_string(turns.join("turns").join("1.txt")).unwrap(),
            "FACTORY-STOP: stuck"
        );
        let journal = rig.kept(session).journal;
        let record = rig.record(session).unwrap();
        assert_eq!(record.offset, journal.len() as u64);
        assert_eq!(record.state, SessionState::Working);
        assert_eq!(record.prompts, 2);
        assert_eq!(record.open, Some(OpenMessage { n: 2, ended: false }));
        assert_eq!(rig.writes(a()), writes + 1, "one record write");
    }

    #[test]
    fn the_journal_unreadable_for_ten_minutes_while_running_makes_the_session_stuck() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        for _ in 0..400 {
            rig.vims.when(
                "exec",
                "foundry-relay-read",
                Reply::not_run("the connection was reset"),
            );
        }
        let ticks = (UNREADABLE_AFTER.as_secs() / READ_EVERY.as_secs()) as usize;

        rig.ticks(&mut owner, a(), ticks - 5);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Working);

        rig.ticks(&mut owner, a(), 10);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);
    }

    #[test]
    fn a_tmux_session_gone_with_no_session_end_fails_the_session() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test/gone")
            .unwrap();

        rig.ticks(&mut owner, a(), 3);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed);
        assert!(record.failure.is_none(), "{record:?}");
    }

    #[test]
    fn a_tmux_session_ended_after_its_session_end_finishes_and_does_not_fail() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.append(session, END);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test/ended")
            .unwrap();

        rig.ticks(&mut owner, a(), 3);

        assert_eq!(rig.record(session).unwrap().state, SessionState::Finished);
    }
}

mod power {
    use super::*;

    #[test]
    fn a_working_session_whose_workspace_sleeps_is_woken_through_admission_with_no_second_launch() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));
        assert_eq!(rig.record(session).unwrap().power, Power::Asleep);

        rig.tick(&mut owner, a());

        let wake = keys::session_key(session, &SessionStep::Wake(1), 1);
        assert_eq!(
            rig.asks(),
            [RoomAsk {
                key: wake.clone(),
                kind: AskKind::Wake,
                vcpu: 4
            }]
        );
        let starts: Vec<Call> = rig
            .vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "start")
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].key(), Some(wake.as_str()));

        let reads = rig.execs("read").len();
        rig.ticks(&mut owner, a(), 2);
        assert!(rig.execs("read").len() > reads, "a wake reads the journal");
        assert_eq!(rig.kept(session).launches, 1, "a wake launches nothing");
        assert_eq!(rig.execs("launch").len(), 1);
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.wake, 1);
        assert_eq!(record.power, Power::Running);
    }

    #[test]
    fn a_wake_with_no_room_waits_with_the_reason_and_sends_no_start() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));

        rig.ticks(&mut owner, a(), 3);

        assert!(
            !rig.vims
                .calls()
                .iter()
                .any(|call| call.command() == "start"),
            "no room, no start"
        );
        assert!(
            owner
                .waiting()
                .is_some_and(|reason| reason.contains("Vims is full")),
            "{:?}",
            owner.waiting()
        );

        *rig.room.granted.lock().unwrap() = true;
        rig.tick(&mut owner, a());
        assert_eq!(
            rig.vims
                .calls()
                .iter()
                .filter(|call| call.command() == "start")
                .count(),
            1
        );
        assert_eq!(owner.waiting(), None);
    }

    #[test]
    fn before_an_end_the_owner_reads_once_and_captures_the_pane_onto_its_own_disk_then_kills() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 2);
        let reads = rig.execs("read").len();

        owner.end();
        rig.ticks(&mut owner, a(), 3);

        assert_eq!(
            rig.execs("read").len(),
            reads + 1,
            "one read before the end"
        );
        let captures = rig.execs("capture");
        assert_eq!(captures.len(), 1);
        assert_eq!(
            captures[0].key(),
            Some(keys::session_key(session, &SessionStep::Capture(1), 1).as_str())
        );
        assert!(owner.ready_to_end());
        assert!(
            rig.disk
                .join(a().to_string())
                .join(session.to_string())
                .join("screen.txt")
                .exists()
        );
        assert_eq!(rig.record(session).unwrap().steps.capture, 1);

        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Done);
        let kills = rig.execs("kill");
        assert_eq!(kills.len(), 1);
        assert_eq!(
            kills[0].key(),
            Some(keys::session_key(session, &SessionStep::Kill(1), 1).as_str())
        );
        assert!(!rig.kept(session).running);
        assert!(
            !kills[0]
                .argv()
                .iter()
                .any(|arg| arg.contains("capture-pane")),
            "the kill does not capture"
        );
    }
}

mod service {
    use super::*;
    use crate::factory::vims::relay::Relay;

    fn relay(rig: &Rig, vims: Option<Arc<dyn Vims>>) -> Relay {
        Relay::new(
            a(),
            rig.store.clone(),
            rig.disk.clone(),
            rig.clock.clone(),
            Box::new(move || vims.clone()),
            Some(Asker::new(rig.room.clone())),
        )
    }

    #[test]
    fn the_relay_drives_each_session_it_owns_once_a_tick_and_lists_vims_once_per_pass_interval() {
        let rig = Rig::new();
        let relay = relay(&rig, Some(rig.vims.clone()));
        let one = SessionId::random();
        let two = SessionId::random();
        relay.own(plan(one, 1));
        relay.own(plan(two, 1));

        for _ in 0..5 {
            rig.clock.advance(READ_EVERY);
            relay.tick();
        }

        assert_eq!(rig.kept(one).launches, 1);
        assert_eq!(rig.kept(two).launches, 1);
        assert!(relay.owns(one) && relay.owns(two));
        let lists = |rig: &Rig| {
            rig.vims
                .calls()
                .iter()
                .filter(|call| call.command() == "ls")
                .count()
        };
        assert_eq!(lists(&rig), 1, "one listing within a pass interval");
        rig.clock.advance(Duration::from_secs(60));
        relay.tick();
        assert_eq!(lists(&rig), 2);
    }

    #[test]
    fn a_relay_on_a_machine_without_the_vims_token_drives_nothing() {
        let rig = Rig::new();
        let relay = relay(&rig, None);
        let session = SessionId::random();
        relay.own(plan(session, 1));

        rig.clock.advance(READ_EVERY);
        relay.tick();

        assert!(rig.vims.calls().is_empty());
        assert!(rig.record(session).is_none());
    }

    #[test]
    fn a_restarted_relay_takes_up_the_live_manual_sessions_this_machine_owns() {
        let rig = Rig::new();
        let first = relay(&rig, Some(rig.vims.clone()));
        let session = SessionId::random();
        let plan = plan(session, 1);
        let workspace = foundry_proto::factory::ManualWorkspace {
            workspace: plan.workspace,
            owner: a(),
            vims_id: Some(WS.into()),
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
        };
        {
            let mut store = rig.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: a(),
                        version,
                        body: FactoryBody::ManualWorkspace(workspace),
                    },
                    a(),
                )
                .unwrap();
        }
        first.own(plan);
        rig.clock.advance(READ_EVERY);
        first.tick();
        assert!(rig.record(session).is_some());

        let second = relay(&rig, Some(rig.vims.clone()));
        second.adopt();

        assert!(second.owns(session));
        rig.clock.advance(READ_EVERY);
        second.tick();
        assert_eq!(rig.kept(session).launches, 1);
    }
}
