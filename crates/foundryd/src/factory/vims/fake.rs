//! Vims in memory, for tests.
//!
//! [`FakeVims`] answers each call from a script kept per command ([`FakeVims::on`]), in the
//! order scripted. A call nothing answers could not run. It keeps what Vims answered a call
//! that carries an idempotency key, an answer or a refusal, as Vims keeps an operation by its
//! key; a failure with no answer from Vims holds no key: a repeat of the key with
//! the same request is answered as the first call was, without spending the script, and the
//! key with a different request is refused with `IDEMPOTENCY_KEY_REUSED`. A reply can be
//! [`Reply::dropped`]: the call was taken and kept by its key, and its answer never came back.
//! A reply can also be tied to a needle ([`FakeVims::when`]): it answers the next call of the
//! command that holds the needle in an argument or on standard input, before the command's own
//! script, so a test names a script by its marker and not by the order of the calls.
//! `operation list` with a key, when nothing is scripted for it, finds what the key made. Its
//! answers go through [`finish`], so a scripted failure reads as the real `vims`'s would. Every
//! call is recorded, in order.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use foundry_proto::ids::SessionId;
use serde_json::{Value, json};

use super::cli::{Outcome, TOKEN_VAR, finish};
use super::keys::accepted;
use super::{ARGUMENT_LIMIT, ARGUMENT_RULE, Call, Exec, KEY_FLAG, Tty, Vims, VimsError, unsplit};

mod workspace;

use workspace::Kept;
pub use workspace::KeptSession;

/// What the fake answers one call with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    outcome: Outcome,
    dropped: bool,
}

impl Reply {
    /// Vims answered with `stdout`.
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self::exit(0, stdout, "")
    }

    pub fn refused(code: &str, message: &str) -> Self {
        let error = json!({"error": {"code": code, "message": message}});
        Self::exit(1, "", error.to_string())
    }

    /// `vims` exited with `status`, `stdout` and `stderr`.
    pub fn exit(status: i32, stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self::outcome(Outcome::Exit {
            status: Some(status),
            stdout: stdout.into(),
            stderr: stderr.into(),
        })
    }

    /// No answer within the limit, from a call Vims never took.
    pub fn timeout() -> Self {
        Self::outcome(Outcome::TimedOut)
    }

    /// `vims` could not run.
    pub fn not_run(reason: impl Into<String>) -> Self {
        Self::outcome(Outcome::NotStarted(reason.into()))
    }

    /// Any outcome.
    pub fn outcome(outcome: Outcome) -> Self {
        Self {
            outcome,
            dropped: false,
        }
    }

    /// The same reply taken by Vims and kept by the call's key, with the answer lost on its
    /// way back: the call itself gets no answer within the limit.
    pub fn dropped(mut self) -> Self {
        self.dropped = true;
        self
    }
}

/// Vims that answers from a script and records every call.
#[derive(Debug, Default)]
pub struct FakeVims {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// Replies for each command, each answered in order.
    script: HashMap<String, VecDeque<Reply>>,
    /// Replies for the calls of a command that hold a needle, each answered in order, kept in
    /// the order the needles were first scripted.
    needles: Vec<(String, String, VecDeque<Reply>)>,
    /// What each key was taken with, and what it was answered.
    taken: HashMap<String, (Call, Outcome)>,
    calls: Vec<Call>,
    kept: Kept,
    lost: Vec<String>,
    ttys: Vec<(String, Exec)>,
    children: VecDeque<Vec<String>>,
    tty_fails: bool,
}

impl FakeVims {
    /// Vims with nothing scripted.
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers the next call of `command`, such as `operation show`, with `reply`. Several
    /// replies for one command answer its calls in the order they were scripted.
    pub fn on(&self, command: &str, reply: Reply) -> &Self {
        self.lock()
            .script
            .entry(command.to_owned())
            .or_default()
            .push_back(reply);
        self
    }

    /// Answers the next call of `command` that holds `needle` in an argument or on its standard
    /// input, with `reply`, before the command's own script is asked. Several replies for one
    /// command and needle answer its calls in order; a call no needle's queue answers falls to
    /// the command's script. A keyed call answered so is kept by its key as any other is.
    pub fn when(&self, command: &str, needle: &str, reply: Reply) -> &Self {
        let mut state = self.lock();
        match state
            .needles
            .iter_mut()
            .find(|(held, wanted, _)| held == command && wanted == needle)
        {
            Some((_, _, queue)) => queue.push_back(reply),
            None => state.needles.push((
                command.to_owned(),
                needle.to_owned(),
                VecDeque::from([reply]),
            )),
        }
        self
    }

    pub fn workspace(&self, id: &str) -> &Self {
        self.lock().kept.add(id);
        self
    }

    pub fn sleep(&self, id: &str) -> &Self {
        self.lock().kept.sleep(id);
        self
    }

    pub fn append(&self, id: &str, session: SessionId, line: &str) -> &Self {
        let mut state = self.lock();
        let journal = &mut state.kept.session(id, session).journal;
        journal.push_str(line);
        journal.push('\n');
        drop(state);
        self
    }

    pub fn pane_at(&self, id: &str, session: SessionId, time: u64) -> &Self {
        self.lock().kept.session(id, session).pane = time;
        self
    }

    pub fn end_session(&self, id: &str, session: SessionId) -> &Self {
        self.lock().kept.session(id, session).running = false;
        self
    }

    pub fn screen_shows(&self, id: &str, session: SessionId, text: &str) -> &Self {
        self.lock()
            .kept
            .session(id, session)
            .typed
            .push(text.to_owned());
        self
    }

    pub fn fail_tty(&self) -> &Self {
        self.lock().tty_fails = true;
        self
    }

    pub fn kept_session(&self, id: &str, session: SessionId) -> Option<KeptSession> {
        self.lock().kept.session_of(id, session)
    }

    pub fn lose(&self, needle: &str) -> &Self {
        self.lock().lost.push(needle.to_owned());
        self
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }

    pub fn tty_child(&self, argv: &[&str]) -> &Self {
        self.lock()
            .children
            .push_back(argv.iter().map(|word| (*word).to_owned()).collect());
        self
    }

    pub fn ttys(&self) -> Vec<(String, Exec)> {
        self.lock().ttys.clone()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn next(&mut self, call: &Call) -> Option<Reply> {
        let reply = self
            .unstarted(call)
            .or_else(|| self.needled(call))
            .or_else(|| self.kept_or_scripted(call))?;
        Some(if self.is_lost(call) {
            reply.dropped()
        } else {
            reply
        })
    }

    fn unstarted(&mut self, call: &Call) -> Option<Reply> {
        if call.command() != "exec" || call.stdin().is_empty() || call.streams_stdin() {
            return None;
        }
        Some(self.kept.unstarted(call.args.first()?))
    }

    fn holds(call: &Call, needle: &str) -> bool {
        call.argv().iter().any(|arg| arg.contains(needle))
            || String::from_utf8_lossy(call.stdin()).contains(needle)
    }

    fn needled(&mut self, call: &Call) -> Option<Reply> {
        let command = call.command();
        for (kind, needle, queue) in &mut self.needles {
            if kind == command && Self::holds(call, needle) && !queue.is_empty() {
                return queue.pop_front();
            }
        }
        None
    }

    fn kept_or_scripted(&mut self, call: &Call) -> Option<Reply> {
        let command = call.command();
        let scripted = self
            .script
            .get(command)
            .is_some_and(|queue| !queue.is_empty());
        if let Some(reply) = self.kept.answer(call, scripted) {
            return Some(reply);
        }
        self.script.get_mut(command).and_then(VecDeque::pop_front)
    }

    fn is_lost(&mut self, call: &Call) -> bool {
        let Some(at) = self
            .lost
            .iter()
            .position(|needle| Self::holds(call, needle))
        else {
            return false;
        };
        self.lost.remove(at);
        true
    }

    /// The answer to `call`, or `None` when nothing answers it.
    fn answer(&mut self, call: &Call) -> Option<Outcome> {
        if Self::sent_key(call).is_some_and(|key| !accepted(&key)) {
            return Some(Self::invalid_key());
        }
        if let Some(key) = call.key() {
            if let Some((first, outcome)) = self.taken.get(key) {
                if first.same_request(call) {
                    return Some(outcome.clone());
                }
                return Some(
                    Reply::refused(
                        "IDEMPOTENCY_KEY_REUSED",
                        &format!("the key {key} was used with a different request"),
                    )
                    .outcome,
                );
            }
            let reply = self.next(call)?;
            // Vims keeps what it answered; a call with no answer from it holds no key.
            let answered = matches!(
                finish(call, reply.outcome.clone()),
                Ok(_) | Err(VimsError::Refused { .. })
            );
            if reply.dropped || answered {
                self.taken
                    .insert(key.to_owned(), (call.clone(), reply.outcome.clone()));
            }
            return Some(if reply.dropped {
                Outcome::TimedOut
            } else {
                reply.outcome
            });
        }
        if let Some(reply) = self.next(call) {
            return Some(if reply.dropped {
                Outcome::TimedOut
            } else {
                reply.outcome
            });
        }
        (call.command() == "operation list").then(|| self.operations(call))
    }

    fn sent_key(call: &Call) -> Option<String> {
        if let Some(key) = call.key() {
            return Some(key.to_owned());
        }
        if call.command() != "operation list" {
            return None;
        }
        let argv = call.argv();
        argv.iter()
            .position(|arg| arg == KEY_FLAG)
            .and_then(|at| argv.get(at + 1))
            .cloned()
    }

    fn invalid_key() -> Outcome {
        let refusal = json!({
            "error": {
                "code": "INVALID_ARGUMENT",
                "message": "idempotencyKey is invalid",
                "retryable": false,
            },
        });
        Reply::exit(1, "", refusal.to_string()).outcome
    }

    fn operations(&self, call: &Call) -> Outcome {
        let key = Self::sent_key(call);
        let found: Vec<Value> = key
            .as_ref()
            .and_then(|key| self.taken.get(key).map(|taken| (key, taken)))
            .and_then(
                |(key, (first, outcome))| match finish(first, outcome.clone()) {
                    Ok(stdout) => {
                        let now = super::Operation::read(&stdout)
                            .and_then(|operation| self.kept.shown(&operation.id))
                            .and_then(|shown| finish(first, Reply::ok(shown).outcome).ok())
                            .unwrap_or(stdout);
                        serde_json::from_str(&now).ok().or_else(|| {
                            now.lines()
                                .rev()
                                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                                .find(|event| event["type"] == "operation")
                                .map(|event| event["data"].clone())
                        })
                    }
                    Err(VimsError::Refused { refusal, .. }) => Some(json!({
                        "id": format!("op_refused:{key}"),
                        "status": "refused",
                        "error": {"code": refusal.code, "message": refusal.message},
                    })),
                    Err(_) => None,
                },
            )
            .into_iter()
            .collect();
        Reply::ok(Value::Array(found).to_string()).outcome
    }
}

impl FakeVims {
    fn unusable(call: &Call) -> bool {
        call.after
            .iter()
            .any(|arg| arg.is_empty() || arg.len() > ARGUMENT_LIMIT)
    }

    fn usage() -> Outcome {
        let error = json!({"error": {"code": "USAGE", "message": ARGUMENT_RULE}});
        Reply::exit(2, "", error.to_string()).outcome
    }

    fn joined(call: &Call) -> Call {
        let mut joined = call.clone();
        if let Some(after) = unsplit(&call.after) {
            joined.after = after;
        }
        joined
    }
}

impl Vims for FakeVims {
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        let outcome = {
            let mut state = self.lock();
            state.calls.push(call.clone());
            if call.command() == "exec" && Self::unusable(call) {
                Some(Self::usage())
            } else {
                state.answer(&Self::joined(call))
            }
        };
        let outcome = outcome.unwrap_or_else(|| {
            Outcome::NotStarted(format!("no answer scripted for `{}`", call.command()))
        });
        finish(call, outcome)
    }

    fn tty(&self, workspace: &str, exec: &Exec) -> Result<Tty, VimsError> {
        super::tty_args(workspace, exec)?;
        let mut state = self.lock();
        state.ttys.push((workspace.to_owned(), exec.clone()));
        if state.tty_fails {
            return Err(VimsError::NotRun {
                command: "vims exec --tty".into(),
                reason: "the fake was told to fail".into(),
            });
        }
        let env = vec![(TOKEN_VAR.to_owned(), "fake-token".to_owned())];
        Ok(match state.children.pop_front() {
            Some(mut argv) => Tty {
                program: argv.remove(0).into(),
                args: argv,
                env,
            },
            None => Tty {
                program: "sleep".into(),
                args: vec!["30".to_owned()],
                env,
            },
        })
    }
}

pub mod real {
    use std::sync::LazyLock;

    use serde_json::{Value, json};

    pub const GITHUB: &str = include_str!("../../fixtures/vims/github.json");
    pub const TEMPLATE: &str = include_str!("../../fixtures/vims/template.json");
    pub const PROFILE: &str = include_str!("../../fixtures/vims/profile.json");
    pub const LIST: &str = include_str!("../../fixtures/vims/list.json");
    pub const NEW: &str = include_str!("samples/new.json");
    pub const OPERATION_CREATE: &str = include_str!("samples/operation-create.json");
    pub const EXEC: &str = include_str!("samples/exec.json");
    pub const OPERATION_EXEC: &str = include_str!("samples/operation-exec.json");
    pub const LOGS: &str = include_str!("samples/logs.ndjson");
    pub const EXEC_ATTACHED: &str = include_str!("samples/exec-attached.ndjson");
    pub const REMOVE: &str = include_str!("samples/remove.json");

    const RETIRED_AT: &str = "2026-11-30T00:00:00.000Z";

    pub fn edited(fixture: &str, edit: impl FnOnce(&mut Value)) -> String {
        let mut answer: Value = serde_json::from_str(fixture).expect("fixture is JSON");
        edit(&mut answer["data"]);
        answer.to_string()
    }

    pub fn github(connections: &[(&str, &str)]) -> String {
        edited(GITHUB, |data| {
            data["connections"] = connections
                .iter()
                .map(|(account, login)| {
                    json!({"account": account, "as": login, "repositories": "all"})
                })
                .collect();
        })
    }

    pub fn github_repos(account: &str, login: &str, repositories: &[&str]) -> String {
        edited(GITHUB, |data| {
            data["connections"] = json!([{
                "account": account,
                "as": login,
                "repositories": repositories,
            }]);
        })
    }

    pub fn template(
        name: &str,
        source_key: Option<&str>,
        sources: &[(&str, &str)],
        vcpu: Option<u32>,
    ) -> String {
        let sources = sources
            .iter()
            .map(|(repository, path)| json!({"repository": repository, "path": path}))
            .collect::<Vec<_>>();
        template_sources(name, source_key, Value::from(sources), vcpu)
    }

    pub fn template_sources(
        name: &str,
        source_key: Option<&str>,
        sources: Value,
        vcpu: Option<u32>,
    ) -> String {
        edited(TEMPLATE, |data| {
            data["name"] = json!(name);
            match source_key {
                Some(key) => data["sourceKey"] = json!(key),
                None => {
                    data.as_object_mut()
                        .expect("data is an object")
                        .remove("sourceKey");
                }
            }
            data["build"]["sources"] = sources;
            let machine = data["machine"]
                .as_object_mut()
                .expect("machine is an object");
            match vcpu {
                Some(vcpu) => machine.insert("cpuMillis".into(), json!(vcpu * 1000)),
                None => machine.remove("cpuMillis"),
            };
        })
    }

    pub fn list(items: &[(&str, &str, &str, &str)]) -> String {
        edited(LIST, |data| {
            let first = data["items"][0].clone();
            data["items"] = items
                .iter()
                .map(|(id, alias, state, reason)| {
                    let mut item = first.clone();
                    item["id"] = json!(id);
                    item["alias"] = json!(alias);
                    item["state"] = json!(state);
                    item["reason"] = json!(reason);
                    item
                })
                .collect();
        })
    }

    pub fn retired(template: &str) -> String {
        edited(template, |data| data["retiredAt"] = json!(RETIRED_AT))
    }

    pub fn new_op(id: &str, workspace: &str, state: &str) -> String {
        edited(NEW, |data| operation(data, id, workspace, state, None))
    }

    pub fn exec_op(id: &str, workspace: &str) -> String {
        edited(EXEC, |data| operation(data, id, workspace, "pending", None))
    }

    pub fn exec_streamed(id: &str, workspace: &str, output: &str, exit_code: i32) -> String {
        let mut events = Vec::new();
        for line in EXEC_ATTACHED.lines() {
            let mut event: Value = serde_json::from_str(line).expect("an event is JSON");
            match event["type"].as_str() {
                Some("started") => event["operationId"] = json!(id),
                Some("stdout") if output.is_empty() => continue,
                Some("stdout") => event["dataBase64"] = json!(standard_base64(output.as_bytes())),
                Some("exit") => event["code"] = json!(exit_code),
                Some("operation") => {
                    operation(
                        &mut event["data"],
                        id,
                        workspace,
                        "succeeded",
                        Some(exit_code),
                    );
                }
                _ => {}
            }
            events.push(event);
        }
        events.iter().map(|event| format!("{event}\n")).collect()
    }

    pub fn exec_streamed_failed(id: &str, workspace: &str, code: &str) -> String {
        let mut events = Vec::new();
        for line in EXEC_ATTACHED.lines() {
            let mut event: Value = serde_json::from_str(line).expect("an event is JSON");
            match event["type"].as_str() {
                Some("started") => event["operationId"] = json!(id),
                Some("operation") => {
                    operation(&mut event["data"], id, workspace, "failed", None);
                    event["data"]["error"] = json!({"code": code, "message": "timed out"});
                }
                _ => continue,
            }
            events.push(event);
        }
        events.iter().map(|event| format!("{event}\n")).collect()
    }

    static EXEC_RESULT: LazyLock<Value> = LazyLock::new(|| {
        let shown: Value = serde_json::from_str(OPERATION_EXEC).expect("fixture is JSON");
        shown["data"]["data"]["result"].clone()
    });

    pub fn operation_exec(
        id: &str,
        workspace: &str,
        state: &str,
        exit_code: Option<i32>,
    ) -> String {
        edited(OPERATION_EXEC, |answer| {
            operation(&mut answer["data"], id, workspace, state, exit_code)
        })
    }

    pub fn logs(output: &str, exit_code: i32) -> String {
        streamed("", output, exit_code)
    }

    pub fn streamed(stderr: &str, stdout: &str, exit_code: i32) -> String {
        let events: Vec<Value> = LOGS
            .lines()
            .map(|line| serde_json::from_str(line).expect("an event is JSON"))
            .collect();
        let event = |kind: &str| {
            events
                .iter()
                .find(|event| event["type"] == kind)
                .expect("the sample holds this event")
                .clone()
        };
        let mut kept = vec![event("started")];
        for (kind, printed) in [("stderr", stderr), ("stdout", stdout)] {
            if !printed.is_empty() {
                let mut printed_event = event(kind);
                printed_event["dataBase64"] = json!(standard_base64(printed.as_bytes()));
                kept.push(printed_event);
            }
        }
        let mut exit = event("exit");
        exit["code"] = json!(exit_code);
        kept.push(exit);
        kept.iter().map(|event| format!("{event}\n")).collect()
    }

    fn operation(data: &mut Value, id: &str, workspace: &str, state: &str, exit_code: Option<i32>) {
        data["id"] = json!(id);
        data["target"]["id"] = json!(workspace);
        data["state"] = json!(state);
        let result = data.get("result").cloned();
        let fields = data.as_object_mut().expect("data is an object");
        match exit_code {
            Some(code) => {
                let mut result = result.unwrap_or_else(|| EXEC_RESULT.clone());
                result["hostResult"]["exitCode"] = json!(code);
                result["workspaceId"] = json!(workspace);
                fields.insert("result".into(), result);
            }
            None => {
                fields.remove("result");
            }
        }
    }

    fn standard_base64(bytes: &[u8]) -> String {
        let mut text: String = crate::base64::encode_url(bytes)
            .chars()
            .map(|char| match char {
                '-' => '+',
                '_' => '/',
                other => other,
            })
            .collect();
        while !text.len().is_multiple_of(4) {
            text.push('=');
        }
        text
    }

    pub fn data(answer: &str) -> String {
        let answer: Value = serde_json::from_str(answer).expect("answer is JSON");
        answer["data"].to_string()
    }

    pub fn profile(skills: &[&str]) -> String {
        edited(PROFILE, |data| {
            let entry = data["manifest"]["claude/skills/factory-build/SKILL.md"].clone();
            data["manifest"] = skills
                .iter()
                .map(|skill| (format!("claude/skills/{skill}/SKILL.md"), entry.clone()))
                .collect::<serde_json::Map<_, _>>()
                .into();
        })
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;
    use crate::factory::vims::{Egress, Exec, Limit, OpState, Outcome, Vims, VimsError};

    fn new_op() -> String {
        real::new_op("op_1", "wsp_1", "pending")
    }

    fn exec(argv: &[&str], stdin: &[u8]) -> Exec {
        Exec {
            cwd: Some("/workspace/repo".into()),
            timeout_seconds: Some(1800),
            no_wait: true,
            argv: argv.iter().map(|part| part.to_string()).collect(),
            stdin: stdin.to_vec(),
        }
    }

    #[test]
    fn a_call_is_answered_by_the_script_for_its_command() {
        let fake = FakeVims::new();
        fake.on(
            "operation show",
            Reply::ok(real::operation_exec("op_9", "wsp_1", "succeeded", Some(0))),
        )
        .on("new", Reply::ok(new_op()));
        let shown = fake.operation("op_9").unwrap();
        assert_eq!(shown.id, "op_9");
        assert_eq!(shown.exit_code, Some(0));
        let made = fake
            .new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap();
        assert_eq!(made.workspace.as_deref(), Some("wsp_1"));
    }

    #[test]
    fn answers_for_one_command_come_in_the_order_scripted() {
        let fake = FakeVims::new();
        fake.on(
            "operation show",
            Reply::ok(real::operation_exec("op_1", "wsp_1", "pending", None)),
        )
        .on(
            "operation show",
            Reply::ok(real::operation_exec("op_1", "wsp_1", "succeeded", Some(0))),
        );
        assert_eq!(fake.operation("op_1").unwrap().state, OpState::Running);
        assert_eq!(fake.operation("op_1").unwrap().state, OpState::Finished);
    }

    #[test]
    fn a_call_nothing_answers_could_not_run() {
        let fake = FakeVims::new();
        let error = fake.operation("op_1").unwrap_err();
        assert!(matches!(error, VimsError::NotRun { .. }), "{error:?}");
        assert!(error.to_string().contains("no answer scripted"), "{error}");
    }

    #[test]
    fn a_repeated_key_is_answered_with_the_first_operation_and_spends_no_script() {
        let fake = FakeVims::new();
        fake.on("new", Reply::ok(new_op()))
            .on("new", Reply::ok(real::new_op("op_2", "wsp_2", "pending")));
        let first = fake
            .new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap();
        let again = fake
            .new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap();
        assert_eq!(again, first);
        let next = fake
            .new_workspace("golden:abc", Egress::Open, "foundry:test:k2")
            .unwrap();
        assert_eq!(next.id, "op_2");
        assert_eq!(fake.calls().len(), 3);
    }

    #[test]
    fn a_reused_key_with_a_different_request_is_refused() {
        let fake = FakeVims::new();
        fake.on("new", Reply::ok(new_op()));
        fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap();
        let error = fake
            .new_workspace("golden:abc", Egress::Closed, "foundry:test:k1")
            .unwrap_err();
        let refusal = error.refusal().expect("a refusal");
        assert_eq!(refusal.code, "IDEMPOTENCY_KEY_REUSED");
        assert_eq!(refusal.limit, None);
        // The first request still holds the key.
        assert_eq!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
                .unwrap()
                .id,
            "op_1"
        );
    }

    #[test]
    fn standard_input_is_part_of_the_request_a_key_holds() {
        let fake = FakeVims::new();
        fake.on("exec", Reply::ok(real::exec_op("op_5", "wsp_1")));
        fake.exec("wsp_1", &exec(&["cat"], b"one"), "foundry:test:k1")
            .unwrap();
        assert_eq!(
            fake.exec("wsp_1", &exec(&["cat"], b"one"), "foundry:test:k1")
                .unwrap()
                .id,
            "op_5"
        );
        let error = fake
            .exec("wsp_1", &exec(&["cat"], b"two"), "foundry:test:k1")
            .unwrap_err();
        assert_eq!(error.code(), Some("IDEMPOTENCY_KEY_REUSED"));
    }

    #[test]
    fn a_reused_key_with_another_command_or_argv_is_refused() {
        let fake = FakeVims::new();
        fake.on("pause", Reply::ok("{}"))
            .on("exec", Reply::ok(real::exec_op("op_5", "wsp_1")));
        fake.pause("wsp_1", "foundry:test:k1").unwrap();
        assert_eq!(
            fake.start("wsp_1", "foundry:test:k1").unwrap_err().code(),
            Some("IDEMPOTENCY_KEY_REUSED")
        );
        fake.exec("wsp_1", &exec(&["true"], b""), "foundry:test:k2")
            .unwrap();
        assert_eq!(
            fake.exec("wsp_1", &exec(&["false"], b""), "foundry:test:k2")
                .unwrap_err()
                .code(),
            Some("IDEMPOTENCY_KEY_REUSED")
        );
    }

    #[test]
    fn a_failure_vims_never_answered_holds_no_key() {
        let fake = FakeVims::new();
        fake.on("new", Reply::exit(1, "", "fetch failed: ECONNRESET"))
            .on(
                "new",
                Reply::outcome(Outcome::Exit {
                    status: None,
                    stdout: String::new(),
                    stderr: String::new(),
                }),
            )
            .on("new", Reply::ok(new_op()));
        for _ in 0..2 {
            assert!(matches!(
                fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1"),
                Err(VimsError::Unknown { .. })
            ));
            assert_eq!(fake.operations_by_key("foundry:test:k1").unwrap(), vec![]);
        }
        assert_eq!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
                .unwrap()
                .id,
            "op_1"
        );
    }

    #[test]
    fn a_dropped_answer_is_no_answer_but_the_call_was_taken() {
        let fake = FakeVims::new();
        fake.on("new", Reply::ok(new_op()).dropped());
        let error = fake
            .new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap_err();
        assert!(
            matches!(error, VimsError::Timeout { seconds: 30, .. }),
            "{error:?}"
        );
        let found = fake.operations_by_key("foundry:test:k1").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "op_1");
        assert_eq!(found[0].workspace.as_deref(), Some("wsp_1"));
        // Sent again with the same key, the call is answered with what Vims took.
        assert_eq!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
                .unwrap()
                .id,
            "op_1"
        );
    }

    #[test]
    fn a_dropped_stream_of_a_waited_stdin_exec_is_found_by_its_key() {
        let fake = FakeVims::new();
        fake.on(
            "exec",
            Reply::exit(3, real::exec_streamed("op_w", "wsp_1", "out\n", 3), "").dropped(),
        );
        let exec = exec(&["cat"], b"one");
        let error = fake.exec("wsp_1", &exec, "foundry:test:k1").unwrap_err();
        assert!(matches!(error, VimsError::Timeout { .. }), "{error:?}");
        let found = fake.operations_by_key("foundry:test:k1").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "op_w");
        assert_eq!(found[0].state, OpState::Finished);
        assert_eq!(found[0].exit_code, Some(3));
        let execs = fake
            .calls()
            .iter()
            .filter(|call| call.command() == "exec")
            .count();
        assert_eq!(execs, 1);
    }

    #[test]
    fn a_key_never_sent_finds_no_operation() {
        let fake = FakeVims::new();
        fake.on("new", Reply::ok(new_op()));
        fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap();
        assert_eq!(fake.operations_by_key("foundry:test:k9").unwrap(), vec![]);
    }

    #[test]
    fn a_call_that_never_reached_vims_holds_no_key() {
        let fake = FakeVims::new();
        fake.on("new", Reply::timeout())
            .on("new", Reply::ok(new_op()));
        assert!(matches!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1"),
            Err(VimsError::Timeout { .. })
        ));
        assert_eq!(fake.operations_by_key("foundry:test:k1").unwrap(), vec![]);
        assert_eq!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
                .unwrap()
                .id,
            "op_1"
        );
    }

    #[test]
    fn a_refusal_is_kept_by_its_key_and_the_next_attempt_is_a_new_call() {
        let fake = FakeVims::new();
        fake.on(
            "new",
            Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
        )
        .on("new", Reply::ok(new_op()));
        let refused = fake
            .new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap_err();
        assert_eq!(refused.refusal().unwrap().limit, Some(Limit::Quota));
        assert_eq!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
                .unwrap_err(),
            refused
        );
        assert_eq!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k2")
                .unwrap()
                .id,
            "op_1"
        );
    }

    #[test]
    fn a_scripted_operation_list_answers_before_the_kept_operations() {
        let fake = FakeVims::new();
        fake.on("operation list", Reply::ok("[]"))
            .on("new", Reply::ok(new_op()).dropped());
        let _ = fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1");
        assert_eq!(fake.operations_by_key("foundry:test:k1").unwrap(), vec![]);
        assert_eq!(fake.operations_by_key("foundry:test:k1").unwrap().len(), 1);
    }

    #[test]
    fn every_call_is_recorded_in_order_with_its_input() {
        let fake = FakeVims::new();
        fake.on("exec", Reply::ok(real::exec_op("op_5", "wsp_1")));
        fake.exec("wsp_1", &exec(&["cat"], b"body"), "foundry:test:k1")
            .unwrap();
        let _ = fake.show("wsp_1");
        let calls = fake.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].command(), "exec");
        assert_eq!(calls[0].stdin(), b"body");
        assert_eq!(calls[0].key(), Some("foundry:test:k1"));
        assert_eq!(calls[1].command(), "show");
        assert_eq!(calls[1].argv(), ["show", "wsp_1", "--json"]);
    }

    #[test]
    fn a_fake_is_vims_other_tasks_can_share() {
        let fake = std::sync::Arc::new(FakeVims::new());
        let vims: std::sync::Arc<dyn Vims> = fake.clone();
        fake.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
        assert_eq!(vims.show("wsp_1").unwrap().id, "wsp_1");
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn a_reply_for_a_needle_answers_the_call_that_holds_it_in_an_argument_or_on_stdin() {
        let fake = FakeVims::new();
        fake.on("exec", Reply::ok(real::exec_op("op_any", "wsp_1")))
            .when(
                "exec",
                "foundry:probe",
                Reply::ok(real::exec_op("op_probe", "wsp_1")),
            )
            .when(
                "exec",
                "the secret body",
                Reply::ok(real::exec_op("op_body", "wsp_1")),
            );
        assert_eq!(
            fake.exec(
                "wsp_1",
                &exec(&["bash", "-lc", "# foundry:probe\ntrue"], b""),
                "foundry:test:k1"
            )
            .unwrap()
            .id,
            "op_probe"
        );
        assert_eq!(
            fake.exec(
                "wsp_1",
                &exec(&["cat"], b"the secret body"),
                "foundry:test:k2"
            )
            .unwrap()
            .id,
            "op_body"
        );
        // A call neither needle matches is answered by the command's own script.
        assert_eq!(
            fake.exec("wsp_1", &exec(&["true"], b""), "foundry:test:k3")
                .unwrap()
                .id,
            "op_any"
        );
    }

    #[test]
    fn replies_for_one_needle_come_in_order_and_each_needle_has_its_own_queue() {
        let fake = FakeVims::new();
        fake.when(
            "exec",
            "needle-a",
            Reply::ok(real::exec_op("op_a1", "wsp_1")),
        )
        .when(
            "exec",
            "needle-a",
            Reply::ok(real::exec_op("op_a2", "wsp_1")),
        )
        .when(
            "exec",
            "needle-b",
            Reply::ok(real::exec_op("op_b1", "wsp_1")),
        );
        let id = |what: &str, key: &str| fake.exec("wsp_1", &exec(&[what], b""), key).unwrap().id;
        assert_eq!(id("needle-b", "foundry:test:k1"), "op_b1");
        assert_eq!(id("needle-a", "foundry:test:k2"), "op_a1");
        assert_eq!(id("needle-a", "foundry:test:k3"), "op_a2");
        // Each reply is spent once: the queue for `a` is empty, so nothing answers.
        assert!(
            fake.exec("wsp_1", &exec(&["needle-a"], b""), "foundry:test:k4")
                .is_err(),
            "a spent needle answers nothing"
        );
    }

    #[test]
    fn a_keyed_call_answered_for_a_needle_is_kept_by_its_key_and_a_repeat_spends_nothing() {
        let fake = FakeVims::new();
        fake.when(
            "exec",
            "needle-a",
            Reply::ok(real::exec_op("op_a1", "wsp_1")),
        );
        fake.exec("wsp_1", &exec(&["needle-a"], b""), "foundry:test:k1")
            .unwrap();
        assert_eq!(
            fake.exec("wsp_1", &exec(&["needle-a"], b""), "foundry:test:k1")
                .unwrap()
                .id,
            "op_a1"
        );
        assert_eq!(fake.operations_by_key("foundry:test:k1").unwrap().len(), 1);
    }

    #[test]
    fn a_run_is_an_exec_with_no_key_and_a_needle_can_answer_it() {
        let fake = FakeVims::new();
        fake.when(
            "exec",
            "foundry:read",
            Reply::ok(real::exec_op("op_read", "wsp_1")),
        );
        let operation = fake
            .run("wsp_1", &exec(&["bash", "-lc", "# foundry:read"], b""))
            .unwrap();
        assert_eq!(operation.id, "op_read");
        assert_eq!(fake.calls()[0].key(), None);
        assert_eq!(fake.calls()[0].command(), "exec");
    }

    mod vims_key_rule {
        use super::*;

        fn refusal(error: VimsError) -> (String, String) {
            let VimsError::Refused { refusal, .. } = error else {
                panic!("{error:?}");
            };
            (refusal.code, refusal.message)
        }

        #[test]
        fn a_key_vims_would_refuse_is_refused_as_vims_refuses_it_and_holds_nothing() {
            let fake = FakeVims::new();
            fake.on("new", Reply::ok(new_op()));
            let invalid = [
                "k1".to_owned(),
                "new".to_owned(),
                ["foundry", "acme__widgets__7__1", "build", "create", "1"].join("/"),
                "foundry:acme widgets:create:1".to_owned(),
                format!("foundry:{}", "a".repeat(121)),
            ];
            for key in &invalid {
                let refused = fake
                    .new_workspace("golden:abc", Egress::Open, key)
                    .unwrap_err();
                assert_eq!(
                    refusal(refused),
                    (
                        "INVALID_ARGUMENT".to_owned(),
                        "idempotencyKey is invalid".to_owned()
                    ),
                    "{key}"
                );
                assert_eq!(
                    refusal(fake.operations_by_key(key).unwrap_err()).0,
                    "INVALID_ARGUMENT",
                    "{key}"
                );
            }
            let longest = format!("foundry:{}", "a".repeat(120));
            let made = fake
                .new_workspace("golden:abc", Egress::Open, &longest)
                .unwrap();
            assert_eq!(made.workspace.as_deref(), Some("wsp_1"));
            assert_eq!(fake.operations_by_key(&longest).unwrap().len(), 1);
        }
    }

    mod long_arguments {
        use super::*;
        use crate::factory::vims::{ARGUMENT_LIMIT, SPLIT_NAME, bootstrap};

        fn refused(call: &Call) {
            let fake = FakeVims::new();
            let error = fake.call(call).unwrap_err();
            assert!(
                matches!(
                    &error,
                    VimsError::Unknown {
                        code: Some(code),
                        status: Some(2),
                        reason,
                        ..
                    } if code == "USAGE" && reason.contains("at most 4096 bytes")
                ),
                "{error:?}"
            );
            assert_eq!(fake.calls().len(), 1);
        }

        #[test]
        fn an_exec_with_an_argument_over_4096_bytes_is_refused_as_vims_0_1_0_does() {
            refused(&Call::new("exec").arg("wsp_1").after([
                "bash",
                "-lc",
                &"x".repeat(ARGUMENT_LIMIT + 1),
            ]));
        }

        #[test]
        fn an_exec_with_an_empty_argument_is_refused_as_vims_0_1_0_does() {
            refused(
                &Call::new("exec")
                    .arg("wsp_1")
                    .after(["bash", "-lc", "true", ""]),
            );
        }

        #[test]
        fn a_tty_exec_with_an_empty_or_over_limit_argument_is_refused_and_not_recorded() {
            let fake = FakeVims::new();
            for argument in [String::new(), "x".repeat(ARGUMENT_LIMIT + 1)] {
                let exec = Exec::of(vec!["python3".into(), "-c".into(), argument]);
                let error = fake.tty("wsp_1", &exec).unwrap_err();
                let refusal = error.refusal().unwrap_or_else(|| panic!("{error:?}"));
                assert_eq!(refusal.code, "USAGE", "{error}");
                assert!(refusal.message.contains("4096"), "{error}");
            }
            assert!(fake.ttys().is_empty());
        }

        #[test]
        fn a_tty_exec_with_a_split_sized_script_is_accepted() {
            let fake = FakeVims::new();
            let exec = Exec::shell(&"x".repeat(ARGUMENT_LIMIT + 1));
            assert!(fake.tty("wsp_1", &exec).is_ok());
            assert_eq!(fake.ttys().len(), 1);
        }

        #[test]
        fn a_refused_exec_takes_no_key_and_spends_no_script() {
            let fake = FakeVims::new();
            fake.on("exec", Reply::ok(real::exec_op("op_1", "wsp_1")));
            let call = Call::new("exec")
                .arg("wsp_1")
                .keyed("foundry:test:k1")
                .after(["bash", "-lc", &"x".repeat(ARGUMENT_LIMIT + 1)]);
            assert!(fake.call(&call).is_err());
            let fine = Call::new("exec")
                .arg("wsp_1")
                .keyed("foundry:test:k1")
                .after(["bash", "-lc", "true"]);
            assert!(fake.call(&fine).is_ok());
        }

        #[test]
        fn a_split_script_is_matched_by_its_marker_and_by_a_needle_across_the_cut() {
            let mut script = String::from("# foundry:test-split\n");
            script.push_str(&"a".repeat(ARGUMENT_LIMIT - script.len() - 5));
            script.push_str("ACROSSTHECUT");
            script.push_str(&"b".repeat(100));
            assert!(script.len() > ARGUMENT_LIMIT);
            for needle in ["# foundry:test-split", "ACROSSTHECUT"] {
                let fake = FakeVims::new();
                fake.when("exec", needle, Reply::ok(real::exec_op("op_9", "wsp_1")));
                let exec = Exec::shell(&script);
                let operation = fake.exec("wsp_1", &exec, "foundry:test:k1").unwrap();
                assert_eq!(operation.id, "op_9", "{needle}");
                let sent = fake.calls().remove(0);
                assert_eq!(sent.after[..2], ["bash", "-c"]);
                assert_eq!(sent.after[2], bootstrap(2));
                assert_eq!(sent.after[3], SPLIT_NAME);
            }
        }

        #[test]
        fn a_split_script_is_kept_by_its_key_like_any_other() {
            let fake = FakeVims::new();
            fake.on("exec", Reply::ok(real::exec_op("op_1", "wsp_1")))
                .on("exec", Reply::ok(real::exec_op("op_2", "wsp_1")));
            let exec = Exec::shell(&"#".repeat(ARGUMENT_LIMIT * 2));
            let first = fake.exec("wsp_1", &exec, "foundry:test:k1").unwrap();
            let again = fake.exec("wsp_1", &exec, "foundry:test:k1").unwrap();
            assert_eq!(again, first);
        }
    }
}
