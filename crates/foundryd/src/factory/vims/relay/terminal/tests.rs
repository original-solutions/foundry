use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::factory::{Keyboard, Power, RunId, SessionTask};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::state::SessionState;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::clock::FakeClock;
use crate::factory::vims::admission::{Asker, Carry};
use crate::factory::vims::relay::owner::Plan;
use crate::factory::vims::relay::schedule::{Action, Facts, Gate, Need, READ_EVERY, Schedule};
use crate::factory::vims::relay::scripts::{Kind, Launch};
use crate::factory::vims::{Call, FakeVims, Reply, Vims};
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const WS: &str = "wsp_view";
const FULL: &str = "Vims is full: 8 of 8 vCPU in use";

struct Room {
    granted: Mutex<bool>,
    asked: Mutex<Vec<String>>,
}

impl Carry for Room {
    fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
        self.asked
            .lock()
            .unwrap()
            .push(String::from_utf8_lossy(body).into_owned());
        let reply = if *self.granted.lock().unwrap() {
            json!({"granted": true})
        } else {
            json!({"granted": false, "reason": FULL})
        };
        Ok(Answer {
            status: 200,
            body: Bytes::from(reply.to_string()),
        })
    }
}

fn me() -> MachineId {
    MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0001))
}

struct SlowHold {
    inner: Arc<FakeVims>,
    slow: Arc<std::sync::atomic::AtomicBool>,
}

impl Vims for SlowHold {
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        if call.command() == "hold" && self.slow.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(3));
        }
        self.inner.call(call)
    }

    fn tty(&self, workspace: &str, exec: &crate::factory::vims::Exec) -> Result<Tty, VimsError> {
        self.inner.tty(workspace, exec)
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    vims: Arc<FakeVims>,
    slow_hold: Arc<std::sync::atomic::AtomicBool>,
    clock: Arc<FakeClock>,
    room: Arc<Room>,
    relay: Arc<Relay>,
}

fn plan(session: SessionId, task: SessionTask, power: Power) -> Plan {
    Plan {
        session,
        workspace: WorkspaceId(Uuid::from_u128(77)),
        vims: WS.into(),
        project: ProjectId(Uuid::from_u128(5)),
        task,
        generation: 1,
        vcpu: 4,
        power,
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

fn factory() -> SessionTask {
    SessionTask::Factory {
        run: RunId::new("original-solutions/foundry", 794, 1).unwrap(),
    }
}

impl Rig {
    fn new() -> Self {
        Self::with(true)
    }

    fn with(listed: bool) -> Self {
        Self::build(listed, true)
    }

    fn build(listed: bool, holds: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::open(dir.path().join("a.db")).unwrap()));
        let vims = Arc::new(FakeVims::new());
        if listed {
            vims.workspace(WS);
        }
        for _ in 0..16 {
            if holds {
                vims.on("hold", crate::factory::vims::Reply::ok("{}"));
            }
        }
        let clock = Arc::new(FakeClock::new());
        let room = Arc::new(Room {
            granted: Mutex::new(true),
            asked: Mutex::new(Vec::new()),
        });
        let slow_hold = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let client: Arc<dyn Vims> = Arc::new(SlowHold {
            inner: vims.clone(),
            slow: slow_hold.clone(),
        });
        let relay = Arc::new(Relay::new(
            me(),
            store,
            dir.path().join("relay"),
            clock.clone(),
            Box::new(move || Some(client.clone())),
            Some(Asker::new(room.clone())),
            Arc::new(|text: &str| text.to_owned()),
        ));
        Self {
            _dir: dir,
            vims,
            slow_hold,
            clock,
            room,
            relay,
        }
    }

    fn session(&self, task: SessionTask, power: Power) -> SessionId {
        let session = SessionId::random();
        self.relay.own(plan(session, task, power));
        for _ in 0..4 {
            self.tick();
        }
        session
    }

    fn tick(&self) {
        self.clock.advance(READ_EVERY);
        self.relay.tick();
    }

    fn calls(&self, command: &str) -> Vec<Call> {
        self.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == command)
            .collect()
    }

    fn launches(&self) -> usize {
        self.calls("exec")
            .iter()
            .filter(|call| call.argv().iter().any(|arg| arg.contains("launch")))
            .count()
    }

    fn holds(&self) -> usize {
        self.calls("hold").len()
    }

    fn screen(&self, session: SessionId) -> PathBuf {
        self.relay
            .with(session, |owner, ctx| owner.screen(ctx))
            .unwrap()
    }
}

mod looking {
    use super::*;

    #[test]
    fn a_sleeping_workspace_with_the_room_full_waits_with_the_reason_and_runs_no_exec() {
        let rig = Rig::new();
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        let session = rig.session(SessionTask::Manual, Power::Asleep);
        let execs = rig.calls("exec").len();
        let view = View::open(&rig.relay, session).unwrap();

        rig.tick();
        rig.tick();

        match view.look() {
            Look::Wait { reason, .. } => assert_eq!(reason.as_deref(), Some(FULL)),
            other => panic!("{other:?}"),
        }
        assert!(rig.calls("start").is_empty());
        assert!(rig.vims.ttys().is_empty());
        assert_eq!(rig.calls("exec").len(), execs);
    }

    #[test]
    fn a_sleeping_workspace_with_room_granted_starts_and_the_look_then_attaches() {
        let rig = Rig::new();
        rig.vims.sleep(WS);
        let session = rig.session(SessionTask::Manual, Power::Asleep);
        let view = View::open(&rig.relay, session).unwrap();

        for _ in 0..4 {
            rig.tick();
        }

        assert_eq!(rig.calls("start").len(), 1);
        assert!(
            matches!(view.look(), Look::Attach { .. }),
            "{:?}",
            view.look()
        );
        assert_eq!(rig.vims.ttys().len(), 1);
    }

    #[test]
    fn a_session_at_rest_for_its_gate_is_not_woken_for_an_open_terminal() {
        let facts = |gate, power, state| Facts {
            state,
            power,
            terminals: 1,
            background: false,
            send: false,
            first_prompt: false,
            keyboard: Keyboard::Factory,
            gate,
            halted: false,
            need: Need::None,
        };
        for (gate, power, state, wake) in [
            (Gate::Paused, Power::Asleep, SessionState::Idle, false),
            (Gate::Paused, Power::Paused, SessionState::Idle, false),
            (Gate::Waiting, Power::Asleep, SessionState::Idle, false),
            (Gate::Waiting, Power::Paused, SessionState::Idle, true),
            (Gate::Building, Power::Asleep, SessionState::Idle, true),
        ] {
            let mut schedule = Schedule::new();
            let action = schedule.next(Duration::from_secs(10), &facts(gate, power, state));
            assert_eq!(
                action == Action::Wake,
                wake,
                "{gate:?} {power:?} {action:?}"
            );
        }
    }

    #[test]
    fn a_waiting_session_with_an_open_view_shows_its_newest_capture_and_runs_nothing() {
        let rig = Rig::new();
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        let session = rig.session(SessionTask::Manual, Power::Asleep);
        let screen = rig.screen(session);
        std::fs::create_dir_all(screen.parent().unwrap()).unwrap();
        std::fs::write(&screen, "the newest capture\n").unwrap();
        let view = View::open(&rig.relay, session).unwrap();
        rig.tick();

        match view.look() {
            Look::Wait { screen, .. } => assert_eq!(screen.unwrap(), b"the newest capture\n"),
            other => panic!("{other:?}"),
        }
        assert!(rig.calls("start").is_empty());
        assert!(rig.vims.ttys().is_empty());
    }

    #[test]
    fn an_open_terminal_that_is_the_only_reason_to_wake_asks_for_a_terminal_open() {
        let rig = Rig::new();
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        let session = SessionId::random();
        rig.relay.own(Plan {
            launch: None,
            ..plan(session, SessionTask::Manual, Power::Asleep)
        });
        rig.relay
            .with(session, |owner, _| owner.set_state(SessionState::Idle))
            .unwrap();
        rig.room.asked.lock().unwrap().clear();
        let _view = View::open(&rig.relay, session).unwrap();

        rig.tick();
        rig.tick();

        let asked = rig.room.asked.lock().unwrap().join("\n");
        assert!(asked.contains("terminal_open"), "{asked}");
        assert!(!asked.contains("\"wake\""), "{asked}");
    }

    #[test]
    fn a_seed_that_finds_no_tmux_session_while_the_session_starts_looks_again_later() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let view = View::open(&rig.relay, session).unwrap();
        rig.vims.end_session(WS, session);

        assert!(
            matches!(view.look(), Look::Later { .. }),
            "{:?}",
            view.look()
        );
        rig.relay
            .with(session, |owner, _| owner.set_state(SessionState::Idle))
            .unwrap();
        assert!(
            matches!(view.look(), Look::Ended { .. }),
            "{:?}",
            view.look()
        );
        assert!(rig.vims.ttys().is_empty());
    }

    #[test]
    fn a_seed_another_owner_refuses_looks_again_later() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let view = View::open(&rig.relay, session).unwrap();
        rig.vims.when(
            "exec",
            "foundry-relay-seed",
            Reply::exit(EXIT_NOT_OWNER, "generation 2 owns this session", ""),
        );

        assert!(
            matches!(view.look(), Look::Later { .. }),
            "{:?}",
            view.look()
        );
        assert!(rig.vims.ttys().is_empty());
    }

    #[test]
    fn a_seed_that_fails_for_any_other_reason_attaches_with_the_newest_capture() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let screen = rig.screen(session);
        std::fs::create_dir_all(screen.parent().unwrap()).unwrap();
        std::fs::write(&screen, "the newest capture\n").unwrap();
        let view = View::open(&rig.relay, session).unwrap();
        for status in [1, 13, 18, 127] {
            rig.vims.when(
                "exec",
                "foundry-relay-seed",
                Reply::exit(status, "", "the session's lock could not be taken"),
            );

            match view.look() {
                Look::Attach { seed, .. } => {
                    assert_eq!(seed, b"the newest capture\n", "{status}");
                }
                other => panic!("{status}: {other:?}"),
            }
        }
    }

    #[test]
    fn opening_registers_a_viewer_and_leaving_unregisters_it() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let terminals = |rig: &Rig| {
            rig.relay
                .with(session, |owner, _| owner.facts().terminals)
                .unwrap()
        };
        assert_eq!(terminals(&rig), 0);

        let view = View::open(&rig.relay, session).unwrap();
        assert_eq!(terminals(&rig), 1);

        drop(view);
        assert_eq!(terminals(&rig), 0);
    }

    #[test]
    fn a_session_this_machine_does_not_own_cannot_be_opened() {
        let rig = Rig::new();
        assert!(View::open(&rig.relay, SessionId::random()).is_none());
    }

    #[test]
    fn a_manual_session_attaches_read_write_and_a_factory_one_read_only_on_open_and_on_reconnect() {
        let rig = Rig::new();
        let manual = rig.session(SessionTask::Manual, Power::Running);
        let built = rig.session(factory(), Power::Running);
        let views = [
            (View::open(&rig.relay, manual).unwrap(), Access::ReadWrite),
            (View::open(&rig.relay, built).unwrap(), Access::ReadOnly),
        ];
        for _ in 0..2 {
            for (view, wanted) in &views {
                match view.look() {
                    Look::Attach { access, .. } => assert_eq!(access, *wanted),
                    other => panic!("{other:?}"),
                }
            }
        }

        let flags: Vec<String> = (0..4).map(|index| attached(&rig, index)).collect();
        assert_eq!(
            flags,
            ["read-write", "read-only", "read-write", "read-only"]
        );
        let attached = rig.vims.ttys();
        assert_ne!(attached[0].1, attached[1].1);
        assert_eq!(attached[0].1, attached[2].1);
    }

    #[test]
    fn the_keyboard_decides_a_factory_session_s_access() {
        let task = factory();
        assert_eq!(access(&task, Keyboard::Factory), Access::ReadOnly);
        assert_eq!(access(&task, Keyboard::Person), Access::ReadWrite);
        assert_eq!(
            access(&task, Keyboard::HandingBack { target: 3 }),
            Access::ReadOnly
        );
        assert_eq!(
            access(&SessionTask::Manual, Keyboard::Factory),
            Access::ReadWrite
        );
    }

    #[test]
    fn a_stopped_session_shows_its_newest_capture_and_sends_no_start() {
        let rig = Rig::with(false);
        let session = rig.session(SessionTask::Manual, Power::Stopped);
        let screen = rig.screen(session);
        std::fs::create_dir_all(screen.parent().unwrap()).unwrap();
        std::fs::write(&screen, "the last screen\n").unwrap();
        let view = View::open(&rig.relay, session).unwrap();

        rig.tick();
        rig.tick();

        match view.look() {
            Look::Wait { screen, .. } => assert_eq!(screen.unwrap(), b"the last screen\n"),
            other => panic!("{other:?}"),
        }
        assert!(rig.calls("start").is_empty());
        assert!(rig.vims.ttys().is_empty());
    }

    #[test]
    fn the_hold_is_renewed_every_renew_every_and_not_after_the_viewer_leaves() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let view = View::open(&rig.relay, session).unwrap();

        assert!(view.renew());
        assert_eq!(held_argv(&rig), [["hold", WS, VIEW_HOLD, "--json"]]);
        assert!(!view.renew());
        rig.clock.advance(RENEW_EVERY - Duration::from_secs(1));
        assert!(!view.renew());
        rig.clock.advance(Duration::from_secs(1));
        assert!(view.renew());
        assert_eq!(rig.holds(), 2);
        assert!(
            held_argv(&rig)
                .iter()
                .all(|argv| !argv.contains(&"off".to_owned()))
        );

        let kept = view.viewer.clone();
        drop(view);
        assert!(!kept.open());
        rig.clock.advance(RENEW_EVERY * 3);
        assert_eq!(rig.holds(), 2);
    }

    #[test]
    fn a_failing_hold_is_retried_no_sooner_than_its_own_schedule() {
        let rig = Rig::build(true, false);
        let session = rig.session(SessionTask::Manual, Power::Running);
        let view = View::open(&rig.relay, session).unwrap();
        let before = rig.holds();

        assert!(!view.renew());
        assert_eq!(rig.holds(), before + 1);
        rig.clock.advance(POLL);
        assert!(!view.renew());
        rig.clock.advance(POLL);
        assert!(!view.renew());
        assert_eq!(rig.holds(), before + 1);
        rig.clock.advance(RENEW_EVERY);
        assert!(!view.renew());
        assert_eq!(rig.holds(), before + 2);
    }

    #[test]
    fn framing_puts_the_notice_first_and_turns_bare_newlines_into_carriage_returns() {
        let framed = String::from_utf8(opening(b"one\ntwo\r\nthree")).unwrap();
        assert_eq!(framed, format!("{NOTICE}\r\none\r\ntwo\r\nthree\r\n"));
    }
}

fn held_argv(rig: &Rig) -> Vec<Vec<String>> {
    rig.calls("hold").iter().map(Call::argv).collect()
}

fn attached(rig: &Rig, index: usize) -> String {
    rig.vims.ttys()[index].1.argv.last().cloned().unwrap()
}

fn holder_ready() -> bool {
    let exe = std::env::current_exe().unwrap();
    exe.parent()
        .and_then(std::path::Path::parent)
        .unwrap()
        .join("foundry-holder")
        .exists()
}

mod driving {
    use super::*;
    use std::time::Instant;

    pub(super) fn terminals(_rig: &Rig) -> (Arc<Terminals>, tempfile::TempDir) {
        assert!(holder_ready(), "build foundry-holder first");
        let data = tempfile::Builder::new()
            .prefix("ft")
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let exe = std::env::current_exe().unwrap();
        let holder = exe
            .parent()
            .and_then(std::path::Path::parent)
            .unwrap()
            .join("foundry-holder");
        (
            Arc::new(Terminals::new(me(), store, data.path(), holder)),
            data,
        )
    }

    async fn text(output: &mut Output, until: &str) -> String {
        let mut seen = String::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !seen.contains(until) {
            assert!(
                Instant::now() < deadline,
                "waiting for {until:?}, saw {seen:?}"
            );
            let next = tokio::time::timeout(Duration::from_millis(500), output.next()).await;
            if let Ok(Some(Ok(bytes))) = next {
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        seen
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_notice_opens_the_terminal_and_a_drop_attaches_again_with_it_and_never_launches() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf first; sleep 0.3"]);
        rig.vims.tty_child(&["sh", "-c", "printf second; sleep 30"]);
        let launches = rig.launches();
        assert!(launches > 0, "the session was never launched");

        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        let seen = text(&mut output, "first").await;
        assert!(seen.contains(NOTICE), "{seen}");
        let dropped = text(&mut output, RECONNECTING).await;
        assert!(!dropped.contains(NOTICE), "{dropped}");
        rig.tick();
        rig.clock.advance(RETRY_AFTER);
        rig.tick();
        let seen = text(&mut output, "second").await;
        assert!(seen.contains(NOTICE), "{seen}");
        rig.tick();

        assert_eq!(rig.vims.ttys().len(), 2);
        assert_eq!(rig.launches(), launches);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_waiting_terminal_shows_the_reason_and_the_newest_capture_and_opens_once_room_comes()
    {
        let rig = Rig::new();
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        let session = rig.session(SessionTask::Manual, Power::Asleep);
        let screen = rig.screen(session);
        std::fs::create_dir_all(screen.parent().unwrap()).unwrap();
        std::fs::write(&screen, "the last screen\n").unwrap();
        let (terminals, _data) = terminals(&rig);
        rig.vims
            .tty_child(&["sh", "-c", "printf live-now; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;

        rig.tick();
        rig.tick();
        let waited = text(&mut output, FULL).await;
        assert!(waited.contains("the last screen"), "{waited}");
        assert!(!waited.contains(NOTICE), "{waited}");
        assert!(rig.vims.ttys().is_empty());

        *rig.room.granted.lock().unwrap() = true;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = String::new();
        while !seen.contains("live-now") {
            assert!(Instant::now() < deadline, "never opened: {seen}");
            rig.tick();
            if let Ok(Some(Ok(bytes))) =
                tokio::time::timeout(Duration::from_millis(200), output.next()).await
            {
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        assert!(seen.contains(NOTICE), "{seen}");
        assert_eq!(rig.calls("start").len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_seed_is_what_a_waiting_capture_returns_and_comes_before_the_attach_output() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims.screen_shows(WS, session, "seeded-screen");
        rig.vims
            .tty_child(&["sh", "-c", "printf live-output; sleep 30"]);

        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        let seen = text(&mut output, "live-output").await;

        let notice = seen.find(NOTICE).expect("the notice");
        let seed = seen
            .find("seeded-screen")
            .expect("the seed reached the stream");
        let live = seen.find("live-output").unwrap();
        assert!(notice < seed && seed < live, "{seen}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn leaving_stops_renewing_and_hangs_the_child_up() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf shown; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, "shown").await;
        let waited = Instant::now();
        while rig.holds() == 0 {
            assert!(waited.elapsed() < Duration::from_secs(10), "never held");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let held = rig.holds();

        drop(output);
        drop(open.typed);
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig
            .relay
            .with(session, |owner, _| owner.facts().terminals)
            .unwrap()
            != 0
        {
            assert!(Instant::now() < deadline, "the viewer never left");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        hung_up(data.path()).await;
        rig.clock.advance(RENEW_EVERY * 3);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(rig.holds(), held);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn input_reaches_a_read_write_terminal_and_is_dropped_on_a_read_only_one() {
        let rig = Rig::new();
        let manual = rig.session(SessionTask::Manual, Power::Running);
        let built = rig.session(factory(), Power::Running);
        let (terminals, _data) = terminals(&rig);
        for _ in 0..2 {
            rig.vims.tty_child(&[
                "sh",
                "-c",
                "stty -echo; read line; printf \"got:$line\"; sleep 30",
            ]);
        }

        let mut writable = open(rig.relay.clone(), terminals.clone(), manual)
            .await
            .unwrap();
        let mut readonly = open(rig.relay.clone(), terminals.clone(), built)
            .await
            .unwrap();
        text(&mut writable.output, NOTICE).await;
        text(&mut readonly.output, NOTICE).await;
        writable
            .typed
            .send(Typed::Input(Bytes::from("hi\n")))
            .await
            .unwrap();
        readonly
            .typed
            .send(Typed::Input(Bytes::from("no\n")))
            .await
            .unwrap();

        text(&mut writable.output, "got:hi").await;
        let quiet = tokio::time::timeout(
            Duration::from_millis(800),
            text(&mut readonly.output, "got:"),
        )
        .await;
        assert!(quiet.is_err());
    }

    async fn ttys(rig: &Rig, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig.vims.ttys().len() < count {
            assert!(
                Instant::now() < deadline,
                "only {} terminals were opened",
                rig.vims.ttys().len()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn no_more_than(rig: &Rig, count: usize) {
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert_eq!(rig.vims.ttys().len(), count);
    }

    async fn ended(output: &mut Output) -> Option<TerminalError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "the stream never ended");
            match tokio::time::timeout(Duration::from_millis(100), output.next()).await {
                Ok(Some(Err(error))) => return Some(error),
                Ok(None) => return None,
                _ => {}
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn steady_output_does_not_starve_the_keyboard_recheck() {
        let rig = Rig::new();
        let session = rig.session(factory(), Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims
            .tty_child(&["sh", "-c", "while true; do printf x; sleep 0.02; done"]);
        rig.vims.tty_child(&["sh", "-c", "printf second; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, "xxx").await;
        assert_eq!(attached(&rig, 0), "read-only");

        rig.relay
            .with(session, |owner, _| owner.set_keyboard(Keyboard::Person))
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while rig.vims.ttys().len() < 2 {
            assert!(
                Instant::now() < deadline,
                "the keyboard was never rechecked"
            );
            let _ = tokio::time::timeout(Duration::from_millis(50), output.next()).await;
        }
        assert_eq!(attached(&rig, 1), "read-write");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn output_keeps_flowing_while_the_owner_is_busy_with_a_slow_step() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims
            .tty_child(&["sh", "-c", "while true; do printf x; sleep 0.02; done"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, "xxx").await;

        let relay = rig.relay.clone();
        let (taken, busy) = std::sync::mpsc::channel();
        let slow = std::thread::spawn(move || {
            relay.with(session, |_, _| {
                taken.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(1500));
            })
        });
        busy.recv().unwrap();
        let began = Instant::now();
        let mut during = 0;
        while began.elapsed() < Duration::from_millis(1200) {
            if let Ok(Some(Ok(bytes))) =
                tokio::time::timeout(Duration::from_millis(50), output.next()).await
                && began.elapsed() > Duration::from_millis(500)
            {
                during += bytes.len();
            }
        }
        slow.join().unwrap();

        assert!(
            during > 0,
            "no output reached the viewer while the owner was busy"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reattach_in_one_open_view_shows_the_notice_again_with_the_new_access() {
        let rig = Rig::new();
        let session = rig.session(factory(), Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf one; sleep 30"]);
        rig.vims.tty_child(&["sh", "-c", "printf two; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        let first = text(&mut output, "one").await;
        assert!(first.contains(NOTICE), "{first}");
        assert_eq!(attached(&rig, 0), "read-only");

        rig.relay
            .with(session, |owner, _| owner.set_keyboard(Keyboard::Person))
            .unwrap();

        let second = text(&mut output, "two").await;
        assert!(second.contains(NOTICE), "{second}");
        assert_eq!(attached(&rig, 1), "read-write");
        assert_eq!(rig.vims.ttys().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_owner_that_is_overtaken_ends_a_live_terminal_and_hangs_the_child_up() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf shown; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, "shown").await;

        rig.relay.own(Plan {
            generation: 2,
            ..plan(session, SessionTask::Manual, Power::Running)
        });

        assert!(matches!(
            ended(&mut output).await,
            Some(TerminalError::Gone(_)) | None
        ));
        no_more_than(&rig, 1).await;
        hung_up(data.path()).await;
    }

    fn held_sockets(data: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(data.join("held"))
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "sock"))
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn hung_up(data: &std::path::Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !held_sockets(data).is_empty() {
            assert!(Instant::now() < deadline, "the child was never hung up");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn input_typed_while_the_view_waits_is_dropped_and_never_stalls_the_socket() {
        let rig = Rig::new();
        *rig.room.granted.lock().unwrap() = false;
        rig.vims.sleep(WS);
        let session = rig.session(SessionTask::Manual, Power::Asleep);
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&[
            "bash",
            "-c",
            "stty -echo; read -t 3 line; printf \"got:[%s]\" \"$line\"; sleep 30",
        ]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, FULL).await;

        let sent = tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..200 {
                open.typed
                    .send(Typed::Input(Bytes::from("typed\n")))
                    .await
                    .unwrap();
            }
        })
        .await;
        assert!(sent.is_ok(), "the typed channel filled and stalled");

        *rig.room.granted.lock().unwrap() = true;
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig.vims.ttys().is_empty() {
            assert!(Instant::now() < deadline, "the session never woke");
            rig.tick();
            let _ = tokio::time::timeout(Duration::from_millis(100), output.next()).await;
        }
        let seen = text(&mut output, "got:[").await;
        assert!(seen.contains("got:[]"), "{seen}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_read_only_viewer_s_resize_reaches_its_own_holder() {
        let rig = Rig::new();
        let session = rig.session(factory(), Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims
            .tty_child(&["bash", "-c", "sleep 1; stty size; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        open.typed
            .send(Typed::Resize {
                cols: 100,
                rows: 30,
            })
            .await
            .unwrap();

        let seen = text(&mut output, "100").await;
        assert!(seen.contains("30 100"), "{seen}");
        assert_eq!(attached(&rig, 0), "read-only");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_terminal_that_keeps_ending_is_retried_with_a_growing_wait_and_says_reconnecting_once()
     {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        for _ in 0..3 {
            rig.vims.tty_child(&["sh", "-c", "printf up"]);
        }
        rig.vims.tty_child(&["sh", "-c", "printf last; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        let mut all = text(&mut output, RECONNECTING).await;
        no_more_than(&rig, 1).await;

        rig.clock.advance(RETRY_AFTER);
        ttys(&rig, 2).await;
        all.push_str(&text(&mut output, "up").await);
        no_more_than(&rig, 2).await;
        rig.clock.advance(RETRY_AFTER);
        no_more_than(&rig, 2).await;
        rig.clock.advance(RETRY_AFTER);
        ttys(&rig, 3).await;

        assert_eq!(all.matches(RECONNECTING).count(), 1, "{all}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_terminal_whose_session_has_ended_is_not_attached_again() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf up; sleep 0.3"]);
        rig.vims.tty_child(&["sh", "-c", "printf again; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, "up").await;
        rig.relay
            .with(session, |owner, _| owner.set_state(SessionState::Idle))
            .unwrap();
        rig.vims.end_session(WS, session);

        let mut seen = String::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut closed = false;
        while !closed {
            assert!(
                Instant::now() < deadline,
                "never said the session ended: {seen}"
            );
            rig.clock.advance(RETRY_AFTER);
            match tokio::time::timeout(Duration::from_millis(100), output.next()).await {
                Ok(Some(Ok(bytes))) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                Ok(Some(Err(_)) | None) => closed = true,
                Err(_) => {}
            }
        }
        assert!(seen.contains("not running"), "{seen}");
        no_more_than(&rig, 1).await;
    }

    fn seeds(rig: &Rig) -> usize {
        rig.calls("exec")
            .iter()
            .filter(|call| call.argv().iter().any(|arg| arg == "foundry-relay-seed"))
            .count()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seed_another_owner_refuses_is_run_again_only_after_a_growing_wait() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        for _ in 0..8 {
            rig.vims.when(
                "exec",
                "foundry-relay-seed",
                Reply::exit(EXIT_NOT_OWNER, "generation 2 owns this session", ""),
            );
        }
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(seeds(&rig), 1);
        rig.clock.advance(RETRY_AFTER);
        let deadline = Instant::now() + Duration::from_secs(5);
        while seeds(&rig) < 2 {
            assert!(Instant::now() < deadline, "the seed was never run again");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        rig.clock.advance(RETRY_AFTER);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(seeds(&rig), 2);
        assert!(rig.vims.ttys().is_empty());
        drop(open);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_view_whose_keyboard_goes_back_to_the_factory_reattaches_read_only_and_drops_input() {
        let rig = Rig::new();
        let session = rig.session(factory(), Power::Running);
        rig.relay
            .with(session, |owner, _| owner.set_keyboard(Keyboard::Person))
            .unwrap();
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf one; sleep 30"]);
        rig.vims.tty_child(&[
            "sh",
            "-c",
            "stty -echo; printf two; read line; printf \"got:$line\"; sleep 30",
        ]);
        let mut open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        text(&mut open.output, "one").await;
        assert_eq!(attached(&rig, 0), "read-write");

        rig.relay
            .with(session, |owner, _| owner.set_keyboard(Keyboard::Factory))
            .unwrap();

        text(&mut open.output, "two").await;
        assert_eq!(attached(&rig, 1), "read-only");
        open.typed
            .send(Typed::Input(Bytes::from("no\n")))
            .await
            .unwrap();
        let quiet =
            tokio::time::timeout(Duration::from_millis(800), text(&mut open.output, "got:")).await;
        assert!(quiet.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_hold_renewal_does_not_hold_back_the_keyboard_recheck() {
        let rig = Rig::new();
        let session = rig.session(factory(), Power::Running);
        rig.relay
            .with(session, |owner, _| owner.set_keyboard(Keyboard::Person))
            .unwrap();
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf one; sleep 30"]);
        rig.vims.tty_child(&["sh", "-c", "printf two; sleep 30"]);
        let mut open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        text(&mut open.output, "one").await;
        let held = Instant::now();
        while rig.holds() == 0 {
            assert!(held.elapsed() < Duration::from_secs(5), "never held");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        rig.slow_hold
            .store(true, std::sync::atomic::Ordering::SeqCst);
        rig.clock.advance(RENEW_EVERY);
        tokio::time::sleep(Duration::from_millis(500)).await;

        let changed = Instant::now();
        rig.relay
            .with(session, |owner, _| owner.set_keyboard(Keyboard::Factory))
            .unwrap();
        while rig.vims.ttys().len() < 2 {
            assert!(
                changed.elapsed() < Duration::from_millis(1500),
                "the recheck waited for the hold"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(attached(&rig, 1), "read-only");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_drop_after_a_long_attach_says_reconnecting_again_and_waits_only_retry_after() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims.tty_child(&["sh", "-c", "printf one; sleep 0.3"]);
        rig.vims.tty_child(&[
            "sh",
            "-c",
            "stty -echo; printf two; read go; printf held; read go",
        ]);
        rig.vims.tty_child(&["sh", "-c", "printf three; sleep 30"]);
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        text(&mut output, RECONNECTING).await;
        rig.clock.advance(RETRY_AFTER);
        text(&mut output, "two").await;
        open.typed
            .send(Typed::Input(Bytes::from("\n")))
            .await
            .unwrap();
        text(&mut output, "held").await;
        rig.clock.advance(LIVED);
        open.typed
            .send(Typed::Input(Bytes::from("\n")))
            .await
            .unwrap();

        text(&mut output, RECONNECTING).await;
        no_more_than(&rig, 2).await;
        rig.clock.advance(RETRY_AFTER);
        text(&mut output, "three").await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_terminal_that_cannot_be_opened_is_not_retried_every_poll() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
        rig.vims.fail_tty();
        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        let seen = text(&mut output, "could not be opened").await;
        assert!(seen.contains("could not be opened"), "{seen}");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(rig.vims.ttys().len(), 1);
    }
}
