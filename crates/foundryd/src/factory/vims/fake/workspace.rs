use std::collections::{BTreeMap, BTreeSet, HashMap};

use foundry_proto::factory::Power;
use foundry_proto::ids::{MachineId, SessionId};
use foundry_proto::state::SessionState;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Reply, real};
use crate::factory::vims::relay::scripts::{
    EXIT_NOT_OWNER, EXIT_NOT_READY, EXIT_NOT_RUNNING, EXIT_SENT_ALREADY, EXIT_SESSION_EXISTS,
    HOOKS, Owner, session_dir,
};
use crate::factory::vims::{Call, PRECONDITION_FAILED};
use crate::sessions::state::{Event, Hook, next_state};

type Exit = (i32, String);

const STEP_PREFIX: &str = "foundry-relay-";
const STEPS: [&str; 10] = [
    "fence", "launch", "prompt", "send", "attach", "capture", "seed", "kill", "read", "check",
];

fn word(power: Power) -> &'static str {
    match power {
        Power::Running => "running",
        Power::Asleep => "asleep",
        _ => "paused",
    }
}

fn listed(power: Power) -> (&'static str, &'static str) {
    match power {
        Power::Running => ("ready", "READY"),
        Power::Asleep => ("paused", "AUTO_SLEEP"),
        _ => ("paused", "USER_PAUSED"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptSession {
    pub owner: Option<Owner>,
    pub running: bool,
    pub launches: u32,
    pub clients: u32,
    pub command: Vec<String>,
    pub hooks: Option<String>,
    pub journal: String,
    pub launch_offset: Option<u64>,
    pub typed: Vec<String>,
    pub prompted: bool,
    pub sent: BTreeSet<u32>,
    pub bodies: BTreeMap<u32, String>,
    pub pane: u64,
}

#[derive(Debug)]
struct Workspace {
    power: Power,
    sessions: HashMap<String, KeptSession>,
}

#[derive(Debug, Default)]
pub(super) struct Kept {
    workspaces: BTreeMap<String, Workspace>,
    operations: HashMap<String, (String, String)>,
}

impl Kept {
    pub(super) fn add(&mut self, id: &str) {
        self.workspaces.insert(
            id.to_owned(),
            Workspace {
                power: Power::Running,
                sessions: HashMap::new(),
            },
        );
    }

    pub(super) fn sleep(&mut self, id: &str) {
        self.workspace(id).power = Power::Asleep;
    }

    pub(super) fn session(&mut self, id: &str, session: SessionId) -> &mut KeptSession {
        self.workspace(id)
            .sessions
            .entry(session_dir(session))
            .or_default()
    }

    pub(super) fn session_of(&self, id: &str, session: SessionId) -> Option<KeptSession> {
        self.workspaces
            .get(id)?
            .sessions
            .get(&session_dir(session))
            .cloned()
    }

    pub(super) fn answer(&mut self, call: &Call, scripted_list: bool) -> Option<Reply> {
        match call.command() {
            "ls" if !scripted_list && !self.workspaces.is_empty() => Some(self.list()),
            "operation show" | "operation logs" => self.operation(call),
            _ => self.workspace_call(call),
        }
    }

    fn workspace(&mut self, id: &str) -> &mut Workspace {
        self.workspaces
            .get_mut(id)
            .expect("the fake keeps this workspace")
    }

    fn list(&self) -> Reply {
        let items: Vec<_> = self
            .workspaces
            .iter()
            .map(|(id, workspace)| {
                let (state, reason) = listed(workspace.power);
                (id.as_str(), id.as_str(), state, reason)
            })
            .collect();
        Reply::ok(real::list(&items))
    }

    pub(super) fn unstarted(&mut self, workspace: &str) -> Reply {
        let operation = format!("op_relay_{}", self.operations.len() + 1);
        let shown = real::operation_exec(&operation, workspace, "running", None);
        let made = real::exec_op(&operation, workspace);
        self.operations.insert(operation, (shown, String::new()));
        Reply::ok(made)
    }

    pub(super) fn shown(&self, operation: &str) -> Option<String> {
        self.operations
            .get(operation)
            .map(|(shown, _)| shown.clone())
    }

    fn operation(&self, call: &Call) -> Option<Reply> {
        let (shown, logs) = self.operations.get(call.args.first()?)?;
        Some(Reply::ok(if call.command() == "operation show" {
            shown
        } else {
            logs
        }))
    }

    fn workspace_call(&mut self, call: &Call) -> Option<Reply> {
        let id = call.args.first()?;
        let workspace = self.workspaces.get_mut(id)?;
        match call.command() {
            "start" => workspace.power = Power::Running,
            "pause" => workspace.power = Power::Paused,
            "show" => {}
            "exec" => {
                return workspace.exec(id, call, &mut self.operations);
            }
            _ => return None,
        }
        let (state, reason) = listed(workspace.power);
        Some(Reply::ok(
            json!({"id": id, "status": {"state": state, "reason": reason}}).to_string(),
        ))
    }
}

impl Workspace {
    fn exec(
        &mut self,
        id: &str,
        call: &Call,
        operations: &mut HashMap<String, (String, String)>,
    ) -> Option<Reply> {
        if self.power != Power::Running {
            let message = format!("workspace is {}", word(self.power));
            return Some(Reply::refused(PRECONDITION_FAILED, &message));
        }
        let [_, _, _, name, dir, _, generation, machine, args @ ..] = call.after.as_slice() else {
            return None;
        };
        let step = name.strip_prefix(STEP_PREFIX)?;
        if !STEPS.contains(&step) {
            return None;
        }
        let ran = match who(generation, machine) {
            Ok(who) => {
                let session = if step == "fence" {
                    Some(self.sessions.entry(dir.clone()).or_default())
                } else {
                    self.sessions.get_mut(dir)
                };
                match session {
                    Some(session) => session.step(step, dir, who, args, call.stdin()),
                    None => stopped(EXIT_NOT_OWNER, "no fence has passed for this session"),
                }
            }
            Err(exit) => exit,
        };
        let (code, output) = ran;
        if call.runs_attached() && !call.streams_stdin() {
            return Some(Reply::exit(code, output, ""));
        }
        let operation = format!("op_relay_{}", operations.len() + 1);
        let shown = real::operation_exec(&operation, id, "succeeded", Some(code));
        operations.insert(operation.clone(), (shown, real::logs(&output, code)));
        Some(if call.streams_stdin() {
            Reply::exit(code, real::exec_streamed(&operation, id, &output, code), "")
        } else {
            Reply::ok(real::exec_op(&operation, id))
        })
    }
}

fn who(generation: &str, machine: &str) -> Result<Owner, Exit> {
    let digits = !generation.is_empty() && generation.bytes().all(|byte| byte.is_ascii_digit());
    let generation = generation
        .parse()
        .ok()
        .filter(|_| digits)
        .ok_or_else(|| stopped(2, "the generation is not a number"))?;
    let id = Some(machine)
        .filter(|machine| {
            machine
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'))
        })
        .and_then(|machine| Uuid::parse_str(machine).ok())
        .ok_or_else(|| stopped(2, "the machine id is not an id"))?;
    Ok(Owner {
        generation,
        machine: MachineId(id),
    })
}

fn stopped(code: i32, text: &str) -> Exit {
    (code, format!("{text}\n"))
}

fn number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, Exit> {
    text.parse()
        .ok()
        .filter(|_| text.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| stopped(2, &format!("{what} is not a number")))
}

impl KeptSession {
    fn step(&mut self, step: &str, dir: &str, who: Owner, args: &[String], stdin: &[u8]) -> Exit {
        let (args, stdin) = if matches!(step, "launch" | "prompt" | "send") {
            let len: usize = match number(
                args.first().map_or("", String::as_str),
                "the length of standard input",
            ) {
                Ok(len) => len,
                Err(exit) => return exit,
            };
            if stdin.len() < len {
                return stopped(
                    1,
                    &format!("standard input ended after {} of {len} bytes", stdin.len()),
                );
            }
            (&args[1..], &stdin[..len])
        } else {
            (args, stdin)
        };
        let done = match step {
            "fence" => self.fence(who),
            "launch" => self.launch(dir, who, args, stdin),
            "prompt" => self.prompt(who, stdin),
            "send" => self.send(who, args, stdin),
            "attach" => self.attach(who, args),
            "capture" => self
                .owned(who)
                .and_then(|()| self.alive())
                .map(|()| self.typed.join("\n")),
            "seed" => self
                .owned(who)
                .and_then(|()| self.alive().map_err(|(_, said)| (EXIT_NOT_RUNNING, said)))
                .map(|()| self.typed.join("\n")),
            "kill" => self.kill(who),
            "read" => self.read(who, args),
            _ => self.owned(who).map(|()| "clean\n".to_owned()),
        };
        done.map_or_else(|exit| exit, |output| (0, output))
    }

    fn owned(&self, who: Owner) -> Result<(), Exit> {
        match self.owner {
            Some(owner) if owner == who => Ok(()),
            Some(owner) => Err(stopped(
                EXIT_NOT_OWNER,
                &format!("generation {} owns this session", owner.generation),
            )),
            None => Err(stopped(
                EXIT_NOT_OWNER,
                "no fence has passed for this session",
            )),
        }
    }

    fn alive(&self) -> Result<(), Exit> {
        if self.running {
            Ok(())
        } else {
            Err(stopped(1, "the session is not running"))
        }
    }

    fn fence(&mut self, who: Owner) -> Result<String, Exit> {
        let may = self
            .owner
            .is_none_or(|owner| owner == who || who.generation > owner.generation);
        if !may {
            return Err(stopped(EXIT_NOT_OWNER, "fence refused"));
        }
        self.owner = Some(who);
        self.clients = 0;
        Ok(format!("fenced for generation {}\n", who.generation))
    }

    fn launch(
        &mut self,
        dir: &str,
        who: Owner,
        args: &[String],
        stdin: &[u8],
    ) -> Result<String, Exit> {
        self.owned(who)?;
        if self.running {
            return Err(stopped(
                EXIT_SESSION_EXISTS,
                "the session is running already, so nothing was launched",
            ));
        }
        self.hooks = Some(String::from_utf8_lossy(stdin).into_owned());
        self.launch_offset = Some(self.journal.len() as u64);
        self.running = true;
        self.launches += 1;
        self.command = [
            "claude".to_owned(),
            "--settings".to_owned(),
            format!("{dir}/{HOOKS}"),
        ]
        .into_iter()
        .chain(args.iter().skip(1).cloned())
        .collect();
        Ok("launched\n".to_owned())
    }

    fn prompt(&mut self, who: Owner, stdin: &[u8]) -> Result<String, Exit> {
        self.owned(who)?;
        if self.prompted {
            return Err(stopped(EXIT_SENT_ALREADY, "the first prompt was claimed"));
        }
        self.alive()?;
        self.idle(None)?;
        self.prompted = true;
        self.typed.push(String::from_utf8_lossy(stdin).into_owned());
        Ok("prompted\n".to_owned())
    }

    fn send(&mut self, who: Owner, args: &[String], stdin: &[u8]) -> Result<String, Exit> {
        let [n, want, flag, ..] = args else {
            return Err(stopped(2, "a send needs its number"));
        };
        let n: u32 = number(n, "the message")?;
        let want: u64 = number(want, "the prompt count")?;
        self.owned(who)?;
        if self.sent.contains(&n) {
            return Err(stopped(EXIT_SENT_ALREADY, "the message was claimed"));
        }
        self.alive()?;
        self.idle(Some(want))?;
        let (line, body) = match stdin.iter().position(|byte| *byte == 0) {
            Some(end) => (&stdin[..end], &stdin[end + 1..]),
            None => (stdin, &stdin[stdin.len()..]),
        };
        let line = String::from_utf8_lossy(line).into_owned();
        if line.is_empty() || line.chars().any(char::is_control) {
            return Err(stopped(
                2,
                "the line has no text or holds a control character",
            ));
        }
        self.sent.insert(n);
        if flag == "body" {
            self.bodies
                .insert(n, String::from_utf8_lossy(body).into_owned());
        }
        self.typed.push(line);
        Ok(format!("sent message {n}\n"))
    }

    fn attach(&mut self, who: Owner, args: &[String]) -> Result<String, Exit> {
        self.owned(who)?;
        self.alive()?;
        match args.first().map(String::as_str) {
            Some("read-only" | "read-write") => {
                self.clients += 1;
                Ok(String::new())
            }
            _ => Err(stopped(2, "an attach is read-only or read-write")),
        }
    }

    fn kill(&mut self, who: Owner) -> Result<String, Exit> {
        self.owned(who)?;
        if !self.running {
            return Ok("the session had ended\n".to_owned());
        }
        self.running = false;
        self.clients = 0;
        Ok("killed\n".to_owned())
    }

    fn read(&self, who: Owner, args: &[String]) -> Result<String, Exit> {
        let [offset, limit, ..] = args else {
            return Err(stopped(2, "a read needs its offset and limit"));
        };
        let offset: usize = number(offset, "the offset")?;
        let limit: usize = number(limit, "the limit")?;
        self.owned(who)?;
        let mut output = if self.running {
            format!("pane {}\n", self.pane)
        } else {
            "nopane\n".to_owned()
        };
        let journal = self.journal.as_bytes();
        let from = offset.min(journal.len());
        let mut to = from.saturating_add(limit).min(journal.len());
        if to > from && journal[to - 1] != b'\n' {
            to = journal[to..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(journal.len(), |end| to + end + 1);
        }
        output.push_str(&String::from_utf8_lossy(&journal[from..to]));
        Ok(output)
    }

    fn idle(&self, prompts: Option<u64>) -> Result<(), Exit> {
        let (state, count) = self.journal_state();
        if state == SessionState::Idle && prompts.is_none_or(|want| want == count) {
            Ok(())
        } else {
            Err(stopped(
                EXIT_NOT_READY,
                &format!("the session is {state:?} with {count} prompts"),
            ))
        }
    }

    fn journal_state(&self) -> (SessionState, u64) {
        let data = self.journal.as_bytes();
        let whole = &data[..data
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1)];
        let launched = self.launch_offset.unwrap_or(0) as usize;
        let prompts = events(whole)
            .filter(|line| {
                line["hook_event_name"].as_str().map(Hook::from_name)
                    == Some(Hook::UserPromptSubmit)
            })
            .count() as u64;
        let state = events(whole.get(launched..).unwrap_or_default())
            .filter_map(|line| Hook::from_payload(&line))
            .fold(SessionState::Starting, |state, hook| {
                next_state(state, Event::Hook(hook))
            });
        (state, prompts)
    }
}

fn events(data: &[u8]) -> impl Iterator<Item = Value> + '_ {
    data.split(|byte| *byte == b'\n')
        .filter_map(|raw| serde_json::from_slice::<Value>(raw).ok())
        .filter(Value::is_object)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::cell::Cell;

    use foundry_proto::factory::Power;
    use foundry_proto::ids::{MachineId, SessionId};
    use uuid::Uuid;

    use crate::factory::vims::Change;
    use crate::factory::vims::answer::WorkspaceState;
    use crate::factory::vims::fake::{FakeVims, Reply, real};
    use crate::factory::vims::relay::keys::{SessionStep, session_key};
    use crate::factory::vims::relay::scripts::{
        Access, Caller, EXIT_NOT_OWNER, EXIT_NOT_READY, EXIT_SENT_ALREADY, EXIT_SESSION_EXISTS,
        Kind, Launch, Owner, Reading, attach_exec, capture_exec, fence_exec, kill_exec,
        launch_exec, prompt_exec, read_exec, send_exec, session_dir,
    };
    use crate::factory::vims::{Exec, OpState, PRECONDITION_FAILED, Vims, VimsError, exec_call};

    const WS: &str = "wsp_1";
    const SESSION: &str = "5e550000-0000-4000-8000-000000000001";
    const MACHINE: &str = "3ac00000-0000-4000-8000-000000000003";
    const OTHER: &str = "3ac00000-0000-4000-8000-000000000004";
    const START: &str = r#"{"hook_event_name":"SessionStart"}"#;
    const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit"}"#;
    const STOP: &str = r#"{"hook_event_name":"Stop"}"#;

    fn session() -> SessionId {
        SessionId(Uuid::parse_str(SESSION).unwrap())
    }

    fn caller(generation: u64, machine: &str) -> Caller {
        Caller::new(
            session(),
            Owner {
                generation,
                machine: MachineId(Uuid::parse_str(machine).unwrap()),
            },
        )
    }

    fn launch() -> Launch {
        Launch {
            checkout: "/workspace/repo".into(),
            model: "opus".into(),
            resume: None,
            kind: Kind::Manual,
            hooks: r#"{"hooks":{}}"#.into(),
        }
    }

    struct Seen {
        pane: Option<u64>,
        journal: String,
    }

    struct Host {
        fake: FakeVims,
        keys: Cell<u32>,
    }

    impl Host {
        fn new() -> Self {
            let fake = FakeVims::new();
            fake.workspace(WS);
            Self {
                fake,
                keys: Cell::new(0),
            }
        }

        fn key(&self) -> String {
            self.keys.set(self.keys.get() + 1);
            format!("foundry:test:key-{}", self.keys.get())
        }

        fn run(&self, exec: &Exec) -> (i32, String) {
            let operation = self.fake.exec(WS, exec, &self.key()).unwrap();
            let shown = self.fake.operation(&operation.id).unwrap();
            assert_eq!(shown.state, OpState::Finished);
            let logs = self.fake.operation_logs(&operation.id).unwrap();
            (shown.exit_code.unwrap(), logs)
        }

        fn exit(&self, exec: &Exec) -> i32 {
            self.run(exec).0
        }

        fn attach(&self, caller: &Caller, access: Access) -> bool {
            let exec = attach_exec(caller, access);
            self.fake.call(&exec_call(WS, &exec).unwrap()).is_ok()
        }

        fn read(&self, caller: &Caller, offset: u64) -> Seen {
            let (code, logs) = self.run(&read_exec(caller, offset));
            assert_eq!(code, 0, "{logs}");
            let reading = Reading::read(&logs).expect("a reading");
            Seen {
                pane: reading.pane,
                journal: reading.journal.to_owned(),
            }
        }

        fn fenced(&self, caller: &Caller) {
            assert_eq!(self.exit(&fence_exec(caller)), 0);
        }

        fn launched(&self, caller: &Caller) {
            assert_eq!(self.exit(&launch_exec(caller, &launch())), 0);
        }

        fn started(&self, caller: &Caller) {
            self.fenced(caller);
            self.launched(caller);
        }

        fn relay(&self) -> super::KeptSession {
            self.fake.kept_session(WS, session()).expect("a session")
        }

        fn append(&self, line: &str) {
            self.fake.append(WS, session(), line);
        }
    }

    #[test]
    fn a_launch_starts_the_tmux_session_once() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.fenced(&me);
        assert_eq!(host.relay().launches, 0);
        host.launched(&me);
        assert!(host.relay().running);
        assert_eq!(host.relay().launches, 1);
        assert_eq!(host.exit(&launch_exec(&me, &launch())), EXIT_SESSION_EXISTS);
        assert_eq!(host.relay().launches, 1);
        let dir = session_dir(session());
        assert_eq!(
            host.relay().command,
            [
                "claude",
                "--settings",
                &format!("{dir}/hooks.json"),
                "--model",
                "opus"
            ]
        );
        assert_eq!(host.relay().hooks.as_deref(), Some(r#"{"hooks":{}}"#));
    }

    #[test]
    fn the_session_outlives_its_exec() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        host.fake.pane_at(WS, session(), 1700);
        let reading = host.read(&me, 0);
        assert_eq!(reading.pane, Some(1700));
        assert_eq!(reading.journal, "");
        assert!(host.relay().running);
    }

    #[test]
    fn the_session_survives_pause_sleep_and_start() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        assert_eq!(host.fake.list().unwrap()[0].power, Power::Running);

        host.fake.pause(WS, "foundry:test:pause-1").unwrap();
        assert_eq!(host.fake.list().unwrap()[0].power, Power::Paused);
        assert_eq!(host.fake.show(WS).unwrap().state, WorkspaceState::Paused);
        let keyed = host
            .fake
            .exec(WS, &read_exec(&me, 0), "while-paused")
            .unwrap_err();
        assert_eq!(keyed.code(), Some(PRECONDITION_FAILED));
        let unkeyed = host.fake.run(WS, &read_exec(&me, 0)).unwrap_err();
        assert_eq!(unkeyed.code(), Some(PRECONDITION_FAILED));
        host.fake.start(WS, "foundry:test:start-1").unwrap();
        assert_eq!(host.fake.list().unwrap()[0].power, Power::Running);
        assert!(host.read(&me, 0).pane.is_some());
        assert_eq!(host.relay().launches, 1);

        host.fake.sleep(WS);
        assert_eq!(host.fake.list().unwrap()[0].power, Power::Asleep);
        assert_eq!(
            host.fake
                .exec(WS, &read_exec(&me, 0), "while-asleep")
                .unwrap_err()
                .code(),
            Some(PRECONDITION_FAILED)
        );
        host.fake.start(WS, "foundry:test:start-2").unwrap();
        assert!(host.read(&me, 0).pane.is_some());
        assert!(host.relay().running);
        assert_eq!(host.relay().launches, 1);
    }

    #[test]
    fn a_kill_ends_the_session_and_a_later_launch_starts_another() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        assert!(host.attach(&me, Access::ReadWrite));
        assert_eq!(host.relay().clients, 1);
        assert_eq!(host.exit(&kill_exec(&me)), 0);
        assert!(!host.relay().running);
        assert_eq!(host.relay().clients, 0);
        assert_eq!(host.read(&me, 0).pane, None);
        assert_eq!(host.exit(&kill_exec(&me)), 0);
        host.launched(&me);
        assert_eq!(host.relay().launches, 2);
        assert!(host.relay().running);
    }

    #[test]
    fn a_fence_detaches_the_clients_and_a_newer_generation_takes_the_session() {
        let host = Host::new();
        let first = caller(1, MACHINE);
        host.started(&first);
        assert!(host.attach(&first, Access::ReadOnly));
        assert_eq!(host.relay().clients, 1);
        host.fenced(&first);
        assert_eq!(host.relay().clients, 0);

        assert!(host.attach(&first, Access::ReadWrite));
        let second = caller(2, MACHINE);
        host.fenced(&second);
        assert_eq!(host.relay().clients, 0);
        assert_eq!(host.relay().owner, Some(second.owner));
        assert!(host.relay().running);

        assert!(!host.attach(&first, Access::ReadWrite));
        assert_eq!(host.relay().clients, 0);
        assert_eq!(
            host.exit(&send_exec(&first, 1, 0, "hello", None)),
            EXIT_NOT_OWNER
        );
        assert_eq!(host.exit(&kill_exec(&first)), EXIT_NOT_OWNER);
        assert!(host.relay().running);
        assert_eq!(host.exit(&fence_exec(&first)), EXIT_NOT_OWNER);
    }

    #[test]
    fn a_step_other_than_a_fence_needs_the_owner() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        assert_eq!(host.exit(&launch_exec(&me, &launch())), EXIT_NOT_OWNER);
        assert_eq!(host.fake.kept_session(WS, session()), None);
        host.fenced(&me);
        assert_eq!(host.relay().owner, Some(me.owner));
        let other = caller(1, OTHER);
        assert_eq!(host.exit(&fence_exec(&other)), EXIT_NOT_OWNER);
        assert_eq!(host.exit(&launch_exec(&other, &launch())), EXIT_NOT_OWNER);
        assert_eq!(host.relay().owner, Some(me.owner));
        assert_eq!(host.relay().launches, 0);
    }

    #[test]
    fn the_test_appends_hook_lines_and_moves_the_pane_time() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        host.append("aaaa");
        host.append("bbbb");
        host.fake.pane_at(WS, session(), 42);
        assert_eq!(host.relay().journal, "aaaa\nbbbb\n");
        let all = host.read(&me, 0);
        assert_eq!(all.pane, Some(42));
        assert_eq!(all.journal, "aaaa\nbbbb\n");
        assert_eq!(host.read(&me, 5).journal, "bbbb\n");
        assert_eq!(host.read(&me, 10).journal, "");
        assert_eq!(host.read(&me, 99).journal, "");
        let mut cut = read_exec(&me, 0);
        cut.argv[9] = "3".into();
        let (code, logs) = host.run(&cut);
        assert_eq!(code, 0);
        assert_eq!(Reading::read(&logs).unwrap().journal, "aaaa\n");
        cut.argv[9] = "5".into();
        let (_, logs) = host.run(&cut);
        assert_eq!(Reading::read(&logs).unwrap().journal, "aaaa\n");
        cut.argv[9] = "6".into();
        let (_, logs) = host.run(&cut);
        assert_eq!(Reading::read(&logs).unwrap().journal, "aaaa\nbbbb\n");
    }

    #[test]
    fn a_hook_line_can_come_before_any_fence() {
        let host = Host::new();
        host.append("early");
        let me = caller(1, MACHINE);
        assert_eq!(host.exit(&launch_exec(&me, &launch())), EXIT_NOT_OWNER);
        host.fenced(&me);
        assert_eq!(host.read(&me, 0).journal, "early\n");
    }

    #[test]
    fn a_prompt_is_typed_once_and_only_into_an_idle_session() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        assert_eq!(host.exit(&prompt_exec(&me, "go")), EXIT_NOT_READY);
        assert!(host.relay().typed.is_empty());
        assert!(!host.relay().prompted);
        host.append(START);
        assert_eq!(host.exit(&prompt_exec(&me, "go")), 0);
        assert_eq!(host.relay().typed, ["go"]);
        assert!(host.relay().prompted);
        assert_eq!(host.exit(&prompt_exec(&me, "again")), EXIT_SENT_ALREADY);
        assert_eq!(host.relay().typed, ["go"]);
        assert_eq!(host.run(&capture_exec(&me)), (0, "go".to_owned()));
    }

    #[test]
    fn a_send_follows_the_guard_and_keeps_its_body_out_of_argv() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        host.append(START);
        assert_eq!(host.exit(&prompt_exec(&me, "go")), 0);
        host.append(PROMPT);
        assert_eq!(
            host.exit(&send_exec(&me, 1, 1, "next", Some("BODY-MARKER-77"))),
            EXIT_NOT_READY
        );
        host.append(STOP);
        assert_eq!(
            host.exit(&send_exec(&me, 1, 5, "next", Some("BODY-MARKER-77"))),
            EXIT_NOT_READY
        );
        assert_eq!(
            host.exit(&send_exec(&me, 1, 1, "next", Some("BODY-MARKER-77"))),
            0
        );
        assert_eq!(host.relay().typed, ["go", "next"]);
        assert_eq!(
            host.relay().bodies.get(&1).map(String::as_str),
            Some("BODY-MARKER-77")
        );
        assert!(host.relay().sent.contains(&1));
        assert_eq!(
            host.exit(&send_exec(&me, 1, 1, "next", Some("BODY-MARKER-77"))),
            EXIT_SENT_ALREADY
        );
        assert_eq!(host.exit(&send_exec(&me, 2, 1, "plain", None)), 0);
        assert!(!host.relay().bodies.contains_key(&2));
        assert_eq!(host.exit(&send_exec(&me, 3, 1, "", None)), 2);
        assert_eq!(host.exit(&send_exec(&me, 3, 1, "bad\u{7}line", None)), 2);
        assert!(!host.relay().sent.contains(&3));
        for call in host.fake.calls() {
            assert!(!call.argv().iter().any(|arg| arg.contains("BODY-MARKER-77")));
        }
    }

    #[test]
    fn a_lost_answer_to_a_launch_found_by_its_key_started_one_session() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.fenced(&me);
        host.fake.lose("foundry-relay-launch");
        let key = session_key(session(), &SessionStep::Launch(1), 1);
        let exec = launch_exec(&me, &launch());
        let error = host.fake.exec(WS, &exec, &key).unwrap_err();
        assert!(matches!(error, VimsError::Timeout { .. }), "{error:?}");
        assert_eq!(host.relay().launches, 1);
        let found = host.fake.operations_by_key(&key).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].state, OpState::Finished);
        assert_eq!(found[0].exit_code, Some(0));
        let again = host.fake.exec(WS, &exec, &key).unwrap();
        assert_eq!(again.id, found[0].id);
        assert_eq!(host.relay().launches, 1);
        assert_eq!(host.fake.operation(&again.id).unwrap().exit_code, Some(0));
    }

    #[test]
    fn a_lose_drops_only_the_next_matching_answer() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.fenced(&me);
        host.fake.lose("foundry-relay-launch");
        let exec = launch_exec(&me, &launch());
        let first = session_key(session(), &SessionStep::Launch(1), 1);
        let error = host.fake.exec(WS, &exec, &first).unwrap_err();
        assert!(matches!(error, VimsError::Timeout { .. }), "{error:?}");
        let second = session_key(session(), &SessionStep::Launch(2), 1);
        let answered = host.fake.exec(WS, &exec, &second).unwrap();
        assert_eq!(
            host.fake.operation(&answered.id).unwrap().exit_code,
            Some(EXIT_SESSION_EXISTS)
        );
        assert_eq!(host.relay().launches, 1);
    }

    #[test]
    fn a_workspace_the_fake_does_not_keep_is_answered_by_the_script() {
        let fake = FakeVims::new();
        fake.workspace(WS);
        fake.on("exec", Reply::ok(real::exec_op("op_9", "wsp_2")));
        let me = caller(1, MACHINE);
        let other = fake
            .exec("wsp_2", &fence_exec(&me), "foundry:test:k1")
            .unwrap();
        assert_eq!(other.id, "op_9");
        assert_eq!(fake.kept_session("wsp_2", session()), None);
        assert_eq!(fake.kept_session(WS, session()), None);
    }

    #[test]
    fn a_command_that_is_no_relay_step_on_a_running_kept_workspace_is_answered_by_the_script() {
        let fake = FakeVims::new();
        fake.workspace(WS);
        fake.on("exec", Reply::ok(real::exec_op("op_9", WS)));
        let exec = Exec {
            cwd: None,
            timeout_seconds: None,
            no_wait: true,
            argv: vec!["true".into()],
            stdin: Vec::new(),
        };
        assert_eq!(fake.exec(WS, &exec, "foundry:test:k1").unwrap().id, "op_9");
    }

    fn idle_after(lines: &[&str], want: u64) -> bool {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        for line in lines {
            host.append(line);
        }
        match host.exit(&send_exec(&me, 1, want, "next", None)) {
            0 => true,
            EXIT_NOT_READY => false,
            other => panic!("exit {other}"),
        }
    }

    #[test]
    fn the_guard_reads_idle_as_p1_s_state_rules_do() {
        let subagent = r#"{"hook_event_name":"Stop","background_tasks":[{"type":"subagent","status":"running"}],"last_assistant_message":"Waiting."}"#;
        let stuck = r#"{"hook_event_name":"Stop","background_tasks":[{"type":"subagent","status":"running"}],"last_assistant_message":"Done.\nFACTORY-STOP: stuck\n"}"#;
        let shell = r#"{"hook_event_name":"Stop","background_tasks":[{"type":"shell","status":"running"}],"last_assistant_message":"Serving."}"#;
        let permission = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission"}"#;
        let end =
            |reason: &str| format!(r#"{{"hook_event_name":"SessionEnd","reason":"{reason}"}}"#);
        assert!(!idle_after(&[START, PROMPT, permission], 1));
        assert!(!idle_after(&[START, PROMPT, subagent], 1));
        assert!(idle_after(&[START, PROMPT, stuck], 1));
        assert!(idle_after(&[START, PROMPT, shell], 1));
        assert!(!idle_after(&[START, PROMPT, STOP, &end("other")], 1));
        assert!(idle_after(&[START, PROMPT, STOP, &end("clear"), START], 1));
        assert!(idle_after(&[START, PROMPT, STOP], 1));
        assert!(!idle_after(&[START, PROMPT], 1));
    }

    #[test]
    fn a_relaunch_reads_the_journal_from_its_offset_and_counts_prompts_from_the_start() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        for line in [START, PROMPT, STOP] {
            host.append(line);
        }
        assert_eq!(host.exit(&kill_exec(&me)), 0);
        host.launched(&me);
        let length = host.relay().journal.len() as u64;
        assert!(length > 0);
        assert_eq!(host.relay().launch_offset, Some(length));
        assert_eq!(
            host.exit(&send_exec(&me, 1, 1, "next", None)),
            EXIT_NOT_READY
        );
        host.append(START);
        assert_eq!(host.exit(&send_exec(&me, 1, 1, "next", None)), 0);
    }

    #[test]
    fn a_step_on_a_session_no_fence_made_makes_none() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        for exec in [
            launch_exec(&me, &launch()),
            kill_exec(&me),
            read_exec(&me, 0),
            capture_exec(&me),
            send_exec(&me, 1, 0, "x", None),
        ] {
            assert_eq!(host.exit(&exec), EXIT_NOT_OWNER);
        }
        assert_eq!(host.fake.kept_session(WS, session()), None);
    }

    #[test]
    fn a_machine_id_is_lowercase_hex_and_dashes_as_the_prelude_takes_it() {
        let host = Host::new();
        let mut exec = fence_exec(&caller(1, MACHINE));
        exec.argv[7] = MACHINE.to_uppercase();
        assert_eq!(host.exit(&exec), 2);
        assert_eq!(host.fake.kept_session(WS, session()), None);
    }

    #[test]
    fn a_kept_workspace_shows_start_and_pause_in_the_words_show_is_read_by() {
        let host = Host::new();
        let fake = &host.fake;
        assert_eq!(fake.show(WS).unwrap().state, WorkspaceState::Running);
        fake.pause(WS, "foundry:test:p1").unwrap();
        assert_eq!(fake.show(WS).unwrap().state, WorkspaceState::Paused);
        let started = fake.start(WS, "foundry:test:s1").unwrap();
        let Change::Workspace(workspace) = started else {
            panic!("{started:?}");
        };
        assert_eq!(workspace.state, WorkspaceState::Running);
        assert_eq!(fake.show(WS).unwrap().state, WorkspaceState::Running);
        fake.sleep(WS);
        assert_eq!(fake.show(WS).unwrap().state, WorkspaceState::Paused);
        let paused = fake.pause(WS, "foundry:test:p2").unwrap();
        let Change::Workspace(workspace) = paused else {
            panic!("{paused:?}");
        };
        assert_eq!(workspace.state, WorkspaceState::Paused);
    }

    mod show_shape {
        use serde_json::{Value, json};

        use super::*;
        use crate::factory::vims::Call;

        fn answered(fake: &FakeVims, command: &'static str) -> Value {
            let call = match command {
                "show" => Call::new(command).arg(WS),
                _ => Call::new(command)
                    .arg(WS)
                    .keyed(format!("foundry:test:{command}")),
            };
            serde_json::from_str(&fake.call(&call).unwrap()).unwrap()
        }

        #[test]
        fn a_kept_workspace_answers_start_pause_and_show_with_its_state_nested_as_vims_does() {
            let host = Host::new();
            let fake = &host.fake;
            let state = |state: &str, reason: &str| json!({"id": WS, "status": {"state": state, "reason": reason}});
            assert_eq!(answered(fake, "show"), state("ready", "READY"));
            assert_eq!(answered(fake, "pause"), state("paused", "USER_PAUSED"));
            assert_eq!(answered(fake, "show"), state("paused", "USER_PAUSED"));
            assert_eq!(answered(fake, "start"), state("ready", "READY"));
            fake.sleep(WS);
            assert_eq!(answered(fake, "show"), state("paused", "AUTO_SLEEP"));
        }

        #[test]
        fn an_exec_on_a_workspace_that_is_not_running_keeps_its_words() {
            let host = Host::new();
            host.fake.sleep(WS);
            let exec = fence_exec(&caller(1, MACHINE));
            let refused = host.fake.exec(WS, &exec, &host.key());
            let Err(error) = refused else {
                panic!("{refused:?}");
            };
            assert!(error.to_string().contains("workspace is asleep"), "{error}");
        }
    }

    #[test]
    fn a_killed_session_cannot_be_attached_or_captured_and_an_access_is_checked() {
        let host = Host::new();
        let me = caller(1, MACHINE);
        host.started(&me);
        let mut bad = attach_exec(&me, Access::ReadOnly);
        *bad.argv.last_mut().unwrap() = "write".into();
        assert!(host.fake.call(&exec_call(WS, &bad).unwrap()).is_err());
        assert_eq!(host.relay().clients, 0);
        assert_eq!(host.exit(&kill_exec(&me)), 0);
        assert!(!host.attach(&me, Access::ReadOnly));
        assert_eq!(host.exit(&capture_exec(&me)), 1);
    }

    #[test]
    fn a_scripted_ls_is_answered_by_the_script_while_a_workspace_is_kept() {
        let fake = FakeVims::new();
        fake.workspace(WS);
        fake.on("ls", Reply::ok(r#"{"items":[]}"#));
        assert!(fake.list().unwrap().is_empty());
    }

    mod vims_0_1_shapes {
        use serde_json::{Value, json};

        use super::*;
        use crate::factory::vims::Call;

        fn answer(host: &Host, call: &Call) -> Value {
            serde_json::from_str(&host.fake.call(call).unwrap()).unwrap()
        }

        #[test]
        fn a_relay_step_sent_with_no_wait_is_pending_and_the_next_show_finishes_it() {
            let host = Host::new();
            let me = caller(1, MACHINE);
            let fence = fence_exec(&me);
            assert!(fence.no_wait);
            let call = exec_call(WS, &fence).unwrap().keyed(host.key());
            assert!(!call.runs_attached());
            let made = answer(&host, &call);
            assert_eq!(made["kind"], "workspace.execute-interactive");
            assert_eq!(made["target"], json!({"kind": "Workspace", "id": WS}));
            assert_eq!(made["state"], "pending");
            assert!(made.get("result").is_none(), "{made}");
            let id = made["id"].as_str().unwrap();
            let shown = answer(&host, &Call::new("operation show").arg(id));
            assert_eq!(shown["id"], id);
            assert_eq!(shown["state"], "succeeded");
            assert_eq!(shown["target"]["id"], WS);
            assert_eq!(shown["result"]["hostResult"]["exitCode"], 0);
            let refused = answer(
                &host,
                &exec_call(WS, &fence_exec(&caller(0, OTHER)))
                    .unwrap()
                    .keyed(host.key()),
            );
            assert_eq!(refused["state"], "pending");
            assert!(refused.get("result").is_none(), "{refused}");
            let refused_id = refused["id"].as_str().unwrap();
            let refused_shown = answer(&host, &Call::new("operation show").arg(refused_id));
            assert_eq!(refused_shown["state"], "succeeded");
            assert_eq!(
                refused_shown["result"]["hostResult"]["exitCode"],
                EXIT_NOT_OWNER
            );
            let logs = host
                .fake
                .call(&Call::new("operation logs").arg(id))
                .unwrap();
            let events: Vec<Value> = logs
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(events.first().unwrap()["type"], "started");
            assert_eq!(events.last().unwrap()["type"], "exit");
            assert_eq!(events.last().unwrap()["code"], 0);
            assert!(events.iter().all(|event| {
                event["version"]
                    .as_str()
                    .unwrap()
                    .starts_with("cv.cli.event/")
            }));
        }
    }

    mod stdin_reaches_the_command {
        use serde_json::Value;

        use super::*;
        use crate::factory::vims::{Call, Operation};

        fn short(mut exec: Exec) -> Exec {
            exec.stdin.pop();
            exec
        }

        fn no_wait(exec: &Exec) -> Call {
            let mut call = Call::new("exec").arg(WS).arg("--no-wait");
            if let Some(seconds) = exec.timeout_seconds {
                call = call.arg("--timeout").arg(seconds.to_string());
            }
            call.after(crate::factory::vims::wire(WS, &exec.argv).unwrap())
                .input(exec.stdin.clone())
        }

        fn waits(exec: &Exec) -> Call {
            let mut call = Call::new("exec").arg(WS);
            if let Some(seconds) = exec.timeout_seconds {
                call = call.arg("--timeout").arg(seconds.to_string());
            }
            call.after(crate::factory::vims::wire(WS, &exec.argv).unwrap())
                .input(exec.stdin.clone())
        }

        #[test]
        fn a_no_wait_exec_that_carries_stdin_never_starts_its_command() {
            let host = Host::new();
            let me = caller(1, MACHINE);
            host.fenced(&me);
            let exec = launch_exec(&me, &launch());
            let made = host.fake.call(&no_wait(&exec).keyed(host.key())).unwrap();
            let operation = Operation::read(&made).unwrap();
            assert_eq!(operation.state, OpState::Running);
            for _ in 0..3 {
                let shown = host.fake.operation(&operation.id).unwrap();
                assert_eq!(shown.state, OpState::Running);
                assert_eq!(shown.exit_code, None);
            }
            assert_eq!(host.fake.operation_logs(&operation.id).unwrap(), "");
            assert_eq!(host.relay().launches, 0);
        }

        #[test]
        fn a_no_wait_exec_that_carries_stdin_never_starts_whatever_the_script_answers() {
            let fake = FakeVims::new();
            fake.on("exec", Reply::ok(real::exec_op("op_scripted", WS)));
            let exec = Exec {
                cwd: None,
                timeout_seconds: Some(60),
                no_wait: true,
                argv: vec!["cat".to_owned()],
                stdin: b"the body".to_vec(),
            };
            let made = fake.call(&no_wait(&exec)).unwrap();
            let operation = Operation::read(&made).unwrap();
            assert_ne!(operation.id, "op_scripted");
            assert_eq!(
                fake.operation(&operation.id).unwrap().state,
                OpState::Running
            );
        }

        #[test]
        fn an_exec_that_carries_stdin_and_waits_streams_its_command_and_then_its_operation() {
            let host = Host::new();
            let me = caller(1, MACHINE);
            host.fenced(&me);
            let call = waits(&launch_exec(&me, &launch())).keyed(host.key());
            let streamed = host.fake.call(&call).unwrap();
            let events: Vec<Value> = streamed
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            let kinds: Vec<&str> = events
                .iter()
                .map(|event| event["type"].as_str().unwrap())
                .collect();
            assert_eq!(kinds.first(), Some(&"started"));
            assert_eq!(kinds[kinds.len() - 2..], ["exit", "operation"]);
            let operation = Operation::read(&streamed).unwrap();
            assert_eq!(operation.state, OpState::Finished);
            assert_eq!(operation.exit_code, Some(0));
            assert_eq!(events[0]["operationId"], operation.id.as_str());
            let shown = host.fake.operation(&operation.id).unwrap();
            assert_eq!(shown.state, OpState::Finished);
            assert_eq!(shown.exit_code, Some(0));
            assert_eq!(host.relay().launches, 1);
        }

        #[test]
        fn a_launch_prompt_and_send_built_as_the_relay_builds_them_run_and_finish() {
            let host = Host::new();
            let me = caller(1, MACHINE);
            host.started(&me);
            let relay = host.relay();
            assert_eq!(relay.launches, 1);
            assert_eq!(relay.hooks.as_deref(), Some(r#"{"hooks":{}}"#));
            assert_eq!(
                relay.command,
                [
                    "claude".to_owned(),
                    "--settings".to_owned(),
                    format!("{}/hooks.json", session_dir(session())),
                    "--model".to_owned(),
                    "opus".to_owned(),
                ]
            );
            host.append(START);
            assert_eq!(host.exit(&prompt_exec(&me, "go")), 0);
            host.append(PROMPT);
            host.append(STOP);
            assert_eq!(
                host.exit(&send_exec(&me, 1, 1, "next", Some("the body"))),
                0
            );
            assert_eq!(host.relay().typed, ["go", "next"]);
            assert_eq!(
                host.relay().bodies.get(&1).map(String::as_str),
                Some("the body")
            );
        }

        #[test]
        fn a_step_whose_command_fails_is_read_as_its_operation_with_the_command_s_code() {
            let host = Host::new();
            let me = caller(1, MACHINE);
            host.fenced(&me);
            assert_eq!(host.exit(&short(launch_exec(&me, &launch()))), 1);
            assert_eq!(host.relay().launches, 0);
            host.launched(&me);
            host.append(START);
            assert_eq!(host.exit(&short(prompt_exec(&me, "go"))), 1);
            assert!(!host.relay().prompted);
            assert_eq!(host.exit(&prompt_exec(&me, "go")), 0);
            host.append(PROMPT);
            host.append(STOP);
            let send = short(send_exec(&me, 1, 1, "next", Some("the body")));
            assert_eq!(host.exit(&send), 1);
            assert!(!host.relay().sent.contains(&1));
        }
    }
}
