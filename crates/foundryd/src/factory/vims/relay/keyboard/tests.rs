use std::sync::{Arc, Mutex};

use bytes::Bytes;
use foundry_proto::factory::{HostSession, Keyboard, Power, RunId, SessionTask};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::state::SessionState;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::clock::FakeClock;
use crate::factory::vims::admission::{Asker, Carry};
use crate::factory::vims::relay::keys::SessionStep;
use crate::factory::vims::relay::owner::Plan;
use crate::factory::vims::relay::schedule::{Gate, READ_EVERY};
use crate::factory::vims::relay::scripts::{self, Access, Kind, Launch, attach_exec};
use crate::factory::vims::relay::terminal::View;
use crate::factory::vims::{Call, FakeVims, Vims};
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const WS: &str = "wsp_keyboard";
const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;

fn marked(n: u32) -> String {
    json!({"hook_event_name": "UserPromptSubmit", "marker": n}).to_string()
}

fn stopped(message: &str) -> String {
    json!({"hook_event_name": "Stop", "last_assistant_message": message}).to_string()
}

fn a() -> MachineId {
    MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0001))
}

struct Room;

impl Carry for Room {
    fn carry(&self, _body: &[u8]) -> Result<Answer, CallError> {
        Ok(Answer {
            status: 200,
            body: Bytes::from(json!({"granted": true}).to_string()),
        })
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    vims: Arc<FakeVims>,
    store: Arc<Mutex<Store>>,
    clock: Arc<FakeClock>,
    relay: Arc<Relay>,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::open(dir.path().join("a.db")).unwrap()));
        let vims = Arc::new(FakeVims::new());
        vims.workspace(WS);
        let clock = Arc::new(FakeClock::new());
        let client: Arc<dyn Vims> = vims.clone();
        let relay = Arc::new(Relay::new(
            a(),
            store.clone(),
            dir.path().join("relay"),
            clock.clone(),
            Box::new(move || Some(client.clone())),
            Some(Asker::new(Arc::new(Room))),
            Arc::new(|text: &str| text.to_owned()),
        ));
        Self {
            _dir: dir,
            vims,
            store,
            clock,
            relay,
        }
    }

    fn ticks(&self, n: usize) {
        for _ in 0..n {
            self.clock.advance(READ_EVERY);
            self.relay.tick();
        }
    }

    fn record(&self, session: SessionId) -> HostSession {
        self.store
            .lock()
            .unwrap()
            .newest_host_session(session)
            .unwrap()
            .unwrap()
    }

    fn execs(&self, step: &str) -> Vec<Call> {
        let name = format!("foundry-relay-{step}");
        self.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == "exec" && call.argv().contains(&name))
            .collect()
    }

    fn clients(&self, session: SessionId) -> u32 {
        self.vims.kept_session(WS, session).unwrap().clients
    }

    fn attach(&self, session: SessionId) {
        self.relay
            .with(session, |owner, ctx| {
                ctx.vims
                    .output(WS, &attach_exec(&owner.caller(ctx), Access::ReadOnly))
                    .unwrap();
            })
            .unwrap();
    }

    fn keyboard(&self, session: SessionId) -> Keyboard {
        self.record(session).keyboard
    }

    fn hold(&self, session: SessionId, keyboard: Keyboard) {
        self.relay
            .with(session, |owner, _| owner.set_keyboard(keyboard))
            .unwrap();
    }

    fn gate(&self, session: SessionId, gate: Gate) {
        self.relay
            .with(session, |owner, _| owner.set_gate(gate))
            .unwrap();
    }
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

fn plan(session: SessionId, task: SessionTask) -> Plan {
    let kind = match &task {
        SessionTask::Manual => Kind::Manual,
        SessionTask::Factory { .. } => Kind::Factory {
            effort: "high".into(),
            extra: Vec::new(),
            builder: String::new(),
        },
    };
    Plan {
        session,
        workspace: WorkspaceId(Uuid::from_u128(77)),
        vims: WS.into(),
        project: ProjectId(Uuid::from_u128(5)),
        task,
        generation: 1,
        vcpu: 4,
        power: Power::Running,
        launch: Some(launch(kind)),
        prompt: None,
    }
}

fn factory() -> SessionTask {
    SessionTask::Factory {
        run: RunId::new("original-solutions/foundry", 800, 1).unwrap(),
    }
}

fn idle_as(rig: &Rig, task: SessionTask) -> SessionId {
    let session = SessionId::random();
    rig.relay.own(plan(session, task));
    rig.ticks(2);
    rig.vims.append(WS, session, START);
    rig.ticks(3);
    assert_eq!(rig.record(session).state, SessionState::Idle);
    session
}

fn idle(rig: &Rig) -> SessionId {
    idle_as(rig, factory())
}

fn sent_and_settled(rig: &Rig, session: SessionId, n: u32) {
    rig.relay
        .with(session, |owner, _| {
            owner.send(n, format!("[foundry message {n}] go"), None);
        })
        .unwrap();
    rig.ticks(1);
    rig.vims.append(WS, session, &marked(n));
    rig.vims.append(WS, session, &stopped("done"));
    rig.ticks(3);
    assert_eq!(rig.record(session).sent, Some(u64::from(n)));
    assert_eq!(rig.record(session).state, SessionState::Idle);
}

fn refused(answer: Result<impl std::fmt::Debug, Refusal>) -> String {
    match answer {
        Err(Refusal::Refused(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

fn held(rig: &Rig, session: SessionId) -> Keyboard {
    rig.relay
        .with(session, |owner, _| owner.session.keyboard)
        .unwrap()
}

fn fence_exits(rig: &Rig, code: i32) {
    rig.vims.when(
        "operation logs",
        "op_fence",
        crate::factory::vims::Reply::ok("tmux: no server"),
    );
    rig.vims.when(
        "exec",
        "foundry-relay-fence",
        crate::factory::vims::Reply::ok(
            json!({"id": "op_fence", "status": "succeeded", "exitCode": code}).to_string(),
        ),
    );
}

mod take_over {
    use super::*;

    #[test]
    fn take_over_on_an_idle_building_session_writes_person_and_a_terminal_turns_read_write() {
        let rig = Rig::new();
        let session = idle(&rig);
        let view = View::open(&rig.relay, session).unwrap();
        assert_eq!(view.access(), Some(Access::ReadOnly));

        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));

        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(view.access(), Some(Access::ReadWrite));
    }

    #[test]
    fn take_over_while_the_session_works_is_taken_too() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay
            .with(session, |owner, _| owner.set_state(SessionState::Working))
            .unwrap();

        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));
        assert_eq!(rig.keyboard(session), Keyboard::Person);
    }

    #[test]
    fn take_over_is_not_offered_while_the_build_is_at_rest_for_its_gate() {
        let rig = Rig::new();
        let session = idle(&rig);
        for gate in [Gate::Waiting, Gate::Paused] {
            rig.gate(session, gate);
            let reason = refused(rig.relay.take_over(session));
            assert!(reason.contains("at rest"), "{reason}");
            assert_eq!(rig.keyboard(session), Keyboard::Factory);
        }
    }

    #[test]
    fn take_over_waits_for_a_queued_send_and_for_one_awaiting_its_marker_then_takes() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay
            .with(session, |owner, _| {
                owner.send(1, "[foundry message 1] go".into(), None);
            })
            .unwrap();

        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Waiting));
        assert_eq!(rig.keyboard(session), Keyboard::Factory);

        rig.ticks(3);
        assert_eq!(rig.record(session).sent, Some(1));
        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Waiting));
        assert_eq!(rig.keyboard(session), Keyboard::Factory);

        rig.vims.append(WS, session, &marked(1));
        rig.vims.append(WS, session, &stopped("done"));
        rig.ticks(3);

        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));
        assert_eq!(rig.keyboard(session), Keyboard::Person);
    }

    #[test]
    fn take_over_is_refused_on_a_manual_session_and_on_an_ended_one() {
        let rig = Rig::new();
        let manual = idle_as(&rig, SessionTask::Manual);
        let reason = refused(rig.relay.take_over(manual));
        assert!(reason.contains("manual"), "{reason}");

        let ended = idle(&rig);
        rig.relay
            .with(ended, |owner, _| owner.set_state(SessionState::Finished))
            .unwrap();
        let reason = refused(rig.relay.take_over(ended));
        assert!(reason.contains("ended"), "{reason}");
        assert_eq!(rig.keyboard(ended), Keyboard::Factory);
    }

    #[test]
    fn take_over_again_is_taken_and_during_a_hand_back_is_refused() {
        let rig = Rig::new();
        let session = idle(&rig);
        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));
        let version = rig.record(session);
        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));
        assert_eq!(rig.record(session), version);

        rig.relay.hand_back(session).unwrap();
        let reason = refused(rig.relay.take_over(session));
        assert!(reason.contains("handed back"), "{reason}");
    }

    #[test]
    fn take_over_waits_while_the_owner_rechecks_and_keeps_the_factory_keyboard() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay
            .with(session, |owner, _| owner.recheck = true)
            .unwrap();

        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Waiting));
        assert_eq!(rig.keyboard(session), Keyboard::Factory);
    }

    #[test]
    fn take_over_is_refused_while_the_factory_is_halted() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay
            .with(session, |owner, _| owner.set_halted(true))
            .unwrap();

        let reason = refused(rig.relay.take_over(session));
        assert!(reason.contains("at rest"), "{reason}");
        assert_eq!(rig.keyboard(session), Keyboard::Factory);
    }

    #[test]
    fn take_over_of_a_stored_session_this_relay_does_not_own_says_it_is_not_here() {
        let rig = Rig::new();
        let session = idle(&rig);
        let record = rig.record(session);
        let other = Rig::new();
        other
            .store
            .lock()
            .unwrap()
            .apply_factory(
                &foundry_proto::factory::FactoryRecord {
                    owner: a(),
                    version: 1,
                    body: foundry_proto::factory::FactoryBody::HostSession(record),
                },
                a(),
            )
            .unwrap();

        let reason = refused(other.relay.take_over(session));
        assert!(reason.contains("not running on this machine"), "{reason}");
        let reason = refused(other.relay.hand_back(session));
        assert!(reason.contains("not running on this machine"), "{reason}");
    }

    #[test]
    fn take_over_of_a_session_still_settling_is_refused() {
        let rig = Rig::new();
        let session = SessionId::random();
        rig.relay.own(plan(session, factory()));

        let reason = refused(rig.relay.take_over(session));
        assert!(reason.contains("settling"), "{reason}");
    }

    #[test]
    fn take_over_of_a_session_nobody_knows_is_unknown() {
        let rig = Rig::new();
        assert_eq!(
            rig.relay.take_over(SessionId::random()),
            Err(Refusal::Unknown("no such session".into()))
        );
    }
    #[test]
    fn take_over_the_store_refuses_is_refused_and_the_factory_keeps_the_keyboard() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.store.lock().unwrap().refuse_writes(true);

        let reason = refused(rig.relay.take_over(session));

        assert!(reason.contains("could not be stored"), "{reason}");
        assert_eq!(held(&rig, session), Keyboard::Factory);
        rig.store.lock().unwrap().refuse_writes(false);
        rig.ticks(3);
        assert_eq!(rig.keyboard(session), Keyboard::Factory);
        assert_eq!(held(&rig, session), Keyboard::Factory);
    }
}

mod hand_back {
    use super::*;

    #[test]
    fn hand_back_writes_handing_back_with_the_newest_message_sent() {
        let rig = Rig::new();
        let session = idle(&rig);
        sent_and_settled(&rig, session, 1);
        sent_and_settled(&rig, session, 2);
        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 2 });
    }

    #[test]
    fn hand_back_with_nothing_sent_targets_zero() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 0 });
    }

    #[test]
    fn hand_back_is_refused_while_the_factory_holds_the_keyboard_and_on_a_manual_session() {
        let rig = Rig::new();
        let session = idle(&rig);
        let reason = refused(rig.relay.hand_back(session));
        assert!(reason.contains("factory holds the keyboard"), "{reason}");
        assert_eq!(rig.keyboard(session), Keyboard::Factory);

        let manual = idle_as(&rig, SessionTask::Manual);
        refused(rig.relay.hand_back(manual));
    }

    #[test]
    fn hand_back_again_changes_nothing() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        rig.relay.hand_back(session).unwrap();
        let fences = rig.execs("fence").len();
        let record = rig.record(session);

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.record(session), record);
        assert_eq!(rig.execs("fence").len(), fences);
    }

    #[test]
    fn hand_back_detaches_every_client_with_a_new_keyed_fence_each_time() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        rig.attach(session);
        rig.attach(session);
        assert_eq!(rig.clients(session), 2);
        let before = rig.execs("fence");

        rig.relay.hand_back(session).unwrap();
        rig.ticks(1);

        assert_eq!(rig.clients(session), 0);
        let first = rig.execs("fence");
        assert_eq!(first.len(), before.len() + 1);

        rig.hold(session, Keyboard::Person);
        rig.attach(session);
        assert_eq!(rig.clients(session), 1);
        rig.relay.hand_back(session).unwrap();
        rig.ticks(1);

        assert_eq!(rig.clients(session), 0);
        let second = rig.execs("fence");
        assert_eq!(second.len(), before.len() + 2);
        let keys: Vec<_> = second
            .iter()
            .map(|call| call.key().unwrap().to_owned())
            .collect();
        let unique: std::collections::BTreeSet<_> = keys.iter().collect();
        assert_eq!(unique.len(), keys.len(), "{keys:?}");
    }

    #[test]
    fn hand_back_with_no_terminal_open_reads_the_journal_exactly_once() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        let before = rig.execs("read").len();
        rig.ticks(4);
        assert_eq!(rig.execs("read").len() - before, 0, "nothing handed back");

        rig.relay.hand_back(session).unwrap();
        rig.ticks(4);

        assert_eq!(rig.execs("read").len() - before, 1);
    }

    #[test]
    fn a_terminal_open_during_a_hand_back_is_read_only() {
        let rig = Rig::new();
        let session = idle(&rig);
        let view = View::open(&rig.relay, session).unwrap();
        rig.relay.take_over(session).unwrap();
        assert_eq!(view.access(), Some(Access::ReadWrite));

        rig.relay.hand_back(session).unwrap();

        assert_eq!(view.access(), Some(Access::ReadOnly));
        let reopened = View::open(&rig.relay, session).unwrap();
        assert_eq!(reopened.access(), Some(Access::ReadOnly));
    }

    #[test]
    fn hand_back_of_an_asleep_session_writes_handing_back_and_runs_no_fence() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        rig.relay
            .with(session, |owner, _| owner.session.power = Power::Asleep)
            .unwrap();
        let fences = rig.execs("fence").len();

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 0 });
        assert_eq!(rig.execs("fence").len(), fences);
    }

    #[test]
    fn a_fence_that_answers_not_owner_overtakes_the_owner() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        let other = scripts::Caller::new(
            session,
            scripts::Owner {
                generation: 2,
                machine: MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0002)),
            },
        );
        rig.vims.output(WS, &scripts::fence_exec(&other)).unwrap();

        rig.relay.hand_back(session).unwrap();
        rig.ticks(1);

        let standing = rig
            .relay
            .with(session, |owner, _| owner.standing())
            .unwrap();
        assert_eq!(
            standing,
            crate::factory::vims::relay::owner::Standing::Overtaken
        );
    }

    #[test]
    fn hand_back_from_an_owner_that_was_overtaken_is_refused_and_runs_no_fence() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        let other = scripts::Caller::new(
            session,
            scripts::Owner {
                generation: 2,
                machine: MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0002)),
            },
        );
        rig.vims.output(WS, &scripts::fence_exec(&other)).unwrap();
        rig.relay.hand_back(session).unwrap();
        rig.ticks(1);
        let stored = rig.keyboard(session);
        rig.relay
            .with(session, |owner, _| {
                owner.session.keyboard = Keyboard::Person
            })
            .unwrap();
        let fences = rig.execs("fence").len();

        let reason = refused(rig.relay.hand_back(session));

        assert!(reason.contains("settling"), "{reason}");
        assert_eq!(rig.keyboard(session), stored);
        assert_eq!(rig.execs("fence").len(), fences);
    }

    #[test]
    fn hand_back_of_a_session_nobody_knows_is_unknown() {
        let rig = Rig::new();
        assert_eq!(
            rig.relay.hand_back(SessionId::random()),
            Err(Refusal::Unknown("no such session".into()))
        );
    }

    #[test]
    fn hand_back_the_store_refuses_is_refused_runs_no_fence_and_the_person_keeps_the_keyboard() {
        let rig = Rig::new();
        let session = idle(&rig);
        rig.relay.take_over(session).unwrap();
        let fences = rig.execs("fence").len();
        rig.store.lock().unwrap().refuse_writes(true);

        let reason = refused(rig.relay.hand_back(session));

        assert!(reason.contains("could not be stored"), "{reason}");
        assert_eq!(rig.execs("fence").len(), fences);
        assert_eq!(held(&rig, session), Keyboard::Person);
        rig.store.lock().unwrap().refuse_writes(false);
        rig.ticks(3);
        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
    }

    #[test]
    fn hand_back_whose_fence_is_still_running_writes_handing_back() {
        let rig = Rig::new();
        let session = idle(&rig);
        sent_and_settled(&rig, session, 1);
        rig.relay.take_over(session).unwrap();
        rig.attach(session);
        rig.vims.when(
            "exec",
            "foundry-relay-fence",
            crate::factory::vims::Reply::ok(
                json!({"id": "op_fence", "status": "running"}).to_string(),
            ),
        );

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(held(&rig, session), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn hand_back_whose_fence_fails_is_refused_and_the_person_keeps_the_keyboard_until_it_is_tried_again()
     {
        let rig = Rig::new();
        let session = idle(&rig);
        sent_and_settled(&rig, session, 1);
        rig.relay.take_over(session).unwrap();
        rig.attach(session);
        fence_exits(&rig, 1);

        let reason = refused(rig.relay.hand_back(session));

        assert!(reason.contains("could not be detached"), "{reason}");
        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
        assert_eq!(rig.clients(session), 1);

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(rig.clients(session), 0);
    }
}

mod detach {
    use std::time::Duration;

    use super::*;
    use crate::factory::vims::Reply;
    use crate::factory::vims::relay::owner::{REFUSED_WAIT, Standing};

    type Keyed = (u32, Option<Duration>, Option<Option<String>>);

    fn fence() -> SessionStep {
        SessionStep::Fence {
            generation: 1,
            machine: a(),
        }
    }

    fn fenced(rig: &Rig, session: SessionId) -> (Keyed, Power) {
        rig.relay
            .with(session, |owner, _| (owner.keyed(&fence()), owner.power()))
            .unwrap()
    }

    fn taken(rig: &Rig) -> SessionId {
        let session = idle(rig);
        sent_and_settled(rig, session, 1);
        rig.relay.take_over(session).unwrap();
        rig.attach(session);
        session
    }

    fn detach_answers(rig: &Rig, reply: Reply) {
        rig.vims.when("exec", "foundry-relay-fence", reply);
    }

    fn detach_runs(rig: &Rig) {
        detach_answers(
            rig,
            Reply::ok(json!({"id": "op_detach", "status": "running"}).to_string()),
        );
    }

    fn detach_exits(rig: &Rig, code: i32) {
        rig.vims.when(
            "operation show",
            "op_detach",
            Reply::ok(
                json!({"id": "op_detach", "status": "succeeded", "exitCode": code}).to_string(),
            ),
        );
    }

    fn detach_failed() -> Reply {
        Reply::ok(
            json!({
                "id": "op_detach",
                "status": "failed",
                "error": {"code": "HOST_COMMAND_TIMEOUT", "message": "timed out"}
            })
            .to_string(),
        )
    }

    fn detach_keys(rig: &Rig) -> Vec<String> {
        rig.execs("fence")
            .iter()
            .filter_map(|call| call.key())
            .filter(|key| key.contains(":detach:"))
            .map(str::to_owned)
            .collect()
    }

    fn restarted(rig: &Rig, session: SessionId) {
        lock(&rig.relay.owners).remove(&session);
        rig.relay.own(plan(session, factory()));
        rig.ticks(4);
    }

    fn regained(rig: &Rig, session: SessionId) {
        rig.relay
            .with(session, |owner, ctx| {
                owner.write_keyboard(ctx, Keyboard::Factory);
            })
            .unwrap();
        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));
    }

    fn handed_back_and_detached(rig: &Rig, session: SessionId) {
        rig.attach(session);
        rig.relay.hand_back(session).unwrap();
        rig.ticks(1);
        assert_eq!(rig.clients(session), 0);
        regained(rig, session);
    }

    fn shows(rig: &Rig) -> usize {
        rig.vims
            .calls()
            .into_iter()
            .filter(|call| {
                call.command() == "operation show" && call.argv().contains(&"op_detach".to_owned())
            })
            .count()
    }

    fn first_detach_listed(rig: &Rig, operations: serde_json::Value) {
        rig.vims.when(
            "operation list",
            &format!(":detach:1:{}:1", a()),
            Reply::ok(operations.to_string()),
        );
    }

    fn refused_and_kept(rig: &Rig, session: SessionId, reply: Reply, said: &str) {
        let before = fenced(rig, session);
        detach_answers(rig, reply);

        let reason = refused(rig.relay.hand_back(session));

        assert!(reason.contains("could not be detached"), "{reason}");
        assert!(reason.contains(said), "{reason}");
        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(rig, session), Keyboard::Person);
        assert_eq!(rig.clients(session), 1);
        assert_eq!(fenced(rig, session), before);
    }

    #[test]
    fn a_detach_is_keyed_as_its_own_step_and_not_as_the_fence() {
        let rig = Rig::new();
        let session = taken(&rig);
        let before = rig.execs("fence").len();

        rig.relay.hand_back(session).unwrap();

        let calls = rig.execs("fence");
        let detach = calls[before..]
            .iter()
            .map(|call| call.key().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(detach.len(), 1, "{detach:?}");
        assert!(
            detach[0].contains(&format!(":detach:1:{}:", a())),
            "{detach:?}"
        );
        assert!(
            calls[..before]
                .iter()
                .all(|call| !call.key().unwrap().contains(":detach:"))
        );
    }

    #[test]
    fn a_detach_refused_on_a_precondition_is_answered_with_the_reason_and_leaves_the_fence_and_power_alone()
     {
        let rig = Rig::new();
        let session = taken(&rig);
        refused_and_kept(
            &rig,
            session,
            Reply::refused("PRECONDITION_FAILED", "the workspace is not running"),
            "the workspace is not running",
        );
        assert_eq!(fenced(&rig, session).1, Power::Running);
    }

    #[test]
    fn a_detach_refused_otherwise_is_answered_with_the_reason_and_leaves_the_fence_alone() {
        let rig = Rig::new();
        let session = taken(&rig);
        refused_and_kept(
            &rig,
            session,
            Reply::refused("INVALID_ARGUMENT", "no such command"),
            "no such command",
        );
    }

    #[test]
    fn a_detach_vims_could_not_run_is_answered_with_the_reason() {
        let rig = Rig::new();
        let session = taken(&rig);
        refused_and_kept(
            &rig,
            session,
            Reply::not_run("vims went away"),
            "vims went away",
        );
    }

    #[test]
    fn a_detach_that_times_out_is_running_and_leaves_the_fence_and_power_alone() {
        let rig = Rig::new();
        let session = taken(&rig);
        let before = fenced(&rig, session);
        detach_answers(&rig, Reply::timeout());

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(fenced(&rig, session), before);
        rig.ticks(3);
        assert_eq!(fenced(&rig, session), before);
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(rig.clients(session), 0);
        let keys = detach_keys(&rig);
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert_eq!(keys[0], keys[1]);
        assert!(keys[0].contains(&format!(":detach:1:{}:", a())), "{keys:?}");
    }

    #[test]
    fn a_hand_back_while_a_refused_detach_is_held_is_answered_at_once_and_runs_nothing() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_answers(&rig, Reply::refused("INVALID_ARGUMENT", "no such command"));
        refused(rig.relay.hand_back(session));
        let fences = rig.execs("fence").len();

        let reason = refused(rig.relay.hand_back(session));

        assert!(reason.contains("could not be detached"), "{reason}");
        assert_eq!(rig.execs("fence").len(), fences);
        assert_eq!(rig.keyboard(session), Keyboard::Person);

        rig.clock.advance(REFUSED_WAIT);
        rig.relay.hand_back(session).unwrap();
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(rig.clients(session), 0);
    }

    #[test]
    fn a_hand_back_of_an_asleep_session_while_a_refused_detach_is_held_needs_no_detach() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_answers(&rig, Reply::refused("INVALID_ARGUMENT", "no such command"));
        refused(rig.relay.hand_back(session));
        rig.relay
            .with(session, |owner, _| owner.session.power = Power::Asleep)
            .unwrap();
        let fences = rig.execs("fence").len();

        rig.relay.hand_back(session).unwrap();

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(held(&rig, session), Keyboard::HandingBack { target: 1 });
        assert_eq!(rig.execs("fence").len(), fences);
    }

    #[test]
    fn a_running_detach_is_read_each_tick_until_it_exits_and_one_that_fails_gives_the_keyboard_back()
     {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();
        rig.ticks(2);
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });

        detach_exits(&rig, 1);
        rig.ticks(2);

        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
        assert_eq!(shows(&rig), 3);
    }

    #[test]
    fn a_running_detach_that_exits_zero_leaves_the_keyboard_handing_back() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();

        detach_exits(&rig, 0);
        rig.ticks(3);

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(shows(&rig), 1);
    }

    #[test]
    fn a_running_detach_that_answers_not_owner_overtakes_the_owner() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();

        detach_exits(&rig, scripts::EXIT_NOT_OWNER);
        rig.ticks(1);

        let standing = rig
            .relay
            .with(session, |owner, _| owner.standing())
            .unwrap();
        assert_eq!(standing, Standing::Overtaken);
    }

    #[test]
    fn a_failed_detach_whose_write_back_the_store_refuses_is_written_on_a_later_tick() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();
        detach_exits(&rig, 1);
        rig.store.lock().unwrap().refuse_writes(true);

        rig.ticks(1);

        assert_eq!(held(&rig, session), Keyboard::Person);
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        rig.store.lock().unwrap().refuse_writes(false);
        rig.ticks(2);
        assert_eq!(rig.keyboard(session), Keyboard::Person);
    }

    #[test]
    fn a_running_detach_that_ends_with_no_exit_code_gives_the_keyboard_back() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();

        rig.vims
            .when("operation show", "op_detach", detach_failed());
        rig.ticks(2);

        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
        assert_eq!(shows(&rig), 1);
    }

    #[test]
    fn a_detach_that_ends_with_no_exit_code_inside_the_call_is_answered_with_the_reason() {
        let rig = Rig::new();
        let session = taken(&rig);
        refused_and_kept(&rig, session, detach_failed(), "HOST_COMMAND_TIMEOUT");
    }

    #[test]
    fn a_send_queued_before_take_over_is_not_typed_while_the_detach_runs() {
        let rig = Rig::new();
        let session = idle(&rig);
        sent_and_settled(&rig, session, 1);
        rig.relay
            .with(session, |owner, _| {
                owner.set_state(SessionState::Working);
                owner.send(2, "[foundry message 2] go".into(), None);
            })
            .unwrap();
        assert_eq!(rig.relay.take_over(session), Ok(TakeOver::Taken));
        rig.attach(session);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();
        rig.vims.append(WS, session, &stopped("the person's turn"));
        let sends = rig.execs("send").len();

        rig.ticks(3);

        assert_eq!(rig.record(session).state, SessionState::Idle);
        assert_eq!(rig.execs("send").len(), sends);

        detach_exits(&rig, 0);
        rig.ticks(2);

        assert_eq!(rig.execs("send").len(), sends + 1);
    }

    #[test]
    fn a_restarted_owner_gives_the_keyboard_back_when_the_detach_it_finds_exited_non_zero() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();
        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "succeeded", "exitCode": 1}]),
        );

        restarted(&rig, session);

        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
    }

    #[test]
    fn a_restarted_owner_gives_the_keyboard_back_when_the_detach_it_finds_ended_with_no_exit_code()
    {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();
        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "failed", "error": "timed out"}]),
        );

        restarted(&rig, session);

        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
    }

    #[test]
    fn a_restarted_owner_keeps_handing_back_when_the_detach_it_finds_answered_not_owner() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_runs(&rig);
        rig.relay.hand_back(session).unwrap();
        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "succeeded", "exitCode": scripts::EXIT_NOT_OWNER}]),
        );

        restarted(&rig, session);

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn a_restarted_owner_keeps_a_hand_back_made_while_not_running_after_an_earlier_detach_failed() {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_answers(
            &rig,
            Reply::ok(json!({"id": "op_detach", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        refused(rig.relay.hand_back(session));
        rig.relay
            .with(session, |owner, _| owner.session.power = Power::Asleep)
            .unwrap();
        rig.relay.hand_back(session).unwrap();
        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "succeeded", "exitCode": 1}]),
        );

        restarted(&rig, session);

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn a_restarted_owner_runs_the_detach_no_one_ran_for_the_hand_back() {
        let rig = Rig::new();
        let session = taken(&rig);
        let step = SessionStep::Detach {
            generation: 1,
            machine: a(),
        };
        rig.relay
            .with(session, |owner, ctx| {
                owner.write(ctx, |record| {
                    record.keyboard = Keyboard::HandingBack { target: 1 };
                    record.attempts.insert(step.to_string(), 1);
                })
            })
            .unwrap();

        restarted(&rig, session);

        let keys = detach_keys(&rig);
        assert_eq!(keys.len(), 1, "{keys:?}");
        assert!(
            keys[0].ends_with(&format!(":detach:1:{}:1", a())),
            "{keys:?}"
        );
        assert_eq!(rig.clients(session), 0);
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(held(&rig, session), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn a_restarted_owner_runs_a_new_detach_for_a_hand_back_made_asleep_then_woken_after_an_earlier_detach_failed()
     {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_answers(
            &rig,
            Reply::ok(json!({"id": "op_detach", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        refused(rig.relay.hand_back(session));
        rig.relay
            .with(session, |owner, _| owner.session.power = Power::Asleep)
            .unwrap();
        rig.relay.hand_back(session).unwrap();
        rig.relay
            .with(session, |owner, ctx| {
                owner.write(ctx, |record| record.power = Power::Running)
            })
            .unwrap();
        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "succeeded", "exitCode": 1}]),
        );

        restarted(&rig, session);

        let keys = detach_keys(&rig);
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(keys[1].ends_with(":2"), "{keys:?}");
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(held(&rig, session), Keyboard::HandingBack { target: 1 });
    }

    fn restarted_while_the_detach_runs(rig: &Rig) -> SessionId {
        let session = taken(rig);
        detach_runs(rig);
        rig.relay.hand_back(session).unwrap();
        first_detach_listed(rig, json!([{"id": "op_detach", "status": "running"}]));

        restarted(rig, session);

        assert_eq!(detach_keys(rig).len(), 1);
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        session
    }

    #[test]
    fn a_restarted_owner_waits_for_a_running_detach_and_gives_the_keyboard_back_when_it_exits_non_zero()
     {
        let rig = Rig::new();
        let session = restarted_while_the_detach_runs(&rig);

        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "succeeded", "exitCode": 1}]),
        );
        rig.ticks(2);

        assert_eq!(detach_keys(&rig).len(), 1);
        assert_eq!(rig.keyboard(session), Keyboard::Person);
        assert_eq!(held(&rig, session), Keyboard::Person);
    }

    #[test]
    fn a_restarted_owner_waits_for_a_running_detach_and_keeps_handing_back_when_it_exits_zero() {
        let rig = Rig::new();
        let session = restarted_while_the_detach_runs(&rig);

        first_detach_listed(
            &rig,
            json!([{"id": "op_detach", "status": "succeeded", "exitCode": 0}]),
        );
        rig.ticks(2);

        assert_eq!(detach_keys(&rig).len(), 1);
        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
        assert_eq!(held(&rig, session), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn a_restarted_owner_keeps_handing_back_when_the_detach_it_finds_exited_zero() {
        let rig = Rig::new();
        let session = taken(&rig);
        rig.relay.hand_back(session).unwrap();
        assert_eq!(rig.clients(session), 0);

        restarted(&rig, session);

        assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn a_detach_that_could_not_run_goes_again_under_its_attempt_and_a_restarted_owner_reuses_no_key()
     {
        let rig = Rig::new();
        let session = taken(&rig);
        detach_answers(&rig, Reply::not_run("vims went away"));
        refused(rig.relay.hand_back(session));
        rig.clock.advance(REFUSED_WAIT);
        handed_back_and_detached(&rig, session);
        assert_eq!(detach_keys(&rig).len(), 2);
        assert_eq!(detach_keys(&rig)[0], detach_keys(&rig)[1]);

        restarted(&rig, session);
        handed_back_and_detached(&rig, session);
        handed_back_and_detached(&rig, session);

        let keys = detach_keys(&rig);
        let mut distinct = keys[1..].to_vec();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), keys.len() - 1, "{keys:?}");
    }

    #[test]
    fn a_refused_detach_writes_the_attempt_the_next_one_goes_under_and_a_restarted_owner_starts_there()
     {
        let rig = Rig::new();
        let session = taken(&rig);
        let name = SessionStep::Detach {
            generation: 1,
            machine: a(),
        }
        .to_string();
        detach_answers(&rig, Reply::refused("INVALID_ARGUMENT", "no such command"));
        refused(rig.relay.hand_back(session));

        assert_eq!(rig.record(session).attempts.get(&name), Some(&2));

        restarted(&rig, session);
        rig.clock.advance(REFUSED_WAIT);
        handed_back_and_detached(&rig, session);

        let keys = detach_keys(&rig);
        assert!(keys[1].ends_with(":2"), "{keys:?}");
        assert_eq!(rig.record(session).attempts.get(&name), Some(&2));
    }

    mod keyed_runner {
        use super::*;

        fn goes_again_at_once(rig: &Rig, session: SessionId) {
            detach_runs(rig);

            rig.relay.hand_back(session).unwrap();

            assert_eq!(rig.keyboard(session), Keyboard::HandingBack { target: 1 });
            let keys = detach_keys(rig);
            assert_eq!(keys.len(), 2, "{keys:?}");
            assert!(keys[0].ends_with(":1"), "{keys:?}");
            assert!(keys[1].ends_with(":2"), "{keys:?}");
        }

        #[test]
        fn a_hand_back_right_after_a_detach_vims_could_not_run_is_held_and_runs_nothing() {
            let rig = Rig::new();
            let session = taken(&rig);
            detach_answers(&rig, Reply::not_run("vims went away"));
            refused(rig.relay.hand_back(session));
            let fences = rig.execs("fence").len();

            let reason = refused(rig.relay.hand_back(session));

            assert!(reason.contains("vims went away"), "{reason}");
            assert_eq!(rig.execs("fence").len(), fences);
            assert_eq!(rig.keyboard(session), Keyboard::Person);
        }

        #[test]
        fn a_hand_back_right_after_a_detach_that_ended_with_no_exit_code_runs_a_new_detach() {
            let rig = Rig::new();
            let session = taken(&rig);
            detach_answers(&rig, detach_failed());
            refused(rig.relay.hand_back(session));

            goes_again_at_once(&rig, session);
        }

        #[test]
        fn a_hand_back_right_after_a_detach_that_exited_non_zero_runs_a_new_detach() {
            let rig = Rig::new();
            let session = taken(&rig);
            detach_answers(
                &rig,
                Reply::ok(
                    json!({"id": "op_detach", "status": "succeeded", "exitCode": 1}).to_string(),
                ),
            );
            refused(rig.relay.hand_back(session));

            goes_again_at_once(&rig, session);
        }
    }
}
