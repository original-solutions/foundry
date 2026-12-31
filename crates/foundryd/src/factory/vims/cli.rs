//! The `vims` command line, each call ended within 30 seconds.
//!
//! [`VimsCli`] runs `vims --token-ref env:FOUNDRY_VIMS_TOKEN …` with the machine's Vims token
//! in that variable, in the child's environment only: the token is never an argument, a log
//! line or an error, and output that echoes it has it hidden before it is read. A call still
//! running 30 seconds after it started, on the factory's clock, is killed with everything it
//! started and is [`VimsError::Timeout`]. [`finish`] reads how a call ended, for the real
//! `vims` and the fake alike.

use std::fmt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::answer::{self, OpState, Streams};
use super::{Call, Exec, Refusal, Tty, Vims, VimsError, tty_args};
use crate::clock::Clock;
use crate::factory::text::escape_line_ends;
use crate::process;
use crate::secrets::{self, Secrets};

/// How long one `vims` call may run before it is killed.
pub const LIMIT: Duration = Duration::from_secs(30);

/// The most `vims` may print on stdout or stderr. Output is never cut short: past this the call
/// gives no answer that can be read.
pub const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// The variable that holds the token in the child's environment.
pub const TOKEN_VAR: &str = "FOUNDRY_VIMS_TOKEN";

/// What `--token-ref` is given: the variable, never the token.
pub const TOKEN_REF: &str = "env:FOUNDRY_VIMS_TOKEN";

/// The most of `vims`'s output an error quotes, from its end.
const QUOTED: usize = 400;

/// How one `vims` call ended, before it is read as an answer or a [`VimsError`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `vims` exited: `status` is `None` when a signal ended it.
    Exit {
        status: Option<i32>,
        stdout: String,
        stderr: String,
    },
    /// `vims` was still running at [`LIMIT`] and was killed.
    TimedOut,
    /// `vims` printed more than [`OUTPUT_LIMIT`] bytes.
    TooLarge,
    /// `vims` could not be started, and why.
    NotStarted(String),
}

/// Reads how `call` ended: its stdout, or the error it is.
pub fn finish(call: &Call, outcome: Outcome) -> Result<String, VimsError> {
    let command = call.text();
    let outcome = match outcome {
        Outcome::Exit {
            status,
            stdout,
            stderr,
        } => Outcome::Exit {
            status,
            stdout: unwrapped(stdout),
            stderr,
        },
        other => other,
    };
    match outcome {
        Outcome::NotStarted(reason) => Err(VimsError::NotRun { command, reason }),
        Outcome::TimedOut => Err(VimsError::Timeout {
            command,
            seconds: LIMIT.as_secs(),
        }),
        Outcome::TooLarge => Err(VimsError::Unknown {
            command,
            reason: format!("it printed more than {OUTPUT_LIMIT} bytes"),
            code: None,
            status: None,
        }),
        Outcome::Exit {
            status: Some(0),
            stdout,
            ..
        } => Ok(stdout),
        Outcome::Exit {
            status,
            stdout,
            stderr,
        } => {
            let streamed = call.streams_stdin();
            if streamed && super::Operation::read(&stdout).is_some() {
                return Ok(stdout);
            }
            let out = json_answer(&stdout, false);
            let err = json_answer(&stderr, true);
            let only_failure = only_failure(&stdout) && only_failure(&stderr);
            let coded = out.as_ref().and_then(json_code).or_else(|| match &err {
                Some(err) => json_code(err),
                None => plain_code(&stderr),
            });
            if (streamed || !call.runs_attached())
                && only_failure
                && let Some(refusal) = coded.as_ref()
                && refusal.is_vims_s()
            {
                return Err(VimsError::Refused {
                    command,
                    refusal: refusal.clone(),
                });
            }
            let said = quoted(match stderr.trim() {
                "" => stdout.trim(),
                said => said,
            });
            let reason = match status {
                Some(status) => format!("it exited with status {status}: {said}"),
                None => format!("a signal ended it: {said}"),
            };
            Err(VimsError::Unknown {
                command,
                reason: reason.trim_end_matches([':', ' ']).to_owned(),
                code: coded.map(|coded| coded.code),
                status,
            })
        }
    }
}

fn unwrapped(stdout: String) -> String {
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(stdout.trim()) else {
        return stdout;
    };
    let enveloped = fields
        .get("version")
        .and_then(Value::as_str)
        .is_some_and(|version| version.starts_with("cv.cli/"));
    let field = |name: &str| fields.get(name).cloned().unwrap_or(Value::Null);
    let only_error = fields
        .keys()
        .all(|name| ["version", "ok", "command", "error"].contains(&name.as_str()));
    match (enveloped, fields.get("ok").and_then(Value::as_bool)) {
        (true, Some(true)) => match fields.get("data").map(opened) {
            None | Some(Value::Null) => String::new(),
            Some(data) => data.to_string(),
        },
        (true, Some(false)) if only_error => {
            serde_json::json!({ "error": field("error") }).to_string()
        }
        _ => stdout,
    }
}

fn opened(data: &Value) -> &Value {
    let workspaces = data
        .get("apiVersion")
        .and_then(Value::as_str)
        .is_some_and(|version| version.starts_with("cv.workspaces/"));
    match data.get("data") {
        Some(inner) if workspaces => inner,
        _ => data,
    }
}

/// The end of `text`, at most [`QUOTED`] bytes, on one line.
fn quoted(text: &str) -> String {
    let kept = crate::tail::tail_bytes(text, QUOTED);
    let cut = if kept.len() < text.len() { "…" } else { "" };
    format!("{cut}{}", escape_line_ends(kept))
}

/// The JSON object `text` answers: all of it, or its last line, or, when `any_line`, its last
/// line that is JSON.
fn json_answer(text: &str, any_line: bool) -> Option<Value> {
    let text = text.trim();
    let line = |line: &str| serde_json::from_str::<Value>(line.trim()).ok();
    serde_json::from_str::<Value>(text)
        .ok()
        .or_else(|| {
            let mut lines = text.lines().rev();
            if any_line {
                lines.find_map(line)
            } else {
                lines.next().and_then(line)
            }
        })
        .filter(Value::is_object)
}

/// Whether `text` holds nothing but a failure: no JSON, or only JSON objects whose fields are
/// all an error's (`error`, `code`, `message`, and a `status` or `state` that says failed). It
/// is read as one JSON value, else line by line, where each line that holds a `{` or a `[`
/// must be such an object: anything else may name work Vims took, an operation, a workspace,
/// a list or an envelope, in a shape the reader does not know.
fn only_failure(text: &str) -> bool {
    let failure = |value: Value| {
        value.as_object().is_some_and(|fields| {
            fields.iter().all(|(name, field)| match name.as_str() {
                "error" | "code" | "message" => true,
                "status" | "state" => field
                    .as_str()
                    .is_some_and(|state| OpState::read(state) == OpState::Failed),
                _ => false,
            })
        })
    };
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(value) => failure(value),
        Err(_) => text
            .lines()
            .filter(|line| line.contains(['{', '[']))
            .all(|line| serde_json::from_str::<Value>(line.trim()).is_ok_and(failure)),
    }
}

/// The code and message of the failure a JSON answer reports: `error.code`, or `code`, or an
/// `error` that is a code. The checks saw the codes and not the shape they came in, so this is
/// a guess. Whether the code is a refusal of Vims's is [`Refusal::is_vims_s`]'s to say.
fn json_code(value: &Value) -> Option<Refusal> {
    let code = [&["error", "code"][..], &["code"], &["error"]]
        .into_iter()
        .filter_map(|path| answer::text(value, &[path]))
        .find(|code| is_code(code))?;
    let message = answer::text(value, &[&["error", "message"], &["message"]]).unwrap_or_default();
    Some(Refusal::new(code, message))
}

/// The code and message of a line of `text` that starts with a code, such as
/// `Error: PRECONDITION_FAILED: …`. Guessed, as [`json_code`] is.
fn plain_code(text: &str) -> Option<Refusal> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let line = ["Error: ", "error: "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .unwrap_or(line);
        let (code, message) = line.split_once(':').unwrap_or((line, ""));
        // In free text a code is a word with an `_` in it, so a capitalised word is not one.
        (is_code(code) && code.contains('_')).then(|| Refusal::new(code, message.trim()))
    })
}

/// Whether `text` reads as a code: capitals, digits and `_`.
fn is_code(text: &str) -> bool {
    text.len() >= 3
        && text.starts_with(|c: char| c.is_ascii_uppercase())
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// The `vims` command line, signed in with the machine's Vims token.
pub struct VimsCli {
    token: String,
    clock: Arc<dyn Clock>,
    program: PathBuf,
}

impl fmt::Debug for VimsCli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VimsCli")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl VimsCli {
    /// The command line signed in with `token`, timing each call on `clock`.
    pub fn new(token: impl Into<String>, clock: Arc<dyn Clock>) -> Self {
        Self {
            token: token.into(),
            clock,
            program: PathBuf::from("vims"),
        }
    }

    /// The same command line running `program` in place of `vims`, for tests.
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    /// The command for one call: the token in its environment and named by reference in its
    /// arguments.
    fn command(&self, call: &Call) -> Command {
        let mut command = Command::new(&self.program);
        command
            .arg("--token-ref")
            .arg(TOKEN_REF)
            .args(call.argv())
            .env(TOKEN_VAR, &self.token);
        command
    }

    /// Runs `vims` once for `call`. The call is killed, with everything it started, once
    /// [`LIMIT`] has passed on the clock before `vims` has exited and closed its output.
    fn run(&self, call: &Call) -> Outcome {
        // Without a token `vims` could sign in as whoever its own configuration names.
        if self.token.trim().is_empty() {
            return Outcome::NotStarted("no Vims token is set".into());
        }
        if call.argv().iter().any(|arg| arg.contains('\0')) {
            return Outcome::NotStarted("an argument contains a NUL byte".into());
        }
        let stdin = (!call.stdin().is_empty()).then(|| call.stdin().to_vec());
        let ran = process::run_bounded(
            &mut self.command(call),
            LIMIT,
            OUTPUT_LIMIT,
            self.clock.as_ref(),
            stdin,
        );
        match ran {
            process::Ran::Exit { held: true, .. } => Outcome::TimedOut,
            process::Ran::Exit {
                stdout_cut: true, ..
            }
            | process::Ran::Exit {
                stderr_cut: true, ..
            } => Outcome::TooLarge,
            process::Ran::Exit {
                code,
                stdout,
                stderr,
                ..
            } => Outcome::Exit {
                status: code,
                stdout: self.hidden(&stdout),
                stderr: self.hidden(&stderr),
            },
            process::Ran::TimedOut => Outcome::TimedOut,
            process::Ran::NotStarted(error) => Outcome::NotStarted(error.to_string()),
        }
    }

    /// `bytes` as text with the token hidden as `***`.
    fn hidden(&self, bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).replace(&self.token, "***")
    }
}

impl Vims for VimsCli {
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        finish(call, self.run(call))
    }

    fn operation_streams(&self, operation: &str, streams: Streams) -> Result<String, VimsError> {
        let call = Call::new("operation logs").arg(operation);
        Ok(self.hidden(answer::read_logs(&self.call(&call)?, streams).as_bytes()))
    }

    fn tty(&self, workspace: &str, exec: &Exec) -> Result<Tty, VimsError> {
        if self.token.trim().is_empty() {
            return Err(VimsError::NotRun {
                command: "vims exec --tty".into(),
                reason: "no Vims token is set".into(),
            });
        }
        let mut args = vec!["--token-ref".to_owned(), TOKEN_REF.to_owned()];
        args.extend(tty_args(workspace, exec)?);
        Ok(Tty {
            program: self.program.clone(),
            args,
            env: vec![(TOKEN_VAR.to_owned(), self.token.clone())],
        })
    }
}

/// The `vims` command line signed in with whatever Vims token the machine holds when each call
/// is made, so a token set after the daemon started is used, and one removed is no longer.
pub struct SignedIn {
    secrets: Arc<dyn Secrets>,
    clock: Arc<dyn Clock>,
    program: PathBuf,
}

impl fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedIn")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl SignedIn {
    /// The command line that reads the Vims token from `secrets` for each call, timing each call
    /// on `clock`.
    pub fn new(secrets: Arc<dyn Secrets>, clock: Arc<dyn Clock>) -> Self {
        Self {
            secrets,
            clock,
            program: PathBuf::from("vims"),
        }
    }

    /// The same client running `program` in place of `vims`, for tests.
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    fn signed(&self, command: String, no_token: &str) -> Result<VimsCli, VimsError> {
        let not_run = |reason: &str| VimsError::NotRun {
            command,
            reason: reason.into(),
        };
        match self.secrets.get(secrets::VIMS) {
            Ok(Some(token)) if !token.trim().is_empty() => {
                Ok(VimsCli::new(token, self.clock.clone()).with_program(&self.program))
            }
            Ok(_) => Err(not_run(no_token)),
            Err(_) => Err(not_run("this machine's Vims token could not be read")),
        }
    }
}

const NO_TOKEN: &str = "this machine holds no Vims token; run `foundryd secret set vims`";

impl Vims for SignedIn {
    /// Runs the call with the token the secret store holds now. With none, or when the store
    /// cannot be read, nothing runs; the error says neither the token nor why the store failed.
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        self.signed(call.text(), NO_TOKEN)?.call(call)
    }

    fn operation_streams(&self, operation: &str, streams: Streams) -> Result<String, VimsError> {
        let call = Call::new("operation logs").arg(operation);
        self.signed(call.text(), NO_TOKEN)?
            .operation_streams(operation, streams)
    }

    fn tty(&self, workspace: &str, exec: &Exec) -> Result<Tty, VimsError> {
        self.signed("vims exec --tty".into(), "this machine holds no Vims token")?
            .tty(workspace, exec)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    use nix::unistd::Pid;

    use super::*;
    use crate::clock::{FakeClock, SystemClock};
    use crate::factory::vims::{Egress, Exec, Limit, Vims};

    const TOKEN: &str = "vims_madeUpToken1234567890abcdefABCDEF";

    /// A `vims` at `dir/vims` that runs `body` with `sh`.
    fn fake_vims(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("vims");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn vims_at(program: &Path, clock: Arc<dyn Clock>) -> VimsCli {
        VimsCli::new(TOKEN, clock).with_program(program)
    }

    fn exec_call() -> Call {
        Call::new("exec")
            .arg("wsp_1")
            .arg("--no-wait")
            .keyed("k1")
            .after(["bash", "-lc", "true"])
            .input(b"body".to_vec())
    }

    fn waited_exec_call() -> Call {
        Call::new("exec")
            .arg("wsp_1")
            .keyed("k1")
            .after(["bash", "-lc", "true"])
            .input(b"body".to_vec())
    }

    fn printing(dir: &Path, stdout: &str, stderr: &str, status: i32) -> PathBuf {
        fs::write(dir.join("stdout"), stdout).unwrap();
        fs::write(dir.join("stderr"), stderr).unwrap();
        fake_vims(
            dir,
            &format!(
                "cat '{}'\ncat '{}' >&2\nexit {status}",
                dir.join("stdout").display(),
                dir.join("stderr").display()
            ),
        )
    }

    fn assert_no_token(error: &VimsError) {
        assert!(!error.to_string().contains(TOKEN), "{error}");
        assert!(!format!("{error:?}").contains(TOKEN), "{error:?}");
    }

    #[test]
    fn the_command_line_names_the_token_by_reference_and_holds_it_in_no_argument() {
        let vims = VimsCli::new(TOKEN, Arc::new(SystemClock));
        let command = vims.command(&exec_call());
        let args: Vec<&OsStr> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "--token-ref",
                "env:FOUNDRY_VIMS_TOKEN",
                "exec",
                "wsp_1",
                "--no-wait",
                "--idempotency-key",
                "k1",
                "--json",
                "--",
                "bash",
                "-lc",
                "true",
            ]
        );
        assert!(
            args.iter()
                .all(|arg| !arg.to_string_lossy().contains(TOKEN))
        );
        assert_eq!(command.get_program(), "vims");
        let token: Vec<_> = command
            .get_envs()
            .filter(|(name, _)| *name == OsStr::new(TOKEN_VAR))
            .collect();
        assert_eq!(token, [(OsStr::new(TOKEN_VAR), Some(OsStr::new(TOKEN)))]);
    }

    #[test]
    fn the_token_reaches_the_child_s_environment_and_the_input_its_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let seen = dir.path().join("seen");
        let program = fake_vims(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$FOUNDRY_VIMS_TOKEN\" > '{seen}'\nprintf '%s\\n' \"$@\" >> '{seen}'\ncat >> '{seen}'\necho '{{\"id\":\"op_1\",\"status\":\"running\"}}'",
                seen = seen.display()
            ),
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        let exec = Exec {
            cwd: Some("/workspace/repo".into()),
            timeout_seconds: Some(1800),
            no_wait: true,
            argv: vec!["bash".into(), "-lc".into(), "cat > /tmp/x".into()],
            stdin: b"the body\nline two".to_vec(),
        };
        let operation = vims.exec("wsp_1", &exec, "k1").unwrap();
        assert_eq!(operation.id, "op_1");
        assert_eq!(
            fs::read_to_string(&seen).unwrap(),
            format!(
                "{TOKEN}\n--token-ref\nenv:FOUNDRY_VIMS_TOKEN\nexec\nwsp_1\n--cwd\nworkspace/repo\n--timeout\n1800\n--idempotency-key\nk1\n--json\n--\nbash\n-lc\ncat > /tmp/x\nthe body\nline two"
            )
        );
    }

    #[test]
    fn a_call_with_no_input_gets_an_empty_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(dir.path(), "cat\necho done");
        let vims = vims_at(&program, Arc::new(SystemClock));
        assert_eq!(
            vims.call(&Call::new("show").arg("wsp_1")).unwrap(),
            "done\n"
        );
    }

    #[test]
    fn a_refusal_carries_vims_s_code_and_message() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo '{\"error\":{\"code\":\"PRECONDITION_FAILED\",\"message\":\"workspace is paused\"}}'\nexit 1",
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        let error = vims.call(&exec_call()).unwrap_err();
        let refusal = error.refusal().expect("a refusal");
        assert_eq!(refusal.code, "PRECONDITION_FAILED");
        assert_eq!(refusal.message, "workspace is paused");
        assert_eq!(refusal.limit, None);
        assert_eq!(
            error.to_string(),
            "`vims exec wsp_1 --no-wait --idempotency-key k1 --json -- bash -lc true <4 bytes on stdin>` was refused by Vims: PRECONDITION_FAILED: workspace is paused"
        );
    }

    #[test]
    fn a_refusal_on_stderr_is_read_too() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo '{\"code\":\"IDEMPOTENCY_KEY_REUSED\",\"message\":\"key k1 was used\"}' >&2\nexit 2",
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        let error = vims.call(&exec_call()).unwrap_err();
        assert_eq!(error.code(), Some("IDEMPOTENCY_KEY_REUSED"));
    }

    #[test]
    fn a_refusal_in_plain_text_is_read_by_its_code() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo 'Error: PRECONDITION_FAILED: workspace is paused' >&2\nexit 1",
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        let error = vims.call(&exec_call()).unwrap_err();
        let refusal = error.refusal().expect("a refusal");
        assert_eq!(refusal.code, "PRECONDITION_FAILED");
        assert_eq!(refusal.message, "workspace is paused");
    }

    #[test]
    fn a_refusal_for_quota_credit_or_a_member_s_limit_says_which() {
        for (code, limit) in [
            ("QUOTA_EXCEEDED", Some(Limit::Quota)),
            ("VCPU_QUOTA_EXCEEDED", Some(Limit::Quota)),
            ("INSUFFICIENT_CREDIT", Some(Limit::Credit)),
            ("MEMBER_LIMIT_EXCEEDED", Some(Limit::Member)),
            ("CREDIT_EXHAUSTED", Some(Limit::Credit)),
            ("PRECONDITION_FAILED", None),
            ("MEMBER_NOT_FOUND", None),
            ("NOT_A_MEMBER", None),
            ("CREDIT_CARD_DECLINED", None),
        ] {
            let refusal = Refusal::new(code, "");
            assert_eq!(refusal.limit, limit, "{code}");
        }
    }

    #[test]
    fn a_failure_with_no_code_of_vims_s_is_no_answer_that_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(dir.path(), "echo 'fetch failed: ECONNRESET' >&2\nexit 1");
        let vims = vims_at(&program, Arc::new(SystemClock));
        let error = vims.call(&exec_call()).unwrap_err();
        assert!(matches!(error, VimsError::Unknown { .. }), "{error:?}");
        assert!(error.to_string().contains("ECONNRESET"), "{error}");
    }

    #[test]
    fn a_vims_that_cannot_be_found_could_not_run() {
        let vims = VimsCli::new(TOKEN, Arc::new(SystemClock)).with_program("/no/such/vims");
        let error = vims.call(&exec_call()).unwrap_err();
        assert!(matches!(error, VimsError::NotRun { .. }), "{error:?}");
        assert_no_token(&error);
    }

    #[test]
    fn an_exit_of_126_or_127_from_a_started_vims_is_no_answer_that_can_be_read() {
        // `vims` is started with no shell between, so these come from it or what it ran.
        let dir = tempfile::tempdir().unwrap();
        for status in [126, 127] {
            let program = fake_vims(dir.path(), &format!("echo 'not found' >&2\nexit {status}"));
            let vims = vims_at(&program, Arc::new(SystemClock));
            assert!(matches!(
                vims.call(&exec_call()),
                Err(VimsError::Unknown { .. })
            ));
        }
    }

    #[test]
    fn a_transport_failure_in_vims_s_error_shape_is_no_answer_that_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        for script in [
            "echo '{\"error\":{\"code\":\"ECONNRESET\",\"message\":\"socket hang up\"}}'\nexit 1",
            "echo '{\"code\":\"econnreset\"}' >&2\nexit 1",
            "echo '{\"error\":{\"code\":\"ERR_SOCKET_CONNECTION_TIMEOUT\"}}'\nexit 1",
            "echo '{\"error\":{\"code\":\"UND_ERR_SOCKET\"}}'\nexit 1",
            "echo 'Error: UND_ERR_SOCKET: other side closed' >&2\nexit 1",
            "echo 'Error: EAI_AGAIN: getaddrinfo vims.example' >&2\nexit 1",
        ] {
            let program = fake_vims(dir.path(), script);
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert!(
                matches!(error, VimsError::Unknown { .. }),
                "{script}: {error:?}"
            );
        }
    }

    #[test]
    fn a_code_vims_is_not_known_to_refuse_with_is_no_answer_and_keeps_its_code() {
        let dir = tempfile::tempdir().unwrap();
        for (script, code) in [
            (
                "echo '{\"error\":{\"code\":\"SERVICE_UNAVAILABLE\",\"message\":\"upstream\"}}'\nexit 1",
                Some("SERVICE_UNAVAILABLE"),
            ),
            (
                "echo '{\"error\":{\"code\":\"GATEWAY_TIMEOUT\"}}'\nexit 1",
                Some("GATEWAY_TIMEOUT"),
            ),
            (
                "echo '{\"error\":{\"code\":\"NETWORK_ERROR\"}}'\nexit 1",
                Some("NETWORK_ERROR"),
            ),
            (
                "echo '{\"code\":\"INTERNAL_ERROR\"}' >&2\nexit 1",
                Some("INTERNAL_ERROR"),
            ),
            (
                "echo 'Error: CONNECTION_RESET: other side closed' >&2\nexit 1",
                Some("CONNECTION_RESET"),
            ),
            ("echo 'FATAL: connection lost' >&2\nexit 1", None),
            ("echo 'WARNING: retrying' >&2\nexit 1", None),
            // Each says Vims did, or is doing, the work, so none is "took nothing".
            (
                "echo '{\"error\":{\"code\":\"CONFLICT\"}}'\nexit 1",
                Some("CONFLICT"),
            ),
            (
                "echo '{\"error\":{\"code\":\"ALREADY_EXISTS\"}}'\nexit 1",
                Some("ALREADY_EXISTS"),
            ),
            (
                "echo 'Error: HOST_COMMAND_TIMEOUT: the command ran past 1800 s' >&2\nexit 1",
                Some("HOST_COMMAND_TIMEOUT"),
            ),
        ] {
            let program = fake_vims(dir.path(), script);
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            match &error {
                VimsError::Unknown { code: found, .. } => {
                    assert_eq!(found.as_deref(), code, "{script}")
                }
                other => panic!("{script}: {other:?}"),
            }
            assert_eq!(error.refusal(), None, "{script}");
            assert_eq!(error.code(), code, "{script}");
        }
    }

    #[test]
    fn a_code_that_says_vims_refused_is_a_refusal() {
        let dir = tempfile::tempdir().unwrap();
        for code in [
            "IDEMPOTENCY_KEY_REUSED",
            "PRECONDITION_FAILED",
            "QUOTA_EXCEEDED",
            "NOT_FOUND",
            "UNAUTHORIZED",
            "FORBIDDEN",
            "INVALID_ARGUMENT",
        ] {
            let program = fake_vims(
                dir.path(),
                &format!("echo '{{\"error\":{{\"code\":\"{code}\"}}}}'\nexit 1"),
            );
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert_eq!(
                error.refusal().map(|refusal| refusal.code.as_str()),
                Some(code)
            );
        }
    }

    #[test]
    fn an_error_cut_inside_a_character_is_cut_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "i=0; while [ $i -lt 500 ]; do printf 'é'; i=$((i+1)); done\nprintf 'x' \nexit 1",
        );
        let text = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err()
            .to_string();
        // 1001 bytes; the cut at byte 601 falls inside an `é`, so it moves on to 602.
        assert!(
            text.ends_with(&format!(": …{}x", "é".repeat(199))),
            "{text}"
        );
    }

    #[test]
    fn a_refusal_as_a_bare_error_code_or_after_other_output_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo '{\"error\":\"PRECONDITION_FAILED\"}'\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert_eq!(error.code(), Some("PRECONDITION_FAILED"));
        let program = fake_vims(
            dir.path(),
            "echo 'connecting...' >&2\necho '{\"error\":{\"code\":\"QUOTA_EXCEEDED\"}}' >&2\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert_eq!(error.code(), Some("QUOTA_EXCEEDED"));
    }

    #[test]
    fn the_output_an_error_quotes_is_one_line_and_cut_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "i=0; while [ $i -lt 2000 ]; do echo \"line $i of the output\"; i=$((i+1)); done\necho 'the end'\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        let text = error.to_string();
        assert!(matches!(error, VimsError::Unknown { .. }), "{error:?}");
        assert!(!text.contains('\n'), "{text}");
        assert!(text.len() < 1000, "{} bytes", text.len());
        assert!(text.contains("the end"), "{text}");
    }

    #[test]
    fn an_empty_token_never_starts_vims() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let program = fake_vims(dir.path(), &format!("touch '{}'", ran.display()));
        let vims = VimsCli::new(" ", Arc::new(SystemClock)).with_program(&program);
        assert!(matches!(
            vims.call(&exec_call()),
            Err(VimsError::NotRun { .. })
        ));
        assert!(!ran.exists());
    }

    #[test]
    fn a_vims_that_prints_the_token_never_puts_it_in_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo \"bad token $FOUNDRY_VIMS_TOKEN\" >&2\necho \"{\\\"error\\\":{\\\"code\\\":\\\"UNAUTHORIZED\\\",\\\"message\\\":\\\"bad token $FOUNDRY_VIMS_TOKEN\\\"}}\"\nexit 1",
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        let error = vims.call(&exec_call()).unwrap_err();
        assert_eq!(error.code(), Some("UNAUTHORIZED"));
        assert_no_token(&error);
        let program = fake_vims(dir.path(), "echo \"no $FOUNDRY_VIMS_TOKEN\" >&2\nexit 1");
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert_no_token(&error);
        assert!(error.to_string().contains("no ***"), "{error}");
    }

    #[test]
    fn a_call_that_succeeds_and_prints_the_token_has_it_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(dir.path(), "echo \"out $FOUNDRY_VIMS_TOKEN\"\nexit 0");
        let vims = vims_at(&program, Arc::new(SystemClock));
        let answer = vims.call(&Call::new("show").arg("wsp_1")).unwrap();
        assert!(!answer.contains(TOKEN), "{answer}");
        assert!(answer.contains("out ***"), "{answer}");
        let logs = vims.operation_logs("op_1").unwrap();
        assert!(!logs.contains(TOKEN), "{logs}");
        assert!(logs.contains("out ***"), "{logs}");
    }

    mod streamed_logs {
        use super::*;

        const STREAMED: &str = "out=$(printf 'out %s\\n' \"$FOUNDRY_VIMS_TOKEN\" | base64 | tr -d '\\n')\nerr=$(printf 'err %s\\n' \"$FOUNDRY_VIMS_TOKEN\" | base64 | tr -d '\\n')\necho '{\"version\":\"cv.cli.event/v0.1\",\"type\":\"stdout\",\"dataBase64\":\"'\"$out\"'\"}'\necho '{\"version\":\"cv.cli.event/v0.1\",\"type\":\"stderr\",\"dataBase64\":\"'\"$err\"'\"}'\necho '{\"version\":\"cv.cli.event/v0.1\",\"type\":\"exit\",\"exitCode\":0}'";

        fn assert_hidden(vims: &dyn Vims) {
            let logs = vims.operation_logs("op_1").unwrap();
            assert!(!logs.contains(TOKEN), "{logs}");
            assert_eq!(logs, "out ***\nerr ***\n");
            let stdout = vims.operation_stdout("op_1").unwrap();
            assert!(!stdout.contains(TOKEN), "{stdout}");
            assert_eq!(stdout, "out ***\n");
        }

        #[test]
        fn operation_logs_that_vims_streamed_in_base64_have_the_token_hidden_once_decoded() {
            let dir = tempfile::tempdir().unwrap();
            let program = fake_vims(dir.path(), STREAMED);
            let vims = vims_at(&program, Arc::new(SystemClock));
            assert_hidden(&vims);
        }

        #[test]
        fn a_signed_in_client_hides_the_token_in_streamed_operation_logs() {
            let dir = tempfile::tempdir().unwrap();
            let program = fake_vims(dir.path(), STREAMED);
            let secrets = Arc::new(crate::secrets::MemorySecrets::default());
            secrets.set(crate::secrets::VIMS, TOKEN).unwrap();
            let vims = SignedIn::new(secrets, Arc::new(SystemClock)).with_program(&program);
            assert_hidden(&vims);
        }

        #[test]
        fn a_signed_in_client_with_no_token_reads_no_logs() {
            let secrets = Arc::new(crate::secrets::MemorySecrets::default());
            let vims = SignedIn::new(secrets, Arc::new(SystemClock));
            let error = vims.operation_logs("op_1").unwrap_err();
            let VimsError::NotRun { reason, .. } = &error else {
                panic!("{error:?}");
            };
            assert!(reason.contains("foundryd secret set vims"), "{reason}");
        }
    }

    #[test]
    fn a_failure_that_names_an_operation_is_no_refusal_and_keeps_its_code() {
        let dir = tempfile::tempdir().unwrap();
        for answer in [
            r#"{"id":"op_5","status":"failed","error":{"code":"PRECONDITION_FAILED"}}"#,
            r#"{"operationId":"op_5","error":{"code":"NOT_FOUND"}}"#,
            r#"{"operation":{"id":"op_5"},"error":{"code":"NOT_FOUND"}}"#,
            r#"{"status":"running","error":{"code":"PRECONDITION_FAILED"}}"#,
            r#"{"workspace":{"id":"wsp_9"},"error":{"code":"PRECONDITION_FAILED"}}"#,
        ] {
            let program = fake_vims(dir.path(), &format!("echo '{answer}'\nexit 1"));
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert!(
                matches!(error, VimsError::Unknown { code: Some(_), .. }),
                "{answer}: {error:?}"
            );
        }
        // An answer's own failed state names no operation, so its code is still Vims's refusal.
        let program = fake_vims(
            dir.path(),
            "echo '{\"status\":\"error\",\"error\":{\"code\":\"PRECONDITION_FAILED\"}}'\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert_eq!(
            error.refusal().map(|refusal| refusal.code.as_str()),
            Some("PRECONDITION_FAILED")
        );
    }

    mod waited_stdin {
        use super::*;
        use crate::factory::vims::fake::real;
        use crate::factory::vims::{OpState, Operation};

        fn called(stdout: &str, stderr: &str, status: i32) -> Result<String, VimsError> {
            let dir = tempfile::tempdir().unwrap();
            let program = printing(dir.path(), stdout, stderr, status);
            vims_at(&program, Arc::new(SystemClock)).call(&waited_exec_call())
        }

        #[test]
        fn the_call_waits_and_carries_its_stdin() {
            let call = waited_exec_call();
            assert!(call.streams_stdin());
            assert_eq!(call.stdin(), b"body");
        }

        #[test]
        fn a_stream_is_read_as_its_operation_whatever_vims_exits_with() {
            for code in [0, 3] {
                let stdout = real::exec_streamed("op_w", "wsp_1", "out\n", code);
                let answered = called(&stdout, "", code).unwrap();
                let operation = Operation::read(&answered).expect("the operation");
                assert_eq!(operation.id, "op_w", "{code}");
                assert_eq!(operation.state, OpState::Finished, "{code}");
                assert_eq!(operation.exit_code, Some(code), "{code}");
            }
        }

        #[test]
        fn a_stream_that_ends_in_a_timed_out_operation_is_read_as_that_failure() {
            let stdout = real::exec_streamed_failed("op_late", "wsp_1", "HOST_COMMAND_TIMEOUT");
            let answered = called(&stdout, "", 1).unwrap();
            let operation = Operation::read(&answered).expect("the operation");
            assert_eq!(operation.state, OpState::Failed);
            assert_eq!(operation.error.as_deref(), Some("HOST_COMMAND_TIMEOUT"));
            assert_eq!(operation.exit_code, None);
        }

        #[test]
        fn a_stream_that_ends_after_its_start_is_no_answer() {
            let stdout = real::exec_streamed("op_s", "wsp_1", "out\n", 0);
            let started = format!("{}\n", stdout.lines().next().unwrap());
            let error = called(&started, "", 1).unwrap_err();
            assert!(matches!(&error, VimsError::Unknown { .. }), "{error:?}");
            assert_eq!(error.refusal(), None);
        }

        #[test]
        fn a_code_vims_refuses_with_and_no_stream_is_a_refusal() {
            for (stdout, stderr) in [
                ("", "Error: PRECONDITION_FAILED: workspace is paused\n"),
                ("{\"error\":{\"code\":\"PRECONDITION_FAILED\"}}\n", ""),
                ("", "{\"error\":{\"code\":\"QUOTA_EXCEEDED\"}}\n"),
            ] {
                let error = called(stdout, stderr, 1).unwrap_err();
                assert!(error.refusal().is_some(), "{stdout} / {stderr}: {error:?}");
            }
        }

        #[test]
        fn a_code_vims_is_not_known_to_refuse_with_and_no_stream_is_no_answer() {
            let error = called("", "Error: HOST_COMMAND_TIMEOUT: past 30 s\n", 1).unwrap_err();
            assert!(
                matches!(&error, VimsError::Unknown { code: Some(code), .. } if code == "HOST_COMMAND_TIMEOUT"),
                "{error:?}"
            );
        }

        #[test]
        fn an_operation_streamed_beside_a_refusal_code_is_that_operation() {
            let stdout = real::exec_streamed("op_7", "wsp_1", "", 1);
            let answered = called(
                &stdout,
                "Error: PRECONDITION_FAILED: stdin upload failed\n",
                1,
            )
            .unwrap();
            let operation = Operation::read(&answered).expect("the operation");
            assert_eq!(operation.id, "op_7");
            assert_eq!(operation.exit_code, Some(1));
        }
    }

    #[test]
    fn a_refusal_on_stderr_beside_an_operation_on_stdout_is_no_refusal() {
        let dir = tempfile::tempdir().unwrap();
        for (stdout, stderr, code) in [
            (
                r#"{"id":"op_7","status":"queued","workspaceId":"wsp_9"}"#,
                "Error: PRECONDITION_FAILED: stdin upload failed",
                "PRECONDITION_FAILED",
            ),
            (
                r#"{"workspace":{"id":"wsp_9"}}"#,
                r#"{"error":{"code":"QUOTA_EXCEEDED"}}"#,
                "QUOTA_EXCEEDED",
            ),
            (
                "",
                r#"{"id":"op_7","error":{"code":"PRECONDITION_FAILED"}}"#,
                "PRECONDITION_FAILED",
            ),
        ] {
            let program = fake_vims(
                dir.path(),
                &format!("echo '{stdout}'\necho '{stderr}' >&2\nexit 1"),
            );
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert!(
                matches!(&error, VimsError::Unknown { code: Some(found), .. } if found == code),
                "{stdout} / {stderr}: {error:?}"
            );
        }
        // Work named on a line other than the one the code is read from counts too.
        for script in [
            "echo '{\"id\":\"op_7\",\"status\":\"queued\"}' >&2\necho '{\"error\":{\"code\":\"QUOTA_EXCEEDED\"}}' >&2\nexit 1",
            "echo '{\"id\":\"op_7\",\"status\":\"queued\"}'\necho 'hint: try again'\necho 'Error: PRECONDITION_FAILED: paused' >&2\nexit 1",
            "printf '{\\n  \"id\": \"op_7\"\\n}\\n'\necho 'Error: PRECONDITION_FAILED: paused' >&2\nexit 1",
            // Output with a `{` the reader cannot read may name work it cannot see.
            "printf '{\\n  \"id\": \"op_7\",\\n  \"status\": \"queued\"\\n}\\nError: QUOTA_EXCEEDED: vCPU\\n' >&2\nexit 1",
            "printf '{\\n  \"id\": \"op_7\"\\n}\\nhint: try again\\n'\necho 'Error: QUOTA_EXCEEDED: vCPU' >&2\nexit 1",
            "echo '{\"op\": 7' >&2\necho 'Error: PRECONDITION_FAILED: paused' >&2\nexit 1",
        ] {
            let program = fake_vims(dir.path(), script);
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert!(
                matches!(&error, VimsError::Unknown { code: Some(_), .. }),
                "{script}: {error:?}"
            );
        }
        // Work in an array or under an envelope is still work.
        for stdout in [
            r#"[{"id":"op_7","status":"queued"}]"#,
            r#"{"data":{"id":"op_7","status":"queued"}}"#,
            r#"{"result":"op_7"}"#,
        ] {
            let program = fake_vims(
                dir.path(),
                &format!("echo '{stdout}'\necho 'Error: QUOTA_EXCEEDED: vCPU' >&2\nexit 1"),
            );
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert!(
                matches!(&error, VimsError::Unknown { code: Some(found), .. } if found == "QUOTA_EXCEEDED"),
                "{stdout}: {error:?}"
            );
        }
        let program = fake_vims(
            dir.path(),
            "printf '[\\n  {\"id\": \"op_7\"}\\n]\\n'\necho 'Error: QUOTA_EXCEEDED: vCPU' >&2\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert!(error.refusal().is_none(), "{error:?}");
        let program = fake_vims(
            dir.path(),
            "echo '[\"op_7\"]'\necho 'hint: try again'\necho 'Error: QUOTA_EXCEEDED: vCPU' >&2\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert!(error.refusal().is_none(), "{error:?}");
        // Stdout that names nothing leaves stderr's code a refusal.
        let program = fake_vims(
            dir.path(),
            "echo '{\"message\":\"bad request\"}'\necho 'Error: PRECONDITION_FAILED: paused' >&2\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert_eq!(error.code(), Some("PRECONDITION_FAILED"));
        assert!(error.refusal().is_some(), "{error:?}");
        // So does a refusal pretty-printed on its own, which the reader reads whole.
        let program = fake_vims(
            dir.path(),
            "printf '{\\n  \"error\": {\"code\": \"PRECONDITION_FAILED\"}\\n}\\n'\nexit 1",
        );
        let error = vims_at(&program, Arc::new(SystemClock))
            .call(&exec_call())
            .unwrap_err();
        assert!(error.refusal().is_some(), "{error:?}");
    }

    #[test]
    fn a_code_in_a_command_s_own_output_on_stdout_is_no_refusal() {
        let dir = tempfile::tempdir().unwrap();
        for script in [
            "echo 'Error: NOT_FOUND: fixture missing'\nexit 1",
            "echo '{\"error\":{\"code\":\"NOT_FOUND\"}}'\necho 'the command went on'\nexit 1",
        ] {
            let program = fake_vims(dir.path(), script);
            let error = vims_at(&program, Arc::new(SystemClock))
                .call(&exec_call())
                .unwrap_err();
            assert!(
                matches!(error, VimsError::Unknown { .. }),
                "{script}: {error:?}"
            );
        }
    }

    #[test]
    fn a_code_from_an_exec_that_waits_for_its_command_is_no_refusal_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let attached =
            Call::new("exec")
                .arg("wsp_1")
                .keyed("k1")
                .after(["bash", "-lc", "make test"]);
        for (script, code) in [
            (
                "echo 'Error: NOT_FOUND: fixture missing' >&2\nexit 1",
                "NOT_FOUND",
            ),
            (
                "echo '{\"error\":{\"code\":\"PRECONDITION_FAILED\"}}' >&2\nexit 1",
                "PRECONDITION_FAILED",
            ),
            (
                "echo '{\"error\":{\"code\":\"PRECONDITION_FAILED\"}}'\nexit 1",
                "PRECONDITION_FAILED",
            ),
        ] {
            let program = fake_vims(dir.path(), script);
            let vims = vims_at(&program, Arc::new(SystemClock));
            let error = vims.call(&attached).unwrap_err();
            assert!(
                matches!(&error, VimsError::Unknown { code: Some(found), .. } if found == code),
                "{script}: {error:?}"
            );
            // The same answer to an `exec --no-wait`, which prints no command's output, is Vims's.
            let error = vims.call(&exec_call()).unwrap_err();
            assert_eq!(
                error.refusal().map(|refusal| refusal.code.as_str()),
                Some(code),
                "{script}"
            );
        }
    }

    #[test]
    fn debug_never_shows_the_token() {
        let vims = VimsCli::new(TOKEN, Arc::new(SystemClock));
        assert!(!format!("{vims:?}").contains(TOKEN));
    }

    #[test]
    fn output_past_the_cap_is_no_answer_that_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            &format!("head -c {} /dev/zero", OUTPUT_LIMIT + 1),
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        assert!(matches!(
            vims.call(&exec_call()),
            Err(VimsError::Unknown { .. })
        ));
    }

    #[test]
    fn a_signal_killed_vims_is_no_answer_that_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(dir.path(), "kill -9 $$");
        let vims = vims_at(&program, Arc::new(SystemClock));
        assert!(matches!(
            vims.call(&exec_call()),
            Err(VimsError::Unknown { .. })
        ));
    }

    /// The pid the script wrote to `file`, once it has.
    fn pid_in(file: &Path) -> i32 {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(10) {
            if let Some(pid) = fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("no pid in {}", file.display());
    }

    /// Whether `pid` answers no signal within 5 seconds.
    fn goes_away(pid: i32) -> bool {
        let begun = Instant::now();
        while nix::sys::signal::kill(Pid::from_raw(pid), None).is_ok()
            && begun.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(10));
        }
        nix::sys::signal::kill(Pid::from_raw(pid), None).is_err()
    }

    #[test]
    fn a_vims_with_no_answer_is_killed_at_30_seconds_on_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let child_file = dir.path().join("child");
        // A distinctive duration, so a stray is easy to tell from any other sleep.
        let program = fake_vims(
            dir.path(),
            &format!(
                "echo $$ > '{}'\nsleep 53.4171 &\necho $! > '{}'\nwait",
                pid_file.display(),
                child_file.display()
            ),
        );
        let clock = Arc::new(FakeClock::new());
        let vims = vims_at(&program, clock.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(vims.call(&Call::new("show").arg("wsp_1")));
        });
        let pid = pid_in(&pid_file);
        let child = pid_in(&child_file);
        clock.advance(Duration::from_millis(29_999));
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "killed before 30 s on the clock"
        );
        clock.advance(Duration::from_millis(1));
        let error = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("killed once 30 s passed on the clock")
            .unwrap_err();
        assert_eq!(
            error,
            VimsError::Timeout {
                command: "vims show wsp_1 --json".into(),
                seconds: 30
            }
        );
        assert!(goes_away(pid), "vims outlived the call");
        assert!(goes_away(child), "what vims started outlived the call");
    }

    #[test]
    fn a_vims_that_never_reads_a_large_input_is_still_killed_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let program = fake_vims(
            dir.path(),
            &format!("echo $$ > '{}'\nsleep 53.4172", pid_file.display()),
        );
        let clock = Arc::new(FakeClock::new());
        let vims = vims_at(&program, clock.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let call = Call::new("exec")
                .arg("wsp_1")
                .input(vec![b'x'; 1024 * 1024]);
            let _ = tx.send(vims.call(&call));
        });
        let pid = pid_in(&pid_file);
        clock.advance(LIMIT);
        let result = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("killed once 30 s passed on the clock");
        assert!(
            matches!(result, Err(VimsError::Timeout { .. })),
            "{result:?}"
        );
        assert!(goes_away(pid), "vims outlived the call");
    }

    #[test]
    fn a_vims_that_exits_while_a_child_holds_its_output_is_killed_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let child_file = dir.path().join("child");
        let program = fake_vims(
            dir.path(),
            &format!(
                "sleep 53.4173 &\necho $! > '{}'\nexit 0",
                child_file.display()
            ),
        );
        let clock = Arc::new(FakeClock::new());
        let vims = vims_at(&program, clock.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(vims.call(&Call::new("show").arg("wsp_1")));
        });
        let child = pid_in(&child_file);
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "answered while a child held the output"
        );
        clock.advance(LIMIT);
        let result = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("killed once 30 s passed on the clock");
        assert!(
            matches!(result, Err(VimsError::Timeout { .. })),
            "{result:?}"
        );
        assert!(goes_away(child), "the child outlived the call");
    }

    #[test]
    fn a_nul_byte_in_an_argument_never_starts_vims() {
        let vims = VimsCli::new(TOKEN, Arc::new(SystemClock));
        assert!(matches!(
            vims.call(&Call::new("show").arg("wsp\0")),
            Err(VimsError::NotRun { .. })
        ));
    }

    #[test]
    fn a_new_workspace_answered_by_a_real_process_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo '{\"operation\":{\"id\":\"op_1\",\"status\":\"queued\",\"workspaceId\":\"wsp_7\"}}'",
        );
        let vims = vims_at(&program, Arc::new(SystemClock));
        let operation = vims
            .new_workspace("golden:abc", Egress::Closed, "k1")
            .unwrap();
        assert_eq!(operation.id, "op_1");
        assert_eq!(operation.workspace.as_deref(), Some("wsp_7"));
    }

    #[test]
    fn a_signed_in_client_with_no_token_does_not_run_and_says_how_to_set_one() {
        let secrets = Arc::new(crate::secrets::MemorySecrets::default());
        let vims = SignedIn::new(secrets, Arc::new(SystemClock));
        let error = vims.call(&Call::new("github")).unwrap_err();
        let VimsError::NotRun { reason, .. } = &error else {
            panic!("{error:?}");
        };
        assert!(reason.contains("foundryd secret set vims"), "{reason}");
    }

    #[test]
    fn a_signed_in_client_reads_the_token_for_each_call_and_never_shows_it() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_vims(
            dir.path(),
            "echo \"{\\\"login\\\":\\\"$FOUNDRY_VIMS_TOKEN\\\"}\"",
        );
        let secrets = Arc::new(crate::secrets::MemorySecrets::default());
        let vims = SignedIn::new(secrets.clone(), Arc::new(SystemClock)).with_program(&program);
        assert!(vims.call(&Call::new("github")).is_err());
        secrets.set(crate::secrets::VIMS, TOKEN).unwrap();
        let answer = vims.call(&Call::new("github")).unwrap();
        assert!(answer.contains("***"), "{answer}");
        assert!(!format!("{vims:?}").contains(TOKEN));
    }

    mod long_arguments {
        use super::*;

        #[test]
        fn a_tty_with_an_empty_argument_is_refused_naming_the_limit() {
            let cli = vims_at(Path::new("/usr/bin/vims"), Arc::new(FakeClock::new()));
            let exec = Exec::script("true", "n", [String::new()]);

            let error = cli.tty("wsp_1", &exec).unwrap_err();

            assert!(matches!(error, VimsError::Refused { .. }), "{error:?}");
            assert!(error.to_string().contains("4096"), "{error}");
        }
    }

    mod relay_terminal {
        use super::*;

        fn attach() -> Exec {
            Exec {
                cwd: None,
                timeout_seconds: None,
                no_wait: false,
                argv: vec!["bash".into(), "-lc".into(), "tmux attach".into()],
                stdin: Vec::new(),
            }
        }

        #[test]
        fn a_tty_is_an_unkeyed_exec_with_the_token_in_the_environment_only() {
            let cli = vims_at(Path::new("/usr/bin/vims"), Arc::new(FakeClock::new()));

            let tty = cli.tty("wsp_1", &attach()).unwrap();

            assert_eq!(tty.program, PathBuf::from("/usr/bin/vims"));
            assert_eq!(
                tty.args[..5],
                ["--token-ref", TOKEN_REF, "exec", "wsp_1", "--tty"]
            );
            assert!(tty.args.iter().all(|arg| !arg.contains(TOKEN)));
            assert!(!tty.args.iter().any(|arg| arg == "--key"));
            assert_eq!(tty.env, [(TOKEN_VAR.to_owned(), TOKEN.to_owned())]);
            assert!(!format!("{tty:?}").contains(TOKEN));
        }

        #[test]
        fn a_tty_with_no_token_is_not_run() {
            let cli = VimsCli::new("  ", Arc::new(FakeClock::new()));

            assert!(matches!(
                cli.tty("wsp_1", &attach()),
                Err(VimsError::NotRun { .. })
            ));
        }

        fn signed_in(token: Option<&str>) -> SignedIn {
            let secrets = Arc::new(crate::secrets::MemorySecrets::default());
            if let Some(token) = token {
                secrets.set(crate::secrets::VIMS, token).unwrap();
            }
            SignedIn::new(secrets, Arc::new(FakeClock::new()))
                .with_program(Path::new("/usr/bin/vims"))
        }

        #[test]
        fn a_signed_in_tty_reads_the_stored_token_into_the_environment_only() {
            let tty = signed_in(Some(TOKEN)).tty("wsp_1", &attach()).unwrap();

            assert_eq!(tty.program, PathBuf::from("/usr/bin/vims"));
            assert_eq!(
                tty.args[..5],
                ["--token-ref", TOKEN_REF, "exec", "wsp_1", "--tty"]
            );
            assert!(tty.args.iter().all(|arg| !arg.contains(TOKEN)));
            assert_eq!(tty.env, [(TOKEN_VAR.to_owned(), TOKEN.to_owned())]);
            assert!(!format!("{tty:?}").contains(TOKEN));
        }

        #[test]
        fn a_signed_in_tty_with_no_token_or_a_blank_one_is_not_run() {
            for token in [None, Some(""), Some("  ")] {
                assert!(
                    matches!(
                        signed_in(token).tty("wsp_1", &attach()),
                        Err(VimsError::NotRun { .. })
                    ),
                    "{token:?}"
                );
            }
        }

        #[test]
        fn an_attached_exec_that_fails_keeps_its_command_s_exit_status() {
            let dir = tempfile::tempdir().unwrap();
            let program = fake_vims(dir.path(), "echo 'the session is not running'\nexit 13");
            let vims = vims_at(&program, Arc::new(SystemClock));

            let error = vims.output("wsp_1", &attach()).unwrap_err();

            assert!(
                matches!(
                    error,
                    VimsError::Unknown {
                        status: Some(13),
                        ..
                    }
                ),
                "{error:?}"
            );
        }

        #[test]
        fn a_vims_a_signal_ends_has_no_exit_status() {
            let dir = tempfile::tempdir().unwrap();
            let program = fake_vims(dir.path(), "kill -TERM $$");
            let vims = vims_at(&program, Arc::new(SystemClock));

            let error = vims.output("wsp_1", &attach()).unwrap_err();

            assert!(
                matches!(error, VimsError::Unknown { status: None, .. }),
                "{error:?}"
            );
        }
    }
}
