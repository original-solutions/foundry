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
use crate::factory::vims::{Call, FakeVims, PRECONDITION_FAILED, Reply, Vims};
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const WS: &str = "wsp_relay";
const GATEWAY_KEY: &str = "gw-key-old-0123";

fn hide() -> crate::factory::ledger::Hide {
    Arc::new(|text: &str| text.replace(GATEWAY_KEY, "***"))
}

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

const WALL: u64 = 1_800_000_000_000;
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
            wall: self.wall(),
            hide: hide(),
        }
    }

    fn wall(&self) -> u64 {
        WALL + u64::try_from(self.clock.now().as_millis()).unwrap()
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
            builder: String::new(),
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
    rig.ticks(&mut owner, a(), 3);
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

        rig.ticks(&mut owner, a(), 2);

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
        rig.ticks(&mut first, a(), 4);
        assert_eq!(first.standing(), Standing::Owned);

        let mut second = Owner::new(plan(session, 1));
        rig.ticks(&mut second, b(), 4);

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
            rig.vims.operation(&again.id).unwrap().exit_code,
            Some(0),
            "the first's key keeps its outcome"
        );

        let calls = rig.vims.calls().len();
        rig.ticks(&mut second, b(), 6);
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
            "test:attach",
        );
        assert!(
            attached.is_err(),
            "an attach runs attached, so it answers no operation"
        );
        assert_eq!(rig.kept(session).clients, 1);

        let mut restarted = Owner::new(plan(session, 1));
        rig.ticks(&mut restarted, a(), 2);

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
        rig.ticks(&mut other, b(), 2);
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
        for _ in 0..3 {
            rig.clock.advance(READ_EVERY);
            newer.tick(&rig.ctx_on(b(), fresh.clone()));
        }
        assert_eq!(newer.standing(), Standing::Owned);
        assert_eq!(rig.kept(session).owner.unwrap().generation, 2);

        rig.ticks(&mut older, a(), 2);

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
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:kill")
            .unwrap();
        assert_eq!(
            rig.vims.operation(&refused.id).unwrap().exit_code,
            Some(scripts::EXIT_NOT_OWNER)
        );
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

        rig.ticks(&mut older, a(), 2);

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
        rig.ticks(&mut old, a(), 4);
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
        rig.clock.advance(READ_EVERY);
        new.tick(&rig.ctx_on(b(), blank.clone()));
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
        rig.ticks(&mut owner, a(), 3);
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

mod entered_its_state {
    use super::*;

    const ASKS: &str = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission"}"#;

    fn watched(rig: &Rig, session: SessionId) -> Owner {
        let mut owner = working(rig, session);
        owner.hold(Arc::new(Closer(AtomicUsize::new(0))));
        owner
    }

    fn read_at(rig: &Rig, owner: &mut Owner, session: SessionId, state: SessionState) -> u64 {
        for _ in 0..12 {
            rig.tick(owner, a());
            let record = rig.record(session).unwrap();
            if record.state == state && record.offset == rig.kept(session).journal.len() as u64 {
                return rig.wall();
            }
        }
        panic!(
            "the session never read {state:?}: {:?}",
            rig.record(session)
        );
    }

    fn since(rig: &Rig, session: SessionId) -> Option<u64> {
        rig.record(session).unwrap().since
    }

    #[test]
    fn a_session_is_stamped_when_its_state_changes_and_not_when_it_stays() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = watched(&rig, session);
        rig.append(session, ASKS);
        let asked = read_at(&rig, &mut owner, session, SessionState::WaitingForYou);
        assert_eq!(since(&rig, session), Some(asked));

        rig.append(session, ASKS);
        assert!(read_at(&rig, &mut owner, session, SessionState::WaitingForYou) > asked);
        assert_eq!(since(&rig, session), Some(asked), "the same wait");
    }

    #[test]
    fn a_wait_answered_and_asked_again_within_one_read_is_a_new_one() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = watched(&rig, session);
        rig.append(session, ASKS);
        let first = read_at(&rig, &mut owner, session, SessionState::WaitingForYou);

        rig.append(session, PROMPT);
        rig.append(session, ASKS);
        let second = read_at(&rig, &mut owner, session, SessionState::WaitingForYou);

        assert!(second > first);
        assert_eq!(since(&rig, session), Some(second));
    }

    #[test]
    fn an_owner_that_takes_a_waiting_session_over_keeps_when_it_began_to_wait() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.append(session, ASKS);
        let asked = read_at(&rig, &mut owner, session, SessionState::WaitingForYou);

        let mut next = Owner::new(plan(session, 2));
        rig.ticks(&mut next, b(), 3);

        let record = rig.record(session).unwrap();
        assert_eq!(
            (record.owner, record.state),
            (b(), SessionState::WaitingForYou)
        );
        assert_eq!(record.since, Some(asked));
    }

    #[test]
    fn a_session_whose_launch_fails_is_stamped_with_its_failure() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.tick(&mut owner, a());
        let failed = rig.wall();
        assert!(owner.write(&rig.ctx(a()), |session| {
            session.state = SessionState::Failed;
            session.failure = Some("no".into());
        }));
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(since(&rig, session), Some(failed));
    }

    fn a_failure_keeps_its_time_through_later_hook_lines(state: SessionState) {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = watched(&rig, session);
        rig.tick(&mut owner, a());
        let failed = rig.wall();
        assert!(owner.write(&rig.ctx(a()), |session| {
            session.state = state;
            session.since = Some(failed);
            session.failure = Some("no".into());
        }));

        for line in [PROMPT, ASKS] {
            rig.append(session, line);
            assert!(read_at(&rig, &mut owner, session, state) > failed);
            assert_eq!(since(&rig, session), Some(failed));
        }
    }

    #[test]
    fn hook_lines_read_after_a_failed_session_leave_its_time_alone() {
        a_failure_keeps_its_time_through_later_hook_lines(SessionState::Failed);
    }

    #[test]
    fn hook_lines_read_after_a_stuck_session_with_a_failure_leave_its_time_alone() {
        a_failure_keeps_its_time_through_later_hook_lines(SessionState::Stuck);
    }
}

mod journal {
    use super::*;

    fn stopped_with(tasks: &[&str]) -> String {
        let tasks: Vec<_> = tasks
            .iter()
            .map(|status| json!({"type": "local_agent", "status": status}))
            .collect();
        json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "done for now",
            "background_tasks": tasks,
        })
        .to_string()
    }

    #[test]
    fn an_idle_session_with_a_background_task_at_work_is_read_until_every_task_has_finished() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.append(session, &stopped_with(&["running", "completed"]));
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Idle);

        let reads = rig.execs("read").len();
        rig.ticks(&mut owner, a(), 10);
        assert_eq!(
            rig.execs("read").len(),
            reads + 5,
            "an idle session with a task at work is read again as soon as its last read is shown"
        );

        rig.append(session, &stopped_with(&["completed", "failed"]));
        rig.ticks(&mut owner, a(), 2);
        let reads = rig.execs("read").len();
        rig.ticks(&mut owner, a(), 5);
        assert_eq!(
            rig.execs("read").len(),
            reads,
            "no read once every task has finished"
        );
    }

    #[test]
    fn a_failed_turn_s_error_is_stored_before_the_offset_moves_past_it() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut owner, a(), 1);
        let turns = rig
            .disk
            .join(a().to_string())
            .join(session.to_string())
            .join("turns");
        std::fs::create_dir_all(turns.join("1.error").join("in the way")).unwrap();
        rig.append(session, START);
        rig.append(session, &marked(1));
        rig.append(
            session,
            &json!({
                "hook_event_name": "StopFailure",
                "last_assistant_message": "API Error: 500",
                "error": "server_error",
            })
            .to_string(),
        );
        rig.tick(&mut owner, a());

        assert_eq!(
            rig.record(session).unwrap().offset,
            0,
            "no offset is written before the turn's error is stored"
        );

        std::fs::remove_dir_all(turns.join("1.error")).unwrap();
        rig.tick(&mut owner, a());

        assert_eq!(
            std::fs::read_to_string(turns.join("1.error")).unwrap(),
            "server_error"
        );
        assert_eq!(
            std::fs::read_to_string(turns.join("1.txt")).unwrap(),
            "API Error: 500"
        );
        assert_eq!(
            rig.record(session).unwrap().offset,
            rig.kept(session).journal.len() as u64
        );
    }

    #[test]
    fn turn_texts_are_stored_before_the_offset_which_is_written_in_one_record_write_with_the_state_counts_and_open_message()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut owner, a(), 4);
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
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(
            rig.record(session).unwrap().offset,
            0,
            "no offset is written before its turn texts are stored"
        );
        assert_eq!(rig.writes(a()), writes);

        std::fs::remove_file(turns.join("turns")).unwrap();
        rig.ticks(&mut owner, a(), 3);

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
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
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
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:ended")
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
        rig.ticks(&mut owner, a(), 8);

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

        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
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

    fn relay(rig: &Rig, vims: Option<Arc<dyn Vims>>) -> Arc<Relay> {
        Arc::new(Relay::new(
            a(),
            rig.store.clone(),
            rig.disk.clone(),
            rig.clock.clone(),
            Box::new(move || vims.clone()),
            Some(Asker::new(rig.room.clone())),
            hide(),
        ))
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
        for _ in 0..2 {
            rig.clock.advance(READ_EVERY);
            first.tick();
        }
        assert!(rig.record(session).is_some());

        let second = relay(&rig, Some(rig.vims.clone()));
        second.adopt();

        assert!(second.owns(session));
        for _ in 0..2 {
            rig.clock.advance(READ_EVERY);
            second.tick();
        }
        assert_eq!(rig.kept(session).launches, 1);
    }
}

mod review_one {
    use super::*;
    use crate::factory::vims::relay::Relay;

    fn starts(rig: &Rig) -> Vec<Call> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "start")
            .collect()
    }

    fn manual_workspace(plan: &Plan, owner: MachineId) -> foundry_proto::factory::ManualWorkspace {
        foundry_proto::factory::ManualWorkspace {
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

    fn put(rig: &Rig, owner: MachineId, body: FactoryBody) {
        let mut store = rig.store.lock().unwrap();
        let version = if owner == a() {
            store.own_next_factory_version().unwrap()
        } else {
            store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
        };
        let applied = store
            .apply_factory(
                &FactoryRecord {
                    owner,
                    version,
                    body,
                },
                owner,
            )
            .unwrap();
        assert_eq!(applied, crate::store::Applied::Stored);
    }

    fn relay(rig: &Rig) -> Arc<Relay> {
        let vims: Arc<dyn Vims> = rig.vims.clone();
        Arc::new(Relay::new(
            a(),
            rig.store.clone(),
            rig.disk.clone(),
            rig.clock.clone(),
            Box::new(move || Some(vims.clone())),
            Some(Asker::new(rig.room.clone())),
            hide(),
        ))
    }

    #[test]
    fn a_failed_launch_s_output_is_hidden_with_the_known_secrets_and_hidden_whole_before_it_is_cut()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let token = "abc123".repeat(7);
        let mut output = format!("{token} ");
        output.push_str(&"w".repeat(1940));
        output.push_str(&format!(" the gateway key {GATEWAY_KEY} was refused"));
        let cut = output.len() - 2000;
        assert!(
            cut > 0 && cut < token.len(),
            "the cut falls inside the token"
        );
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(json!({"id": "op_launch", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.on("operation logs", Reply::ok(output));
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 2);

        let failure = rig.record(session).unwrap().failure.unwrap();
        assert!(!failure.contains(GATEWAY_KEY), "{failure}");
        assert!(!failure.contains(&token[cut..]), "{failure}");
        assert!(failure.contains("was refused"), "{failure}");
        assert!(failure.chars().count() <= 2000);
    }

    #[test]
    fn a_launch_refused_on_a_sleeping_workspace_wakes_it_through_admission_and_launches_once_it_runs()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::refused(PRECONDITION_FAILED, "workspace is asleep"),
        );
        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(owner.standing(), Standing::Owned);
        assert_eq!(rig.kept(session).launches, 0);
        rig.vims.sleep(WS);

        rig.ticks(&mut owner, a(), 8);

        assert_eq!(rig.asks().len(), 1, "{:?}", rig.asks());
        assert_eq!(rig.asks()[0].kind, AskKind::Wake);
        assert_eq!(starts(&rig).len(), 1);
        assert_eq!(rig.kept(session).launches, 1);
        assert_eq!(
            rig.execs("launch").len(),
            2,
            "one refused while asleep, one once it runs"
        );
    }

    #[test]
    fn a_read_cut_at_its_limit_with_the_tmux_session_gone_reads_on_to_its_session_end_and_finishes()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        let padding = "x".repeat(200);
        let line = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": padding},
        })
        .to_string();
        for _ in 0..(2 * scripts::READ_LIMIT as usize / line.len()) {
            rig.append(session, &line);
        }
        rig.append(session, END);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:ended")
            .unwrap();

        rig.ticks(&mut owner, a(), 6);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Finished);
        assert_eq!(record.offset, rig.kept(session).journal.len() as u64);
    }

    #[test]
    fn an_older_owner_s_own_kill_refused_by_a_newer_fence_stops_it_and_closes_its_holders() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut older = started(&rig, session, 1);
        let closer = Arc::new(Closer(AtomicUsize::new(0)));
        older.hold(closer.clone());
        let fresh = Arc::new(Mutex::new(
            Store::open(rig._dir.path().join("b.db")).unwrap(),
        ));
        let mut newer = Owner::new(Plan {
            launch: None,
            ..plan(session, 2)
        });
        for _ in 0..3 {
            rig.clock.advance(READ_EVERY);
            newer.tick(&rig.ctx_on(b(), fresh.clone()));
        }
        assert_eq!(newer.standing(), Standing::Owned);

        assert_eq!(older.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(older.kill(&rig.ctx(a())), Progress::Overtaken);

        assert_eq!(rig.execs("kill").len(), 1);
        assert_eq!(older.standing(), Standing::Overtaken);
        assert_eq!(closer.0.load(Ordering::SeqCst), 1);
        assert!(rig.kept(session).running);
    }

    #[test]
    fn a_new_owner_settles_every_kind_of_step_the_old_one_sent_and_sends_none_of_them_again() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut old, a(), 2);
        rig.append(session, START);
        rig.ticks(&mut old, a(), 4);
        assert_eq!(rig.execs("prompt").len(), 1);
        rig.append(session, PROMPT);
        rig.ticks(&mut old, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Working);
        rig.vims.sleep(WS);
        old.set_power(Power::Asleep, &rig.ctx(a()));
        rig.ticks(&mut old, a(), 2);
        assert_eq!(starts(&rig).len(), 1);
        old.end();
        rig.ticks(&mut old, a(), 4);
        assert_eq!(rig.execs("capture").len(), 1);
        assert_eq!(old.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(old.kill(&rig.ctx(a())), Progress::Done);

        let blank = Arc::new(Mutex::new(
            Store::open(rig._dir.path().join("b.db")).unwrap(),
        ));
        let mut new = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 2)
        });
        for _ in 0..6 {
            rig.clock.advance(READ_EVERY);
            new.tick(&rig.ctx_on(b(), blank.clone()));
        }

        assert_eq!(new.standing(), Standing::Owned);
        let record = blank
            .lock()
            .unwrap()
            .newest_host_session(session)
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                record.steps.launch,
                record.steps.capture,
                record.steps.kill,
                record.steps.wake
            ),
            (1, 1, 1, 1),
            "{record:?}"
        );
        assert_eq!(
            rig.execs("prompt").len(),
            1,
            "the prompt is not typed again"
        );
        assert_eq!(rig.execs("launch").len(), 1);

        new.end();
        for _ in 0..3 {
            rig.clock.advance(READ_EVERY);
            new.tick(&rig.ctx_on(b(), blank.clone()));
        }
        let captures = rig.execs("capture");
        assert_eq!(
            captures.last().unwrap().key(),
            Some(keys::session_key(session, &SessionStep::Capture(2), 1).as_str())
        );
    }

    #[test]
    fn a_new_owner_carries_on_from_the_newest_record_s_offset_and_open_message_and_reads_its_result()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut old, a(), 1);
        rig.append(session, START);
        rig.append(session, &marked(1));
        rig.ticks(&mut old, a(), 2);
        let before = rig.record(session).unwrap();
        assert_eq!(before.open, Some(OpenMessage { n: 1, ended: false }));

        let mut new = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 2)
        });
        rig.ticks(&mut new, b(), 2);
        let carried = rig.record(session).unwrap();
        assert_eq!((carried.generation, carried.owner), (2, b()));
        assert_eq!(
            (carried.offset, carried.prompts, carried.open, carried.state),
            (before.offset, before.prompts, before.open, before.state)
        );

        rig.append(session, &stopped("FACTORY-STOP: needs-info"));
        rig.ticks(&mut new, b(), 4);

        let text = rig
            .disk
            .join(b().to_string())
            .join(session.to_string())
            .join("turns")
            .join("1.txt");
        assert_eq!(
            std::fs::read_to_string(text).unwrap(),
            "FACTORY-STOP: needs-info"
        );
        assert_eq!(
            rig.record(session).unwrap().open,
            Some(OpenMessage { n: 1, ended: true })
        );
    }

    #[test]
    fn a_taken_up_idle_session_on_a_sleeping_workspace_is_not_woken() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut first, a(), 2);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Idle);
        rig.vims.sleep(WS);
        first.set_power(Power::Asleep, &rig.ctx(a()));

        let mut taken = Owner::new(Plan {
            launch: None,
            power: Power::Asleep,
            ..plan(session, 1)
        });
        rig.ticks(&mut taken, a(), 5);

        assert!(starts(&rig).is_empty());
        assert!(rig.asks().is_empty());
        assert_eq!(taken.power(), Power::Asleep);
    }

    #[test]
    fn the_listing_sets_each_owned_session_s_power_and_unknown_for_a_workspace_it_does_not_list() {
        let rig = Rig::new();
        let relay = relay(&rig);
        let listed = SessionId::random();
        let unlisted = SessionId::random();
        relay.own(plan(listed, 1));
        relay.own(Plan {
            vims: "wsp_gone".into(),
            ..plan(unlisted, 1)
        });
        for _ in 0..2 {
            rig.clock.advance(READ_EVERY);
            relay.tick();
        }
        assert_eq!(rig.record(listed).unwrap().power, Power::Running);

        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        rig.clock.advance(Duration::from_secs(60));
        relay.tick();

        assert_eq!(rig.record(listed).unwrap().power, Power::Asleep);
        assert_eq!(
            relay.with(unlisted, |owner, _| owner.power()),
            Some(Power::Unknown)
        );
    }

    #[test]
    fn adopt_takes_up_only_the_live_manual_sessions_this_machine_owns_on_a_workspace_kept() {
        let rig = Rig::new();
        let live = plan(SessionId::random(), 1);
        let session_of = |plan: &Plan, owner: MachineId, edit: &dyn Fn(&mut HostSession)| {
            let mut session = HostSession {
                session: plan.session,
                generation: plan.generation,
                owner,
                workspace: plan.workspace,
                project: plan.project,
                task: SessionTask::Manual,
                state: SessionState::Idle,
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
            };
            edit(&mut session);
            put(&rig, owner, FactoryBody::HostSession(session));
        };
        session_of(&live, a(), &|_| {});
        put(
            &rig,
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&live, a())),
        );

        let others = plan(SessionId::random(), 1);
        session_of(&others, b(), &|_| {});
        put(
            &rig,
            b(),
            FactoryBody::ManualWorkspace(manual_workspace(&others, b())),
        );

        let ended = Plan {
            workspace: WorkspaceId(Uuid::from_u128(78)),
            ..plan(SessionId::random(), 1)
        };
        session_of(&ended, a(), &|session| {
            session.state = SessionState::Finished
        });
        put(
            &rig,
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&ended, a())),
        );

        let removing = Plan {
            workspace: WorkspaceId(Uuid::from_u128(79)),
            ..plan(SessionId::random(), 1)
        };
        session_of(&removing, a(), &|_| {});
        put(
            &rig,
            a(),
            FactoryBody::ManualWorkspace(foundry_proto::factory::ManualWorkspace {
                removal_asked: true,
                ..manual_workspace(&removing, a())
            }),
        );

        let factory = Plan {
            workspace: WorkspaceId(Uuid::from_u128(80)),
            ..plan(SessionId::random(), 1)
        };
        session_of(&factory, a(), &|session| {
            session.task = SessionTask::Factory {
                run: RunId::new("original-solutions/foundry", 791, 1).unwrap(),
            }
        });
        put(
            &rig,
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&factory, a())),
        );

        let relay = relay(&rig);
        relay.adopt();

        assert!(relay.owns(live.session));
        for skipped in [&others, &ended, &removing, &factory] {
            assert!(relay.standing(skipped.session).is_none(), "{skipped:?}");
        }
    }

    #[test]
    fn a_listing_takes_up_a_live_session_this_machine_owns_that_no_earlier_round_found() {
        let rig = Rig::new();
        let relay = relay(&rig);
        let plan = plan(SessionId::random(), 1);
        rig.clock.advance(READ_EVERY);
        relay.tick();
        assert!(!relay.owns(plan.session));

        put(
            &rig,
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
        );
        put(
            &rig,
            a(),
            FactoryBody::HostSession(HostSession {
                session: plan.session,
                generation: plan.generation,
                owner: a(),
                workspace: plan.workspace,
                project: plan.project,
                task: SessionTask::Manual,
                state: SessionState::Idle,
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
            }),
        );
        rig.clock.advance(READ_EVERY);
        relay.tick();
        assert!(
            !relay.owns(plan.session),
            "only a listing takes sessions up"
        );

        rig.clock.advance(Duration::from_secs(60));
        relay.tick();
        rig.clock.advance(READ_EVERY);
        relay.tick();

        assert!(relay.owns(plan.session));
        assert_eq!(relay.standing(plan.session), Some(Standing::Owned));
    }

    #[test]
    fn own_replaces_an_owner_only_with_a_newer_generation_and_closes_the_older_s_holders() {
        let rig = Rig::new();
        let relay = relay(&rig);
        let session = SessionId::random();
        relay.own(plan(session, 2));
        let closer = Arc::new(Closer(AtomicUsize::new(0)));
        relay.with(session, |owner, _| owner.hold(closer.clone()));

        relay.own(plan(session, 1));
        assert_eq!(
            relay.with(session, |owner, _| owner.plan().generation),
            Some(2)
        );
        assert_eq!(closer.0.load(Ordering::SeqCst), 0);

        relay.own(plan(session, 3));
        assert_eq!(
            relay.with(session, |owner, _| owner.plan().generation),
            Some(3)
        );
        assert_eq!(closer.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_restarted_relay_still_types_the_first_prompt_its_plan_kept_on_disk() {
        let rig = Rig::new();
        let first = relay(&rig);
        let plan = Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(SessionId::random(), 1)
        };
        let session = plan.session;
        put(
            &rig,
            a(),
            FactoryBody::ManualWorkspace(manual_workspace(&plan, a())),
        );
        first.own(plan);
        for _ in 0..2 {
            rig.clock.advance(READ_EVERY);
            first.tick();
        }
        assert_eq!(rig.kept(session).launches, 1);
        assert!(rig.execs("prompt").is_empty());
        drop(first);

        let second = relay(&rig);
        second.adopt();
        rig.append(session, START);
        for _ in 0..8 {
            rig.clock.advance(READ_EVERY);
            second.tick();
        }

        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
        assert_eq!(rig.kept(session).launches, 1);
    }
}

mod review_two {
    use super::*;
    use crate::factory::vims::relay::{Busy, Relay};

    fn relay(rig: &Rig) -> Arc<Relay> {
        let vims: Arc<dyn Vims> = rig.vims.clone();
        Arc::new(Relay::new(
            a(),
            rig.store.clone(),
            rig.disk.clone(),
            rig.clock.clone(),
            Box::new(move || Some(vims.clone())),
            Some(Asker::new(rig.room.clone())),
            hide(),
        ))
    }

    #[test]
    fn a_session_owned_after_a_listing_keeps_its_plan_s_power_until_the_next_listing() {
        let rig = Rig::new();
        let relay = relay(&rig);
        relay.own(plan(SessionId::random(), 1));
        for _ in 0..2 {
            rig.clock.advance(READ_EVERY);
            relay.tick();
        }

        rig.vims.workspace("wsp_two");
        let session = SessionId::random();
        relay.own(Plan {
            vims: "wsp_two".into(),
            ..plan(session, 1)
        });
        for _ in 0..5 {
            rig.clock.advance(READ_EVERY);
            relay.tick();
        }

        assert_eq!(
            relay.with(session, |owner, _| owner.power()),
            Some(Power::Running)
        );
        assert_eq!(
            rig.vims.kept_session("wsp_two", session).unwrap().launches,
            1
        );
        let reads = rig
            .execs("read")
            .iter()
            .filter(|call| call.argv().contains(&"wsp_two".to_owned()))
            .count();
        assert!(reads >= 1, "the new session's journal is read");
    }

    #[test]
    fn the_plan_is_kept_on_disk_before_anything_is_sent_so_an_outage_at_settling_loses_nothing() {
        let rig = Rig::new();
        let session = SessionId::random();
        for _ in 0..4 {
            rig.vims
                .on("operation list", Reply::not_run("Vims cannot be reached"));
        }
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });

        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.standing(), Standing::Settling);
        let (launch, prompt) = kept(&rig.disk.join(a().to_string()), session, 1);
        assert_eq!(launch, Some(super::launch(Kind::Manual)));
        assert_eq!(prompt.as_deref(), Some("fix the flaky test"));
    }

    #[test]
    fn a_kept_plan_is_read_back_only_for_its_own_generation() {
        let rig = Rig::new();
        let session = SessionId::random();
        for _ in 0..8 {
            rig.vims
                .on("operation list", Reply::not_run("Vims cannot be reached"));
        }
        let mut first = Owner::new(Plan {
            prompt: Some("one".into()),
            ..factory_plan(session, 1)
        });
        rig.tick(&mut first, a());
        let mut second = Owner::new(Plan {
            prompt: Some("two".into()),
            ..factory_plan(session, 2)
        });
        rig.tick(&mut second, a());

        let dir = rig.disk.join(a().to_string());
        assert_eq!(kept(&dir, session, 2).1.as_deref(), Some("two"));
        assert_eq!(kept(&dir, session, 1), (None, None));
    }

    #[test]
    fn a_new_session_on_a_sleeping_workspace_is_woken_through_admission_before_its_fence() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.sleep(WS);
        let mut owner = Owner::new(Plan {
            power: Power::Asleep,
            ..plan(session, 1)
        });

        rig.tick(&mut owner, a());

        assert!(rig.execs("fence").is_empty(), "no exec before the wake");
        assert_eq!(rig.asks().len(), 1);
        assert_eq!(rig.asks()[0].kind, AskKind::Wake);
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(owner.standing(), Standing::Owned);
        assert_eq!(rig.kept(session).launches, 1);
        let calls = rig.vims.calls();
        let started = calls
            .iter()
            .position(|call| call.command() == "start")
            .unwrap();
        let fenced = calls
            .iter()
            .position(|call| call.argv().iter().any(|arg| arg == "foundry-relay-fence"))
            .unwrap();
        assert!(started < fenced);
    }

    #[test]
    fn a_session_on_a_stopped_workspace_sends_nothing() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            power: Power::Stopped,
            ..plan(session, 1)
        });

        rig.ticks(&mut owner, a(), 5);

        assert!(
            !rig.vims
                .calls()
                .iter()
                .any(|call| matches!(call.command(), "exec" | "start")),
            "{:?}",
            rig.vims.calls()
        );
        assert!(rig.asks().is_empty());
        assert_eq!(owner.standing(), Standing::Settling);
    }

    #[test]
    fn owning_a_session_again_at_its_generation_keeps_the_owner_it_has() {
        let rig = Rig::new();
        let relay = relay(&rig);
        let session = SessionId::random();
        relay.own(plan(session, 1));
        rig.clock.advance(READ_EVERY);
        relay.tick();
        let closer = Arc::new(Closer(AtomicUsize::new(0)));
        relay.with(session, |owner, _| owner.hold(closer.clone()));

        relay.own(plan(session, 1));
        relay.adopt();
        rig.clock.advance(READ_EVERY);
        relay.tick();

        assert_eq!(closer.0.load(Ordering::SeqCst), 0);
        assert_eq!(relay.standing(session), Some(Standing::Owned));
        assert_eq!(
            rig.execs("fence").len(),
            1,
            "the owner it has is not fenced again"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemon_s_loop_drives_each_owned_session_on_its_own_blocking_task() {
        let rig = Rig::new();
        let relay = relay(&rig);
        let one = SessionId::random();
        let two = SessionId::random();
        relay.own(plan(one, 1));
        relay.own(plan(two, 1));
        let running = tokio::spawn(relay.clone().run());

        let mut launched = false;
        for _ in 0..200 {
            rig.clock.advance(READ_EVERY);
            tokio::time::sleep(Duration::from_millis(20)).await;
            let owned = |session| relay.standing(session) == Some(Standing::Owned);
            if rig.kept(one).launches == 1
                && rig.kept(two).launches == 1
                && owned(one)
                && owned(two)
            {
                launched = true;
                break;
            }
        }
        running.abort();

        assert!(launched, "the loop launched both sessions");
        assert_eq!(relay.standing(one), Some(Standing::Owned));
        assert_eq!(relay.standing(two), Some(Standing::Owned));
    }

    #[test]
    fn a_busy_mark_is_let_go_when_the_work_it_guards_panics() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        let taken = Busy::take(&flag).expect("free at first");
        assert!(Busy::take(&flag).is_none(), "taken while held");
        drop(taken);

        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = Busy::take(&flag).unwrap();
            panic!("a tick that panics");
        }));

        assert!(caught.is_err());
        assert!(
            Busy::take(&flag).is_some(),
            "the mark is let go after a panic"
        );
    }
}

mod review_three {
    use std::thread::ThreadId;

    use super::*;
    use crate::factory::vims::relay::Relay;
    use crate::factory::vims::relay::schedule::FIRST_PROMPT_READS;

    fn signing_in(rig: &Rig, signed: Arc<Mutex<Vec<ThreadId>>>) -> Arc<Relay> {
        let vims: Arc<dyn Vims> = rig.vims.clone();
        Arc::new(Relay::new(
            a(),
            rig.store.clone(),
            rig.disk.clone(),
            rig.clock.clone(),
            Box::new(move || {
                signed.lock().unwrap().push(std::thread::current().id());
                Some(vims.clone())
            }),
            Some(Asker::new(rig.room.clone())),
            hide(),
        ))
    }

    fn starts(rig: &Rig) -> Vec<Call> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "start")
            .collect()
    }

    fn asleep(rig: &Rig, owner: &mut Owner) {
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));
    }

    #[test]
    fn a_round_signs_in_to_vims_once_however_many_sessions_it_drives() {
        let rig = Rig::new();
        let signed = Arc::new(Mutex::new(Vec::new()));
        let relay = signing_in(&rig, signed.clone());
        for _ in 0..3 {
            relay.own(plan(SessionId::random(), 1));
        }

        for _ in 0..4 {
            rig.clock.advance(READ_EVERY);
            relay.tick();
        }

        assert_eq!(signed.lock().unwrap().len(), 4, "one sign-in a round");
    }

    #[tokio::test]
    async fn the_daemon_s_loop_signs_in_and_reads_the_store_off_the_runtime() {
        let rig = Rig::new();
        let signed = Arc::new(Mutex::new(Vec::new()));
        let relay = signing_in(&rig, signed.clone());
        let session = SessionId::random();
        relay.own(plan(session, 1));
        let running = tokio::spawn(relay.clone().run());

        for _ in 0..200 {
            rig.clock.advance(READ_EVERY);
            tokio::time::sleep(Duration::from_millis(20)).await;
            if rig.kept(session).launches == 1 {
                break;
            }
        }
        running.abort();

        assert_eq!(rig.kept(session).launches, 1, "the loop launched it");
        let signed = signed.lock().unwrap().clone();
        assert!(!signed.is_empty());
        assert!(
            !signed.contains(&std::thread::current().id()),
            "a round signed in on the runtime's thread"
        );
    }

    #[test]
    fn the_same_owner_settles_its_own_launch_whose_answer_was_lost_by_its_key_and_sends_it_once() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.lose("foundry-relay-launch");
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 4);

        let key = keys::session_key(session, &SessionStep::Launch(1), 1);
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 1, "the launch is not sent again");
        assert_eq!(launches[0].key(), Some(key.as_str()));
        assert!(
            rig.vims
                .calls()
                .iter()
                .any(|call| call.command() == "operation list" && call.argv().contains(&key)),
            "the lost answer is looked up by its key"
        );
        assert_eq!(rig.kept(session).launches, 1, "no second Claude Code");
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.launch, 1);
        assert_eq!(record.state, SessionState::Starting);
    }

    #[test]
    fn a_wake_whose_start_answer_was_lost_is_found_by_its_key_with_no_second_ask_or_start() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        asleep(&rig, &mut owner);
        let wake = keys::session_key(session, &SessionStep::Wake(1), 1);
        rig.vims.lose(&wake);

        rig.ticks(&mut owner, a(), 3);

        assert_eq!(rig.asks().len(), 1, "{:?}", rig.asks());
        let starts = starts(&rig);
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].key(), Some(wake.as_str()));
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.wake, 1);
        assert_eq!(record.power, Power::Running);
        assert_eq!(rig.kept(session).launches, 1);
    }

    #[test]
    fn a_wake_whose_start_vims_never_took_asks_and_starts_again_under_the_same_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        asleep(&rig, &mut owner);
        let wake = keys::session_key(session, &SessionStep::Wake(1), 1);
        rig.vims.when("start", &wake, Reply::timeout());

        rig.ticks(&mut owner, a(), 3);

        let asks = rig.asks();
        assert_eq!(asks.len(), 2, "{asks:?}");
        assert!(asks.iter().all(|ask| ask.key == wake));
        let starts = starts(&rig);
        assert_eq!(starts.len(), 2);
        assert!(starts.iter().all(|call| call.key() == Some(wake.as_str())));
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.wake, 1);
        assert_eq!(record.power, Power::Running);
    }

    #[test]
    fn a_first_prompt_unconfirmed_after_its_reads_is_marked_and_cleared_once_its_prompt_is_read() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 5);
        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
        assert!(!rig.record(session).unwrap().prompt_unconfirmed);

        rig.clock.advance(FIRST_PROMPT_READS);
        rig.ticks(&mut owner, a(), 3);
        let record = rig.record(session).unwrap();
        assert!(record.prompt_unconfirmed, "{record:?}");
        assert_eq!(record.prompts, 0);

        rig.append(session, PROMPT);
        owner.set_power(Power::Asleep, &rig.ctx(a()));
        rig.tick(&mut owner, a());
        owner.set_power(Power::Running, &rig.ctx(a()));
        rig.ticks(&mut owner, a(), 2);

        let record = rig.record(session).unwrap();
        assert!(!record.prompt_unconfirmed, "{record:?}");
        assert_eq!(record.prompts, 1);
        assert_eq!(rig.execs("prompt").len(), 1);
    }

    #[test]
    fn a_failed_kill_s_output_is_hidden_with_the_known_secrets() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.vims.when(
            "exec",
            "foundry-relay-kill",
            Reply::ok(json!({"id": "op_kill", "status": "succeeded", "exitCode": 2}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok(format!("tmux: no server for {GATEWAY_KEY}\n")),
        );

        let Progress::Failed(text) = owner.kill(&rig.ctx(a())) else {
            panic!("the kill failed");
        };

        assert!(!text.contains(GATEWAY_KEY), "{text}");
        assert!(text.contains("tmux: no server for"), "{text}");
    }

    #[test]
    fn a_refused_exec_s_text_is_hidden_with_the_known_secrets_before_it_waits() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.vims.when(
            "exec",
            "foundry-relay-kill",
            Reply::refused(
                PRECONDITION_FAILED,
                &format!("workspace is paused by {GATEWAY_KEY}"),
            ),
        );

        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);

        let waiting = owner.waiting().expect("the refusal is the reason it waits");
        assert!(!waiting.contains(GATEWAY_KEY), "{waiting}");
        assert!(waiting.contains("workspace is paused by"), "{waiting}");
        assert_eq!(rig.record(session).unwrap().power, Power::Paused);
    }

    #[test]
    fn a_refused_wake_s_text_is_hidden_with_the_known_secrets_before_it_waits() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        asleep(&rig, &mut owner);
        rig.vims.when(
            "start",
            WS,
            Reply::refused("FORBIDDEN", &format!("no credit left on {GATEWAY_KEY}")),
        );

        rig.tick(&mut owner, a());

        let waiting = owner.waiting().expect("the refusal is the reason it waits");
        assert!(!waiting.contains(GATEWAY_KEY), "{waiting}");
        assert!(waiting.contains("no credit left on"), "{waiting}");

        rig.ticks(&mut owner, a(), 14);
        assert_eq!(starts(&rig).len(), 1, "no start within 30 s of the refusal");
        assert_eq!(rig.asks().len(), 1);

        rig.ticks(&mut owner, a(), 1);
        let starts = starts(&rig);
        assert_eq!(starts.len(), 2);
        let next = keys::session_key(session, &SessionStep::Wake(1), 2);
        assert_eq!(starts[1].key(), Some(next.as_str()));
        assert_eq!(owner.waiting(), None);
        assert_eq!(rig.record(session).unwrap().power, Power::Running);
    }

    #[test]
    fn a_record_the_store_refuses_is_written_again_before_anything_else_is_sent() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(plan(session, 1));
        rig.store.lock().unwrap().refuse_writes(true);

        rig.ticks(&mut owner, a(), 2);
        assert_eq!(owner.standing(), Standing::Owned, "the fence passed");
        assert!(owner.record().is_none());
        assert!(rig.record(session).is_none());
        let before = rig.vims.calls().len();
        rig.tick(&mut owner, a());
        assert_eq!(
            rig.vims.calls().len(),
            before,
            "nothing is sent while the record is unwritten"
        );

        rig.store.lock().unwrap().refuse_writes(false);
        rig.ticks(&mut owner, a(), 2);

        assert!(owner.record().is_some());
        assert!(rig.record(session).is_some());
        assert_eq!(rig.kept(session).launches, 1);
    }

    fn exits(rig: &Rig, step: &str, code: i32, logs: &str) {
        rig.vims
            .when("exec", &format!("foundry-relay-{step}"), ended(step, code));
        rig.vims.on("operation logs", Reply::ok(logs.to_owned()));
    }

    fn ended(step: &str, code: i32) -> Reply {
        let id = format!("op_{step}");
        if ["launch", "prompt", "send"].contains(&step) {
            Reply::exit(
                code,
                crate::factory::vims::fake::real::exec_streamed(&id, WS, "", code),
                "",
            )
        } else {
            Reply::ok(json!({"id": id, "status": "succeeded", "exitCode": code}).to_string())
        }
    }

    fn restarted(plan: Plan) -> Owner {
        Owner::new(Plan {
            launch: None,
            ..plan
        })
    }

    #[test]
    fn a_fence_that_ran_and_failed_on_a_restart_fails_the_manual_session_with_its_output_and_is_not_sent_again()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        exits(
            &rig,
            "fence",
            1,
            &format!("flock: no space left on device {GATEWAY_KEY}\n"),
        );
        let mut again = restarted(plan(session, 1));

        rig.ticks(&mut again, a(), 4);

        assert_eq!(rig.execs("fence").len(), 2, "the failed fence is a result");
        let record = rig.record(session).unwrap();
        assert_eq!(
            again.record(),
            Some(&record),
            "its own live record never outranks it"
        );
        assert_eq!(record.state, SessionState::Failed);
        let failure = record.failure.unwrap();
        assert!(failure.contains("no space left on device"), "{failure}");
        assert!(!failure.contains(GATEWAY_KEY), "{failure}");
        assert_ne!(again.standing(), Standing::Owned);
        assert_eq!(rig.execs("launch").len(), 1, "nothing is launched again");
    }

    #[test]
    fn a_fence_that_ran_and_failed_on_a_restart_makes_a_factory_session_stuck_with_its_output() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut first, a(), 2);
        assert_eq!(first.standing(), Standing::Owned);
        exits(&rig, "fence", 1, "flock: no space left on device\n");
        let mut again = restarted(factory_plan(session, 1));

        rig.ticks(&mut again, a(), 4);

        assert_eq!(rig.execs("fence").len(), 2);
        let record = rig.record(session).unwrap();
        assert_eq!(
            again.record(),
            Some(&record),
            "its own live record never outranks it"
        );
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no space left on device"))
        );
        assert_eq!(rig.execs("launch").len(), 1, "no resume is spent");
    }

    #[test]
    fn a_fence_that_ran_and_failed_on_a_takeover_makes_the_factory_session_stuck_with_its_output() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut first, a(), 2);
        exits(&rig, "fence", 1, "flock: no space left on device\n");
        let mut taken = restarted(factory_plan(session, 2));

        rig.ticks(&mut taken, b(), 4);

        assert_eq!(rig.execs("fence").len(), 2, "the failed fence is a result");
        let record = rig.record(session).unwrap();
        assert_eq!((record.owner, record.generation), (b(), 2));
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no space left on device"))
        );
        assert_eq!(taken.standing(), Standing::Settling);
        assert!(
            taken
                .waiting()
                .is_some_and(|output| output.contains("no space left on device")),
            "{:?}",
            taken.waiting()
        );
        assert_eq!(rig.execs("launch").len(), 1, "no resume is spent");
    }

    #[test]
    fn a_fence_refused_or_lost_never_takes_the_result_path_and_a_refusal_is_tried_again_after_30_s()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            Reply::refused("UNAUTHORIZED", &format!("token {GATEWAY_KEY} expired")),
        );
        let mut owner = Owner::new(plan(session, 1));

        rig.tick(&mut owner, a());
        let waiting = owner.waiting().expect("the refusal is the reason it waits");
        assert!(waiting.contains("expired") && !waiting.contains(GATEWAY_KEY));
        rig.ticks(&mut owner, a(), 14);
        assert_eq!(rig.execs("fence").len(), 1, "no send within 30 s");
        assert!(rig.record(session).is_none());

        rig.vims.lose("foundry-relay-fence");
        rig.ticks(&mut owner, a(), 1);
        let fences = rig.execs("fence");
        assert_eq!(fences.len(), 2);
        let next = keys::session_key(
            session,
            &SessionStep::Fence {
                generation: 1,
                machine: a(),
            },
            2,
        );
        assert_eq!(fences[1].key(), Some(next.as_str()));
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.standing(), Standing::Owned);
        assert_eq!(rig.execs("fence").len(), 2, "a lost answer is found by key");
        assert_eq!(owner.waiting(), None, "cleared once the fence ran");
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Starting);
        assert_eq!(
            record.attempts.get(
                &SessionStep::Fence {
                    generation: 1,
                    machine: a(),
                }
                .to_string()
            ),
            Some(&2),
            "the record holds the attempt the fence ran under"
        );
        assert_eq!(rig.kept(session).launches, 1);
    }

    #[test]
    fn a_first_prompt_that_ran_and_failed_fails_the_session_with_its_output_and_is_not_sent_again()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        exits(&rig, "prompt", 1, "tmux: can't find session\n");

        rig.ticks(&mut owner, a(), 5);

        assert_eq!(rig.execs("prompt").len(), 1, "a failed prompt is a result");
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("can't find session"))
        );
    }

    #[test]
    fn a_first_prompt_not_ready_is_tried_again_on_the_next_tick() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        exits(&rig, "prompt", EXIT_NOT_READY, "not idle\n");

        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.execs("prompt").len(), 1);
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(rig.execs("prompt").len(), 2);
        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
        assert_ne!(rig.record(session).unwrap().state, SessionState::Failed);
    }

    #[test]
    fn a_capture_that_ran_and_failed_lets_the_end_go_on_once_with_no_screen() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 2);
        exits(&rig, "capture", 2, "tmux: bad argument\n");

        owner.end();
        rig.ticks(&mut owner, a(), 4);

        assert!(owner.ready_to_end());
        assert_eq!(
            rig.execs("capture").len(),
            1,
            "a failed capture is a result"
        );
        assert_eq!(rig.record(session).unwrap().steps.capture, 1);
        assert!(!owner.screen(&rig.ctx(a())).exists());
    }

    #[test]
    fn a_capture_refused_as_not_the_owner_is_overtaken_and_the_end_does_not_go_on() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 2);
        exits(&rig, "capture", scripts::EXIT_NOT_OWNER, "");

        owner.end();
        rig.ticks(&mut owner, a(), 4);

        assert_eq!(owner.standing(), Standing::Overtaken);
        assert!(!owner.ready_to_end());
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Overtaken);
    }

    #[test]
    fn a_refused_kill_waits_30_s_then_goes_under_its_next_key_and_clears_the_reason() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.vims.when(
            "exec",
            "foundry-relay-kill",
            Reply::refused("FORBIDDEN", "the member's limit is reached"),
        );

        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        assert!(
            owner
                .waiting()
                .is_some_and(|waiting| waiting.contains("the member's limit is reached"))
        );
        assert_eq!(rig.record(session).unwrap().power, Power::Running);
        rig.clock.advance(Duration::from_secs(29));
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(rig.execs("kill").len(), 1, "no send within 30 s");

        rig.clock.advance(Duration::from_secs(1));
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Done);

        let kills = rig.execs("kill");
        assert_eq!(kills.len(), 2);
        let next = keys::session_key(session, &SessionStep::Kill(1), 2);
        assert_eq!(kills[1].key(), Some(next.as_str()));
        assert_eq!(owner.waiting(), None);
    }

    #[test]
    fn an_exec_whose_operation_failed_waits_30_s_with_vims_s_reason_then_goes_under_its_next_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.vims.when(
            "exec",
            "foundry-relay-kill",
            Reply::ok(
                json!({
                    "id": "op_kill",
                    "status": "failed",
                    "error": {
                        "code": "HOST_COMMAND_TIMEOUT",
                        "message": format!("ran past its limit near {GATEWAY_KEY}"),
                    },
                })
                .to_string(),
            ),
        );

        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        let waiting = owner.waiting().expect("Vims's reason is what it waits on");
        assert!(waiting.contains("ran past its limit"), "{waiting}");
        assert!(!waiting.contains(GATEWAY_KEY), "{waiting}");
        rig.clock.advance(Duration::from_secs(29));
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(rig.execs("kill").len(), 1, "no send within 30 s");

        rig.clock.advance(Duration::from_secs(1));
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Done);

        let kills = rig.execs("kill");
        assert_eq!(kills.len(), 2);
        let next = keys::session_key(session, &SessionStep::Kill(1), 2);
        assert_eq!(kills[1].key(), Some(next.as_str()));
        assert_eq!(owner.waiting(), None);
    }

    #[test]
    fn a_factory_session_s_failed_first_prompt_is_stuck_once_and_neither_sent_nor_written_again() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 1);
        rig.append(session, START);
        exits(&rig, "prompt", 1, "tmux: can't find session\n");
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);
        let writes = rig.writes(a());

        rig.ticks(&mut owner, a(), 5);

        assert_eq!(rig.execs("prompt").len(), 1, "a failed prompt is a result");
        assert_eq!(rig.writes(a()), writes, "the record is not written again");
    }

    fn operation_list(rig: &Rig, session: SessionId, step: &SessionStep, code: i32) {
        rig.vims.when(
            "operation list",
            &keys::session_key(session, step, 1),
            Reply::ok(
                json!([{"id": format!("op_{step}"), "status": "succeeded", "exitCode": code}])
                    .to_string(),
            ),
        );
    }

    #[test]
    fn a_new_owner_settles_the_sends_the_old_one_made_and_looks_no_further_than_the_next() {
        let rig = Rig::new();
        let session = SessionId::random();
        operation_list(&rig, session, &SessionStep::Send(1), 0);
        operation_list(&rig, session, &SessionStep::Send(2), 0);
        let mut new = restarted(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 2);

        assert_eq!(new.standing(), Standing::Owned);
        assert_eq!(rig.record(session).unwrap().sent, Some(2));
        let looked = |step: SessionStep| {
            let key = keys::session_key(session, &step, 1);
            rig.vims
                .calls()
                .iter()
                .any(|call| call.command() == "operation list" && call.argv().contains(&key))
        };
        assert!(looked(SessionStep::Send(3)));
        assert!(!looked(SessionStep::Send(4)));
    }

    #[test]
    fn a_new_owner_launches_again_when_the_old_one_s_launch_was_refused_as_not_the_owner() {
        let rig = Rig::new();
        let session = SessionId::random();
        operation_list(
            &rig,
            session,
            &SessionStep::Launch(1),
            scripts::EXIT_NOT_OWNER,
        );
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 1);
        let second = keys::session_key(session, &SessionStep::Launch(2), 1);
        assert_eq!(launches[0].key(), Some(second.as_str()));
        assert_eq!(rig.kept(session).launches, 1);
        assert_eq!(rig.record(session).unwrap().steps.launch, 2);
    }

    #[test]
    fn a_launch_vims_never_took_is_sent_again_under_the_same_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims
            .when("exec", "foundry-relay-launch", Reply::timeout());
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 5);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        let key = keys::session_key(session, &SessionStep::Launch(1), 1);
        assert!(launches.iter().all(|call| call.key() == Some(key.as_str())));
        assert_eq!(rig.kept(session).launches, 1);
        assert_eq!(rig.record(session).unwrap().steps.launch, 1);
    }

    #[test]
    fn a_new_owner_that_cannot_read_the_session_s_record_waits_and_writes_nothing() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = working(&rig, session);
        old.retire();
        let offset = rig.record(session).unwrap().offset;
        assert!(offset > 0);
        let damaged = format!("{session}/1/{}", machine(9));
        let db = rusqlite::Connection::open(rig._dir.path().join("a.db")).unwrap();
        db.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES ('host_session', ?1, ?2, 1, '{not json')",
            rusqlite::params![damaged, machine(9).to_string()],
        )
        .unwrap();
        let fences = rig.execs("fence").len();
        let mut new = restarted(plan(session, 2));

        rig.ticks(&mut new, b(), 2);

        assert_eq!(new.standing(), Standing::Settling);
        assert_eq!(rig.execs("fence").len(), fences, "no fence before the read");
        assert_eq!(rig.writes(b()), 0, "nothing written from a guessed state");

        db.execute(
            "DELETE FROM factory_records WHERE kind = 'host_session' AND id = ?1",
            rusqlite::params![damaged],
        )
        .unwrap();
        rig.ticks(&mut new, b(), 2);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.records_by(b()).pop().unwrap();
        assert_eq!(record.offset, offset, "it carries on from the record");
    }

    #[test]
    fn a_new_owner_that_finds_the_first_prompt_failed_does_not_send_it_again() {
        let rig = Rig::new();
        let session = SessionId::random();
        let factory = |generation| Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, generation)
        };
        let mut old = Owner::new(factory(1));
        rig.ticks(&mut old, a(), 1);
        rig.append(session, START);
        exits(&rig, "prompt", 1, "tmux: can't find session\n");
        rig.ticks(&mut old, a(), 3);
        assert_eq!(rig.execs("prompt").len(), 1);

        let mut new = restarted(factory(2));
        rig.ticks(&mut new, b(), 4);

        assert_eq!(new.standing(), Standing::Owned);
        assert_eq!(rig.execs("prompt").len(), 1, "a failed prompt is a result");
    }

    #[test]
    fn a_restarted_owner_that_finds_its_fence_failed_does_not_fence_again() {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        exits(&rig, "fence", 1, "flock: no space left on device\n");
        let mut again = restarted(plan(session, 1));
        rig.ticks(&mut again, a(), 3);
        assert_eq!(rig.execs("fence").len(), 2);

        let mut third = restarted(plan(session, 1));
        rig.ticks(&mut third, a(), 3);

        assert_eq!(rig.execs("fence").len(), 2, "a failed fence is a result");
        assert_ne!(third.standing(), Standing::Owned);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
    }

    fn ended_with(
        rig: &Rig,
        session: SessionId,
        step: &SessionStep,
        attempt: u32,
        code: i32,
        logs: &str,
    ) {
        let id = format!("op_{step}_{attempt}");
        rig.vims.when(
            "operation list",
            &keys::session_key(session, step, attempt),
            Reply::ok(json!([{"id": id, "status": "succeeded", "exitCode": code}]).to_string()),
        );
        rig.vims
            .when("operation logs", &id, Reply::ok(logs.to_owned()));
    }

    #[test]
    fn a_new_owner_that_finds_the_first_prompt_failed_by_its_key_records_the_failure_the_old_one_never_synced()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = started(&rig, session, 1);
        old.retire();
        ended_with(
            &rig,
            session,
            &SessionStep::Prompt,
            1,
            1,
            &format!("tmux: can't find session near {GATEWAY_KEY}\n"),
        );
        let mut new = restarted(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 2)
        });

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.records_by(b()).pop().expect("the new owner wrote");
        assert_eq!(record.state, SessionState::Failed);
        let failure = record.failure.expect("the failure is recorded");
        assert!(failure.contains("tmux: can't find session"), "{failure}");
        assert!(!failure.contains(GATEWAY_KEY), "{failure}");
        assert!(
            rig.execs("prompt").is_empty(),
            "a failed prompt is a result"
        );
        let writes = rig.writes(b());
        rig.ticks(&mut new, b(), 3);
        assert_eq!(rig.writes(b()), writes, "the failure is written once");
    }

    #[test]
    fn a_new_owner_that_finds_the_launch_failed_by_its_key_makes_a_factory_session_stuck_with_its_output()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        ended_with(
            &rig,
            session,
            &SessionStep::Launch(1),
            1,
            1,
            "no such file: claude\n",
        );
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Stuck);
        assert_eq!(record.steps.launch, 1);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no such file: claude"))
        );
        assert!(
            rig.execs("launch").is_empty(),
            "a failed launch is a result"
        );
        assert_eq!(rig.kept(session).launches, 0);
    }

    #[test]
    fn a_restarted_owner_whose_failed_fence_was_never_written_fails_the_session_with_its_output() {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        ended_with(
            &rig,
            session,
            &fence,
            2,
            1,
            "flock: no space left on device\n",
        );
        let mut again = restarted(plan(session, 1));

        rig.ticks(&mut again, a(), 3);

        assert_eq!(rig.execs("fence").len(), 1, "a failed fence is a result");
        assert_ne!(again.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("flock: no space left on device"))
        );
    }

    #[test]
    fn a_new_owner_does_not_rewrite_a_failure_the_record_already_holds() {
        let rig = Rig::new();
        let session = SessionId::random();
        let factory = |generation| Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, generation)
        };
        let mut old = Owner::new(factory(1));
        rig.ticks(&mut old, a(), 1);
        rig.append(session, START);
        exits(&rig, "prompt", 1, "tmux: can't find session\n");
        rig.ticks(&mut old, a(), 3);
        old.retire();
        let logs = |rig: &Rig| {
            rig.vims
                .calls()
                .iter()
                .filter(|call| {
                    call.command() == "operation logs"
                        && call.argv().iter().any(|arg| arg == "op_prompt")
                })
                .count()
        };
        let read = logs(&rig);

        let mut new = restarted(factory(2));
        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        assert_eq!(
            logs(&rig),
            read,
            "the old owner's failure is not read again"
        );
        let record = rig.records_by(b()).pop().unwrap();
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("tmux: can't find session"))
        );
    }

    #[test]
    fn a_factory_session_whose_launch_failed_stays_stuck_through_reads_and_a_power_cycle() {
        let rig = Rig::new();
        let session = SessionId::random();
        exits(&rig, "launch", 1, "no such file: claude\n");
        let mut owner = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut owner, a(), 10);
        owner.set_power(Power::Unknown, &rig.ctx(a()));
        rig.tick(&mut owner, a());
        owner.set_power(Power::Running, &rig.ctx(a()));

        rig.ticks(&mut owner, a(), 10);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no such file: claude"))
        );
        assert_eq!(rig.execs("launch").len(), 1);
    }

    #[test]
    fn a_new_owner_of_a_factory_session_stuck_by_a_failed_launch_keeps_it_stuck_and_sends_nothing()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let factory = |generation| Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, generation)
        };
        exits(&rig, "launch", 1, "no such file: claude\n");
        let mut old = Owner::new(factory(1));
        rig.ticks(&mut old, a(), 2);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);
        old.retire();

        let mut new = Owner::new(factory(2));
        rig.ticks(&mut new, b(), 10);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no such file: claude")),
            "the launch's output is kept"
        );
        assert!(
            rig.execs("prompt").is_empty(),
            "no prompt to a session that never ran"
        );
        assert_eq!(rig.execs("launch").len(), 1, "a failed launch is a result");
    }

    #[test]
    fn a_new_owner_of_a_factory_session_stuck_by_a_failed_prompt_with_its_tmux_gone_keeps_it_stuck()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let factory = |generation| Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, generation)
        };
        let mut old = Owner::new(factory(1));
        rig.ticks(&mut old, a(), 1);
        rig.append(session, START);
        exits(&rig, "prompt", 1, "tmux: can't find session\n");
        rig.ticks(&mut old, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);
        old.retire();
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();

        let mut new = restarted(factory(2));
        rig.ticks(&mut new, b(), 10);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("tmux: can't find session"))
        );
    }

    fn made(rig: &Rig, session: SessionId) {
        let me = caller(session, 1, a());
        rig.vims
            .exec(WS, &scripts::fence_exec(&me), "test:fence")
            .unwrap();
        rig.vims
            .exec(
                WS,
                &scripts::launch_exec(&me, &launch(Kind::Manual)),
                "test:launch",
            )
            .unwrap();
    }

    #[test]
    fn a_launch_that_finds_its_session_already_made_is_a_launch_not_a_failure() {
        let rig = Rig::new();
        let session = SessionId::random();
        made(&rig, session);
        let before = rig.execs("launch").len();
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 4);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Idle, "{record:?}");
        assert_eq!(record.failure, None);
        assert_eq!(record.steps.launch, 1);
        assert_eq!(rig.execs("launch").len(), before + 1, "sent once");
        assert_eq!(rig.kept(session).launches, 1, "no second Claude Code");
    }

    #[test]
    fn a_new_owner_that_finds_the_launch_ended_with_its_session_already_made_does_not_fail_it() {
        let rig = Rig::new();
        let session = SessionId::random();
        made(&rig, session);
        ended_with(
            &rig,
            session,
            &SessionStep::Launch(1),
            1,
            EXIT_SESSION_EXISTS,
            "",
        );
        rig.append(session, START);
        let before = rig.execs("launch").len();
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 6);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Idle, "{record:?}");
        assert_eq!(record.failure, None);
        assert_eq!(record.steps.launch, 1);
        assert_eq!(rig.execs("launch").len(), before, "not launched again");
    }

    #[test]
    fn a_first_prompt_already_typed_is_a_prompt_not_a_failure() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        let typed = rig
            .vims
            .exec(
                WS,
                &scripts::prompt_exec(&caller(session, 1, a()), "fix the flaky test"),
                "test:prompt",
            )
            .unwrap();
        assert_eq!(
            rig.vims.operation(&typed.id).unwrap().exit_code,
            Some(0),
            "typed before the owner sends it"
        );
        let before = rig.execs("prompt").len();

        rig.ticks(&mut owner, a(), 4);

        let record = rig.record(session).unwrap();
        assert_ne!(record.state, SessionState::Failed, "{record:?}");
        assert_eq!(record.failure, None);
        assert_eq!(rig.execs("prompt").len(), before + 1, "sent once");
        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
    }

    #[test]
    fn a_new_owner_that_finds_the_first_prompt_already_typed_by_its_key_neither_fails_nor_sends_it()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut old, a(), 2);
        old.retire();
        ended_with(
            &rig,
            session,
            &SessionStep::Prompt,
            1,
            EXIT_SENT_ALREADY,
            "",
        );
        let mut new = restarted(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 2)
        });

        rig.ticks(&mut new, b(), 4);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.records_by(b()).pop().unwrap();
        assert_ne!(record.state, SessionState::Failed, "{record:?}");
        assert_eq!(record.failure, None);
        assert!(rig.execs("prompt").is_empty(), "not sent again");
    }

    #[test]
    fn a_factory_session_stuck_by_a_failed_prompt_stays_stuck_when_its_journal_moves_on() {
        let rig = Rig::new();
        let session = SessionId::random();
        let factory = |generation| Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, generation)
        };
        rig.vims.when(
            "exec",
            "foundry-relay-prompt",
            Reply::ok(json!({"id": "op_prompt", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.when(
            "operation logs",
            "op_prompt",
            Reply::ok("tmux: send-keys failed\n".to_owned()),
        );
        let mut old = Owner::new(factory(1));
        rig.ticks(&mut old, a(), 1);
        rig.append(session, START);
        rig.ticks(&mut old, a(), 3);
        let stuck = rig.record(session).unwrap();
        assert_eq!(stuck.state, SessionState::Stuck);
        let failure = stuck.failure.clone().expect("the prompt's failure");
        assert!(failure.contains("send-keys failed"), "{failure}");

        rig.append(session, PROMPT);
        rig.append(session, &stopped("done"));
        old.set_power(Power::Unknown, &rig.ctx(a()));
        rig.tick(&mut old, a());
        old.set_power(Power::Running, &rig.ctx(a()));
        rig.ticks(&mut old, a(), 5);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Stuck, "{record:?}");
        assert_eq!(record.failure.as_deref(), Some(failure.as_str()));
        assert_eq!(
            record.offset,
            rig.kept(session).journal.len() as u64,
            "the read moved on"
        );

        old.retire();
        rig.append(session, PROMPT);
        let mut new = restarted(factory(2));
        rig.ticks(&mut new, b(), 5);

        let record = rig.records_by(b()).pop().unwrap();
        assert_eq!(record.state, SessionState::Stuck, "{record:?}");
        assert_eq!(record.failure.as_deref(), Some(failure.as_str()));
    }

    #[test]
    fn a_launch_that_could_not_run_waits_30_s_and_goes_again_under_the_same_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::not_run("the connection was reset"),
        );
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.execs("launch").len(), 1);
        assert!(
            owner
                .waiting()
                .is_some_and(|waiting| waiting.contains("the connection was reset"))
        );
        rig.ticks(&mut owner, a(), 13);
        assert_eq!(rig.execs("launch").len(), 1, "no send within 30 s");

        rig.ticks(&mut owner, a(), 2);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        let key = keys::session_key(session, &SessionStep::Launch(1), 1);
        assert!(
            launches.iter().all(|call| call.key() == Some(key.as_str())),
            "Vims never had the key, so no attempt is skipped"
        );
        assert_eq!(rig.kept(session).launches, 1);
        assert_eq!(owner.waiting(), None);
    }

    #[test]
    fn a_wake_whose_start_could_not_run_waits_30_s_and_starts_again_under_the_same_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        asleep(&rig, &mut owner);
        let wake = keys::session_key(session, &SessionStep::Wake(1), 1);
        rig.vims
            .when("start", &wake, Reply::not_run("Vims cannot be reached"));

        rig.tick(&mut owner, a());
        assert_eq!(starts(&rig).len(), 1);
        rig.ticks(&mut owner, a(), 14);
        assert_eq!(starts(&rig).len(), 1, "no start within 30 s");
        rig.ticks(&mut owner, a(), 2);

        let starts = starts(&rig);
        assert_eq!(starts.len(), 2);
        assert!(starts.iter().all(|call| call.key() == Some(wake.as_str())));
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.wake, 1);
        assert_eq!(record.power, Power::Running);
    }

    fn running(id: &str) -> Reply {
        Reply::ok(json!({"id": id, "status": "running"}).to_string())
    }

    fn ended_ok(id: &str) -> Reply {
        Reply::ok(json!({"id": id, "status": "succeeded", "exitCode": 0}).to_string())
    }

    fn shows(rig: &Rig, id: &str) -> usize {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| {
                call.command() == "operation show" && call.argv().contains(&id.to_owned())
            })
            .count()
    }

    #[test]
    fn a_launch_vims_answers_as_running_is_asked_for_under_its_key_until_it_ends_and_is_sent_once()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims
            .when("exec", "foundry-relay-launch", running("op_launch"));
        rig.vims
            .when("operation show", "op_launch", running("op_launch"))
            .when("operation show", "op_launch", ended_ok("op_launch"));
        rig.vims
            .when("operation logs", "op_launch", Reply::ok(String::new()));
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 4);

        assert_eq!(owner.standing(), Standing::Owned);
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 1, "a running launch is not sent again");
        assert_eq!(
            launches[0].key(),
            Some(keys::session_key(session, &SessionStep::Launch(1), 1).as_str())
        );
        assert_eq!(shows(&rig, "op_launch"), 2);
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.launch, 1);
        assert!(record.failure.is_none(), "{record:?}");
    }

    #[test]
    fn a_read_vims_answers_as_running_is_asked_for_until_it_ends_and_its_lines_are_applied_with_no_second_read()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        let stop = json!({"hook_event_name": "Stop", "last_assistant_message": "done"}).to_string();
        rig.vims
            .when("exec", "foundry-relay-read", running("op_read"));
        rig.vims
            .when("operation show", "op_read", running("op_read"))
            .when("operation show", "op_read", ended_ok("op_read"));
        rig.vims.when(
            "operation logs",
            "op_read",
            Reply::ok(format!("pane 5\n{stop}\n")),
        );
        let reads = rig.execs("read").len();

        rig.ticks(&mut owner, a(), 3);

        assert_eq!(
            rig.execs("read").len(),
            reads + 1,
            "one read, asked for until it ended"
        );
        assert_eq!(shows(&rig, "op_read"), 2);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Idle);
    }

    #[test]
    fn a_read_s_journal_is_only_what_it_printed_on_stdout() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        let before = rig.record(session).unwrap().offset;
        let stop = json!({"hook_event_name": "Stop", "last_assistant_message": "done"}).to_string();
        rig.vims
            .when("exec", "foundry-relay-read", running("op_read"));
        rig.vims
            .when("operation show", "op_read", ended_ok("op_read"));
        rig.vims.when(
            "operation logs",
            "op_read",
            Reply::ok(crate::factory::vims::fake::real::streamed(
                "pane 9\n",
                &format!("pane 5\n{stop}\n"),
                0,
            )),
        );

        rig.ticks(&mut owner, a(), 3);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Idle);
        assert_eq!(record.offset, before + format!("{stop}\n").len() as u64);
    }
}

mod lifecycle {
    use super::*;

    fn prompted(session: SessionId) -> Plan {
        Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        }
    }

    #[test]
    fn a_session_that_ends_before_its_first_prompt_goes_is_not_sent_it() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(prompted(session));
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        rig.append(session, END);

        rig.ticks(&mut owner, a(), 5);

        assert_eq!(rig.record(session).unwrap().state, SessionState::Finished);
        assert!(
            rig.execs("prompt").is_empty(),
            "an ended session is sent nothing"
        );
    }

    #[test]
    fn an_owner_whose_fence_failed_asks_for_no_wake_when_its_workspace_sleeps() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(json!({"id": "op_fence", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok("flock: no space left on device\n".to_owned()),
        );
        let mut owner = Owner::new(prompted(session));
        rig.tick(&mut owner, a());
        assert!(owner.waiting().is_some(), "the fence failed");
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));

        rig.ticks(&mut owner, a(), 5);

        assert!(rig.asks().is_empty(), "{:?}", rig.asks());
        assert!(
            !rig.vims
                .calls()
                .iter()
                .any(|call| call.command() == "start"),
            "a failed fence owes nothing to wake for"
        );
        assert_eq!(rig.execs("fence").len(), 1);
    }

    fn found(
        rig: &Rig,
        session: SessionId,
        step: &SessionStep,
        attempt: u32,
        code: i32,
        logs: &str,
    ) {
        let id = format!("op_found_{attempt}");
        rig.vims.when(
            "operation list",
            &keys::session_key(session, step, attempt),
            Reply::ok(json!([{"id": id, "status": "succeeded", "exitCode": code}]).to_string()),
        );
        rig.vims
            .when("operation logs", &id, Reply::ok(logs.to_owned()));
    }

    #[test]
    fn a_restarted_owner_on_a_sleeping_workspace_writes_the_failure_its_own_fence_left_unwritten_with_no_wake()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = started(&rig, session, 1);
        first.retire();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        found(
            &rig,
            session,
            &fence,
            2,
            1,
            "flock: no space left on device\n",
        );
        rig.vims.sleep(WS);
        let mut again = Owner::new(Plan {
            launch: None,
            power: Power::Asleep,
            ..plan(session, 1)
        });

        rig.ticks(&mut again, a(), 4);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no space left on device"))
        );
        assert_eq!(rig.execs("fence").len(), 1, "a failed fence is a result");
        assert_ne!(again.standing(), Standing::Owned);
        assert!(rig.asks().is_empty(), "{:?}", rig.asks());
        assert!(starts(&rig).is_empty(), "no workspace is woken to write it");
    }

    #[test]
    fn a_restarted_owner_on_a_paused_workspace_writes_the_failure_its_own_fence_left_unwritten_with_no_wake()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut first, a(), 2);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Idle);
        first.retire();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        found(
            &rig,
            session,
            &fence,
            2,
            1,
            "flock: no space left on device\n",
        );
        let mut again = Owner::new(Plan {
            launch: None,
            power: Power::Paused,
            ..prompted(session)
        });

        rig.ticks(&mut again, a(), 4);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no space left on device"))
        );
        assert!(
            rig.execs("prompt").is_empty(),
            "a failed session is sent nothing"
        );
        assert!(rig.asks().is_empty(), "{:?}", rig.asks());
        assert!(starts(&rig).is_empty(), "no workspace is woken to write it");
    }

    fn starts(rig: &Rig) -> Vec<Call> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "start")
            .collect()
    }

    #[test]
    fn a_restarted_owner_whose_fence_failure_cannot_be_read_never_wakes_a_sleeping_workspace_for_it()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = started(&rig, session, 1);
        first.retire();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &fence, 2),
            Reply::ok(json!([{"id": "op_lost", "status": "succeeded", "exitCode": 1}]).to_string()),
        );
        for _ in 0..10 {
            rig.vims.when(
                "operation logs",
                "op_lost",
                Reply::refused(PRECONDITION_FAILED, "the output is gone"),
            );
        }
        rig.vims.sleep(WS);
        let mut again = Owner::new(Plan {
            launch: None,
            power: Power::Asleep,
            ..prompted(session)
        });

        rig.ticks(&mut again, a(), 2);
        assert!(again.record().is_none(), "{:?}", again.record());
        rig.ticks(&mut again, a(), 4);

        let record = again.record().expect("settled without its output");
        assert_eq!(record.state, SessionState::Failed);
        assert_eq!(
            record.failure.as_deref(),
            Some("the output of the fence:1 step could not be read in 3 passes")
        );
        assert!(rig.asks().is_empty(), "{:?}", rig.asks());
        assert!(
            starts(&rig).is_empty(),
            "nothing it can do needs the workspace"
        );
        assert_eq!(rig.execs("fence").len(), 1, "a failed fence is a result");
        assert!(rig.execs("prompt").is_empty());
    }

    #[test]
    fn a_session_whose_launch_failed_does_not_wake_its_workspace_when_it_sleeps() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(json!({"id": "op_launch", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.when(
            "operation logs",
            "op_launch",
            Reply::ok("no such file: claude\n".to_owned()),
        );
        let mut owner = Owner::new(prompted(session));
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));

        rig.ticks(&mut owner, a(), 5);

        assert!(rig.asks().is_empty(), "{:?}", rig.asks());
        assert!(starts(&rig).is_empty(), "a failed session is not woken");
        assert_eq!(rig.execs("launch").len(), 1);
    }

    #[test]
    fn a_new_owner_that_finds_a_launch_failed_by_key_wakes_its_sleeping_workspace_once_to_write_it()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        found(
            &rig,
            session,
            &SessionStep::Launch(1),
            1,
            1,
            "no such file: claude\n",
        );
        rig.vims.sleep(WS);
        let mut new = Owner::new(Plan {
            power: Power::Asleep,
            ..factory_plan(session, 2)
        });

        rig.ticks(&mut new, b(), 4);
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no such file: claude"))
        );
        rig.vims.sleep(WS);
        new.set_power(Power::Asleep, &rig.ctx(b()));
        rig.ticks(&mut new, b(), 5);

        assert_eq!(starts(&rig).len(), 1, "woken once, to write the failure");
        assert!(
            rig.execs("launch").is_empty(),
            "a failed launch is a result"
        );
    }

    #[test]
    fn a_factory_session_whose_first_prompt_failed_stays_stuck_when_its_tmux_goes_through_a_power_cycle()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("build #791".into()),
            ..factory_plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 1);
        rig.append(session, START);
        rig.vims.when(
            "exec",
            "foundry-relay-prompt",
            Reply::ok(json!({"id": "op_prompt", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.when(
            "operation logs",
            "op_prompt",
            Reply::ok("tmux: can't find session\n".to_owned()),
        );
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();
        owner.set_power(Power::Unknown, &rig.ctx(a()));
        rig.tick(&mut owner, a());
        owner.set_power(Power::Running, &rig.ctx(a()));

        rig.ticks(&mut owner, a(), 10);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("can't find session"))
        );
        assert_eq!(rig.execs("prompt").len(), 1);
    }

    fn rewrite(rig: &Rig, record: HostSession) {
        let mut store = rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: record.owner,
                    version,
                    body: FactoryBody::HostSession(record),
                },
                a(),
            )
            .unwrap();
    }

    #[test]
    fn a_new_owner_of_a_failed_session_sends_no_first_prompt() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = started(&rig, session, 1);
        old.retire();
        rewrite(
            &rig,
            HostSession {
                state: SessionState::Failed,
                ..rig.record(session).unwrap()
            },
        );
        let mut new = Owner::new(Plan {
            launch: None,
            generation: 2,
            ..prompted(session)
        });

        rig.ticks(&mut new, b(), 5);

        assert_eq!(new.standing(), Standing::Owned);
        assert!(
            rig.execs("prompt").is_empty(),
            "a failed session is sent nothing"
        );
    }

    #[test]
    fn a_launch_only_plan_is_kept_on_disk_before_its_owner_settles() {
        let rig = Rig::new();
        let session = SessionId::random();
        for _ in 0..4 {
            rig.vims
                .on("operation list", Reply::not_run("Vims cannot be reached"));
        }
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.standing(), Standing::Settling);
        let (launch, prompt) = kept(&rig.disk.join(a().to_string()), session, 1);
        assert_eq!(launch, Some(super::launch(Kind::Manual)));
        assert_eq!(prompt, None);
    }

    #[test]
    fn a_new_owner_of_an_idle_session_that_owes_its_first_prompt_wakes_its_sleeping_workspace_to_type_it()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut old, a(), 2);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Idle);
        old.retire();
        rig.vims.sleep(WS);
        let mut new = Owner::new(Plan {
            launch: None,
            generation: 2,
            power: Power::Asleep,
            ..prompted(session)
        });

        rig.ticks(&mut new, b(), 4);

        assert_eq!(rig.asks().len(), 1, "{:?}", rig.asks());
        assert_eq!(rig.asks()[0].kind, AskKind::Wake);
        assert_eq!(rig.execs("prompt").len(), 1);
    }

    #[test]
    fn a_first_prompt_still_unconfirmed_when_its_session_finishes_is_marked_unconfirmed() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(prompted(session));
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
        rig.append(session, END);
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Finished);

        rig.clock
            .advance(crate::factory::vims::relay::schedule::FIRST_PROMPT_READS);
        rig.ticks(&mut owner, a(), 2);

        let record = rig.record(session).unwrap();
        assert!(record.prompt_unconfirmed, "{record:?}");
        assert_eq!(rig.execs("prompt").len(), 1);
    }

    #[test]
    fn a_new_owner_whose_fence_failed_writes_the_fence_output_not_an_older_launch_failure() {
        let rig = Rig::new();
        let session = SessionId::random();
        found(
            &rig,
            session,
            &SessionStep::Launch(1),
            1,
            1,
            "no such file: claude\n",
        );
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(json!({"id": "op_fence", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.when(
            "operation logs",
            "op_fence",
            Reply::ok("flock: no space left on device\n".to_owned()),
        );
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 4);

        assert_eq!(new.standing(), Standing::Settling);
        let records = rig.records_by(b());
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].state, SessionState::Stuck);
        let failure = records[0].failure.clone().unwrap();
        assert!(failure.contains("no space left on device"), "{failure}");
        assert!(!failure.contains("no such file"), "{failure}");
        assert_eq!(rig.execs("fence").len(), 1);
    }

    #[test]
    fn a_new_owner_of_a_session_that_has_had_a_prompt_never_marks_its_first_prompt_unconfirmed() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = working(&rig, session);
        old.retire();
        for _ in 0..60 {
            rig.vims.when(
                "exec",
                "foundry-relay-read",
                Reply::not_run("Vims cannot be reached"),
            );
        }
        let mut new = Owner::new(Plan {
            launch: None,
            generation: 2,
            ..plan(session, 1)
        });
        rig.ticks(&mut new, b(), 2);
        assert_eq!(new.standing(), Standing::Owned);

        rig.clock
            .advance(crate::factory::vims::relay::schedule::FIRST_PROMPT_READS);
        rig.ticks(&mut new, b(), 3);

        let record = rig.record(session).unwrap();
        assert!(!record.prompt_unconfirmed, "{record:?}");
        assert_eq!(record.prompts, 1);
    }

    #[test]
    fn a_new_owner_keeps_a_session_stuck_by_an_older_fence_s_failure_stuck_when_its_tmux_is_gone() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut first, a(), 2);
        first.retire();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        found(
            &rig,
            session,
            &fence,
            2,
            1,
            "flock: no space left on device\n",
        );
        let mut again = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 1)
        });
        rig.ticks(&mut again, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();

        let mut new = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 2)
        });
        rig.ticks(&mut new, b(), 10);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no space left on device"))
        );
    }

    #[test]
    fn a_first_prompt_waiting_on_a_session_whose_tmux_is_gone_is_tried_no_more() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(prompted(session));
        rig.ticks(&mut owner, a(), 4);
        for _ in 0..40 {
            rig.vims.when(
                "exec",
                "foundry-relay-prompt",
                Reply::ok(
                    json!({"id": "op_prompt", "status": "succeeded", "exitCode": EXIT_NOT_READY})
                        .to_string(),
                ),
            );
            rig.vims.when(
                "operation logs",
                "op_prompt",
                Reply::ok("not idle\n".to_owned()),
            );
        }
        rig.append(session, START);
        rig.append(session, PROMPT);
        rig.ticks(&mut owner, a(), 4);
        assert!(!rig.execs("prompt").is_empty());
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();
        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
        let tried = rig.execs("prompt").len();

        rig.ticks(&mut owner, a(), 5);

        assert_eq!(
            rig.execs("prompt").len(),
            tried,
            "a failed session is sent nothing"
        );
    }

    #[test]
    fn a_new_owner_of_a_finished_session_sends_no_first_prompt() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = started(&rig, session, 1);
        rig.append(session, START);
        rig.append(session, END);
        rig.ticks(&mut old, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Finished);
        old.retire();
        let mut new = Owner::new(Plan {
            launch: None,
            generation: 2,
            ..prompted(session)
        });

        rig.ticks(&mut new, b(), 5);

        assert_eq!(new.standing(), Standing::Owned);
        assert!(
            rig.execs("prompt").is_empty(),
            "a finished session is sent nothing"
        );
    }

    #[test]
    fn a_new_owner_of_a_session_whose_record_holds_a_fence_s_failure_sends_no_first_prompt() {
        let rig = Rig::new();
        let session = SessionId::random();
        let factory = |generation| Plan {
            launch: None,
            prompt: Some("build #791".into()),
            ..factory_plan(session, generation)
        };
        let mut first = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut first, a(), 2);
        first.retire();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        found(
            &rig,
            session,
            &fence,
            2,
            1,
            "flock: no space left on device\n",
        );
        let mut again = Owner::new(factory(1));
        rig.ticks(&mut again, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Stuck);

        let mut new = Owner::new(factory(2));
        rig.ticks(&mut new, b(), 5);

        assert_eq!(new.standing(), Standing::Owned);
        assert!(
            rig.execs("prompt").is_empty(),
            "a failed session is sent nothing"
        );
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.state, SessionState::Stuck);
        assert!(
            record
                .failure
                .is_some_and(|failure| failure.contains("no space left on device"))
        );
    }

    #[test]
    fn an_owner_whose_launch_failed_keeps_no_plan_on_disk() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(json!({"id": "op_launch", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.when(
            "operation logs",
            "op_launch",
            Reply::ok("no such file: claude\n".to_owned()),
        );
        let mut owner = Owner::new(prompted(session));
        rig.tick(&mut owner, a());
        let dir = rig.disk.join(a().to_string());
        assert!(kept(&dir, session, 1).1.is_some(), "kept before the launch");

        rig.ticks(&mut owner, a(), 3);

        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
        assert_eq!(
            kept(&dir, session, 1),
            (None, None),
            "nothing is owed once it failed"
        );
    }
}

mod factory_sends;

mod first_fence {
    use super::*;

    const FULL: &str = "flock: no space left on device";

    fn fence_exits(rig: &Rig, code: i32) {
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(
                json!({"id": "op_first_fence", "status": "succeeded", "exitCode": code})
                    .to_string(),
            ),
        );
        rig.vims.when(
            "operation logs",
            "op_first_fence",
            Reply::ok(format!("{FULL} {GATEWAY_KEY}\n")),
        );
    }

    fn fence_found(rig: &Rig, session: SessionId, machine: MachineId, code: i32) {
        fence_found_at(rig, session, 1, machine, code);
    }

    fn fence_found_at(
        rig: &Rig,
        session: SessionId,
        generation: u64,
        machine: MachineId,
        code: i32,
    ) {
        let fence = SessionStep::Fence {
            generation,
            machine,
        };
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &fence, 1),
            Reply::ok(
                json!([{"id": "op_found_fence", "status": "succeeded", "exitCode": code}])
                    .to_string(),
            ),
        );
        rig.vims.when(
            "operation logs",
            "op_found_fence",
            Reply::ok(format!("{FULL} {GATEWAY_KEY}\n")),
        );
    }

    fn restarted(plan: Plan) -> Owner {
        Owner::new(Plan {
            launch: None,
            ..plan
        })
    }

    fn written_by(rig: &Rig, machine: MachineId) -> Vec<HostSession> {
        rig.store
            .lock()
            .unwrap()
            .factory_since(machine, 0, usize::MAX)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record.body {
                FactoryBody::HostSession(session) => Some(session),
                _ => None,
            })
            .collect()
    }

    fn failure_of(record: &HostSession) -> String {
        let failure = record
            .failure
            .clone()
            .expect("the fence's output is the failure");
        assert!(failure.contains(FULL), "{failure}");
        assert!(!failure.contains(GATEWAY_KEY), "{failure}");
        failure
    }

    #[test]
    fn a_manual_session_whose_first_fence_fails_ends_failed_with_its_output_and_is_not_owned_elsewhere()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 4);

        let record = rig.record(session).expect("the failure is written");
        assert_eq!(record.owner, a());
        assert_eq!(record.generation, 1);
        assert_eq!(record.state, SessionState::Failed);
        failure_of(&record);
        assert_ne!(owner.standing(), Standing::Elsewhere);
        assert_eq!(rig.execs("fence").len(), 1, "the failed fence is a result");
        assert!(rig.execs("launch").is_empty(), "nothing is launched");
    }

    #[test]
    fn a_factory_run_whose_first_fence_fails_is_stuck_with_its_output_and_spends_no_resume() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let mut owner = Owner::new(factory_plan(session, 1));

        rig.ticks(&mut owner, a(), 4);

        let record = rig.record(session).expect("the reason is written");
        assert_eq!(record.owner, a());
        assert_eq!(record.state, SessionState::Stuck);
        failure_of(&record);
        assert_ne!(owner.standing(), Standing::Elsewhere);
        assert_eq!(rig.execs("fence").len(), 1);
        assert!(rig.execs("launch").is_empty(), "no resume is spent");
    }

    #[test]
    fn a_restarted_manual_owner_finds_its_failed_first_fence_by_key_and_writes_the_failure() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_found(&rig, session, a(), 1);
        let mut owner = restarted(plan(session, 1));

        rig.ticks(&mut owner, a(), 4);

        let record = rig.record(session).expect("the failure is written");
        assert_eq!(record.owner, a());
        assert_eq!(record.state, SessionState::Failed);
        failure_of(&record);
        assert_ne!(owner.standing(), Standing::Elsewhere);
        assert!(rig.execs("fence").is_empty(), "the fence is not sent again");
        assert!(rig.execs("launch").is_empty());
    }

    #[test]
    fn a_restarted_factory_owner_finds_its_failed_first_fence_by_key_and_is_stuck() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_found(&rig, session, a(), 1);
        let mut owner = restarted(factory_plan(session, 1));

        rig.ticks(&mut owner, a(), 4);

        let record = rig.record(session).expect("the reason is written");
        assert_eq!(record.state, SessionState::Stuck);
        failure_of(&record);
        assert!(rig.execs("fence").is_empty(), "the fence is not sent again");
        assert!(rig.execs("launch").is_empty(), "no resume is spent");
    }

    #[test]
    fn a_restarted_owner_whose_failed_fence_s_output_cannot_be_read_writes_nothing_until_it_can() {
        let rig = Rig::new();
        let session = SessionId::random();
        for _ in 0..2 {
            rig.vims.when(
                "operation logs",
                "op_found_fence",
                Reply::refused("not_found", "the operation has expired"),
            );
        }
        fence_found(&rig, session, a(), 1);
        let mut owner = restarted(plan(session, 1));

        rig.ticks(&mut owner, a(), 2);

        assert_eq!(
            rig.record(session),
            None,
            "nothing is written without the output"
        );
        assert_eq!(rig.writes(a()), 0);
        assert_ne!(owner.standing(), Standing::Elsewhere);

        rig.ticks(&mut owner, a(), 3);

        let record = rig
            .record(session)
            .expect("the failure is written once it is read");
        assert_eq!(record.owner, a());
        assert_eq!(record.state, SessionState::Failed);
        failure_of(&record);
        assert_eq!(rig.writes(a()), 1, "written once");
        assert!(rig.execs("fence").is_empty(), "the fence is not sent again");
        assert!(rig.execs("launch").is_empty());
    }

    #[test]
    fn a_restarted_owner_whose_first_fence_failure_is_written_writes_it_no_more() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let mut first = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut first, a(), 3);
        let written = rig.record(session).unwrap();
        assert_eq!(written.state, SessionState::Stuck);
        let writes = rig.writes(a());
        first.retire();
        let mut again = restarted(factory_plan(session, 1));

        rig.ticks(&mut again, a(), 4);

        assert_eq!(rig.writes(a()), writes, "written once");
        assert_eq!(rig.record(session).unwrap(), written);
        assert_eq!(again.record(), Some(&written));
        assert_eq!(rig.execs("fence").len(), 1, "the fence is not sent again");
    }

    #[test]
    fn a_fence_that_exits_3_on_a_session_another_machine_owns_leaves_its_record_untouched() {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let held = rig.record(session).unwrap();
        let mut second = Owner::new(plan(session, 1));

        rig.ticks(&mut second, b(), 4);
        let mut again = restarted(plan(session, 1));
        rig.ticks(&mut again, b(), 4);

        assert_eq!(second.standing(), Standing::Elsewhere);
        assert_eq!(again.standing(), Standing::Elsewhere);
        assert!(rig.records_by(b()).is_empty(), "{:?}", rig.records_by(b()));
        assert_eq!(rig.writes(b()), 0, "b writes nothing");
        assert_eq!(rig.record(session).unwrap(), held);
    }

    #[test]
    fn a_split_fleet_fence_that_fails_beside_another_machine_s_live_record_of_its_generation_writes_its_failure_and_the_live_record_outranks_it()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let held = rig.record(session).unwrap();
        fence_exits(&rig, 1);
        let mut second = Owner::new(plan(session, 1));

        rig.ticks(&mut second, b(), 4);

        assert_ne!(second.standing(), Standing::Elsewhere, "only exit 3 is");
        assert!(second.record().is_none(), "{:?}", second.record());
        let written = written_by(&rig, b());
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].generation, 1);
        assert_eq!(written[0].state, SessionState::Failed);
        failure_of(&written[0]);
        assert_eq!(rig.record(session).unwrap(), held, "the live record wins");
    }

    #[test]
    fn a_split_fleet_failure_is_settled_from_the_live_record_of_its_generation() {
        let rig = Rig::new();
        let session = SessionId::random();
        let _held = working(&rig, session);
        let live = rig.record(session).unwrap();
        assert!(live.offset > 0);
        fence_exits(&rig, 1);
        let mut second = Owner::new(plan(session, 1));

        rig.ticks(&mut second, b(), 4);

        let written = written_by(&rig, b());
        assert_eq!(written.len(), 1, "{written:?}");
        failure_of(&written[0]);
        assert_eq!(
            (written[0].offset, written[0].prompts),
            (live.offset, live.prompts)
        );
        assert_eq!(rig.record(session).unwrap(), live, "the live record wins");
    }

    #[test]
    fn a_restarted_split_fleet_owner_whose_failed_fence_is_found_by_key_writes_its_failure_beside_another_machine_s_live_record()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let held = rig.record(session).unwrap();
        fence_found(&rig, session, b(), 1);
        let mut second = restarted(plan(session, 1));

        rig.ticks(&mut second, b(), 4);

        assert_ne!(second.standing(), Standing::Elsewhere, "only exit 3 is");
        assert!(second.record().is_none(), "{:?}", second.record());
        let written = written_by(&rig, b());
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].generation, 1);
        assert_eq!(written[0].state, SessionState::Failed);
        failure_of(&written[0]);
        assert_eq!(rig.record(session).unwrap(), held, "the live record wins");
        assert_eq!(rig.execs("fence").len(), 1, "only the first owner's fence");
    }

    #[test]
    fn a_restarted_split_fleet_owner_whose_failure_is_written_beside_another_machine_s_live_record_writes_it_no_more()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let held = rig.record(session).unwrap();
        fence_exits(&rig, 1);
        let mut second = Owner::new(plan(session, 1));
        rig.ticks(&mut second, b(), 4);
        let written = written_by(&rig, b());
        assert_eq!(written.len(), 1, "{written:?}");
        let writes = rig.writes(b());
        let logs = |rig: &Rig| {
            rig.vims
                .calls()
                .into_iter()
                .filter(|call| call.command() == "operation logs")
                .count()
        };
        let fetched = logs(&rig);
        second.retire();
        let mut again = restarted(plan(session, 1));

        rig.ticks(&mut again, b(), 4);

        assert_eq!(rig.writes(b()), writes, "written once");
        assert_eq!(written_by(&rig, b()), written);
        assert_eq!(
            logs(&rig),
            fetched,
            "the written failure's output is not read again"
        );
        assert!(again.record().is_none(), "{:?}", again.record());
        assert_eq!(rig.record(session).unwrap(), held, "the live record wins");
        assert_eq!(rig.execs("fence").len(), 2, "the fence is not sent again");
    }

    #[test]
    fn a_restarted_split_fleet_owner_whose_failure_is_written_beside_another_machine_s_finished_record_writes_it_no_more()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        fence_exits(&rig, 1);
        let mut second = Owner::new(plan(session, 1));
        rig.ticks(&mut second, b(), 4);
        let written = written_by(&rig, b());
        assert_eq!(written.len(), 1, "{written:?}");
        second.retire();
        let finished = HostSession {
            state: SessionState::Finished,
            ..rig.record(session).unwrap()
        };
        assert_eq!((finished.owner, finished.failure.as_ref()), (a(), None));
        {
            let mut store = rig.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            let record = FactoryRecord {
                owner: a(),
                version,
                body: FactoryBody::HostSession(finished.clone()),
            };
            assert_eq!(
                store.apply_factory(&record, a()).unwrap(),
                crate::store::Applied::Stored
            );
        }
        let writes = rig.writes(b());
        let logs = |rig: &Rig| {
            rig.vims
                .calls()
                .into_iter()
                .filter(|call| call.command() == "operation logs")
                .count()
        };
        let fetched = logs(&rig);
        let mut again = restarted(plan(session, 1));

        rig.ticks(&mut again, b(), 4);

        assert_eq!(rig.writes(b()), writes, "written once");
        assert_eq!(written_by(&rig, b()), written);
        assert_eq!(
            logs(&rig),
            fetched,
            "the written failure's output is not read again"
        );
        assert_eq!(rig.record(session).unwrap(), finished);
    }

    #[test]
    fn a_takeover_by_a_machine_whose_failure_is_written_beside_the_live_record_below_settles_from_the_live_record()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let _held = working(&rig, session);
        let below = rig.record(session).unwrap();
        assert!(below.offset > 0);
        fence_exits(&rig, 1);
        let mut failed = Owner::new(plan(session, 1));
        rig.ticks(&mut failed, b(), 4);
        assert_eq!(written_by(&rig, b()).len(), 1, "b's failure is written");
        assert_eq!(rig.record(session).unwrap(), below, "the live record wins");
        failed.retire();
        let mut takeover = Owner::new(plan(session, 2));

        rig.ticks(&mut takeover, b(), 3);

        assert_eq!(takeover.standing(), Standing::Owned);
        let record = rig.record(session).expect("b's record is written");
        assert_eq!((record.owner, record.generation), (b(), 2));
        assert_eq!(record.failure, None, "{record:?}");
        assert_ne!(record.state, SessionState::Failed);
        assert_eq!(
            record.offset, below.offset,
            "settled from the live record below"
        );
        assert_eq!(record.prompts, below.prompts);
        assert_eq!(record.state, below.state);
        assert_eq!(takeover.record(), Some(&record));
    }

    #[test]
    fn an_owner_that_cannot_read_the_record_when_its_first_fence_fails_still_writes_its_failure() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims
            .when(
                "exec",
                "foundry-relay-fence",
                Reply::ok(json!({"id": "op_first_fence", "status": "running"}).to_string()),
            )
            .when(
                "operation show",
                "op_first_fence",
                Reply::ok(
                    json!({"id": "op_first_fence", "status": "succeeded", "exitCode": 1})
                        .to_string(),
                ),
            )
            .when(
                "operation logs",
                "op_first_fence",
                Reply::ok(format!("{FULL} {GATEWAY_KEY}\n")),
            );
        let mut owner = Owner::new(factory_plan(session, 1));
        rig.tick(&mut owner, a());
        assert!(rig.record(session).is_none(), "the fence is still running");
        let damaged = format!("{session}/1/{}", machine(9));
        let db = rusqlite::Connection::open(rig._dir.path().join("a.db")).unwrap();
        db.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES ('host_session', ?1, ?2, 1, '{not json')",
            rusqlite::params![damaged, machine(9).to_string()],
        )
        .unwrap();

        rig.ticks(&mut owner, a(), 3);

        assert_ne!(owner.standing(), Standing::Elsewhere);
        let written = written_by(&rig, a());
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].state, SessionState::Stuck);
        failure_of(&written[0]);
        assert_eq!(owner.record(), Some(&written[0]));
        assert_eq!(rig.execs("fence").len(), 1, "the fence is not sent again");
        assert!(rig.execs("launch").is_empty());
    }

    fn store_of(rig: &Rig, name: &str) -> Arc<Mutex<Store>> {
        Arc::new(Mutex::new(Store::open(rig._dir.path().join(name)).unwrap()))
    }

    fn ticks_on(rig: &Rig, owner: &mut Owner, me: MachineId, store: &Arc<Mutex<Store>>, n: usize) {
        for _ in 0..n {
            rig.clock.advance(READ_EVERY);
            owner.tick(&rig.ctx_on(me, store.clone()));
        }
    }

    fn sessions_in(store: &Arc<Mutex<Store>>) -> Vec<HostSession> {
        store.lock().unwrap().host_sessions().unwrap()
    }

    fn arrive(store: &Arc<Mutex<Store>>, record: HostSession) {
        let owner = record.owner;
        let applied = store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner,
                    version: 1,
                    body: FactoryBody::HostSession(record),
                },
                owner,
            )
            .unwrap();
        assert_eq!(applied, crate::store::Applied::Stored);
    }

    #[test]
    fn a_first_fence_failure_is_written_on_the_tick_its_fence_ends() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let mut owner = Owner::new(plan(session, 1));

        rig.tick(&mut owner, a());

        let record = rig.record(session).expect("written on the same tick");
        assert_eq!(record.state, SessionState::Failed);
        failure_of(&record);
    }

    #[test]
    fn a_fence_that_exits_3_writes_nothing_where_the_other_machine_s_record_has_not_arrived() {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let blank = store_of(&rig, "b.db");
        let mut second = Owner::new(plan(session, 1));

        ticks_on(&rig, &mut second, b(), &blank, 4);
        let mut again = restarted(plan(session, 1));
        ticks_on(&rig, &mut again, b(), &blank, 4);

        assert_eq!(second.standing(), Standing::Elsewhere);
        assert_eq!(again.standing(), Standing::Elsewhere);
        assert!(sessions_in(&blank).is_empty(), "{:?}", sessions_in(&blank));
    }

    fn ended_by_a(rig: &Rig, session: SessionId) -> HostSession {
        let mut old = started(rig, session, 1);
        old.retire();
        let ended = HostSession {
            state: SessionState::Failed,
            failure: Some("the old reason".into()),
            ..rig.record(session).unwrap()
        };
        let mut store = rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: a(),
                    version,
                    body: FactoryBody::HostSession(ended.clone()),
                },
                a(),
            )
            .unwrap();
        ended
    }

    fn a_restarted_owner_of_a_new_generation_writes_its_found_fence_failure_over_an_ended_one(
        machine: MachineId,
    ) {
        let rig = Rig::new();
        let session = SessionId::random();
        ended_by_a(&rig, session);
        fence_found_at(&rig, session, 2, machine, 1);
        let mut owner = restarted(plan(session, 2));

        rig.ticks(&mut owner, machine, 4);

        let record = rig.record(session).expect("the new failure is written");
        assert_eq!((record.owner, record.generation), (machine, 2));
        assert_eq!(record.state, SessionState::Failed);
        let failure = failure_of(&record);
        assert!(!failure.contains("the old reason"), "{failure}");
        assert_eq!(rig.execs("fence").len(), 1, "only the first owner's fence");
    }

    #[test]
    fn a_restarted_owner_taking_over_an_ended_session_writes_its_found_fence_failure() {
        a_restarted_owner_of_a_new_generation_writes_its_found_fence_failure_over_an_ended_one(b());
    }

    #[test]
    fn a_restarted_owner_of_its_own_ended_session_s_next_generation_writes_its_found_fence_failure()
    {
        a_restarted_owner_of_a_new_generation_writes_its_found_fence_failure_over_an_ended_one(a());
    }

    #[test]
    fn a_fence_failure_the_store_refused_is_written_once_it_takes_it_and_another_machine_s_live_record_of_its_generation_still_outranks_it()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        let held = rig.record(session).unwrap();
        fence_exits(&rig, 1);
        let blank = store_of(&rig, "b.db");
        let refuse = rusqlite::Connection::open(rig._dir.path().join("b.db")).unwrap();
        refuse
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON factory_records
                 WHEN NEW.kind = 'host_session'
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
            .unwrap();
        let mut second = Owner::new(plan(session, 1));
        ticks_on(&rig, &mut second, b(), &blank, 1);
        assert!(
            sessions_in(&blank).is_empty(),
            "the store refused the failure"
        );
        refuse.execute_batch("DROP TRIGGER refuse").unwrap();
        arrive(&blank, held.clone());

        ticks_on(&rig, &mut second, b(), &blank, 3);

        assert_ne!(second.standing(), Standing::Elsewhere, "only exit 3 is");
        assert!(second.record().is_none(), "{:?}", second.record());
        assert_eq!(sessions_in(&blank), vec![held]);
        let by_b: i64 = refuse
            .query_row(
                "SELECT count(*) FROM factory_records WHERE kind = 'host_session' AND owner = ?1",
                rusqlite::params![b().to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(by_b, 1, "b's failure lands beside a's live record");
    }

    #[test]
    fn a_first_fence_failure_the_store_refused_is_written_once_the_store_takes_it() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let mut owner = Owner::new(plan(session, 1));
        rig.store.lock().unwrap().refuse_writes(true);

        rig.ticks(&mut owner, a(), 2);
        assert!(rig.record(session).is_none(), "the store refused it");
        assert!(owner.record().is_none(), "nothing written is shown");
        rig.store.lock().unwrap().refuse_writes(false);
        rig.tick(&mut owner, a());

        let record = rig.record(session).expect("the failure is written");
        assert_eq!(owner.record(), Some(&record));
        assert_eq!((record.owner, record.generation), (a(), 1));
        assert_eq!(record.state, SessionState::Failed);
        failure_of(&record);
        assert_ne!(owner.standing(), Standing::Elsewhere);
        assert_eq!(rig.execs("fence").len(), 1, "the failed fence is a result");
    }

    #[test]
    fn a_restarted_owner_whose_found_fence_failed_on_a_generation_another_machine_ended_writes_its_own_failure_beside_it()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let ended = ended_by_a(&rig, session);
        fence_found(&rig, session, b(), 1);
        let mut second = restarted(plan(session, 1));

        rig.ticks(&mut second, b(), 4);

        assert_ne!(second.standing(), Standing::Elsewhere, "only exit 3 is");
        let written = second.record().cloned().expect("b's failure is written");
        assert_eq!((written.owner, written.generation), (b(), 1));
        assert_eq!(written.state, SessionState::Failed);
        let failure = failure_of(&written);
        assert!(!failure.contains("the old reason"), "{failure}");
        let writes = rig.writes(b());
        assert!(writes > 0);
        rig.ticks(&mut second, b(), 6);
        assert_eq!(rig.writes(b()), writes, "written once");
        assert_eq!(
            rig.record(session).unwrap(),
            ended,
            "of two failures, the lower machine's"
        );
    }

    #[test]
    fn a_written_first_fence_failure_is_the_owner_s_record_though_it_never_owned_the_session() {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let mut owner = Owner::new(plan(session, 1));
        assert!(owner.record().is_none());

        rig.ticks(&mut owner, a(), 2);

        let written = rig.record(session).expect("the failure is written");
        assert_eq!(owner.record(), Some(&written));
        assert_eq!(written.state, SessionState::Failed);
        assert_ne!(owner.standing(), Standing::Owned);
        assert_ne!(owner.standing(), Standing::Elsewhere);
    }

    #[test]
    fn a_written_fence_failure_is_no_longer_the_owner_s_record_once_another_machine_s_live_record_of_its_generation_arrives()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        fence_exits(&rig, 1);
        let blank = store_of(&rig, "b.db");
        let mut second = Owner::new(plan(session, 1));
        ticks_on(&rig, &mut second, b(), &blank, 2);
        let failed = second.record().cloned().expect("b's failure is its record");
        assert_eq!(failed.state, SessionState::Failed);
        assert_eq!(sessions_in(&blank), vec![failed.clone()]);
        let live = HostSession {
            owner: a(),
            state: SessionState::Working,
            failure: None,
            ..failed.clone()
        };

        arrive(&blank, live.clone());
        ticks_on(&rig, &mut second, b(), &blank, 2);

        assert!(second.record().is_none(), "{:?}", second.record());
        assert_ne!(second.standing(), Standing::Elsewhere, "only exit 3 is");
        assert_eq!(
            sessions_in(&blank),
            vec![live],
            "a's record outranks b's failure"
        );
        assert_eq!(rig.execs("fence").len(), 1);
    }

    #[test]
    fn a_restarted_owner_whose_fence_passed_is_not_ended_by_another_machine_s_failed_record_of_its_generation()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = working(&rig, session);
        old.retire();
        let below = rig.record(session).unwrap();
        assert!(below.offset > 0);
        let mut first = Owner::new(plan(session, 2));
        rig.store.lock().unwrap().refuse_writes(true);
        rig.ticks(&mut first, b(), 2);
        assert_eq!(first.standing(), Standing::Owned, "b's fence passed");
        assert_eq!(
            rig.record(session).unwrap(),
            below,
            "b's write never landed"
        );
        first.retire();
        rig.store.lock().unwrap().refuse_writes(false);
        let other = machine(3);
        let failed = HostSession {
            generation: 2,
            owner: other,
            state: SessionState::Failed,
            failure: Some("flock: the other machine's fence failed".into()),
            offset: 0,
            prompts: 0,
            ..below.clone()
        };
        rig.store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner: other,
                    version: 1,
                    body: FactoryBody::HostSession(failed.clone()),
                },
                other,
            )
            .unwrap();
        assert_eq!(rig.record(session).unwrap(), failed);
        let mut again = restarted(plan(session, 2));

        rig.ticks(&mut again, b(), 3);

        assert_eq!(again.standing(), Standing::Owned);
        let record = rig.record(session).expect("b's record is written");
        assert_eq!((record.owner, record.generation), (b(), 2));
        assert_eq!(record.failure, None, "{record:?}");
        assert_ne!(record.state, SessionState::Failed);
        assert_eq!(
            record.offset, below.offset,
            "settled from the generation below"
        );
        assert_eq!(record.prompts, below.prompts);
        assert_eq!(again.record(), Some(&record));
    }

    #[test]
    fn a_takeover_whose_fence_fails_ends_the_session_and_the_older_owner_stops() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = working(&rig, session);
        fence_exits(&rig, 1);
        let mut takeover = Owner::new(plan(session, 2));

        rig.ticks(&mut takeover, b(), 2);

        let record = rig
            .record(session)
            .expect("the takeover's failure is written");
        assert_eq!((record.owner, record.generation), (b(), 2));
        assert_eq!(record.state, SessionState::Failed);
        failure_of(&record);
        assert_eq!(takeover.record(), Some(&record));
        assert_eq!(
            rig.execs("launch").len(),
            1,
            "only the older owner launched"
        );
        let writes = rig.writes(a());

        rig.ticks(&mut old, a(), 2);

        assert_eq!(old.standing(), Standing::Overtaken);
        assert!(old.record().is_none());
        assert_eq!(
            rig.writes(a()),
            writes,
            "the older owner writes nothing more"
        );
        assert_eq!(rig.record(session).unwrap(), record);
    }
}

mod refused_attempts {
    use std::collections::BTreeMap;

    use super::*;

    const FORBIDDEN: &str = "the member's limit is reached";

    fn put(rig: &Rig, session: HostSession) {
        let mut store = rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let applied = store
            .apply_factory(
                &FactoryRecord {
                    owner: session.owner,
                    version,
                    body: FactoryBody::HostSession(session),
                },
                a(),
            )
            .unwrap();
        assert_eq!(applied, crate::store::Applied::Stored);
    }

    fn never_had(rig: &Rig, session: SessionId, step: &SessionStep, attempt: u32) {
        rig.vims.when(
            "operation list",
            &keys::session_key(session, step, attempt),
            Reply::ok("[]".to_owned()),
        );
    }

    fn listed(rig: &Rig) -> Vec<String> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "operation list")
            .filter_map(|call| {
                let argv = call.argv();
                argv.iter()
                    .position(|arg| arg == "--idempotency-key")
                    .and_then(|at| argv.get(at + 1).cloned())
            })
            .collect()
    }

    fn refused_once(rig: &Rig, session: SessionId) -> Owner {
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::refused("FORBIDDEN", FORBIDDEN),
        );
        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(owner.standing(), Standing::Owned);
        assert_eq!(rig.execs("launch").len(), 1);
        assert!(
            owner
                .waiting()
                .is_some_and(|waiting| waiting.contains(FORBIDDEN))
        );
        assert!(rig.record(session).unwrap().attempts.is_empty());
        rig.clock.advance(Duration::from_secs(30));
        owner
    }

    #[test]
    fn a_new_owner_starts_its_lookup_at_the_attempt_the_record_holds_and_finds_the_launch_failed() {
        let rig = Rig::new();
        let session = SessionId::random();
        put(
            &rig,
            HostSession {
                owner: a(),
                attempts: BTreeMap::from([("launch:1".to_owned(), 3)]),
                ..Owner::new(factory_plan(session, 1)).session
            },
        );
        never_had(&rig, session, &SessionStep::Launch(1), 1);
        never_had(&rig, session, &SessionStep::Launch(1), 2);
        ended_with(&rig, session, 3, "no such file: claude\n");
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.state, SessionState::Stuck, "{record:?}");
        assert!(
            record
                .failure
                .as_ref()
                .is_some_and(|failure| failure.contains("no such file: claude")),
            "{record:?}"
        );
        assert_eq!(
            record.attempts.get("launch:1"),
            Some(&3),
            "the new owner keeps the attempt"
        );
        assert!(
            rig.execs("launch").is_empty(),
            "a failed launch is a result"
        );
        let launch_keys: Vec<String> = listed(&rig)
            .into_iter()
            .filter(|key| key.contains(":launch:1:"))
            .collect();
        assert_eq!(
            launch_keys,
            [3, 4]
                .map(|attempt| keys::session_key(session, &SessionStep::Launch(1), attempt))
                .to_vec()
        );
    }

    fn ended_with(rig: &Rig, session: SessionId, attempt: u32, logs: &str) {
        let id = format!("op_launch_{attempt}");
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &SessionStep::Launch(1), attempt),
            Reply::ok(json!([{"id": id, "status": "succeeded", "exitCode": 1}]).to_string()),
        );
        rig.vims
            .when("operation logs", &id, Reply::ok(logs.to_owned()));
    }

    #[test]
    fn a_call_after_a_refusal_waits_until_the_record_holds_its_attempt() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = refused_once(&rig, session);
        rig.store.lock().unwrap().refuse_writes(true);

        rig.tick(&mut owner, a());

        assert_eq!(
            rig.execs("launch").len(),
            1,
            "no call goes under attempt 2 before the record holds it"
        );

        rig.store.lock().unwrap().refuse_writes(false);
        rig.tick(&mut owner, a());

        assert_eq!(
            rig.record(session).unwrap().attempts.get("launch:1"),
            Some(&2)
        );
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        let second = keys::session_key(session, &SessionStep::Launch(1), 2);
        assert_eq!(launches[1].key(), Some(second.as_str()));
        assert_eq!(rig.kept(session).launches, 1);
    }

    #[test]
    fn a_new_owner_finds_a_launch_sent_after_a_refusal_whose_answer_and_step_were_lost() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = refused_once(&rig, session);
        rig.vims.lose("foundry-relay-launch");
        rig.tick(&mut old, a());
        assert_eq!(rig.kept(session).launches, 1);
        assert_eq!(rig.record(session).unwrap().steps.launch, 0);
        old.retire();
        never_had(&rig, session, &SessionStep::Launch(1), 1);
        let mut new = Owner::new(plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        assert_eq!(rig.execs("launch").len(), 2, "the launch is not sent again");
        assert_eq!(rig.kept(session).launches, 1);
        let record = rig.records_by(b()).pop().expect("the new owner wrote");
        assert_eq!(record.steps.launch, 1, "{record:?}");
        assert_ne!(record.state, SessionState::Failed, "{record:?}");
    }

    fn settled(rig: &Rig, session: SessionId) -> Vec<String> {
        let mut new = Owner::new(factory_plan(session, 2));
        for _ in 0..4 {
            if new.standing() == Standing::Owned {
                break;
            }
            rig.tick(&mut new, b());
        }
        assert_eq!(new.standing(), Standing::Owned);
        listed(rig)
    }

    #[test]
    fn a_settle_with_no_refusal_lists_each_key_once_and_a_failed_listing_reads_only_its_own_key_again()
     {
        let clean = Rig::new();
        let session = SessionId::random();
        let baseline = settled(&clean, session);
        let fence = SessionStep::Fence {
            generation: 2,
            machine: b(),
        };
        let mut expected = [
            fence,
            SessionStep::Detach {
                generation: 2,
                machine: b(),
            },
            SessionStep::Prompt,
            SessionStep::Launch(1),
            SessionStep::Capture(1),
            SessionStep::Kill(1),
            SessionStep::Wake(1),
            SessionStep::Send(1),
        ]
        .iter()
        .map(|step| keys::session_key(session, step, 1))
        .collect::<Vec<_>>();
        expected.sort();
        let mut sorted = baseline.clone();
        sorted.sort();
        assert_eq!(sorted, expected);

        let rig = Rig::new();
        let failing = keys::session_key(session, &SessionStep::Launch(1), 1);
        rig.vims.when("operation list", &failing, Reply::timeout());
        let read = settled(&rig, session);

        assert_eq!(read.len(), baseline.len() + 1, "{read:?}");
        for key in &baseline {
            let times = read.iter().filter(|listed| *listed == key).count();
            let expected = if *key == failing { 2 } else { 1 };
            assert_eq!(times, expected, "{key} in {read:?}");
        }
    }

    fn starts(rig: &Rig) -> Vec<Call> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "start")
            .collect()
    }

    fn restarted(plan: Plan) -> Owner {
        Owner::new(Plan {
            launch: None,
            ..plan
        })
    }

    fn fence_of(machine: MachineId) -> SessionStep {
        SessionStep::Fence {
            generation: 1,
            machine,
        }
    }

    #[test]
    fn a_new_owner_with_an_attempt_recorded_sends_the_step_once_under_that_attempt() {
        let rig = Rig::new();
        let session = SessionId::random();
        put(
            &rig,
            HostSession {
                owner: a(),
                attempts: BTreeMap::from([("launch:1".to_owned(), 2)]),
                ..Owner::new(factory_plan(session, 1)).session
            },
        );
        never_had(&rig, session, &SessionStep::Launch(1), 1);
        never_had(&rig, session, &SessionStep::Launch(1), 2);
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 1);
        let second = keys::session_key(session, &SessionStep::Launch(1), 2);
        assert_eq!(launches[0].key(), Some(second.as_str()));
        assert_eq!(rig.kept(session).launches, 1);
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.attempts.get("launch:1"), Some(&2), "{record:?}");
    }

    #[test]
    fn an_owned_wake_refused_waits_to_start_again_until_the_record_holds_its_next_attempt() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));
        rig.vims
            .when("start", WS, Reply::refused("FORBIDDEN", FORBIDDEN));
        rig.tick(&mut owner, a());
        assert_eq!(starts(&rig).len(), 1);
        rig.clock.advance(Duration::from_secs(30));
        rig.store.lock().unwrap().refuse_writes(true);

        rig.tick(&mut owner, a());

        assert_eq!(starts(&rig).len(), 1, "no start before the record holds it");

        rig.store.lock().unwrap().refuse_writes(false);
        rig.tick(&mut owner, a());

        assert_eq!(
            rig.record(session).unwrap().attempts.get("wake:1"),
            Some(&2)
        );
        let starts = starts(&rig);
        assert_eq!(starts.len(), 2);
        let next = keys::session_key(session, &SessionStep::Wake(1), 2);
        assert_eq!(starts[1].key(), Some(next.as_str()));
    }

    #[test]
    fn a_wake_refused_before_the_fence_writes_nothing_and_its_attempt_goes_into_the_fence_s_record()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.sleep(WS);
        rig.vims
            .when("start", WS, Reply::refused("FORBIDDEN", FORBIDDEN));
        let mut owner = Owner::new(Plan {
            power: Power::Asleep,
            ..plan(session, 1)
        });

        rig.tick(&mut owner, a());
        assert_eq!(starts(&rig).len(), 1);
        rig.clock.advance(Duration::from_secs(30));
        rig.tick(&mut owner, a());

        let starts = starts(&rig);
        assert_eq!(starts.len(), 2, "no record is owed before the fence");
        let next = keys::session_key(session, &SessionStep::Wake(1), 2);
        assert_eq!(starts[1].key(), Some(next.as_str()));
        assert!(rig.execs("fence").is_empty());
        assert!(rig.record(session).is_none());
        assert_eq!(rig.writes(a()), 0);

        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.standing(), Standing::Owned);
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.wake, 1, "{record:?}");
        assert_eq!(record.attempts.get("wake:1"), Some(&2), "{record:?}");
    }

    #[test]
    fn a_restarted_owner_whose_fence_failed_after_a_refusal_finds_it_by_the_recorded_attempt_and_does_not_fence_again()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        started(&rig, session, 1);
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            Reply::refused("FORBIDDEN", FORBIDDEN),
        );
        let mut again = restarted(plan(session, 1));
        rig.tick(&mut again, a());
        assert_eq!(rig.execs("fence").len(), 2);
        never_had(&rig, session, &fence_of(a()), 2);
        rig.clock.advance(Duration::from_secs(30));
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(json!({"id": "op_fence", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        rig.vims.on(
            "operation logs",
            Reply::ok("flock: no space left on device\n".to_owned()),
        );
        rig.ticks(&mut again, a(), 2);
        assert_eq!(rig.execs("fence").len(), 3);
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed, "{record:?}");
        assert_eq!(
            record.attempts.get(&fence_of(a()).to_string()),
            Some(&3),
            "{record:?}"
        );

        let mut third = restarted(plan(session, 1));
        rig.ticks(&mut third, a(), 3);

        assert_eq!(rig.execs("fence").len(), 3, "a failed fence is a result");
        assert_ne!(third.standing(), Standing::Owned);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
    }

    #[test]
    fn a_new_owner_asks_again_for_a_step_vims_answers_as_running_and_keeps_the_rest_of_its_reads() {
        let rig = Rig::new();
        let session = SessionId::random();
        put(
            &rig,
            HostSession {
                owner: a(),
                ..Owner::new(factory_plan(session, 1)).session
            },
        );
        let launch = keys::session_key(session, &SessionStep::Launch(1), 1);
        rig.vims
            .when(
                "operation list",
                &launch,
                Reply::ok(json!([{"id": "op_launch", "status": "running"}]).to_string()),
            )
            .when(
                "operation list",
                &launch,
                Reply::ok(
                    json!([{"id": "op_launch", "status": "succeeded", "exitCode": 0}]).to_string(),
                ),
            );
        let mut new = Owner::new(factory_plan(session, 2));

        rig.tick(&mut new, b());
        assert_eq!(new.standing(), Standing::Settling);
        rig.ticks(&mut new, b(), 2);

        assert_eq!(new.standing(), Standing::Owned);
        let read = listed(&rig);
        assert_eq!(
            read.iter().filter(|key| **key == launch).count(),
            2,
            "{read:?}"
        );
        let mut once = read.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len() + 1, read.len(), "{read:?}");
        assert!(
            rig.execs("launch").is_empty(),
            "a running launch is a launch"
        );
        let record = rig.record(session).unwrap();
        assert_eq!(record.owner, b());
        assert_eq!(record.steps.launch, 1, "{record:?}");
    }

    fn prompting(rig: &Rig, session: SessionId) -> Owner {
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 3);
        rig.append(session, START);
        owner
    }

    fn prompt_exits(rig: &Rig, attempt: u32, code: i32) {
        let id = format!("op_prompt_{attempt}");
        rig.vims.when(
            "exec",
            "foundry-relay-prompt",
            Reply::ok(json!({"id": id, "status": "succeeded", "exitCode": code}).to_string()),
        );
        rig.vims
            .when("operation logs", &id, Reply::ok("not idle\n".to_owned()));
    }

    fn prompt_keys(session: SessionId, attempts: &[u32]) -> Vec<String> {
        attempts
            .iter()
            .map(|attempt| keys::session_key(session, &SessionStep::Prompt, *attempt))
            .collect()
    }

    #[test]
    fn a_prompt_tried_again_after_claude_was_not_ready_writes_no_attempt() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = prompting(&rig, session);
        prompt_exits(&rig, 1, EXIT_NOT_READY);
        prompt_exits(&rig, 2, EXIT_NOT_READY);
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.execs("prompt").len(), 1);
        let writes = rig.writes(a());

        rig.ticks(&mut owner, a(), 2);

        let sent: Vec<String> = rig
            .execs("prompt")
            .iter()
            .filter_map(|call| call.key().map(str::to_owned))
            .collect();
        assert_eq!(sent, prompt_keys(session, &[1, 2, 3]));
        assert_eq!(
            rig.writes(a()),
            writes,
            "an attempt Vims kept an operation for needs no record"
        );
        assert!(rig.record(session).unwrap().attempts.is_empty());
    }

    #[test]
    fn a_new_owner_follows_a_prompt_refused_then_not_ready_from_the_recorded_attempt_and_sends_none()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut old = prompting(&rig, session);
        rig.vims.when(
            "exec",
            "foundry-relay-prompt",
            Reply::refused("FORBIDDEN", FORBIDDEN),
        );
        rig.ticks(&mut old, a(), 3);
        assert_eq!(rig.execs("prompt").len(), 1);
        rig.clock.advance(Duration::from_secs(30));
        prompt_exits(&rig, 2, EXIT_NOT_READY);
        prompt_exits(&rig, 3, 0);
        rig.ticks(&mut old, a(), 3);
        assert_eq!(rig.execs("prompt").len(), 3);
        assert_eq!(
            rig.record(session).unwrap().attempts,
            BTreeMap::from([("prompt".to_owned(), 2)]),
            "only the attempt after the refusal is recorded"
        );
        old.retire();
        never_had(&rig, session, &SessionStep::Prompt, 1);
        let mut new = Owner::new(Plan {
            launch: None,
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 2)
        });
        let before = listed(&rig).len();

        rig.ticks(&mut new, b(), 4);

        assert_eq!(new.standing(), Standing::Owned);
        assert_eq!(rig.execs("prompt").len(), 3, "the prompt is not sent again");
        let read: Vec<String> = listed(&rig)
            .into_iter()
            .skip(before)
            .filter(|key| key.contains(":prompt:"))
            .collect();
        assert_eq!(read, prompt_keys(session, &[2, 3, 4]));
    }

    #[test]
    fn a_new_owner_finds_a_message_sent_under_the_recorded_attempt_and_counts_it_sent() {
        let rig = Rig::new();
        let session = SessionId::random();
        let send = SessionStep::Send(1);
        put(
            &rig,
            HostSession {
                owner: a(),
                attempts: BTreeMap::from([(send.to_string(), 2)]),
                ..Owner::new(factory_plan(session, 1)).session
            },
        );
        never_had(&rig, session, &send, 1);
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &send, 2),
            Reply::ok(json!([{"id": "op_send", "status": "succeeded", "exitCode": 0}]).to_string()),
        );
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.records_by(b()).pop().expect("the new owner wrote");
        assert_eq!(record.sent, Some(1), "{record:?}");
        assert!(rig.execs("send").is_empty());
        let read: Vec<String> = listed(&rig)
            .into_iter()
            .filter(|key| key.contains(":send:1:"))
            .collect();
        assert_eq!(
            read,
            [2, 3].map(|attempt| keys::session_key(session, &send, attempt))
        );
    }

    #[test]
    fn a_record_keeps_only_the_attempts_a_new_owner_still_looks_up() {
        let rig = Rig::new();
        let session = SessionId::random();
        let old_fence = fence_of(a()).to_string();
        put(
            &rig,
            HostSession {
                owner: a(),
                steps: SessionSteps {
                    launch: 2,
                    capture: 2,
                    kill: 2,
                    wake: 2,
                },
                sent: Some(3),
                attempts: BTreeMap::from([
                    (old_fence, 2),
                    ("prompt".to_owned(), 2),
                    ("launch:1".to_owned(), 2),
                    ("launch:2".to_owned(), 2),
                    ("capture:1".to_owned(), 2),
                    ("capture:3".to_owned(), 2),
                    ("kill:1".to_owned(), 2),
                    ("kill:2".to_owned(), 2),
                    ("wake:1".to_owned(), 2),
                    ("wake:2".to_owned(), 2),
                    ("send:3".to_owned(), 2),
                    ("send:4".to_owned(), 2),
                ]),
                ..Owner::new(factory_plan(session, 1)).session
            },
        );
        let mut new = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut new, b(), 3);

        assert_eq!(new.standing(), Standing::Owned);
        let record = rig.records_by(b()).pop().expect("the new owner wrote");
        assert_eq!(
            record.attempts,
            BTreeMap::from([
                ("prompt".to_owned(), 2),
                ("launch:2".to_owned(), 2),
                ("capture:3".to_owned(), 2),
                ("kill:2".to_owned(), 2),
                ("wake:2".to_owned(), 2),
                ("send:4".to_owned(), 2),
            ]),
            "{record:?}"
        );
    }

    #[test]
    fn a_launch_refused_on_a_sleeping_workspace_records_its_next_attempt_before_it_goes_again() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.when(
            "exec",
            "foundry-relay-launch",
            Reply::refused(PRECONDITION_FAILED, "workspace is asleep"),
        );
        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(owner.standing(), Standing::Owned);
        rig.vims.sleep(WS);

        rig.ticks(&mut owner, a(), 8);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        let second = keys::session_key(session, &SessionStep::Launch(1), 2);
        assert_eq!(launches[1].key(), Some(second.as_str()));
        assert_eq!(
            rig.record(session).unwrap().attempts.get("launch:1"),
            Some(&2)
        );
    }

    fn ended_without_a_code(rig: &Rig, step: &str) {
        rig.vims.when(
            "exec",
            &format!("foundry-relay-{step}"),
            Reply::ok(
                json!({
                    "id": format!("op_{step}"),
                    "status": "failed",
                    "error": {"code": "HOST_COMMAND_TIMEOUT", "message": "ran past its limit"},
                })
                .to_string(),
            ),
        );
    }

    #[test]
    fn a_kill_whose_operation_vims_ended_goes_under_its_next_key_with_no_attempt_written() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        ended_without_a_code(&rig, "kill");
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        let writes = rig.writes(a());
        rig.clock.advance(Duration::from_secs(30));

        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Waiting);
        assert_eq!(owner.kill(&rig.ctx(a())), Progress::Done);

        let kills = rig.execs("kill");
        assert_eq!(kills.len(), 2);
        let next = keys::session_key(session, &SessionStep::Kill(1), 2);
        assert_eq!(kills[1].key(), Some(next.as_str()));
        let record = rig.record(session).unwrap();
        assert!(record.attempts.is_empty(), "{record:?}");
        assert_eq!(rig.writes(a()), writes + 1, "only the kill's own step");
    }

    #[test]
    fn a_fence_whose_operation_vims_ended_passes_under_its_next_key_and_records_no_attempt() {
        let rig = Rig::new();
        let session = SessionId::random();
        ended_without_a_code(&rig, "fence");
        let mut owner = Owner::new(plan(session, 1));
        rig.tick(&mut owner, a());
        assert_ne!(owner.standing(), Standing::Owned);
        rig.clock.advance(Duration::from_secs(30));

        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.standing(), Standing::Owned);
        let fences = rig.execs("fence");
        assert_eq!(fences.len(), 2);
        let next = keys::session_key(session, &fence_of(a()), 2);
        assert_eq!(fences[1].key(), Some(next.as_str()));
        let record = rig.record(session).unwrap();
        assert!(record.attempts.is_empty(), "{record:?}");
    }

    fn streamed_a_failure(rig: &Rig, step: &str) {
        rig.vims.when(
            "exec",
            &format!("foundry-relay-{step}"),
            Reply::exit(
                1,
                crate::factory::vims::fake::real::exec_streamed_failed(
                    &format!("op_{step}"),
                    WS,
                    "HOST_COMMAND_TIMEOUT",
                ),
                "",
            ),
        );
    }

    #[test]
    fn a_launch_whose_stream_ends_in_a_failed_operation_goes_again_under_its_next_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        streamed_a_failure(&rig, "launch");
        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.execs("launch").len(), 1);
        rig.clock.advance(Duration::from_secs(30));

        rig.ticks(&mut owner, a(), 4);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        let next = keys::session_key(session, &SessionStep::Launch(1), 2);
        assert_eq!(launches[1].key(), Some(next.as_str()));
        assert_ne!(rig.record(session).unwrap().state, SessionState::Failed);
    }

    #[test]
    fn a_prompt_whose_stream_ends_in_a_failed_operation_is_typed_once_under_its_next_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        streamed_a_failure(&rig, "prompt");
        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.execs("prompt").len(), 1);
        assert!(rig.kept(session).typed.is_empty());
        rig.clock.advance(Duration::from_secs(30));

        rig.ticks(&mut owner, a(), 4);

        let prompts = rig.execs("prompt");
        assert_eq!(prompts.len(), 2);
        let next = keys::session_key(session, &SessionStep::Prompt, 2);
        assert_eq!(prompts[1].key(), Some(next.as_str()));
        assert_eq!(rig.kept(session).typed, ["fix the flaky test"]);
        assert_ne!(rig.record(session).unwrap().state, SessionState::Failed);
    }
}

mod ending {
    use super::*;

    const UNNAMED_START: &str = r#"{"hook_event_name":"SessionStart"}"#;

    fn resumes(command: &[String], id: &str) -> bool {
        command
            .windows(2)
            .any(|pair| pair[0] == "--resume" && pair[1] == id)
    }

    fn calls_of(rig: &Rig, command: &str) -> Vec<Call> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == command)
            .collect()
    }

    fn read_started(rig: &Rig, session: SessionId, start: &str) -> Owner {
        let mut owner = started(rig, session, 1);
        rig.append(session, start);
        rig.ticks(&mut owner, a(), 2);
        owner
    }

    fn ran_and_failed(rig: &Rig, step: &str, logs: &str) {
        rig.vims.when(
            "exec",
            &format!("foundry-relay-{step}"),
            Reply::ok(
                json!({"id": format!("op_{step}"), "status": "succeeded", "exitCode": 1})
                    .to_string(),
            ),
        );
        for _ in 0..20 {
            rig.vims.on("operation logs", Reply::ok(logs.to_owned()));
        }
    }

    fn failed_at_its_first_prompt(rig: &Rig, session: SessionId) -> Owner {
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        ran_and_failed(rig, "prompt", "tmux: can't find session\n");
        rig.ticks(&mut owner, a(), 5);
        assert_eq!(rig.execs("prompt").len(), 1);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
        owner
    }

    fn stopped_by_hand(rig: &Rig, session: SessionId, start: &str) -> Owner {
        let mut owner = read_started(rig, session, start);
        owner.stop(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 6);
        assert_eq!(rig.execs("kill").len(), 1, "{:?}", rig.vims.calls());
        owner
    }

    #[test]
    fn a_manual_stop_captures_then_kills_under_their_keys_and_leaves_the_workspace() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = read_started(&rig, session, START);

        owner.stop(&rig.ctx(a())).unwrap();
        assert!(rig.record(session).unwrap().stop_pending);
        rig.ticks(&mut owner, a(), 6);

        let captures = rig.execs("capture");
        let kills = rig.execs("kill");
        assert_eq!(captures.len(), 1);
        assert_eq!(kills.len(), 1);
        assert_eq!(
            captures[0].key(),
            Some(keys::session_key(session, &SessionStep::Capture(1), 1).as_str())
        );
        assert_eq!(
            kills[0].key(),
            Some(keys::session_key(session, &SessionStep::Kill(1), 1).as_str())
        );
        let calls = rig.vims.calls();
        let at = |name: &str| {
            calls
                .iter()
                .position(|call| call.argv().iter().any(|arg| arg == name))
                .unwrap()
        };
        assert!(at("foundry-relay-capture") < at("foundry-relay-kill"));
        assert!(!rig.kept(session).running);
        let record = rig.record(session).unwrap();
        assert!(!record.stop_pending);
        assert_eq!(record.state, SessionState::Finished);
        assert_eq!(record.steps.kill, 1);
        for command in ["remove", "stop", "pause"] {
            assert!(calls_of(&rig, command).is_empty(), "the workspace stays");
        }
    }

    #[test]
    fn a_manual_stop_on_a_sleeping_workspace_is_pending_until_its_wake_then_captures_and_kills() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = read_started(&rig, session, START);
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));

        owner.stop(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 4);

        assert!(calls_of(&rig, "start").is_empty(), "no room, no wake");
        assert!(rig.execs("capture").is_empty());
        assert!(rig.execs("kill").is_empty());
        assert!(rig.record(session).unwrap().stop_pending);
        assert!(
            owner
                .waiting()
                .is_some_and(|reason| reason.contains("Vims is full")),
            "{:?}",
            owner.waiting()
        );

        *rig.room.granted.lock().unwrap() = true;
        rig.ticks(&mut owner, a(), 6);

        assert_eq!(calls_of(&rig, "start").len(), 1);
        assert_eq!(rig.execs("capture").len(), 1);
        assert_eq!(rig.execs("kill").len(), 1);
        let record = rig.record(session).unwrap();
        assert!(!record.stop_pending);
        assert_eq!(record.state, SessionState::Finished);
        assert_eq!(
            rig.kept(session).launches,
            1,
            "a wake to stop launches nothing"
        );
    }

    #[test]
    fn an_owner_restarted_while_a_stop_is_pending_captures_and_kills() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut first = read_started(&rig, session, START);
        first.stop(&rig.ctx(a())).unwrap();
        drop(first);

        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 8);

        assert_eq!(rig.execs("capture").len(), 1);
        assert_eq!(rig.execs("kill").len(), 1);
        assert!(!rig.kept(session).running);
        let record = rig.record(session).unwrap();
        assert!(!record.stop_pending);
        assert_eq!(record.state, SessionState::Finished);
    }

    #[test]
    fn a_stop_is_refused_once_the_session_has_finished_and_on_a_factory_session() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = stopped_by_hand(&rig, session, START);
        assert!(owner.stop(&rig.ctx(a())).is_err());

        let factory = SessionId::random();
        let mut owner = Owner::new(factory_plan(factory, 1));
        rig.ticks(&mut owner, a(), 2);
        assert!(owner.stop(&rig.ctx(a())).is_err());
        assert!(!rig.record(factory).unwrap().stop_pending);
    }

    #[test]
    fn resume_of_a_stopped_session_is_the_next_launch_with_claude_code_s_session_id_and_no_first_prompt()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("build it".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 2);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.execs("prompt").len(), 1);
        owner.stop(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 6);
        assert_eq!(rig.execs("kill").len(), 1);

        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 3);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        assert_eq!(
            launches[1].key(),
            Some(keys::session_key(session, &SessionStep::Launch(2), 1).as_str())
        );
        let kept = rig.kept(session);
        assert_eq!(kept.launches, 2);
        assert!(resumes(&kept.command, "cc-1"), "{:?}", kept.command);
        assert_eq!(
            rig.execs("prompt").len(),
            1,
            "the first prompt is not sent again"
        );
        let record = rig.record(session).unwrap();
        assert_eq!(record.steps.launch, 2);
        assert!(!record.fresh_resume);
        assert_ne!(record.state, SessionState::Finished);
    }

    #[test]
    fn resume_with_no_claude_code_session_id_in_the_journal_launches_a_fresh_session_and_says_so() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = stopped_by_hand(&rig, session, UNNAMED_START);

        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 3);

        let kept = rig.kept(session);
        assert_eq!(kept.launches, 2);
        assert!(
            !kept.command.iter().any(|arg| arg == "--resume"),
            "{:?}",
            kept.command
        );
        assert!(rig.record(session).unwrap().fresh_resume);
    }

    #[test]
    fn resume_is_refused_while_the_session_runs() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = read_started(&rig, session, START);

        assert!(owner.resume(&rig.ctx(a())).is_err());
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.kept(session).launches, 1);
    }

    #[test]
    fn a_restarted_owner_resumes_a_finished_session_from_the_launch_its_disk_kept() {
        let rig = Rig::new();
        let session = SessionId::random();
        drop(stopped_by_hand(&rig, session, START));

        let mut owner = Owner::new(Plan {
            launch: None,
            ..plan(session, 1)
        });
        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 4);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        assert_eq!(
            launches[1].key(),
            Some(keys::session_key(session, &SessionStep::Launch(2), 1).as_str())
        );
        assert!(resumes(&rig.kept(session).command, "cc-1"));
    }

    #[test]
    fn resume_of_a_session_that_failed_with_no_session_end_launches_with_claude_code_s_session_id()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = working(&rig, session);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);

        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 3);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2, "{:?}", rig.vims.calls());
        assert_eq!(
            launches[1].key(),
            Some(keys::session_key(session, &SessionStep::Launch(2), 1).as_str())
        );
        assert!(
            resumes(&launches[1].argv(), "cc-1"),
            "{:?}",
            launches[1].argv()
        );
        assert!(resumes(&rig.kept(session).command, "cc-1"));
    }

    #[test]
    fn resume_on_a_sleeping_workspace_with_no_room_waits_then_wakes_and_launches_once_room_is_granted()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = stopped_by_hand(&rig, session, START);
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        owner.set_power(Power::Asleep, &rig.ctx(a()));

        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 4);

        assert!(calls_of(&rig, "start").is_empty(), "no room, no wake");
        assert_eq!(rig.execs("launch").len(), 1);
        assert!(
            owner
                .waiting()
                .is_some_and(|reason| reason.contains("Vims is full")),
            "{:?}",
            owner.waiting()
        );

        *rig.room.granted.lock().unwrap() = true;
        rig.ticks(&mut owner, a(), 6);

        let starts = calls_of(&rig, "start");
        assert_eq!(starts.len(), 1);
        assert_eq!(
            starts[0].key(),
            Some(keys::session_key(session, &SessionStep::Wake(1), 1).as_str())
        );
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2);
        assert_eq!(
            launches[1].key(),
            Some(keys::session_key(session, &SessionStep::Launch(2), 1).as_str())
        );
        let calls = rig.vims.calls();
        let woke = calls
            .iter()
            .position(|call| call.command() == "start")
            .unwrap();
        let relaunched = calls
            .iter()
            .rposition(|call| call.argv().iter().any(|arg| arg == "foundry-relay-launch"))
            .unwrap();
        assert!(woke < relaunched);
    }

    #[test]
    fn resume_of_a_factory_session_is_refused_and_sends_no_launch() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(rig.execs("launch").len(), 1);

        assert!(owner.resume(&rig.ctx(a())).is_err());
        rig.ticks(&mut owner, a(), 3);

        assert_eq!(rig.execs("launch").len(), 1);
        assert_eq!(rig.kept(session).launches, 1);
    }

    #[test]
    fn a_stop_while_the_first_launch_s_answer_is_lost_captures_and_kills_once_the_launch_is_found()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.vims.lose("foundry-relay-launch");
        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(
            rig.kept(session).launches,
            1,
            "the launch ran, its answer lost"
        );

        owner.stop(&rig.ctx(a())).unwrap();
        assert!(rig.record(session).unwrap().stop_pending);
        rig.ticks(&mut owner, a(), 12);

        assert_eq!(rig.execs("launch").len(), 1, "the launch is not sent again");
        let captures = rig.execs("capture");
        let kills = rig.execs("kill");
        assert_eq!(captures.len(), 1, "{:?}", rig.vims.calls());
        assert_eq!(kills.len(), 1, "{:?}", rig.vims.calls());
        assert_eq!(
            captures[0].key(),
            Some(keys::session_key(session, &SessionStep::Capture(1), 1).as_str())
        );
        assert_eq!(
            kills[0].key(),
            Some(keys::session_key(session, &SessionStep::Kill(1), 1).as_str())
        );
        assert!(!rig.kept(session).running);
        let record = rig.record(session).unwrap();
        assert!(!record.stop_pending);
        assert_eq!(record.state, SessionState::Finished);
    }

    #[test]
    fn a_session_resumed_after_its_first_prompt_failed_is_not_failed_again_by_a_later_restart() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = failed_at_its_first_prompt(&rig, session);

        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(rig.execs("launch").len(), 2);
        assert_eq!(
            kept(&rig.ctx(a()).dir, session, 1),
            (None, None),
            "nothing is owed once the resume launched"
        );
        drop(owner);

        let mut again = Owner::new(Plan {
            launch: None,
            ..plan(session, 1)
        });
        rig.ticks(&mut again, a(), 4);

        let record = rig.record(session).unwrap();
        assert_ne!(record.state, SessionState::Failed, "{record:?}");
        assert!(record.failure.is_none(), "{record:?}");
        assert_eq!(rig.execs("launch").len(), 2);
        assert_eq!(
            rig.execs("prompt").len(),
            1,
            "the first prompt is not sent again"
        );
    }

    #[test]
    fn a_resume_after_a_failed_first_prompt_kept_across_a_restart_launches_with_claude_code_s_session_id()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = failed_at_its_first_prompt(&rig, session);

        owner.resume(&rig.ctx(a())).unwrap();
        drop(owner);
        let (launch, prompt) = kept(&rig.ctx(a()).dir, session, 1);
        let mut again = Owner::new(Plan {
            launch,
            prompt,
            ..plan(session, 1)
        });
        rig.ticks(&mut again, a(), 4);

        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2, "{:?}", rig.vims.calls());
        assert_eq!(
            launches[1].key(),
            Some(keys::session_key(session, &SessionStep::Launch(2), 1).as_str())
        );
        assert!(
            resumes(&launches[1].argv(), "cc-1"),
            "{:?}",
            launches[1].argv()
        );
        let record = rig.record(session).unwrap();
        assert_ne!(record.state, SessionState::Failed, "{record:?}");
        assert_eq!(
            rig.execs("prompt").len(),
            1,
            "the first prompt is not sent again"
        );
    }

    #[test]
    fn a_restarted_owner_resumes_a_session_whose_launch_failed_from_the_launch_its_disk_kept() {
        let rig = Rig::new();
        let session = SessionId::random();
        ran_and_failed(&rig, "launch", "no such file: claude\n");
        let mut owner = Owner::new(plan(session, 1));
        rig.ticks(&mut owner, a(), 4);
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
        drop(owner);

        let mut again = Owner::new(Plan {
            launch: None,
            ..plan(session, 1)
        });
        again.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut again, a(), 4);

        assert_eq!(rig.execs("launch").len(), 2, "{:?}", rig.vims.calls());
        assert_eq!(rig.kept(session).launches, 1);
        let record = rig.record(session).unwrap();
        assert_ne!(record.state, SessionState::Failed, "{record:?}");
        assert!(record.fresh_resume);
    }
}

mod log_reads {
    use super::*;

    const EXPIRED: &str = "the operation has expired";

    fn logs_fail(rig: &Rig, operation: &str, times: usize) {
        for _ in 0..times {
            rig.vims.when(
                "operation logs",
                operation,
                Reply::refused("not_found", EXPIRED),
            );
        }
    }

    fn exits(rig: &Rig, step: &str, operation: &str, code: i32) {
        let ended = json!({"id": operation, "status": "succeeded", "exitCode": code}).to_string();
        let streams = ["launch", "prompt", "send"]
            .iter()
            .any(|kind| step.ends_with(&format!("-{kind}")));
        let answer = if streams {
            Reply::exit(
                code,
                crate::factory::vims::fake::real::exec_streamed(operation, WS, "", code),
                "",
            )
        } else {
            Reply::ok(ended.clone())
        };
        rig.vims.when("exec", step, answer);
        for _ in 0..4 {
            rig.vims
                .when("operation show", operation, Reply::ok(ended.clone()));
        }
    }

    fn reads(rig: &Rig, operation: &str) -> usize {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| {
                call.command() == "operation logs" && call.argv().iter().any(|arg| arg == operation)
            })
            .count()
    }

    fn fence_found(rig: &Rig, session: SessionId) {
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &fence, 1),
            Reply::ok(
                json!([{"id": "op_found_fence", "status": "succeeded", "exitCode": 1}]).to_string(),
            ),
        );
        logs_fail(rig, "op_found_fence", 3);
    }

    fn restarted(plan: Plan) -> Owner {
        Owner::new(Plan {
            launch: None,
            ..plan
        })
    }

    const FENCE_FALLBACK: &str = "the output of the fence:1 step could not be read in 3 passes";

    fn settles_after_three_reads(plan: Plan, ended: SessionState) {
        let rig = Rig::new();
        let session = plan.session;
        fence_found(&rig, session);
        let mut owner = restarted(plan);

        for read in 1..=2 {
            rig.tick(&mut owner, a());
            assert_eq!(reads(&rig, "op_found_fence"), read);
            assert_eq!(
                rig.record(session),
                None,
                "nothing is written after read {read}"
            );
            assert_eq!(rig.writes(a()), 0);
            assert!(
                owner
                    .waiting()
                    .is_some_and(|waiting| waiting.contains("could not be read yet")),
                "{:?}",
                owner.waiting()
            );
        }

        rig.tick(&mut owner, a());

        let record = rig
            .record(session)
            .expect("the failure is written after the third read");
        assert_eq!(record.owner, a());
        assert_eq!(record.state, ended);
        assert_eq!(record.failure.as_deref(), Some(FENCE_FALLBACK));
        assert_eq!(rig.writes(a()), 1);
        assert_eq!(owner.waiting(), None);

        rig.ticks(&mut owner, a(), 4);

        assert_eq!(
            reads(&rig, "op_found_fence"),
            3,
            "the logs are not read again"
        );
        assert_eq!(rig.writes(a()), 1, "written once");
        assert!(rig.execs("fence").is_empty(), "no fence is sent");
        assert!(rig.execs("launch").is_empty());
    }

    #[test]
    fn a_restarted_manual_owner_whose_failed_fence_s_logs_fail_three_times_fails_without_its_output()
     {
        settles_after_three_reads(plan(SessionId::random(), 1), SessionState::Failed);
    }

    #[test]
    fn a_restarted_factory_owner_whose_failed_fence_s_logs_fail_three_times_is_stuck_without_its_output()
     {
        settles_after_three_reads(factory_plan(SessionId::random(), 1), SessionState::Stuck);
    }

    #[test]
    fn a_launch_that_exits_1_whose_logs_fail_three_times_fails_the_session_without_its_output() {
        let rig = Rig::new();
        let session = SessionId::random();
        exits(&rig, "foundry-relay-launch", "op_launch", 1);
        logs_fail(&rig, "op_launch", 3);
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 8);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed, "{record:?}");
        assert_eq!(
            record.failure.as_deref(),
            Some("the output of the launch:1 step could not be read in 3 passes")
        );
        assert_eq!(reads(&rig, "op_launch"), 3, "the logs are not read again");
        assert_eq!(rig.execs("launch").len(), 1, "a failed launch is a result");
        assert!(!rig.kept(session).running);
    }

    #[test]
    fn a_capture_that_exits_0_whose_logs_fail_three_times_lets_the_end_go_on_and_keeps_no_screen() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 2);
        exits(&rig, "foundry-relay-capture", "op_capture", 0);
        logs_fail(&rig, "op_capture", 3);

        owner.end();
        rig.ticks(&mut owner, a(), 6);

        assert!(owner.ready_to_end());
        assert_eq!(rig.execs("capture").len(), 1);
        assert_eq!(reads(&rig, "op_capture"), 3, "the logs are not read again");
        assert_eq!(rig.record(session).unwrap().steps.capture, 1);
        assert!(
            !owner.screen(&rig.ctx(a())).exists(),
            "the fallback text is not kept as the screen"
        );
    }

    #[test]
    fn a_capture_that_exits_0_keeps_only_what_it_printed_on_stdout_as_the_screen() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = started(&rig, session, 1);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 2);
        exits(&rig, "foundry-relay-capture", "op_capture", 0);
        rig.vims.when(
            "operation logs",
            "op_capture",
            Reply::ok(crate::factory::vims::fake::real::streamed(
                "bash: warning: setlocale: LC_ALL: cannot change locale\n",
                "$ claude\n> done\n",
                0,
            )),
        );

        owner.end();
        rig.ticks(&mut owner, a(), 3);

        assert!(owner.ready_to_end());
        let screen = std::fs::read_to_string(owner.screen(&rig.ctx(a()))).unwrap();
        assert_eq!(screen, "$ claude\n> done\n");
    }

    #[test]
    fn a_launch_that_exits_1_fails_with_what_it_printed_on_stderr() {
        let rig = Rig::new();
        let session = SessionId::random();
        exits(&rig, "foundry-relay-fence", "op_fence", 0);
        rig.vims
            .when("operation logs", "op_fence", Reply::ok(String::new()));
        exits(&rig, "foundry-relay-launch", "op_launch", 1);
        rig.vims.when(
            "operation logs",
            "op_launch",
            Reply::ok(crate::factory::vims::fake::real::streamed(
                "bash: claude: command not found\n",
                "",
                1,
            )),
        );
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 10);

        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed, "{record:?}");
        assert!(
            record
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("claude: command not found")),
            "{record:?}"
        );
    }

    #[test]
    fn a_read_that_answers_before_the_limit_uses_the_real_output_and_each_operation_counts_from_0()
    {
        let rig = Rig::new();
        let session = SessionId::random();
        exits(&rig, "foundry-relay-fence", "op_fence", 0);
        logs_fail(&rig, "op_fence", 2);
        rig.vims.when("operation logs", "op_fence", Reply::ok(""));
        exits(&rig, "foundry-relay-launch", "op_launch", 1);
        logs_fail(&rig, "op_launch", 2);
        rig.vims.when(
            "operation logs",
            "op_launch",
            Reply::ok("bash: claude: command not found\n"),
        );
        let mut owner = Owner::new(plan(session, 1));

        rig.ticks(&mut owner, a(), 10);

        assert_eq!(reads(&rig, "op_fence"), 3);
        assert_eq!(reads(&rig, "op_launch"), 3);
        let record = rig.record(session).unwrap();
        assert_eq!(record.state, SessionState::Failed, "{record:?}");
        assert!(
            record
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("claude: command not found")),
            "{record:?}"
        );
    }
}

mod split_fleet_takeover {
    use std::collections::BTreeMap;

    use super::*;
    use crate::test_log::Logged;

    const LAUNCH_FAILURE: &str = "no such file: claude";
    const FENCE_FAILURE: &str = "flock: no space left on device";

    fn c() -> MachineId {
        machine(3)
    }

    fn d() -> MachineId {
        machine(4)
    }

    fn put(rig: &Rig, record: HostSession) {
        let mut store = rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let owner = record.owner;
        let applied = store
            .apply_factory(
                &FactoryRecord {
                    owner,
                    version,
                    body: FactoryBody::HostSession(record),
                },
                owner,
            )
            .unwrap();
        assert_eq!(applied, crate::store::Applied::Stored);
    }

    fn record(
        session: SessionId,
        generation: u64,
        owner: MachineId,
        failure: Option<&str>,
    ) -> HostSession {
        HostSession {
            owner,
            state: if failure.is_some() {
                SessionState::Stuck
            } else {
                SessionState::Working
            },
            failure: failure.map(str::to_owned),
            steps: SessionSteps {
                launch: 1,
                ..SessionSteps::default()
            },
            ..Owner::new(factory_plan(session, generation)).session
        }
    }

    fn advanced(session: SessionId, generation: u64, owner: MachineId) -> HostSession {
        HostSession {
            offset: 700,
            prompts: 3,
            steps: SessionSteps {
                launch: PROBES + 8,
                capture: 2,
                kill: 0,
                wake: 1,
            },
            sent: Some(5),
            attempts: BTreeMap::from([(format!("launch:{}", PROBES + 8), 2)]),
            ..record(session, generation, owner, Some(LAUNCH_FAILURE))
        }
    }

    fn stale_copy(live: &HostSession, owner: MachineId) -> HostSession {
        HostSession {
            owner,
            offset: 0,
            prompts: 0,
            steps: SessionSteps {
                launch: 1,
                ..SessionSteps::default()
            },
            sent: None,
            attempts: BTreeMap::new(),
            failure: Some(FENCE_FAILURE.to_owned()),
            ..live.clone()
        }
    }

    fn fence_listed(
        rig: &Rig,
        session: SessionId,
        generation: u64,
        machine: MachineId,
        attempt: u32,
        operations: serde_json::Value,
    ) {
        let step = SessionStep::Fence {
            generation,
            machine,
        };
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &step, attempt),
            Reply::ok(operations.to_string()),
        );
    }

    fn fence_ran(
        rig: &Rig,
        session: SessionId,
        generation: u64,
        machine: MachineId,
        attempt: u32,
        code: i32,
    ) {
        fence_listed(
            rig,
            session,
            generation,
            machine,
            attempt,
            json!([{
                "id": format!("op_fence_{generation}_{machine}_{attempt}"),
                "status": "succeeded",
                "exitCode": code,
            }]),
        );
    }

    fn step_exited(rig: &Rig, session: SessionId, step: &SessionStep, code: i32) {
        rig.vims.when(
            "operation list",
            &keys::session_key(session, step, 1),
            Reply::ok(
                json!([{"id": format!("op_{step}"), "status": "succeeded", "exitCode": code}])
                    .to_string(),
            ),
        );
    }

    fn fence_never_ran(
        rig: &Rig,
        session: SessionId,
        generation: u64,
        machine: MachineId,
        attempt: u32,
    ) {
        fence_listed(rig, session, generation, machine, attempt, json!([]));
    }

    fn spent_by(session: SessionId, live: &HostSession) -> Vec<String> {
        let launches = (1..=live.steps.launch).map(SessionStep::Launch);
        let sends = (1..=u32::try_from(live.sent.unwrap_or(0)).unwrap()).map(SessionStep::Send);
        launches
            .chain(sends)
            .map(|step| keys::session_key(session, &step, 1))
            .collect()
    }

    fn keys_sent(rig: &Rig) -> Vec<String> {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "exec")
            .filter_map(|call| call.key().map(str::to_owned))
            .collect()
    }

    fn takeover(rig: &Rig, session: SessionId, generation: u64, ticks: usize) -> Owner {
        let mut owner = Owner::new(factory_plan(session, generation));
        rig.ticks(&mut owner, c(), ticks);
        owner
    }

    fn assert_settled_from(rig: &Rig, live: &HostSession) {
        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        let attempts = |record: &HostSession| {
            record
                .attempts
                .iter()
                .filter(|(name, _)| !name.starts_with("fence:"))
                .map(|(name, attempt)| (name.clone(), *attempt))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(
            (
                written.offset,
                written.prompts,
                written.steps,
                written.sent,
                attempts(written)
            ),
            (
                live.offset,
                live.prompts,
                live.steps,
                live.sent,
                attempts(live)
            ),
            "{written:?}"
        );
        assert_eq!(written.failure, live.failure, "{written:?}");
        let spent = spent_by(live.session, live);
        let sent = keys_sent(rig);
        assert!(
            !sent.iter().any(|key| spent.contains(key)),
            "a spent step key was sent again: {sent:?}"
        );
    }

    #[test]
    fn a_takeover_settles_from_the_record_of_the_machine_whose_fence_passed_and_not_from_the_stale_copy_a_failed_fence_wrote()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let live = advanced(session, 1, b());
        put(&rig, live.clone());
        put(&rig, stale_copy(&live, a()));
        fence_ran(&rig, session, 1, b(), 1, 0);
        fence_ran(&rig, session, 1, a(), 1, 1);

        takeover(&rig, session, 2, 4);

        assert_settled_from(&rig, &live);
        assert_eq!(rig.record(session).unwrap().owner, c());
    }

    #[test]
    fn a_lone_fence_failure_is_not_the_session_s_state_and_the_takeover_settles_from_the_generation_below()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let below = HostSession {
            steps: SessionSteps {
                launch: 3,
                capture: 1,
                kill: 0,
                wake: 0,
            },
            sent: Some(2),
            offset: 300,
            prompts: 2,
            ..record(session, 1, b(), None)
        };
        put(&rig, below.clone());
        put(&rig, record(session, 2, a(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 2, a(), 1, 1);

        let owner = takeover(&rig, session, 3, 4);

        assert_eq!(owner.standing(), Standing::Owned);
        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert_ne!(written.state, SessionState::Stuck, "{written:?}");
        assert_eq!(
            (written.offset, written.steps, written.sent),
            (below.offset, below.steps, below.sent)
        );
        let spent = spent_by(session, &below);
        let sent = keys_sent(&rig);
        assert!(
            !sent.iter().any(|key| spent.contains(key)),
            "a spent step key was sent again: {sent:?}"
        );
        assert!(rig.execs("launch").is_empty());
    }

    #[test]
    fn a_failure_written_by_the_machine_whose_fence_passed_still_ends_the_session_for_a_takeover() {
        let rig = Rig::new();
        let session = SessionId::random();
        let live = advanced(session, 1, b());
        put(&rig, live.clone());
        fence_ran(&rig, session, 1, b(), 1, 0);

        takeover(&rig, session, 2, 4);

        assert_settled_from(&rig, &live);
        let written = rig.records_by(c());
        assert_eq!(written.last().unwrap().state, SessionState::Stuck);
    }

    #[test]
    fn a_failed_record_whose_writer_s_fence_was_refused_once_and_then_passed_is_kept_and_the_session_ends()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let live = HostSession {
            attempts: BTreeMap::from([(
                SessionStep::Fence {
                    generation: 1,
                    machine: a(),
                }
                .to_string(),
                2,
            )]),
            ..advanced(session, 1, a())
        };
        put(&rig, live.clone());
        fence_never_ran(&rig, session, 1, a(), 1);
        fence_ran(&rig, session, 1, a(), 2, 0);

        takeover(&rig, session, 2, 4);

        assert_settled_from(&rig, &live);
        let written = rig.records_by(c());
        assert_eq!(written.last().unwrap().state, SessionState::Stuck);
    }

    #[test]
    fn a_failed_record_whose_writer_s_fence_was_refused_once_and_then_failed_is_dropped() {
        let rig = Rig::new();
        let session = SessionId::random();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        }
        .to_string();
        put(
            &rig,
            HostSession {
                attempts: BTreeMap::from([(fence, 2)]),
                ..record(session, 1, a(), Some(FENCE_FAILURE))
            },
        );
        fence_never_ran(&rig, session, 1, a(), 1);
        fence_ran(&rig, session, 1, a(), 2, 1);

        takeover(&rig, session, 2, 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(rig.execs("launch").len(), 1, "settled as if no record");
    }

    #[test]
    fn one_settle_drops_failed_fence_records_across_generations_and_ends_from_the_record_that_kept_its_fence()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let live = advanced(session, 1, b());
        put(&rig, live.clone());
        put(&rig, stale_copy(&live, a()));
        put(&rig, record(session, 2, d(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 1, b(), 1, 0);
        fence_ran(&rig, session, 1, a(), 1, 1);
        fence_ran(&rig, session, 2, d(), 1, 1);

        takeover(&rig, session, 3, 4);

        assert_settled_from(&rig, &live);
        let written = rig.records_by(c());
        assert_eq!(written.last().unwrap().state, SessionState::Stuck);
    }

    #[test]
    fn a_failed_listing_of_the_writer_s_fence_makes_settle_wait_and_write_nothing_until_it_succeeds()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        put(&rig, record(session, 1, a(), Some(FENCE_FAILURE)));
        let key = keys::session_key(
            session,
            &SessionStep::Fence {
                generation: 1,
                machine: a(),
            },
            1,
        );
        for _ in 0..3 {
            rig.vims.when("operation list", &key, Reply::timeout());
        }
        fence_ran(&rig, session, 1, a(), 1, 1);
        let mut owner = Owner::new(factory_plan(session, 2));

        rig.ticks(&mut owner, c(), 3);

        assert!(rig.records_by(c()).is_empty(), "{:?}", rig.records_by(c()));
        assert!(rig.execs("launch").is_empty());

        rig.ticks(&mut owner, c(), 4);

        let written = rig.records_by(c());
        let written = written.last().expect("settled once the listing worked");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(rig.execs("launch").len(), 1);
    }

    #[test]
    fn a_failed_record_whose_writer_s_fence_lists_no_operation_is_kept_with_a_warning_and_the_session_ends()
     {
        let logged = Logged::default();
        let _guard = logged.capture();
        let rig = Rig::new();
        let session = SessionId::random();
        let live = advanced(session, 1, a());
        put(&rig, live.clone());

        takeover(&rig, session, 2, 4);

        assert_settled_from(&rig, &live);
        let written = rig.records_by(c());
        assert_eq!(written.last().unwrap().state, SessionState::Stuck);
        let warned = logged.warnings();
        assert!(
            warned.iter().any(|line| line.contains(&session.to_string())
                && line.contains(&a().to_string())
                && line.contains("generation 1")),
            "{warned:?}"
        );
    }

    #[test]
    fn a_sole_holder_s_fence_failure_is_skipped_by_the_next_takeover_which_resumes_from_the_record_below_it_or_from_none()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let below = HostSession {
            steps: SessionSteps {
                launch: 2,
                ..SessionSteps::default()
            },
            sent: Some(1),
            offset: 120,
            ..record(session, 1, b(), None)
        };
        put(&rig, below.clone());
        put(&rig, record(session, 2, a(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 2, a(), 1, 1);

        takeover(&rig, session, 3, 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(
            (written.offset, written.steps, written.sent),
            (below.offset, below.steps, below.sent)
        );
        let spent = spent_by(session, &below);
        assert!(!keys_sent(&rig).iter().any(|key| spent.contains(key)));

        let bare = Rig::new();
        let alone = SessionId::random();
        put(&bare, record(alone, 2, a(), Some(FENCE_FAILURE)));
        fence_ran(&bare, alone, 2, a(), 1, 1);

        takeover(&bare, alone, 3, 4);

        let written = bare.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(bare.execs("launch").len(), 1, "as if there were no record");
    }

    #[test]
    fn a_failed_record_whose_writer_s_fence_exited_0_once_and_non_zero_once_is_kept_and_the_session_ends()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let live = advanced(session, 1, a());
        put(&rig, live.clone());
        fence_ran(&rig, session, 1, a(), 1, 0);
        fence_ran(&rig, session, 1, a(), 2, 1);

        takeover(&rig, session, 2, 4);

        assert_settled_from(&rig, &live);
        let written = rig.records_by(c());
        assert_eq!(written.last().unwrap().state, SessionState::Stuck);
    }

    #[test]
    fn one_writer_s_failed_records_at_two_generations_are_judged_each_by_its_own_fence() {
        let rig = Rig::new();
        let session = SessionId::random();
        let live = advanced(session, 1, a());
        put(&rig, live.clone());
        put(&rig, record(session, 2, a(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 1, a(), 1, 0);
        fence_ran(&rig, session, 2, a(), 1, 1);

        takeover(&rig, session, 3, 4);

        assert_settled_from(&rig, &live);
        let written = rig.records_by(c());
        assert_eq!(written.last().unwrap().state, SessionState::Stuck);
    }

    #[test]
    fn this_machine_s_own_failed_fence_record_of_a_lower_generation_is_dropped_by_its_takeover() {
        let rig = Rig::new();
        let session = SessionId::random();
        let below = HostSession {
            steps: SessionSteps {
                launch: 2,
                ..SessionSteps::default()
            },
            sent: Some(1),
            offset: 120,
            ..record(session, 1, b(), None)
        };
        put(&rig, below.clone());
        put(&rig, record(session, 2, c(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 2, c(), 1, 1);

        takeover(&rig, session, 3, 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.generation, 3, "{written:?}");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(
            (written.offset, written.steps, written.sent),
            (below.offset, below.steps, below.sent)
        );

        let bare = Rig::new();
        let alone = SessionId::random();
        put(&bare, record(alone, 2, c(), Some(FENCE_FAILURE)));
        fence_ran(&bare, alone, 2, c(), 1, 1);

        takeover(&bare, alone, 3, 4);

        let written = bare.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.generation, 3, "{written:?}");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(bare.execs("launch").len(), 1, "as if there were no record");
    }

    #[test]
    fn a_takeover_with_nothing_to_launch_keeps_the_only_record_it_would_drop_and_ends_the_session_from_it()
     {
        let logged = Logged::default();
        let _guard = logged.capture();
        let rig = Rig::new();
        let session = SessionId::random();
        put(&rig, record(session, 1, a(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 1, a(), 1, 1);
        let mut owner = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 2)
        });

        rig.ticks(&mut owner, c(), 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(written.state, SessionState::Stuck, "{written:?}");
        assert_eq!(
            written.failure.as_deref(),
            Some(FENCE_FAILURE),
            "{written:?}"
        );
        assert!(rig.execs("launch").is_empty());
        let warned = logged.warnings();
        assert!(
            warned.iter().any(|line| line.contains(&session.to_string())
                && line.contains(&a().to_string())
                && line.contains("generation 1")
                && line.contains("nothing to launch")),
            "{warned:?}"
        );
    }

    #[test]
    fn a_takeover_with_nothing_to_launch_does_not_end_the_session_from_a_dropped_record_when_the_other_machine_launched()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        put(&rig, record(session, 1, b(), Some(FENCE_FAILURE)));
        fence_ran(&rig, session, 1, b(), 1, 1);
        fence_ran(&rig, session, 1, a(), 1, 0);
        step_exited(&rig, session, &SessionStep::Launch(1), 0);
        step_exited(&rig, session, &SessionStep::Send(1), 0);
        let mut owner = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 2)
        });

        rig.ticks(&mut owner, c(), 2);

        let written = rig.records_by(c());
        let written = written.first().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert!(
            !matches!(written.state, SessionState::Stuck | SessionState::Failed),
            "{written:?}"
        );
        let sent = keys_sent(&rig);
        for step in [SessionStep::Launch(1), SessionStep::Send(1)] {
            let key = keys::session_key(session, &step, 1);
            assert!(!sent.contains(&key), "a spent key was sent again: {sent:?}");
        }
    }

    #[test]
    fn a_takeover_with_nothing_to_launch_keeps_the_last_record_it_dropped_and_not_the_newest() {
        let logged = Logged::default();
        let _guard = logged.capture();
        let rig = Rig::new();
        let session = SessionId::random();
        put(
            &rig,
            HostSession {
                steps: SessionSteps {
                    launch: 2,
                    capture: 1,
                    ..SessionSteps::default()
                },
                sent: Some(1),
                ..record(session, 1, b(), Some(FENCE_FAILURE))
            },
        );
        put(
            &rig,
            HostSession {
                steps: SessionSteps {
                    launch: 4,
                    capture: 3,
                    kill: 2,
                    wake: 1,
                },
                sent: Some(6),
                ..record(session, 2, d(), Some(LAUNCH_FAILURE))
            },
        );
        fence_ran(&rig, session, 1, b(), 1, 1);
        fence_ran(&rig, session, 2, d(), 1, 1);
        let mut owner = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 3)
        });

        rig.ticks(&mut owner, c(), 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(
            written.failure.as_deref(),
            Some(FENCE_FAILURE),
            "{written:?}"
        );
        assert_eq!(
            (written.steps, written.sent),
            (
                SessionSteps {
                    launch: 4,
                    capture: 3,
                    kill: 2,
                    wake: 1,
                },
                Some(6)
            ),
            "{written:?}"
        );
        let warned = logged.warnings();
        assert!(
            warned.iter().any(|line| line.contains(&session.to_string())
                && line.contains(&b().to_string())
                && line.contains("generation 1")),
            "{warned:?}"
        );
    }

    #[test]
    fn a_takeover_with_nothing_to_launch_keeps_the_counters_of_the_record_it_keeps_above_what_the_probes_find()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let counters = SessionSteps {
            launch: PROBES + 2,
            capture: 2,
            kill: 1,
            wake: 1,
        };
        put(
            &rig,
            HostSession {
                steps: counters,
                sent: Some(3),
                ..record(session, 1, a(), Some(FENCE_FAILURE))
            },
        );
        fence_ran(&rig, session, 1, a(), 1, 1);
        let mut owner = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 2)
        });

        rig.ticks(&mut owner, c(), 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(
            written.failure.as_deref(),
            Some(FENCE_FAILURE),
            "{written:?}"
        );
        assert_eq!((written.steps, written.sent), (counters, Some(3)));
    }

    #[test]
    fn a_takeover_that_drops_every_record_starts_its_counters_at_the_highest_a_dropped_record_holds()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let counters = SessionSteps {
            launch: PROBES + 8,
            capture: PROBES + 8,
            kill: 2,
            wake: 2,
        };
        let dropped = HostSession {
            steps: counters,
            sent: Some(3),
            ..record(session, 1, a(), Some(FENCE_FAILURE))
        };
        put(&rig, dropped.clone());
        fence_ran(&rig, session, 1, a(), 1, 1);
        for k in 1..=PROBES + 8 {
            step_exited(&rig, session, &SessionStep::Launch(k), 0);
            step_exited(&rig, session, &SessionStep::Capture(k), 0);
        }
        for step in [
            SessionStep::Kill(1),
            SessionStep::Wake(1),
            SessionStep::Send(1),
        ] {
            step_exited(&rig, session, &step, 0);
        }

        takeover(&rig, session, 2, 4);

        let written = rig.records_by(c());
        let written = written.first().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(
            (written.steps, written.sent),
            (counters, Some(3)),
            "{written:?}"
        );
        let spent = spent_by(session, &dropped);
        let sent = keys_sent(&rig);
        assert!(
            !sent.iter().any(|key| spent.contains(key)),
            "a spent step key was sent again: {sent:?}"
        );
    }

    #[test]
    fn a_takeover_that_settles_from_a_record_below_a_dropped_one_starts_at_the_dropped_copy_s_higher_attempts_and_counters()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let below = HostSession {
            steps: SessionSteps {
                launch: 1,
                capture: 1,
                ..SessionSteps::default()
            },
            sent: Some(1),
            ..record(session, 1, b(), None)
        };
        put(&rig, below);
        put(
            &rig,
            HostSession {
                steps: SessionSteps {
                    launch: 1,
                    capture: 3,
                    ..SessionSteps::default()
                },
                sent: Some(2),
                attempts: BTreeMap::from([("send:3".to_owned(), 2)]),
                ..record(session, 2, d(), Some(FENCE_FAILURE))
            },
        );
        fence_ran(&rig, session, 2, d(), 1, 1);
        step_exited(&rig, session, &SessionStep::Send(1), 0);
        for message in [2, 3] {
            rig.vims.when(
                "operation list",
                &keys::session_key(session, &SessionStep::Send(message), 2),
                Reply::ok(
                    json!([{"id": format!("op_send_{message}"), "status": "succeeded", "exitCode": 0}])
                        .to_string(),
                ),
            );
        }

        takeover(&rig, session, 3, 4);

        let written = rig.records_by(c());
        let written = written.first().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert_eq!(
            (written.steps.capture, written.sent),
            (3, Some(3)),
            "{written:?}"
        );
        let sent = keys_sent(&rig);
        for message in [2, 3] {
            for attempt in 1..=3 {
                let key = keys::session_key(session, &SessionStep::Send(message), attempt);
                assert!(!sent.contains(&key), "a sent message went again: {sent:?}");
            }
        }
    }

    #[test]
    fn a_takeover_writes_the_attempt_a_dropped_record_holds_for_a_step_it_has_not_run() {
        for below in [true, false] {
            let rig = Rig::new();
            let session = SessionId::random();
            if below {
                put(
                    &rig,
                    HostSession {
                        steps: SessionSteps {
                            launch: 1,
                            capture: 1,
                            ..SessionSteps::default()
                        },
                        sent: Some(2),
                        ..record(session, 1, b(), None)
                    },
                );
            }
            put(
                &rig,
                HostSession {
                    steps: SessionSteps {
                        launch: 1,
                        capture: 1,
                        ..SessionSteps::default()
                    },
                    sent: Some(2),
                    attempts: BTreeMap::from([("send:3".to_owned(), 2)]),
                    ..record(session, 2, d(), Some(FENCE_FAILURE))
                },
            );
            fence_ran(&rig, session, 2, d(), 1, 1);
            step_exited(&rig, session, &SessionStep::Launch(1), 0);
            step_exited(&rig, session, &SessionStep::Capture(1), 0);

            takeover(&rig, session, 3, 4);

            let written = rig.records_by(c());
            let written = written.last().expect("the takeover wrote its record");
            assert_eq!(written.failure, None, "below: {below}, {written:?}");
            assert_eq!(
                (written.sent, written.attempts.get("send:3")),
                (Some(2), Some(&2)),
                "below: {below}, {written:?}"
            );
        }
    }

    #[test]
    fn a_kept_record_whose_writer_s_fence_lists_no_operation_is_warned_of_once_while_settle_waits_on_another_step()
     {
        let logged = Logged::default();
        let _guard = logged.capture();
        let rig = Rig::new();
        let session = SessionId::random();
        put(&rig, record(session, 1, a(), Some(FENCE_FAILURE)));
        for _ in 0..2 {
            rig.vims.when(
                "operation list",
                &keys::session_key(session, &SessionStep::Launch(1), 1),
                Reply::ok(json!([{"id": "op_launch", "status": "running"}]).to_string()),
            );
        }

        takeover(&rig, session, 2, 4);

        let written = rig.records_by(c());
        let written = written.last().expect("the takeover wrote its record");
        assert_eq!(
            written.failure.as_deref(),
            Some(FENCE_FAILURE),
            "{written:?}"
        );
        let warned = logged
            .warnings()
            .into_iter()
            .filter(|line| {
                line.contains(&session.to_string()) && line.contains("lists no operation")
            })
            .count();
        assert_eq!(warned, 1);
    }

    #[test]
    fn a_takeover_with_nothing_to_launch_probes_from_the_attempt_a_dropped_record_copied() {
        let rig = Rig::new();
        let session = SessionId::random();
        put(
            &rig,
            HostSession {
                attempts: BTreeMap::from([("launch:1".to_owned(), 2)]),
                ..record(session, 1, b(), Some(FENCE_FAILURE))
            },
        );
        fence_ran(&rig, session, 1, b(), 1, 1);
        fence_ran(&rig, session, 1, a(), 1, 0);
        fence_never_ran(&rig, session, 1, a(), 2);
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &SessionStep::Launch(1), 1),
            Reply::ok("[]".to_owned()),
        );
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &SessionStep::Launch(1), 2),
            Reply::ok(
                json!([{"id": "op_launch_2", "status": "succeeded", "exitCode": 0}]).to_string(),
            ),
        );
        let mut owner = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 2)
        });

        rig.ticks(&mut owner, c(), 2);

        let written = rig.records_by(c());
        let written = written.first().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert!(
            !matches!(written.state, SessionState::Stuck | SessionState::Failed),
            "{written:?}"
        );
        let sent = keys_sent(&rig);
        for attempt in [1, 2] {
            let key = keys::session_key(session, &SessionStep::Launch(1), attempt);
            assert!(!sent.contains(&key), "a spent key was sent again: {sent:?}");
        }
    }

    fn drained_takeover_probes_from_the_highest_attempt(newer_copied: u32, older_copied: u32) {
        let rig = Rig::new();
        let session = SessionId::random();
        put(
            &rig,
            HostSession {
                attempts: BTreeMap::from([("launch:1".to_owned(), newer_copied)]),
                ..record(session, 2, d(), Some(FENCE_FAILURE))
            },
        );
        put(
            &rig,
            HostSession {
                attempts: BTreeMap::from([("launch:1".to_owned(), older_copied)]),
                ..record(session, 1, b(), Some(FENCE_FAILURE))
            },
        );
        fence_ran(&rig, session, 2, d(), 1, 1);
        fence_ran(&rig, session, 1, b(), 1, 1);
        for attempt in [1, 2] {
            rig.vims.when(
                "operation list",
                &keys::session_key(session, &SessionStep::Launch(1), attempt),
                Reply::ok("[]".to_owned()),
            );
        }
        rig.vims.when(
            "operation list",
            &keys::session_key(session, &SessionStep::Launch(1), 3),
            Reply::ok(
                json!([{"id": "op_launch_3", "status": "succeeded", "exitCode": 0}]).to_string(),
            ),
        );
        let mut owner = Owner::new(Plan {
            launch: None,
            ..factory_plan(session, 3)
        });

        rig.ticks(&mut owner, c(), 2);

        let written = rig.records_by(c());
        let written = written.first().expect("the takeover wrote its record");
        assert_eq!(written.failure, None, "{written:?}");
        assert!(
            !matches!(written.state, SessionState::Stuck | SessionState::Failed),
            "{written:?}"
        );
        let sent = keys_sent(&rig);
        for attempt in [1, 2, 3] {
            let key = keys::session_key(session, &SessionStep::Launch(1), attempt);
            assert!(!sent.contains(&key), "a spent key was sent again: {sent:?}");
        }
    }

    #[test]
    fn a_takeover_that_drops_two_records_probes_from_the_highest_attempt_when_the_older_holds_it() {
        drained_takeover_probes_from_the_highest_attempt(2, 3);
    }

    #[test]
    fn a_takeover_that_drops_two_records_probes_from_the_highest_attempt_when_the_newer_holds_it() {
        drained_takeover_probes_from_the_highest_attempt(3, 2);
    }

    #[test]
    fn a_fence_refused_once_then_ended_by_vims_then_failed_leaves_its_attempt_for_a_takeover_that_drops_it()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let fence = SessionStep::Fence {
            generation: 1,
            machine: a(),
        };
        rig.vims
            .when(
                "exec",
                "foundry-relay-fence",
                Reply::refused("FORBIDDEN", "the member's limit is reached"),
            )
            .when(
                "exec",
                "foundry-relay-fence",
                Reply::ok(
                    json!({
                        "id": "op_fence_2",
                        "status": "failed",
                        "error": {"code": "HOST_COMMAND_TIMEOUT", "message": "ran past its limit"},
                    })
                    .to_string(),
                ),
            )
            .when(
                "exec",
                "foundry-relay-fence",
                Reply::ok(
                    json!({"id": "op_fence_3", "status": "succeeded", "exitCode": 1}).to_string(),
                ),
            )
            .when(
                "operation logs",
                "op_fence_3",
                Reply::ok(format!("{FENCE_FAILURE}\n")),
            );
        let mut loser = Owner::new(factory_plan(session, 1));
        for _ in 0..12 {
            rig.tick(&mut loser, a());
            rig.clock.advance(Duration::from_secs(30));
        }

        let written = rig.records_by(a());
        let written = written
            .last()
            .expect("the losing machine wrote its failure");
        assert_eq!(written.state, SessionState::Stuck, "{written:?}");
        assert_eq!(
            written.attempts.get(&fence.to_string()),
            Some(&3),
            "{written:?}"
        );

        fence_never_ran(&rig, session, 1, a(), 1);
        fence_never_ran(&rig, session, 1, a(), 1);
        takeover(&rig, session, 2, 4);

        let taken = rig.records_by(c());
        let taken = taken.last().expect("the takeover wrote its record");
        assert_eq!(taken.failure, None, "{taken:?}");
        assert_eq!(rig.execs("launch").len(), 1, "settled as if no record");
    }
}

mod relaunch_reads {
    use super::*;

    #[test]
    fn a_relaunch_drops_the_read_sent_before_it_so_the_new_session_is_launched_once() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("fix the flaky test".into()),
            ..factory_plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 4);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 4);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();
        for _ in 0..20 {
            if owner.gone() && owner.reading.is_some() {
                break;
            }
            rig.tick(&mut owner, a());
        }
        assert!(owner.gone() && owner.reading.is_some());

        assert!(owner.relaunch(launch(Kind::Factory {
            effort: "high".into(),
            extra: Vec::new(),
            builder: String::new(),
        })));
        rig.ticks(&mut owner, a(), 6);

        assert!(!owner.gone());
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert_eq!(rig.kept(session).launches, 2);
    }
}

mod resume_reads {
    use super::*;

    #[test]
    fn a_resume_drops_the_read_sent_before_it_so_the_resumed_session_is_launched_once() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = Owner::new(Plan {
            prompt: Some("build it".into()),
            ..plan(session, 1)
        });
        rig.ticks(&mut owner, a(), 4);
        rig.append(session, START);
        rig.ticks(&mut owner, a(), 4);
        rig.vims
            .exec(WS, &kill_exec(&caller(session, 1, a())), "test:gone")
            .unwrap();
        for _ in 0..20 {
            if rig.record(session).unwrap().state == SessionState::Failed && owner.reading.is_some()
            {
                break;
            }
            rig.tick(&mut owner, a());
        }
        assert_eq!(rig.record(session).unwrap().state, SessionState::Failed);
        assert!(owner.reading.is_some());

        owner.resume(&rig.ctx(a())).unwrap();
        rig.ticks(&mut owner, a(), 6);

        assert_ne!(rig.record(session).unwrap().state, SessionState::Failed);
        let launches = rig.execs("launch");
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert_eq!(rig.kept(session).launches, 2);
    }
}

mod project_builder {
    use super::*;

    fn launch_by(builder: &str) -> Launch {
        Launch {
            checkout: "/workspace/widgets".into(),
            model: "opus".into(),
            resume: None,
            kind: Kind::Factory {
                effort: "high".into(),
                extra: Vec::new(),
                builder: builder.into(),
            },
            hooks: "{}".into(),
        }
    }

    #[test]
    fn a_kept_launch_keeps_its_builder_and_is_written_as_before_without_one() {
        let json = serde_json::to_string(&KeptLaunch::from(&launch_by("acme-build"))).unwrap();
        let read = Launch::from(serde_json::from_str::<KeptLaunch>(&json).unwrap());
        assert!(
            matches!(&read.kind, Kind::Factory { builder, .. } if builder == "acme-build"),
            "{json}"
        );
        let plain = serde_json::to_string(&KeptLaunch::from(&launch_by(""))).unwrap();
        assert!(!plain.contains("builder"), "{plain}");
        let read = Launch::from(serde_json::from_str::<KeptLaunch>(&plain).unwrap());
        assert!(matches!(&read.kind, Kind::Factory { builder, .. } if builder.is_empty()));
    }
}
