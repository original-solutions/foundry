use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::factory::{Keyboard, Power, RunId, SessionTask};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::clock::FakeClock;
use crate::factory::vims::admission::{Asker, Carry};
use crate::factory::vims::relay::owner::{Plan, Standing};
use crate::factory::vims::relay::schedule::READ_EVERY;
use crate::factory::vims::relay::scripts::{Kind, Launch};
use crate::factory::vims::{Call, FakeVims, Vims};
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const WS: &str = "wsp_view";
const FULL: &str = "Vims is full: 8 of 8 vCPU in use";

struct Room {
    granted: Mutex<bool>,
}

impl Carry for Room {
    fn carry(&self, _body: &[u8]) -> Result<Answer, CallError> {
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

struct Rig {
    _dir: tempfile::TempDir,
    vims: Arc<FakeVims>,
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
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::open(dir.path().join("a.db")).unwrap()));
        let vims = Arc::new(FakeVims::new());
        if listed {
            vims.workspace(WS);
        }
        for _ in 0..16 {
            vims.on("hold", crate::factory::vims::Reply::ok("{}"));
        }
        let clock = Arc::new(FakeClock::new());
        let room = Arc::new(Room {
            granted: Mutex::new(true),
        });
        let client: Arc<dyn Vims> = vims.clone();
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
            clock,
            room,
            relay,
        }
    }

    fn session(&self, task: SessionTask, power: Power) -> SessionId {
        let session = SessionId::random();
        self.relay.own(plan(session, task, power));
        self.tick();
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
    fn a_manual_session_is_read_write_and_a_factory_one_read_only_on_open_and_on_reconnect() {
        let rig = Rig::new();
        let manual = rig.session(SessionTask::Manual, Power::Running);
        let built = rig.session(factory(), Power::Running);
        for _ in 0..2 {
            for (session, wanted) in [(manual, Access::ReadWrite), (built, Access::ReadOnly)] {
                let view = View::open(&rig.relay, session).unwrap();
                match view.look() {
                    Look::Attach { access, tty, .. } => {
                        assert_eq!(access, wanted);
                        let flag = if wanted == Access::ReadWrite {
                            "read-write"
                        } else {
                            "read-only"
                        };
                        let _ = flag;
                        assert_eq!(tty.argv()[0], "vims");
                    }
                    other => panic!("{other:?}"),
                }
            }
        }
        let attached = rig.vims.ttys();
        assert_eq!(attached.len(), 4);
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
    fn a_session_at_rest_shows_its_newest_capture_and_sends_no_start() {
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
        assert!(!view.renew());
        rig.clock.advance(RENEW_EVERY - Duration::from_secs(1));
        assert!(!view.renew());
        rig.clock.advance(Duration::from_secs(1));
        assert!(view.renew());
        assert_eq!(rig.holds(), 2);

        let kept = view.viewer.clone();
        drop(view);
        assert!(!kept.open());
        rig.clock.advance(RENEW_EVERY * 3);
        assert_eq!(rig.holds(), 2);
    }

    #[test]
    fn framing_puts_the_notice_first_and_turns_bare_newlines_into_carriage_returns() {
        let framed = String::from_utf8(opening(b"one\ntwo\r\nthree")).unwrap();
        assert_eq!(framed, format!("{NOTICE}\r\none\r\ntwo\r\nthree\r\n"));
    }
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

    fn terminals(rig: &Rig) -> (Arc<Terminals>, tempfile::TempDir) {
        assert!(holder_ready(), "build foundry-holder first");
        let data = tempfile::Builder::new()
            .prefix("ft")
            .tempdir_in("/tmp")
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
        let _ = rig;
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

        let open = open(rig.relay.clone(), terminals.clone(), session)
            .await
            .unwrap();
        let mut output = open.output;
        let seen = text(&mut output, "first").await;
        assert!(seen.contains(NOTICE), "{seen}");
        let dropped = text(&mut output, RECONNECTING).await;
        assert!(!dropped.contains(NOTICE), "{dropped}");
        rig.clock.advance(RETRY_AFTER);
        let seen = text(&mut output, "second").await;
        assert!(seen.contains(NOTICE), "{seen}");

        assert_eq!(rig.vims.ttys().len(), 2);
        assert_eq!(rig.launches(), launches);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn leaving_stops_renewing_and_hangs_the_child_up() {
        let rig = Rig::new();
        let session = rig.session(SessionTask::Manual, Power::Running);
        let (terminals, _data) = terminals(&rig);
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
        let _ = TerminalId(Uuid::nil());
        let _ = Standing::Owned;
    }
}
