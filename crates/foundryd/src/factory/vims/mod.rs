//! The `vims` command line behind a trait: the real one, or a scripted fake in tests.
//!
//! [`Vims`] has one required call, [`Vims::call`], which runs `vims` once. Every command P2c
//! uses is a provided method built on it, so the real [`VimsCli`] and the [`FakeVims`] build each
//! command line and read each answer by the same code, as `factory::github` does for `gh`. Each
//! call is one `vims … --json`; one that makes or changes something carries its idempotency key
//! ([`keys`]). A call answers within 30 seconds or is [`VimsError::Timeout`].
//!
//! The real client signs in with the machine's Vims token, `secrets::VIMS`, which reaches `vims`
//! only through the child's environment, named by `--token-ref env:FOUNDRY_VIMS_TOKEN`.
//!
//! Vims is the first host of several (P2c, "Hosts"). What is here is Vims's own. The acting
//! coordinator calls it to check a turn-on ([`rules`]), and the Vims host's [`worker`] to make
//! and set up a run's build workspace, once the conditions and the room of [`room`] hold.

macro_rules! digits {
    () => {
        r#"digits() {
  case "$1" in '' | *[!0123456789]*) echo "$2 is not a number"; exit 2 ;; esac
}
"#
    };
}

pub(crate) use digits;

macro_rules! stdin_take {
    () => {
        concat!(
            crate::factory::vims::digits!(),
            r#"take() {
  local got
  if [ "$1" -eq 0 ]; then
    : > "$2"
    return
  fi
  head -c "$1" > "$2" || return 1
  got=$(wc -c < "$2") || return 1
  if [ "$((got))" -ne "$1" ]; then
    echo "standard input ended after $((got)) of $1 bytes"
    return 1
  fi
}
"#
        )
    };
}

pub(crate) use stdin_take;

macro_rules! trust {
    () => {
        r#"trust() {
  python3 -I -c '
import json, os, sys, tempfile
folder = os.path.realpath(sys.argv[1])
base = os.environ.get("HOME") or os.path.expanduser("~")
path = os.path.realpath(os.path.join(base, ".claude.json"))
mode = 0o600
try:
    with open(path, "rb") as handle:
        raw = handle.read()
    mode = os.stat(path).st_mode & 0o777
    state = json.loads(raw)
except FileNotFoundError:
    state = {}
except Exception:
    sys.exit(1)
if not isinstance(state, dict):
    sys.exit(1)
projects = state.setdefault("projects", {})
if not isinstance(projects, dict):
    sys.exit(1)
entry = projects.setdefault(folder, {})
if not isinstance(entry, dict):
    sys.exit(1)
if entry.get("hasTrustDialogAccepted") is True:
    sys.exit(0)
entry["hasTrustDialogAccepted"] = True
fd, temp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".claude.json.")
try:
    os.fchmod(fd, mode)
    with os.fdopen(fd, "w") as handle:
        json.dump(state, handle, indent=2)
        handle.flush()
        os.fsync(handle.fileno())
    os.replace(temp, path)
except Exception:
    try:
        os.unlink(temp)
    except Exception:
        pass
    sys.exit(1)
' "$1"
}
"#
    };
}

pub(crate) use trust;

pub mod admission;
pub mod answer;
pub mod cli;
pub mod fake;
pub mod gate;
pub mod ids;
pub mod keys;
pub mod relay;
pub mod room;
pub mod rules;
pub mod turns;
pub mod worker;

use std::fmt;

pub use answer::{
    Change, Connection, GithubLink, GithubLinks, Listed, OpState, Operation, Streams, Template,
    TemplateSource, Workspace, WorkspaceState,
};
pub use cli::{LIMIT, Outcome, SignedIn, TOKEN_REF, TOKEN_VAR, VimsCli};
pub use fake::{FakeVims, Reply};
pub use keys::{Role, Step, key};

use foundry_proto::factory::{VimsOptions, VimsSettings};

/// Vims's fleet settings in words, for an item that shows a setting's value: the login and the
/// vCPU limit, leaving out a blank login.
pub fn settings_text(settings: &VimsSettings) -> String {
    let mut text = String::new();
    if !settings.login.trim().is_empty() {
        text.push_str(&format!("as {}, ", settings.login));
    }
    text.push_str(&format!("{} vCPU", settings.vcpu_limit));
    text
}

/// Vims's options for one project in words, each part starting with `, `, or nothing when both
/// templates are blank.
pub fn options_text(options: &VimsOptions) -> String {
    let mut text = String::new();
    if let Some(template) = options.template() {
        text.push_str(&format!(", template {template}"));
    }
    if let Some(gate) = options.gate_template() {
        text.push_str(&format!(", gate template {gate}"));
    }
    text
}

/// The flag that carries a call's idempotency key, and that `operation list` filters by.
pub(super) const KEY_FLAG: &str = "--idempotency-key";

/// One `vims` call: its command, its arguments, its idempotency key, the argv it runs after
/// `--`, and the bytes for its standard input. Every call answers in JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    command: &'static str,
    args: Vec<String>,
    key: Option<String>,
    after: Vec<String>,
    input: Vec<u8>,
}

impl Call {
    /// A call of `command`, its words separated by one space, such as `operation show`.
    pub fn new(command: &'static str) -> Self {
        Self {
            command,
            args: Vec::new(),
            key: None,
            after: Vec::new(),
            input: Vec::new(),
        }
    }

    /// The call with `arg` after the arguments it has.
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// The call carrying the idempotency key `key`.
    pub fn keyed(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// The call running `argv` after `--`.
    pub fn after<I, S>(mut self, argv: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.after = argv.into_iter().map(Into::into).collect();
        self
    }

    /// The call with `input` on its standard input.
    pub fn input(mut self, input: Vec<u8>) -> Self {
        self.input = input;
        self
    }

    /// The command, such as `operation show`.
    pub fn command(&self) -> &str {
        self.command
    }

    /// The idempotency key the call carries.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// The bytes for its standard input.
    pub fn stdin(&self) -> &[u8] {
        &self.input
    }

    /// The arguments after `vims`: the command's words, its arguments, its key, `--json`, and
    /// then `--` and the argv it runs.
    pub fn argv(&self) -> Vec<String> {
        let mut argv: Vec<String> = self.command.split(' ').map(str::to_owned).collect();
        argv.extend(self.args.iter().cloned());
        if let Some(key) = &self.key {
            argv.push(KEY_FLAG.into());
            argv.push(key.clone());
        }
        argv.push("--json".into());
        if !self.after.is_empty() {
            argv.push("--".into());
            argv.extend(self.after.iter().cloned());
        }
        argv
    }

    pub fn runs_attached(&self) -> bool {
        self.command == "exec" && !self.args.iter().any(|arg| arg == "--no-wait")
    }

    pub fn streams_stdin(&self) -> bool {
        self.runs_attached() && !self.input.is_empty()
    }

    /// Whether `other` asks for the same thing, whatever key either carries.
    pub fn same_request(&self, other: &Call) -> bool {
        self.command == other.command
            && self.args == other.args
            && self.after == other.after
            && self.input == other.input
    }

    /// The command for messages, on one line, with its input shown as its size.
    pub fn text(&self) -> String {
        let mut shown = vec!["vims".to_string()];
        shown.extend(self.argv().iter().map(|arg| one_line(arg)));
        if !self.input.is_empty() {
            shown.push(format!("<{} bytes on stdin>", self.input.len()));
        }
        shown.join(" ")
    }
}

/// Why a `vims` call gave no answer to act on. The text names the command, never the token,
/// which reaches `vims` only through its environment, and never a call's input. It can quote
/// the end of what `vims` printed, with the machine's own token hidden but not the tokens Vims
/// issues, so it goes through P2's rule for comments before it reaches an event or a comment.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VimsError {
    /// Vims answered and refused the call, with its code.
    #[error("`{command}` was refused by Vims: {refusal}")]
    Refused { command: String, refusal: Refusal },
    /// No answer within [`LIMIT`]: `vims` was killed with everything it started. Vims may have
    /// taken the call; its key finds out.
    #[error("`{command}` gave no answer within {seconds} s")]
    Timeout { command: String, seconds: u64 },
    /// `vims` could not be started, so Vims never saw the call.
    #[error("cannot run `{command}`: {reason}")]
    NotRun { command: String, reason: String },
    /// `vims` ran and gave no answer that can be read: it failed with no code Vims is known to
    /// refuse with (a transport or server failure's code is none), a signal ended it, or it
    /// printed too much or what the call did not expect. Vims may have taken the call; its key
    /// finds out. `code` is the code the failure named, if any.
    #[error("`{command}` gave no answer Foundry can read: {reason}")]
    Unknown {
        command: String,
        reason: String,
        code: Option<String>,
        status: Option<i32>,
    },
}

impl VimsError {
    /// Vims's refusal, when it refused.
    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            VimsError::Refused { refusal, .. } => Some(refusal),
            _ => None,
        }
    }

    /// The code the failure named: Vims's, when it refused, or the code of a failure that is
    /// no answer. Whether the call may be sent again under a new key is the variant's to say,
    /// never the code's.
    pub fn code(&self) -> Option<&str> {
        match self {
            VimsError::Refused { refusal, .. } => Some(&refusal.code),
            VimsError::Unknown { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    pub fn is_not_found(&self) -> bool {
        self.code() == Some(NOT_FOUND)
    }
}

/// Vims's refusal of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// Vims's code, such as `IDEMPOTENCY_KEY_REUSED` or `PRECONDITION_FAILED`.
    pub code: String,
    /// What Vims said.
    pub message: String,
    /// The limit it was refused for, when it was refused for quota, credit or a member's limit.
    pub limit: Option<Limit>,
}

impl Refusal {
    /// The refusal `code` with `message`, its limit read from the code.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        let limit = Limit::of(&code);
        Self {
            code,
            message: message.into(),
            limit,
        }
    }
}

/// The code Vims refuses a call with when the workspace is not in a state to take it, such as
/// one that is not running.
pub const PRECONDITION_FAILED: &str = "PRECONDITION_FAILED";

pub const NOT_FOUND: &str = "NOT_FOUND";

pub const LOG_READS: u32 = 3;

/// The codes read as Vims's refusal, besides those of a [`Limit`]: each says Vims answered
/// and took nothing. P2c saw the first two; the rest are guesses at codes that only an answer
/// from Vims can carry. Any other code says nothing of whether Vims took the call: a server's
/// or a gateway's, and those that say the work ran or is under way (`HOST_COMMAND_TIMEOUT`,
/// `CONFLICT`, `ALREADY_EXISTS`).
const REFUSALS: [&str; 10] = [
    "IDEMPOTENCY_KEY_REUSED",
    PRECONDITION_FAILED,
    NOT_FOUND,
    "UNAUTHORIZED",
    "UNAUTHENTICATED",
    "FORBIDDEN",
    "PERMISSION_DENIED",
    "INVALID_ARGUMENT",
    "BAD_REQUEST",
    "VALIDATION_FAILED",
];

impl Refusal {
    /// Whether the code is one Vims refuses with, so Vims answered and took nothing.
    fn is_vims_s(&self) -> bool {
        REFUSALS.contains(&self.code.as_str()) || self.limit.is_some()
    }

    pub fn is_not_found(&self) -> bool {
        self.code == NOT_FOUND
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.is_empty() {
            f.write_str(&self.code)
        } else {
            write!(f, "{}: {}", self.code, self.message)
        }
    }
}

/// The limit a refusal was for. A run that meets one waits and spends no retry (P2c, V10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// The account's quota, such as its vCPU.
    Quota,
    /// The account's credit.
    Credit,
    /// A member's own limit.
    Member,
}

impl Limit {
    /// The limit `code` names. P2c saw none of these codes, so this is a guess: a code that
    /// speaks of `QUOTA`, or of `CREDIT` or a `MEMBER` together with a limit (`LIMIT`,
    /// `EXCEEDED`, `INSUFFICIENT`, `EXHAUSTED`). Any other code is no limit, so a run refused for
    /// it is not left waiting on a limit that never lifts.
    fn of(code: &str) -> Option<Self> {
        let code = code.to_ascii_uppercase();
        let limited = ["LIMIT", "EXCEEDED", "INSUFFICIENT", "EXHAUSTED"]
            .iter()
            .any(|word| code.contains(word));
        if code.contains("QUOTA") {
            Some(Limit::Quota)
        } else if limited && code.contains("CREDIT") {
            Some(Limit::Credit)
        } else if limited && code.contains("MEMBER") {
            Some(Limit::Member)
        } else {
            None
        }
    }
}

/// Whether a new workspace may reach the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Egress {
    /// The template's own egress.
    Open,
    /// `--egress closed`: only through a grant and Vims's package caches.
    Closed,
}

/// A command for `vims exec` to run in a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exec {
    /// The folder it runs in, as a path in the workspace. Vims takes it without its leading
    /// `/`, which the call drops.
    pub cwd: Option<String>,
    /// How long it may run, in seconds.
    pub timeout_seconds: Option<u64>,
    pub no_wait: bool,
    /// The argv, run with no shell.
    pub argv: Vec<String>,
    /// The bytes for its standard input.
    pub stdin: Vec<u8>,
}

impl Exec {
    pub fn shell(command: &str) -> Exec {
        Exec::of(vec![
            "bash".to_owned(),
            "-lc".to_owned(),
            command.to_owned(),
        ])
    }

    pub fn script(script: &str, name: &str, args: impl IntoIterator<Item = String>) -> Exec {
        let mut exec = Exec::shell(script);
        exec.argv.push(name.to_owned());
        exec.argv.extend(args);
        exec
    }

    pub fn script_with_stdin(
        script: &str,
        name: &str,
        lead: impl IntoIterator<Item = String>,
        stdin: Vec<u8>,
        rest: impl IntoIterator<Item = String>,
    ) -> Exec {
        let length = stdin.len().to_string();
        Exec {
            no_wait: false,
            stdin,
            ..Exec::script(script, name, lead.into_iter().chain([length]).chain(rest))
        }
    }

    pub fn cwd(self, cwd: impl Into<String>) -> Exec {
        Exec {
            cwd: Some(cwd.into()),
            ..self
        }
    }

    pub fn timeout(self, seconds: Option<u64>) -> Exec {
        Exec {
            timeout_seconds: seconds,
            ..self
        }
    }

    pub fn no_wait(self, no_wait: bool) -> Exec {
        Exec { no_wait, ..self }
    }

    pub fn sends_no_wait(&self) -> bool {
        self.no_wait && self.stdin.is_empty()
    }

    fn of(argv: Vec<String>) -> Exec {
        Exec {
            cwd: None,
            timeout_seconds: None,
            no_wait: true,
            argv,
            stdin: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Tty {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Tty {
    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec![self.program.to_string_lossy().into_owned()];
        argv.extend(self.args.iter().cloned());
        argv
    }
}

impl fmt::Debug for Tty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tty")
            .field("program", &self.program)
            .field("args", &self.args)
            .finish_non_exhaustive()
    }
}

/// The `vims` command line. Each provided method is one command P2c uses.
pub trait Vims: Send + Sync {
    /// Runs `vims` once for `call` and answers its stdout, or why it gave none.
    fn call(&self, call: &Call) -> Result<String, VimsError>;

    /// `vims new <source key>`: a workspace made from `source_key` (`golden:<digest>`).
    fn new_workspace(
        &self,
        source_key: &str,
        egress: Egress,
        key: &str,
    ) -> Result<Operation, VimsError> {
        let mut call = Call::new("new").arg(source_key).arg("--no-wait");
        if egress == Egress::Closed {
            call = call.arg("--egress").arg("closed");
        }
        let call = call.keyed(key);
        read(&call, self.call(&call)?, Operation::read, "an operation")
    }

    /// `vims exec <workspace>`: runs `exec`'s argv, with its input on standard input.
    fn exec(&self, workspace: &str, exec: &Exec, key: &str) -> Result<Operation, VimsError> {
        let call = exec_call(workspace, exec)?.keyed(key);
        read(&call, self.call(&call)?, Operation::read, "an operation")
    }

    /// `vims exec <workspace>` with no idempotency key: a read, which is safe to repeat, as
    /// [`hold`](Vims::hold) is. It makes nothing, so a repeat is a new operation that reads the
    /// same thing again.
    fn run(&self, workspace: &str, exec: &Exec) -> Result<Operation, VimsError> {
        let call = exec_call(workspace, exec)?;
        read(&call, self.call(&call)?, Operation::read, "an operation")
    }

    fn output(&self, workspace: &str, exec: &Exec) -> Result<String, VimsError> {
        self.call(&exec_call(workspace, exec)?)
    }

    fn tty(&self, workspace: &str, exec: &Exec) -> Result<Tty, VimsError> {
        let _ = (workspace, exec);
        Err(VimsError::NotRun {
            command: "vims exec --tty".into(),
            reason: "this client cannot open a terminal".into(),
        })
    }

    /// `vims operation show <operation>`.
    fn operation(&self, operation: &str) -> Result<Operation, VimsError> {
        let call = Call::new("operation show").arg(operation);
        read(&call, self.call(&call)?, Operation::read, "an operation")
    }

    /// `vims operation list` of the operations a key made: none for a key Vims never took.
    fn operations_by_key(&self, key: &str) -> Result<Vec<Operation>, VimsError> {
        // Guessed: the list is filtered by the same flag that carries a key.
        let call = Call::new("operation list").arg(KEY_FLAG).arg(key);
        read(
            &call,
            self.call(&call)?,
            Operation::read_list,
            "a list of operations",
        )
    }

    /// `vims operation logs <operation>`: its output.
    fn operation_logs(&self, operation: &str) -> Result<String, VimsError> {
        self.operation_streams(operation, Streams::Both)
    }

    fn operation_stdout(&self, operation: &str) -> Result<String, VimsError> {
        self.operation_streams(operation, Streams::Stdout)
    }

    fn operation_streams(&self, operation: &str, streams: Streams) -> Result<String, VimsError> {
        let call = Call::new("operation logs").arg(operation);
        Ok(answer::read_logs(&self.call(&call)?, streams))
    }

    /// `vims operation cancel <operation>`.
    fn cancel(&self, operation: &str, key: &str) -> Result<Change, VimsError> {
        let call = Call::new("operation cancel").arg(operation).keyed(key);
        read(
            &call,
            self.call(&call)?,
            Change::read,
            "an operation, a workspace or nothing",
        )
    }

    /// `vims pause <workspace>`.
    fn pause(&self, workspace: &str, key: &str) -> Result<Change, VimsError> {
        change(self, "pause", workspace, key)
    }

    /// `vims start <workspace>`.
    fn start(&self, workspace: &str, key: &str) -> Result<Change, VimsError> {
        change(self, "start", workspace, key)
    }

    /// `vims stop <workspace>`.
    fn stop(&self, workspace: &str, key: &str) -> Result<Change, VimsError> {
        change(self, "stop", workspace, key)
    }

    /// `vims remove <workspace> --in-use`.
    fn remove(&self, workspace: &str, key: &str) -> Result<Change, VimsError> {
        let call = Call::new("remove")
            .arg(workspace)
            .arg("--in-use")
            .keyed(key);
        read(
            &call,
            self.call(&call)?,
            Change::read_removed,
            "an operation, a workspace or nothing",
        )
    }

    /// `vims hold <workspace> <name>`, and with `off` when `on` is false. A hold is its own key
    /// and safe to repeat, so it carries no idempotency key.
    fn hold(&self, workspace: &str, name: &str, on: bool) -> Result<(), VimsError> {
        let mut call = Call::new("hold").arg(workspace).arg(name);
        if !on {
            call = call.arg("off");
        }
        self.call(&call).map(drop)
    }

    /// `vims show <workspace>`.
    fn show(&self, workspace: &str) -> Result<Workspace, VimsError> {
        let call = Call::new("show").arg(workspace);
        read(&call, self.call(&call)?, Workspace::read, "a workspace")
    }

    fn list(&self) -> Result<Vec<Listed>, VimsError> {
        let mut listed = Vec::new();
        let mut cursors = std::collections::HashSet::new();
        let mut call = Call::new("ls");
        loop {
            let (page, next) = read(
                &call,
                self.call(&call)?,
                Listed::read_page,
                "a page of workspaces",
            )?;
            listed.extend(page);
            let Some(next) = next else {
                return Ok(listed);
            };
            if !cursors.insert(next.clone()) {
                return Err(VimsError::Unknown {
                    command: call.text(),
                    reason: "it gave the same page cursor twice".into(),
                    code: None,
                    status: None,
                });
            }
            call = Call::new("ls").arg("--cursor").arg(next);
        }
    }

    /// `vims templates show <template>`.
    fn template(&self, template: &str) -> Result<Template, VimsError> {
        let call = Call::new("templates show").arg(template);
        read(&call, self.call(&call)?, Template::read, "a template")
    }

    /// `vims workspace turn-grant put <workspace> --turn <turn> --read-only <connection> --for
    /// <for_>`: read-only access through `connection` for `for_`, such as `30m`.
    fn grant(
        &self,
        workspace: &str,
        turn: &str,
        connection: &str,
        for_: &str,
        key: &str,
    ) -> Result<Change, VimsError> {
        let call = Call::new("workspace turn-grant put")
            .arg(workspace)
            .arg("--turn")
            .arg(turn)
            .arg("--read-only")
            .arg(connection)
            .arg("--for")
            .arg(for_)
            .keyed(key);
        read(
            &call,
            self.call(&call)?,
            |stdout| Change::read_made(stdout, answer::Grant::Put),
            "an operation, a workspace or nothing",
        )
    }

    /// `vims workspace turn-grant rm <workspace> --turn <turn> <connection>`: the grant taken
    /// away.
    fn ungrant(
        &self,
        workspace: &str,
        turn: &str,
        connection: &str,
        key: &str,
    ) -> Result<Change, VimsError> {
        // Guessed: P2c gives `rm` no shape; this one mirrors `put`.
        let call = Call::new("workspace turn-grant rm")
            .arg(workspace)
            .arg("--turn")
            .arg(turn)
            .arg(connection)
            .keyed(key);
        read(
            &call,
            self.call(&call)?,
            |stdout| Change::read_made(stdout, answer::Grant::Rm),
            "an operation, a workspace or nothing",
        )
    }

    /// `vims connection list`.
    fn connections(&self) -> Result<Vec<Connection>, VimsError> {
        let call = Call::new("connection list");
        read(
            &call,
            self.call(&call)?,
            Connection::read_list,
            "a list of connections",
        )
    }

    /// `vims github`: the GitHub logins Vims acts as.
    fn github(&self) -> Result<GithubLinks, VimsError> {
        self.github_answer()?
    }

    fn github_answer(&self) -> Result<Result<GithubLinks, VimsError>, VimsError> {
        let call = Call::new("github");
        let stdout = self.call(&call)?;
        Ok(read(&call, stdout, GithubLinks::read, "GitHub logins"))
    }

    /// Whether the Vims profile holds the skill `skill`, such as `factory-build`.
    fn profile_has_skill(&self, skill: &str) -> Result<bool, VimsError> {
        // Guessed: P2c names `vims profile save` only; the read is `profile show`.
        let call = Call::new("profile show");
        let stdout = self.call(&call)?;
        read(
            &call,
            stdout,
            |stdout| answer::profile_has_skill(stdout, skill),
            "a profile",
        )
    }
}

const ARGUMENT_LIMIT: usize = 4096;

const ARGUMENT_RULE: &str = "Each execution argument must be non-empty and at most 4096 bytes.";

const SPLIT_NAME: &str = "foundry-split";

fn bootstrap(pieces: usize) -> String {
    let joined: String = (1..=pieces).map(|n| format!("${{{n}}}")).collect();
    format!("exec bash -lc \"{joined}\" \"${{@:{}}}\"", pieces + 1)
}

fn pieces_of(script: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = script;
    while !rest.is_empty() {
        let mut end = rest.len().min(ARGUMENT_LIMIT);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        pieces.push(piece);
        rest = tail;
    }
    pieces
}

fn is_split_script(argv: &[String]) -> bool {
    matches!(argv, [shell, flag, script, ..]
        if shell == "bash" && flag == "-lc" && script.len() > ARGUMENT_LIMIT)
}

fn wire(workspace: &str, argv: &[String]) -> Result<Vec<String>, VimsError> {
    let splits = is_split_script(argv);
    if let Some((at, arg)) = argv
        .iter()
        .enumerate()
        .filter(|(at, _)| !(splits && *at == 2))
        .find(|(_, arg)| arg.is_empty() || arg.len() > ARGUMENT_LIMIT)
    {
        return Err(VimsError::Refused {
            command: format!("vims exec {workspace}"),
            refusal: Refusal::new(
                "USAGE",
                format!(
                    "Argument {at} of the exec is {} bytes. {ARGUMENT_RULE}",
                    arg.len()
                ),
            ),
        });
    }
    if !splits {
        return Ok(argv.to_vec());
    }
    let pieces = pieces_of(&argv[2]);
    let mut sent = vec![
        "bash".to_owned(),
        "-c".to_owned(),
        bootstrap(pieces.len()),
        SPLIT_NAME.to_owned(),
    ];
    sent.extend(pieces.into_iter().map(str::to_owned));
    sent.extend(argv[3..].iter().cloned());
    Ok(sent)
}

fn unsplit(after: &[String]) -> Option<Vec<String>> {
    let [shell, flag, boot, name, rest @ ..] = after else {
        return None;
    };
    if shell != "bash" || flag != "-c" || name != SPLIT_NAME {
        return None;
    }
    let pieces = (1..=rest.len()).find(|k| *boot == bootstrap(*k))?;
    let script = rest[..pieces].concat();
    Some(
        ["bash".to_owned(), "-lc".to_owned(), script]
            .into_iter()
            .chain(rest[pieces..].iter().cloned())
            .collect(),
    )
}

pub fn tty_args(workspace: &str, exec: &Exec) -> Result<Vec<String>, VimsError> {
    let mut args = vec!["exec".to_owned(), workspace.to_owned(), "--tty".to_owned()];
    if let Some(cwd) = &exec.cwd {
        args.push("--cwd".into());
        args.push(cwd.trim_start_matches('/').to_owned());
    }
    if let Some(seconds) = exec.timeout_seconds {
        args.push("--timeout".into());
        args.push(seconds.to_string());
    }
    args.push("--".into());
    args.extend(wire(workspace, &exec.argv)?);
    Ok(args)
}

/// The `exec` call for `exec` in `workspace`, with no key.
fn exec_call(workspace: &str, exec: &Exec) -> Result<Call, VimsError> {
    let mut call = Call::new("exec").arg(workspace);
    if exec.sends_no_wait() {
        call = call.arg("--no-wait");
    }
    if let Some(cwd) = &exec.cwd {
        call = call.arg("--cwd").arg(cwd.trim_start_matches('/'));
    }
    if let Some(seconds) = exec.timeout_seconds {
        call = call.arg("--timeout").arg(seconds.to_string());
    }
    Ok(call
        .after(wire(workspace, &exec.argv)?)
        .input(exec.stdin.clone()))
}

/// `vims <command> <workspace>` with `key`, for a change with no other argument.
fn change<V: Vims + ?Sized>(
    vims: &V,
    command: &'static str,
    workspace: &str,
    key: &str,
) -> Result<Change, VimsError> {
    let call = Call::new(command).arg(workspace).keyed(key);
    read(
        &call,
        vims.call(&call)?,
        Change::read,
        "an operation, a workspace or nothing",
    )
}

/// `text` with `\r` and `\n` written as escapes.
fn one_line(text: &str) -> String {
    text.replace('\r', "\\r").replace('\n', "\\n")
}

/// `stdout` read by `parse`, or the call's answer that cannot be read.
fn read<T>(
    call: &Call,
    stdout: String,
    parse: impl FnOnce(&str) -> Option<T>,
    expected: &str,
) -> Result<T, VimsError> {
    parse(&stdout).ok_or_else(|| VimsError::Unknown {
        command: call.text(),
        reason: format!(
            "expected {expected} in its {} bytes of output",
            stdout.len()
        ),
        code: None,
        status: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(fake: &FakeVims) -> Vec<String> {
        fake.calls().last().expect("a call").argv()
    }

    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn new_makes_a_workspace_from_a_source_key_with_egress_closed_only_when_asked() {
        let fake = FakeVims::new();
        fake.on("new", Reply::ok(r#"{"id":"op_1"}"#))
            .on("new", Reply::ok(r#"{"id":"op_2"}"#));
        fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1")
            .unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "new",
                "golden:abc",
                "--no-wait",
                "--idempotency-key",
                "foundry:test:k1",
                "--json"
            ])
        );
        fake.new_workspace("golden:abc", Egress::Closed, "foundry:test:k2")
            .unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "new",
                "golden:abc",
                "--no-wait",
                "--egress",
                "closed",
                "--idempotency-key",
                "foundry:test:k2",
                "--json"
            ])
        );
    }

    mod exec_constructors {
        use super::*;

        #[test]
        fn a_shell_exec_runs_its_command_in_a_login_bash_without_waiting_or_input() {
            assert_eq!(
                Exec::shell("make check"),
                Exec {
                    cwd: None,
                    timeout_seconds: None,
                    no_wait: true,
                    argv: strings(&["bash", "-lc", "make check"]),
                    stdin: Vec::new(),
                }
            );
        }

        #[test]
        fn a_script_exec_names_its_script_then_passes_its_args() {
            let exec = Exec::script("echo $1", "foundry-x", strings(&["a", "b"]));
            assert_eq!(
                exec.argv,
                strings(&["bash", "-lc", "echo $1", "foundry-x", "a", "b"])
            );
            assert!(exec.stdin.is_empty());
        }

        #[test]
        fn a_script_with_stdin_carries_its_length_between_the_lead_and_the_rest() {
            let exec = Exec::script_with_stdin(
                "s",
                "foundry-x",
                strings(&["dir", "7"]),
                "café".as_bytes().to_vec(),
                strings(&["--model", "m"]),
            );
            assert_eq!(
                exec.argv,
                strings(&[
                    "bash",
                    "-lc",
                    "s",
                    "foundry-x",
                    "dir",
                    "7",
                    "5",
                    "--model",
                    "m"
                ])
            );
            assert_eq!(exec.stdin, "café".as_bytes());
            let empty = Exec::script_with_stdin("s", "n", Vec::new(), Vec::new(), Vec::new());
            assert_eq!(empty.argv, strings(&["bash", "-lc", "s", "n", "0"]));
        }

        #[test]
        fn the_setters_change_only_their_own_field() {
            let exec = Exec::shell("true")
                .cwd("/workspace/r")
                .timeout(Some(60))
                .no_wait(false);
            assert_eq!(
                exec,
                Exec {
                    cwd: Some("/workspace/r".into()),
                    timeout_seconds: Some(60),
                    no_wait: false,
                    ..Exec::shell("true")
                }
            );
            assert_eq!(exec.timeout(None).timeout_seconds, None);
        }
    }

    #[test]
    fn exec_runs_an_argv_after_dashes_with_its_input_on_stdin_and_the_cwd_without_its_slash() {
        let fake = FakeVims::new();
        fake.on("exec", Reply::ok(r#"{"id":"op_1"}"#))
            .on("exec", Reply::ok(r#"{"id":"op_2"}"#));
        let exec = Exec {
            cwd: Some("/workspace/tc-supplier-portal-v2".into()),
            timeout_seconds: Some(1800),
            no_wait: true,
            argv: strings(&["bash", "-lc", "composer install --no-interaction"]),
            stdin: b"the body".to_vec(),
        };
        fake.exec("wsp_1", &exec, "foundry:test:k1").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "exec",
                "wsp_1",
                "--cwd",
                "workspace/tc-supplier-portal-v2",
                "--timeout",
                "1800",
                "--idempotency-key",
                "foundry:test:k1",
                "--json",
                "--",
                "bash",
                "-lc",
                "composer install --no-interaction",
            ])
        );
        assert_eq!(fake.calls()[0].stdin(), b"the body");

        let plain = Exec {
            cwd: None,
            timeout_seconds: None,
            no_wait: false,
            argv: strings(&["true"]),
            stdin: Vec::new(),
        };
        fake.exec("wsp_1", &plain, "foundry:test:k2").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "exec",
                "wsp_1",
                "--idempotency-key",
                "foundry:test:k2",
                "--json",
                "--",
                "true"
            ])
        );
    }

    #[test]
    fn run_is_an_exec_with_no_key_and_the_same_argv() {
        let fake = FakeVims::new();
        fake.on("exec", Reply::ok(r#"{"id":"op_1"}"#))
            .on("exec", Reply::ok(r#"{"id":"op_2"}"#));
        let exec = Exec {
            cwd: Some("/workspace/widgets".into()),
            timeout_seconds: Some(60),
            no_wait: true,
            argv: strings(&["bash", "-lc", "cat result"]),
            stdin: Vec::new(),
        };
        assert_eq!(fake.run("wsp_1", &exec).unwrap().id, "op_1");
        let plain = fake.calls()[0].argv();
        assert_eq!(
            plain,
            strings(&[
                "exec",
                "wsp_1",
                "--no-wait",
                "--cwd",
                "workspace/widgets",
                "--timeout",
                "60",
                "--json",
                "--",
                "bash",
                "-lc",
                "cat result",
            ])
        );
        assert_eq!(fake.calls()[0].key(), None);
        // A read is safe to repeat: the same call again is a new call, and is answered afresh.
        assert_eq!(fake.run("wsp_1", &exec).unwrap().id, "op_2");
    }

    #[test]
    fn each_operation_command_has_its_shape() {
        let fake = FakeVims::new();
        fake.on("operation show", Reply::ok(r#"{"id":"op_1"}"#))
            .on("operation list", Reply::ok("[]"))
            .on("operation logs", Reply::ok("line one\n"))
            .on("operation cancel", Reply::ok(r#"{"id":"op_1"}"#));
        fake.operation("op_1").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&["operation", "show", "op_1", "--json"])
        );
        fake.operations_by_key("foundry:test:k1").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "operation",
                "list",
                "--idempotency-key",
                "foundry:test:k1",
                "--json"
            ])
        );
        assert_eq!(fake.calls().last().unwrap().key(), None);
        fake.operation_logs("op_1").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&["operation", "logs", "op_1", "--json"])
        );
        fake.cancel("op_1", "foundry:test:k2").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "operation",
                "cancel",
                "op_1",
                "--idempotency-key",
                "foundry:test:k2",
                "--json"
            ])
        );
    }

    #[test]
    fn each_workspace_change_carries_its_key() {
        let fake = FakeVims::new();
        for command in ["pause", "start", "stop", "remove"] {
            fake.on(command, Reply::ok("{}"));
        }
        fake.pause("wsp_1", "foundry:test:k1").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "pause",
                "wsp_1",
                "--idempotency-key",
                "foundry:test:k1",
                "--json"
            ])
        );
        fake.start("wsp_1", "foundry:test:k2").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "start",
                "wsp_1",
                "--idempotency-key",
                "foundry:test:k2",
                "--json"
            ])
        );
        fake.stop("wsp_1", "foundry:test:k3").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "stop",
                "wsp_1",
                "--idempotency-key",
                "foundry:test:k3",
                "--json"
            ])
        );
        fake.remove("wsp_1", "foundry:test:k4").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "remove",
                "wsp_1",
                "--in-use",
                "--idempotency-key",
                "foundry:test:k4",
                "--json"
            ])
        );
    }

    #[test]
    fn hold_is_put_on_and_let_go_with_no_key() {
        let fake = FakeVims::new();
        fake.on("hold", Reply::ok("{}")).on("hold", Reply::ok("{}"));
        fake.hold("wsp_1", "foundry", true).unwrap();
        assert_eq!(
            argv(&fake),
            strings(&["hold", "wsp_1", "foundry", "--json"])
        );
        fake.hold("wsp_1", "foundry", false).unwrap();
        assert_eq!(
            argv(&fake),
            strings(&["hold", "wsp_1", "foundry", "off", "--json"])
        );
        assert!(fake.calls().iter().all(|call| call.key().is_none()));
    }

    #[test]
    fn a_grant_is_read_only_and_put_and_removed_with_its_key() {
        let fake = FakeVims::new();
        fake.on("workspace turn-grant put", Reply::ok("{}"))
            .on("workspace turn-grant rm", Reply::ok("{}"));
        fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1")
            .unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "workspace",
                "turn-grant",
                "put",
                "wsp_1",
                "--turn",
                "fetch",
                "--read-only",
                "conn_gh",
                "--for",
                "30m",
                "--idempotency-key",
                "foundry:test:k1",
                "--json"
            ])
        );
        fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k2")
            .unwrap();
        assert_eq!(
            argv(&fake),
            strings(&[
                "workspace",
                "turn-grant",
                "rm",
                "wsp_1",
                "--turn",
                "fetch",
                "conn_gh",
                "--idempotency-key",
                "foundry:test:k2",
                "--json"
            ])
        );
    }

    #[test]
    fn each_read_has_its_shape() {
        let fake = FakeVims::new();
        fake.on("show", Reply::ok(r#"{"id":"wsp_1"}"#))
            .on(
                "templates show",
                Reply::ok(fake::real::template("t", None, &[], None)),
            )
            .on("connection list", Reply::ok("[]"))
            .on("github", Reply::ok(fake::real::github(&[])))
            .on("profile show", Reply::ok(fake::real::profile(&[])));
        fake.show("wsp_1").unwrap();
        assert_eq!(argv(&fake), strings(&["show", "wsp_1", "--json"]));
        fake.template("tc-supplier-portal-v2").unwrap();
        assert_eq!(
            argv(&fake),
            strings(&["templates", "show", "tc-supplier-portal-v2", "--json"])
        );
        fake.connections().unwrap();
        assert_eq!(argv(&fake), strings(&["connection", "list", "--json"]));
        fake.github().unwrap();
        assert_eq!(argv(&fake), strings(&["github", "--json"]));
        fake.profile_has_skill("factory-build").unwrap();
        assert_eq!(argv(&fake), strings(&["profile", "show", "--json"]));
        assert!(fake.calls().iter().all(|call| call.key().is_none()));
    }

    #[test]
    fn an_exec_operation_gives_its_exit_code() {
        let fake = FakeVims::new();
        fake.on(
            "operation show",
            Reply::ok(
                r#"{"id":"op_3","status":"succeeded","result":{"exitCode":2,"output":"tail"}}"#,
            ),
        );
        let operation = fake.operation("op_3").unwrap();
        assert_eq!(operation.state, OpState::Finished);
        assert_eq!(operation.exit_code, Some(2));
        assert_eq!(operation.error, None);
    }

    #[test]
    fn a_command_past_its_limit_is_a_failed_operation_with_host_command_timeout() {
        let fake = FakeVims::new();
        fake.on(
            "operation show",
            Reply::ok(r#"{"id":"op_3","status":"failed","error":{"code":"HOST_COMMAND_TIMEOUT","message":"timed out"}}"#),
        );
        let operation = fake.operation("op_3").unwrap();
        assert_eq!(operation.state, OpState::Failed);
        assert_eq!(operation.exit_code, None);
        assert_eq!(operation.error.as_deref(), Some("HOST_COMMAND_TIMEOUT"));
    }

    #[test]
    fn each_operation_state_is_read() {
        for (status, state) in [
            ("queued", OpState::Running),
            ("pending", OpState::Running),
            ("running", OpState::Running),
            ("succeeded", OpState::Finished),
            ("completed", OpState::Finished),
            ("failed", OpState::Failed),
            ("fail", OpState::Failed),
            ("cancelled", OpState::Cancelled),
            ("canceled", OpState::Cancelled),
            ("Weird", OpState::Other("weird".into())),
        ] {
            let fake = FakeVims::new();
            fake.on(
                "operation show",
                Reply::ok(format!(r#"{{"id":"op_1","status":"{status}"}}"#)),
            );
            assert_eq!(fake.operation("op_1").unwrap().state, state, "{status}");
        }
    }

    #[test]
    fn an_operation_list_is_read_as_an_array_or_under_operations() {
        let fake = FakeVims::new();
        fake.on("operation list", Reply::ok(r#"[{"id":"op_1"}]"#))
            .on(
                "operation list",
                Reply::ok(r#"{"operations":[{"id":"op_2"}]}"#),
            )
            .on("operation list", Reply::ok(r#"{"operations":[]}"#));
        assert_eq!(
            fake.operations_by_key("foundry:test:k").unwrap()[0].id,
            "op_1"
        );
        assert_eq!(
            fake.operations_by_key("foundry:test:k").unwrap()[0].id,
            "op_2"
        );
        assert!(fake.operations_by_key("foundry:test:k").unwrap().is_empty());
    }

    #[test]
    fn an_operation_list_the_reader_cannot_read_in_full_is_no_empty_list() {
        // An empty list says Vims never took the key, so a list read in part, or in a shape
        // not guessed, must not read as one.
        for answer in [
            r#"[{"id":"op_1"},{"opId":"op_7","status":"queued"}]"#,
            r#"{"results":[{"id":"op_7"}]}"#,
            r#"{"operations":{}}"#,
            "{}",
        ] {
            let fake = FakeVims::new();
            fake.on("operation list", Reply::ok(answer));
            assert!(
                matches!(
                    fake.operations_by_key("foundry:test:k"),
                    Err(VimsError::Unknown { .. })
                ),
                "{answer}"
            );
        }
    }

    #[test]
    fn operation_logs_are_read_as_text_or_from_json() {
        let fake = FakeVims::new();
        fake.on("operation logs", Reply::ok(r#"{"logs":"one\ntwo\n"}"#))
            .on("operation logs", Reply::ok("plain\n"));
        assert_eq!(fake.operation_logs("op_1").unwrap(), "one\ntwo\n");
        assert_eq!(fake.operation_logs("op_1").unwrap(), "plain\n");
    }

    #[test]
    fn a_change_with_an_operation_gives_it_and_one_without_is_done() {
        let fake = FakeVims::new();
        fake.on(
            "pause",
            Reply::ok(r#"{"operation":{"id":"op_4","status":"running"}}"#),
        )
        .on(
            "pause",
            Reply::ok(r#"{"workspace":{"id":"wsp_1","status":"paused"}}"#),
        )
        .on("pause", Reply::ok(""));
        assert!(matches!(
            fake.pause("wsp_1", "foundry:test:k1").unwrap(),
            Change::Operation(operation) if operation.id == "op_4"
        ));
        assert!(matches!(
            fake.pause("wsp_1", "foundry:test:k2").unwrap(),
            Change::Workspace(workspace) if workspace.state == WorkspaceState::Paused
        ));
        assert_eq!(
            fake.pause("wsp_1", "foundry:test:k3").unwrap(),
            Change::Done
        );
    }

    #[test]
    fn an_operation_at_the_top_of_a_change_is_read_in_each_spelling() {
        let fake = FakeVims::new();
        for answer in [
            r#"{"id":"op_5"}"#,
            r#"{"operationId":"op_5","status":"queued"}"#,
            r#"{"operation_id":"op_5","status":"queued"}"#,
        ] {
            fake.on("remove", Reply::ok(answer));
        }
        for key in ["foundry:test:k1", "foundry:test:k2", "foundry:test:k3"] {
            assert!(
                matches!(
                    fake.remove("wsp_1", key).unwrap(),
                    Change::Operation(operation) if operation.id == "op_5"
                ),
                "{key}"
            );
        }
    }

    #[test]
    fn a_workspace_at_the_top_of_a_change_gives_its_state() {
        let fake = FakeVims::new();
        fake.on("stop", Reply::ok(r#"{"id":"wsp_1","status":"stopped"}"#))
            .on("stop", Reply::ok("{}"));
        assert!(matches!(
            fake.stop("wsp_1", "foundry:test:k1").unwrap(),
            Change::Workspace(workspace) if workspace.state == WorkspaceState::Stopped
        ));
        assert_eq!(fake.stop("wsp_1", "foundry:test:k2").unwrap(), Change::Done);
    }

    #[test]
    fn an_operation_with_an_error_field_is_still_an_operation() {
        for answer in [
            r#"{"id":"op_5","status":"running","error":null}"#,
            r#"{"id":"op_5","status":"cancelled","error":{"code":"CANCELLED"}}"#,
            r#"{"id":"op_5","status":"failed","error":{"code":"PRECONDITION_FAILED"}}"#,
        ] {
            let fake = FakeVims::new();
            fake.on("operation cancel", Reply::ok(answer));
            assert!(
                matches!(
                    fake.cancel("op_5", "foundry:test:k1").unwrap(),
                    Change::Operation(operation) if operation.id == "op_5"
                ),
                "{answer}"
            );
        }
    }

    #[test]
    fn a_grant_answered_with_the_grant_is_made_and_one_with_an_error_cannot_be_read() {
        let fake = FakeVims::new();
        fake.on(
            "workspace turn-grant put",
            Reply::ok(
                r#"{"turn":"fetch","connection":"conn_gh","expiresAt":"2026-11-28T10:30:00Z"}"#,
            ),
        )
        .on(
            "workspace turn-grant rm",
            Reply::ok(r#"{"error":{"code":"PRECONDITION_FAILED"}}"#),
        );
        assert_eq!(
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1")
                .unwrap(),
            Change::Done
        );
        let error = fake
            .ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k2")
            .unwrap_err();
        assert!(matches!(error, VimsError::Unknown { .. }), "{error:?}");
        assert!(
            error
                .to_string()
                .contains("an operation, a workspace or nothing"),
            "{error}"
        );
    }

    #[test]
    fn a_grant_answered_with_an_error_and_a_state_cannot_be_read() {
        for answer in [
            r#"{"status":"error","error":{"code":"PRECONDITION_FAILED"}}"#,
            r#"{"state":"failed","error":"grant not removed"}"#,
            r#"{"status":"error","message":"grant not found"}"#,
            r#"{"state":"cancelled"}"#,
            r#"{"id":"tg_1","status":"revoked","error":{"code":"PRECONDITION_FAILED"}}"#,
            r#"{"status":"succeeded","error":{"code":"PRECONDITION_FAILED"}}"#,
        ] {
            let fake = FakeVims::new();
            fake.on("workspace turn-grant put", Reply::ok(answer))
                .on("workspace turn-grant rm", Reply::ok(answer));
            assert!(
                matches!(
                    fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1"),
                    Err(VimsError::Unknown { .. })
                ),
                "{answer}"
            );
            assert!(
                matches!(
                    fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k2"),
                    Err(VimsError::Unknown { .. })
                ),
                "{answer}"
            );
        }
    }

    #[test]
    fn a_grant_on_its_own_id_is_made_only_by_a_state_that_says_so_for_its_direction() {
        for (state, put, rm) in [
            ("active", true, false),
            ("granted", true, false),
            ("revoked", false, true),
            ("removed", false, true),
            ("revoking", false, false),
            ("rejected", false, false),
            ("denied", false, false),
            ("mystery", false, false),
        ] {
            let answer = format!(r#"{{"id":"tg_1","status":"{state}"}}"#);
            let fake = FakeVims::new();
            fake.on("workspace turn-grant put", Reply::ok(answer.clone()))
                .on("workspace turn-grant rm", Reply::ok(answer));
            let granted = fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1");
            assert_eq!(granted.is_ok(), put, "put {state}: {granted:?}");
            if let Err(error) = granted {
                assert!(matches!(error, VimsError::Unknown { .. }), "put {state}");
            }
            let removed = fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k2");
            assert_eq!(removed.is_ok(), rm, "rm {state}: {removed:?}");
            if let Err(error) = removed {
                assert!(matches!(error, VimsError::Unknown { .. }), "rm {state}");
            }
        }
    }

    #[test]
    fn a_grant_taken_away_is_made_only_by_an_empty_answer_or_a_state_that_says_so() {
        for (answer, removed) in [
            ("", true),
            ("{}", true),
            (r#"{"status":"succeeded"}"#, true),
            (r#"{"id":"tg_1","status":"revoked"}"#, true),
            (
                r#"{"turn":"fetch","connection":"conn_gh","expiresAt":"2026-11-28T10:30:00Z"}"#,
                false,
            ),
            (r#"{"id":"tg_1","turn":"fetch"}"#, false),
        ] {
            let fake = FakeVims::new();
            fake.on("workspace turn-grant rm", Reply::ok(answer));
            let result = fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k1");
            assert_eq!(result.is_ok(), removed, "{answer}: {result:?}");
            if let Err(error) = result {
                assert!(matches!(error, VimsError::Unknown { .. }), "{answer}");
            }
        }
    }

    #[test]
    fn a_grant_with_its_own_id_and_the_state_of_its_direction_is_made() {
        let fake = FakeVims::new();
        fake.on(
            "workspace turn-grant put",
            Reply::ok(r#"{"id":"tg_1","status":"active","turn":"fetch"}"#),
        )
        .on(
            "workspace turn-grant rm",
            Reply::ok(r#"{"id":"tg_1","status":"revoked"}"#),
        );
        assert_eq!(
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1")
                .unwrap(),
            Change::Done
        );
        assert_eq!(
            fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k2")
                .unwrap(),
            Change::Done
        );
    }

    #[test]
    fn a_grant_answered_with_a_state_under_way_or_unknown_and_no_id_cannot_be_read() {
        for answer in [
            r#"{"status":"active"}"#,
            r#"{"status":"pending"}"#,
            r#"{"state":"queued"}"#,
            r#"{"status":"running","turn":"fetch"}"#,
        ] {
            let fake = FakeVims::new();
            fake.on("workspace turn-grant put", Reply::ok(answer))
                .on("workspace turn-grant rm", Reply::ok(answer));
            assert!(
                matches!(
                    fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1"),
                    Err(VimsError::Unknown { .. })
                ),
                "{answer}"
            );
            assert!(
                matches!(
                    fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k2"),
                    Err(VimsError::Unknown { .. })
                ),
                "{answer}"
            );
        }
        let fake = FakeVims::new();
        fake.on(
            "workspace turn-grant put",
            Reply::ok(r#"{"status":"succeeded"}"#),
        );
        assert_eq!(
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1")
                .unwrap(),
            Change::Done
        );
    }

    #[test]
    fn a_grant_answered_with_its_own_id_is_made_and_one_with_a_state_is_an_operation() {
        let fake = FakeVims::new();
        fake.on(
            "workspace turn-grant put",
            Reply::ok(r#"{"id":"tg_1","turn":"fetch","connection":"conn_gh"}"#),
        )
        .on(
            "workspace turn-grant put",
            Reply::ok(r#"{"id":"op_3","status":"running"}"#),
        );
        assert_eq!(
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k1")
                .unwrap(),
            Change::Done
        );
        assert!(matches!(
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k2").unwrap(),
            Change::Operation(operation) if operation.id == "op_3"
        ));
    }

    #[test]
    fn a_change_answer_that_names_no_operation_or_workspace_cannot_be_read() {
        for answer in [
            r#"{"error":{"code":"PRECONDITION_FAILED"},"id":"req_1"}"#,
            r#"{"error":{"code":"PRECONDITION_FAILED","message":"paused"}}"#,
            r#"{"status":"queued","workspaceId":"wsp_1"}"#,
            r#"{"operation":"op_9"}"#,
            "null",
            "[]",
            "not json",
        ] {
            let fake = FakeVims::new();
            fake.on("remove", Reply::ok(answer));
            assert!(
                matches!(
                    fake.remove("wsp_1", "foundry:test:k1"),
                    Err(VimsError::Unknown { .. })
                ),
                "{answer}"
            );
        }
    }

    #[test]
    fn show_gives_the_workspace_s_state_and_its_source_key() {
        let fake = FakeVims::new();
        fake.on(
            "show",
            Reply::ok(r#"{"workspace":{"id":"wsp_1","name":"brave-otter","status":"Paused","versions":{"base":{"variantDigest":"sha256:e355a3c80fa7"}}}}"#),
        );
        let workspace = fake.show("wsp_1").unwrap();
        assert_eq!(workspace.id, "wsp_1");
        assert_eq!(workspace.name.as_deref(), Some("brave-otter"));
        assert_eq!(workspace.state, WorkspaceState::Paused);
        assert_eq!(workspace.source_key.as_deref(), Some("golden:e355a3c80fa7"));
    }

    #[test]
    fn each_workspace_state_is_read() {
        for (status, state) in [
            ("running", WorkspaceState::Running),
            ("ready", WorkspaceState::Running),
            ("Paused", WorkspaceState::Paused),
            ("stopped", WorkspaceState::Stopped),
            ("sleeping", WorkspaceState::Asleep),
            ("asleep", WorkspaceState::Asleep),
            ("starting", WorkspaceState::Other("starting".into())),
        ] {
            let fake = FakeVims::new();
            fake.on(
                "show",
                Reply::ok(format!(r#"{{"id":"wsp_1","status":"{status}"}}"#)),
            );
            assert_eq!(fake.show("wsp_1").unwrap().state, state, "{status}");
        }
    }

    #[test]
    fn a_template_gives_its_source_key_checkout_path_size_and_whether_it_is_retired() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::ok(fake::real::template(
                "tc-supplier-portal-v2",
                Some("golden:abc123"),
                &[(
                    "Trilogy-Care/tc-supplier-portal-v2",
                    "/workspace/tc-supplier-portal-v2",
                )],
                Some(4),
            )),
        );
        let template = fake.template("tc-supplier-portal-v2").unwrap();
        assert_eq!(template.name, "tc-supplier-portal-v2");
        assert_eq!(template.source_key.as_deref(), Some("golden:abc123"));
        assert_eq!(template.vcpu, Some(4));
        assert!(!template.retired);
        assert_eq!(
            template.sources,
            [TemplateSource {
                repo: Some("Trilogy-Care/tc-supplier-portal-v2".into()),
                path: "/workspace/tc-supplier-portal-v2".into(),
            }]
        );
    }

    fn template_with(edit: impl FnOnce(&mut serde_json::Value)) -> Reply {
        Reply::ok(fake::real::edited(
            &fake::real::template("t", None, &[], None),
            edit,
        ))
    }

    #[test]
    fn a_template_with_one_golden_key_anywhere_gives_it_and_with_two_gives_none() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            template_with(|data| data["build"]["key"] = "golden:one".into()),
        )
        .on(
            "templates show",
            template_with(|data| {
                data["build"]["key"] = "golden:one".into();
                data["setBack"]["key"] = "golden:two".into();
            }),
        )
        .on(
            "templates show",
            template_with(|data| {
                data["build"]["detail"] = serde_json::json!({"key": "golden:deep"});
            }),
        );
        assert_eq!(
            fake.template("t").unwrap().source_key.as_deref(),
            Some("golden:one")
        );
        assert_eq!(fake.template("t").unwrap().source_key, None);
        assert_eq!(
            fake.template("t").unwrap().source_key.as_deref(),
            Some("golden:deep")
        );
    }

    #[test]
    fn connections_are_listed() {
        let fake = FakeVims::new();
        fake.on(
            "connection list",
            Reply::ok(
                r#"{"connections":[{"id":"conn_1","provider":"github","name":"Trilogy GitHub"}]}"#,
            ),
        );
        assert_eq!(
            fake.connections().unwrap(),
            [Connection {
                id: "conn_1".into(),
                provider: Some("github".into()),
                name: Some("Trilogy GitHub".into()),
            }]
        );
    }

    const REAL_GITHUB: &str = fake::real::GITHUB;
    const REAL_TEMPLATE: &str = fake::real::TEMPLATE;
    const REAL_PROFILE: &str = fake::real::PROFILE;

    #[test]
    fn the_real_github_answer_gives_the_login_for_each_connected_owner() {
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(REAL_GITHUB));
        let links = fake.github().unwrap();
        assert!(links.names("trilogy-care/tc-people", "tomkaczocha"));
        assert!(links.names("Care-Vicinity/app", "tomkaczocha"));
        assert!(!links.names("rawphp/app", "tomkaczocha"));
    }

    #[test]
    fn the_real_template_answer_gives_its_key_sources_and_vcpu() {
        let fake = FakeVims::new();
        fake.on("templates show", Reply::ok(REAL_TEMPLATE));
        let template = fake.template("tc-supplier-portal-v2").unwrap();
        assert_eq!(template.name, "tc-supplier-portal-v2");
        assert_eq!(
            template.source_key.as_deref(),
            Some("golden:da6eec3b28bab42566f19b5dc8a38c0f6cb0c1719f54f721bdee5dd5b1e1cf0e")
        );
        assert_eq!(
            template.sources,
            [TemplateSource {
                repo: Some("Trilogy-Care/tc-supplier-portal-v2".into()),
                path: "/workspace/tc-supplier-portal-v2".into(),
            }]
        );
        assert_eq!(template.vcpu, Some(4));
        assert!(!template.retired);
    }

    #[test]
    fn a_real_template_answer_with_a_retired_at_is_retired() {
        let retired = REAL_TEMPLATE.replace(
            r#""retiredAt":null"#,
            r#""retiredAt":"2026-11-30T00:00:00.000Z""#,
        );
        let fake = FakeVims::new();
        fake.on("templates show", Reply::ok(retired));
        assert!(fake.template("tc-supplier-portal-v2").unwrap().retired);
    }

    #[test]
    fn the_real_profile_answer_says_whether_it_holds_a_skill() {
        let fake = FakeVims::new();
        fake.on("profile show", Reply::ok(REAL_PROFILE)).on(
            "profile show",
            Reply::ok(REAL_PROFILE.replace("skills/factory-build/", "skills/other/")),
        );
        assert!(fake.profile_has_skill("factory-build").unwrap());
        assert!(!fake.profile_has_skill("factory-build").unwrap());
    }

    #[test]
    fn a_real_failure_envelope_is_read_as_the_refusal_it_carries() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::exit(
                5,
                r#"{"version":"cv.cli/v0.1","ok":false,"command":"templates","error":{"code":"NOT_FOUND","message":"no such template"}}"#,
                "",
            ),
        );
        let error = fake.template("gone").unwrap_err();
        assert_eq!(error.refusal().map(|r| r.code.as_str()), Some("NOT_FOUND"));
    }

    fn enveloped(data: &str) -> String {
        format!(r#"{{"version":"cv.cli/v0.1","ok":true,"command":"workspace","data":{data}}}"#)
    }

    #[test]
    fn an_enveloped_answer_reads_as_the_answer_it_wraps() {
        let fake = FakeVims::new();
        let stop = r#"{"id":"op_1","status":"running"}"#;
        let grant = r#"{"id":"grant_1","status":"active"}"#;
        let shown = r#"{"id":"op_3","status":"succeeded","result":{"exitCode":2}}"#;
        let listed = r#"{"operations":[{"id":"op_2"}]}"#;
        for answer in [stop.to_owned(), enveloped(stop)] {
            fake.on("stop", Reply::ok(answer));
        }
        for answer in [grant.to_owned(), enveloped(grant)] {
            fake.on("workspace turn-grant put", Reply::ok(answer));
        }
        for answer in [shown.to_owned(), enveloped(shown)] {
            fake.on("operation show", Reply::ok(answer));
        }
        for answer in [listed.to_owned(), enveloped(listed)] {
            fake.on("operation list", Reply::ok(answer));
        }
        assert_eq!(
            fake.stop("wsp_1", "foundry:test:k1").unwrap(),
            fake.stop("wsp_1", "foundry:test:k2").unwrap()
        );
        assert_eq!(
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k3")
                .unwrap(),
            fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k4")
                .unwrap()
        );
        assert_eq!(
            fake.operation("op_3").unwrap(),
            fake.operation("op_3").unwrap()
        );
        assert_eq!(
            fake.operations_by_key("foundry:test:k").unwrap(),
            fake.operations_by_key("foundry:test:k").unwrap()
        );
    }

    #[test]
    fn a_success_envelope_with_no_data_is_an_empty_answer() {
        for answer in [
            r#"{"version":"cv.cli/v0.1","ok":true,"command":"workspace"}"#.to_owned(),
            enveloped("null"),
        ] {
            let fake = FakeVims::new();
            for command in [
                "stop",
                "remove",
                "workspace turn-grant put",
                "workspace turn-grant rm",
            ] {
                fake.on(command, Reply::ok(answer.clone()));
            }
            assert_eq!(
                fake.stop("wsp_1", "foundry:test:k1").unwrap(),
                Change::Done,
                "{answer}"
            );
            assert_eq!(
                fake.remove("wsp_1", "foundry:test:k2").unwrap(),
                Change::Done,
                "{answer}"
            );
            assert_eq!(
                fake.grant("wsp_1", "fetch", "conn_gh", "30m", "foundry:test:k3")
                    .unwrap(),
                Change::Done,
                "{answer}"
            );
            assert_eq!(
                fake.ungrant("wsp_1", "fetch", "conn_gh", "foundry:test:k4")
                    .unwrap(),
                Change::Done,
                "{answer}"
            );
        }
    }

    #[test]
    fn a_real_failure_envelope_that_also_carries_data_is_not_a_refusal() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::exit(
                5,
                r#"{"version":"cv.cli/v0.1","ok":false,"command":"templates","data":{"id":"wsp_1"},"error":{"code":"NOT_FOUND","message":"no such template"}}"#,
                "",
            ),
        );
        let error = fake.template("gone").unwrap_err();
        assert!(error.refusal().is_none(), "{error:?}");
    }

    #[test]
    fn the_real_github_answer_gives_no_login_for_a_repo_its_connection_does_not_list() {
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(REAL_GITHUB));
        let links = fake.github().unwrap();
        assert!(links.names("Trilogy-Care/TC-Supplier-Portal-v2", "tomkaczocha"));
        assert!(!links.names("Trilogy-Care/tc-foo", "tomkaczocha"));
        assert!(links.names("Care-Vicinity/any", "tomkaczocha"));
    }

    fn with_connection(account: &str, login: &str, repositories: serde_json::Value) -> String {
        let mut answer: serde_json::Value = serde_json::from_str(REAL_GITHUB).unwrap();
        answer["data"]["connections"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "account": account,
                "as": login,
                "repositories": repositories,
            }));
        answer.to_string()
    }

    #[test]
    fn any_connection_of_the_owner_that_covers_the_repo_names_its_login() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(with_connection(
                "Trilogy-Care",
                "tomkaczocha",
                serde_json::json!("all"),
            )),
        )
        .on(
            "github",
            Reply::ok(with_connection(
                "Trilogy-Care",
                "someone",
                serde_json::json!(["tc-foo"]),
            )),
        );
        let all = fake.github().unwrap();
        assert!(all.names("Trilogy-Care/tc-foo", "tomkaczocha"));
        let listed = fake.github().unwrap();
        assert!(listed.names("Trilogy-Care/tc-foo", "someone"));
        assert!(!listed.names("Trilogy-Care/tc-foo", "tomkaczocha"));
        assert!(listed.names("Trilogy-Care/ledger", "tomkaczocha"));
        assert!(!listed.names("Trilogy-Care/tc-bar", "tomkaczocha"));
        assert!(!listed.names("Trilogy-Care/tc-bar", "someone"));
    }

    #[test]
    fn a_real_github_answer_with_repositories_in_another_shape_is_unreadable() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(REAL_GITHUB.replacen(r#""repositories":"all""#, r#""repositories":5"#, 1)),
        );
        assert!(fake.github().is_err());
    }

    #[test]
    fn a_real_github_answer_with_no_connections_names_no_login() {
        let mut answer: serde_json::Value = serde_json::from_str(REAL_GITHUB).unwrap();
        answer["data"]["connections"] = serde_json::json!([]);
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(answer.to_string()));
        let links = fake.github().unwrap();
        assert!(!links.names("Trilogy-Care/tc-supplier-portal-v2", "tomkaczocha"));
    }

    #[test]
    fn a_real_template_answer_counts_part_of_a_cpu_as_a_whole_vcpu() {
        for (millis, vcpu) in [("2500", 3), ("500", 1), ("4000", 4)] {
            let fake = FakeVims::new();
            fake.on(
                "templates show",
                Reply::ok(
                    REAL_TEMPLATE
                        .replace(r#""cpuMillis":4000"#, &format!(r#""cpuMillis":{millis}"#)),
                ),
            );
            assert_eq!(
                fake.template("tc-supplier-portal-v2").unwrap().vcpu,
                Some(vcpu),
                "{millis}"
            );
        }
    }

    #[test]
    fn github_gives_the_login_for_each_owner_it_names() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(fake::real::github(&[("Trilogy-Care", "tomkaczocha")])),
        )
        .on("github", Reply::ok(fake::real::github(&[])));
        let links = fake.github().unwrap();
        assert!(links.names("trilogy-care/app", "tomkaczocha"));
        assert!(!links.names("rawphp/app", "tomkaczocha"));
        let none = fake.github().unwrap();
        assert!(none.links.is_empty());
        assert!(!none.names("anyone/app", "tomkaczocha"));
    }

    #[test]
    fn a_github_connection_whose_account_or_login_cannot_be_read_makes_the_answer_unreadable() {
        for answer in [
            r#"{"connections":[{"as":"bot"}]}"#,
            r#"{"connections":[{"account":"Trilogy-Care"}]}"#,
            r#"{"connections":[{"account":"Trilogy-Care","as":"tomkaczocha"},{"account":"rawphp"}]}"#,
            r#"{"connections":[{"account":"","as":"bot"}]}"#,
            r#"{"connections":[{"account":"Trilogy-Care","as":""}]}"#,
            r#"{"connections":{"account":"Trilogy-Care","as":"bot"}}"#,
        ] {
            let fake = FakeVims::new();
            fake.on("github", Reply::ok(enveloped(answer)));
            let error = fake.github().unwrap_err();
            assert!(matches!(error, VimsError::Unknown { .. }), "{answer}");
        }
    }

    #[test]
    fn the_profile_says_whether_it_holds_a_skill() {
        let fake = FakeVims::new();
        fake.on(
            "profile show",
            Reply::ok(fake::real::profile(&["factory-build", "other"])),
        )
        .on("profile show", Reply::ok(fake::real::profile(&["other"])))
        .on("profile show", Reply::ok(fake::real::profile(&[])));
        assert!(fake.profile_has_skill("factory-build").unwrap());
        assert!(!fake.profile_has_skill("factory-build").unwrap());
        assert!(!fake.profile_has_skill("factory-build").unwrap());
    }

    fn template_of(answer: &str) -> Result<Template, VimsError> {
        let fake = FakeVims::new();
        fake.on("templates show", Reply::ok(enveloped(answer)));
        fake.template("t")
    }

    #[test]
    fn a_non_golden_source_key_in_a_removed_place_is_not_read() {
        for answer in [
            r#"{"name":"t","source_key":"abc"}"#,
            r#"{"name":"t","source":{"key":"abc"}}"#,
        ] {
            assert_eq!(template_of(answer).unwrap().source_key, None, "{answer}");
        }
    }

    #[test]
    fn template_sources_under_a_removed_list_key_are_not_read() {
        for answer in [
            r#"{"name":"t","sources":[{"repository":"a/b","path":"/w/b"}]}"#,
            r#"{"name":"t","repos":[{"repository":"a/b","path":"/w/b"}]}"#,
            r#"{"name":"t","repositories":[{"repository":"a/b","path":"/w/b"}]}"#,
            r#"{"name":"t","build":{"sources":[{"repository":"a/b","sourcePath":"/w/b"}]}}"#,
            r#"{"name":"t","build":{"sources":[{"repository":"a/b","mountPath":"/w/b"}]}}"#,
        ] {
            assert!(template_of(answer).unwrap().sources.is_empty(), "{answer}");
        }
    }

    #[test]
    fn a_template_source_names_its_repo_only_by_repository() {
        for answer in [
            r#"{"name":"t","build":{"sources":[{"repo":"a/b","path":"/w/b"}]}}"#,
            r#"{"name":"t","build":{"sources":[{"fullName":"a/b","path":"/w/b"}]}}"#,
            r#"{"name":"t","build":{"sources":[{"url":"a/b","path":"/w/b"}]}}"#,
        ] {
            let template = template_of(answer).unwrap();
            assert_eq!(template.sources.len(), 1, "{answer}");
            assert_eq!(template.sources[0].repo, None, "{answer}");
        }
    }

    #[test]
    fn a_template_size_or_retirement_in_a_removed_place_is_not_read() {
        for answer in [
            r#"{"name":"t","vcpu":4}"#,
            r#"{"name":"t","vcpus":4}"#,
            r#"{"name":"t","machine":{"vcpu":4}}"#,
            r#"{"name":"t","resources":{"vcpu":4}}"#,
        ] {
            assert_eq!(template_of(answer).unwrap().vcpu, None, "{answer}");
        }
        for answer in [
            r#"{"name":"t","retired":true}"#,
            r#"{"name":"t","status":"retired"}"#,
        ] {
            assert!(!template_of(answer).unwrap().retired, "{answer}");
        }
    }

    #[test]
    fn a_template_wrapped_under_its_own_name_cannot_be_read() {
        let answer = r#"{"template":{"name":"t"}}"#;
        assert!(
            matches!(template_of(answer), Err(VimsError::Unknown { .. })),
            "{answer}"
        );
    }

    #[test]
    fn a_github_answer_in_any_removed_shape_is_unreadable() {
        for answer in [
            r#"{"links":[{"account":"Trilogy-Care","as":"bot"}]}"#,
            r#"{"accounts":[{"account":"Trilogy-Care","as":"bot"}]}"#,
            r#"{"organizations":[{"account":"Trilogy-Care","as":"bot"}]}"#,
            r#"[{"account":"Trilogy-Care","as":"bot"}]"#,
            r#"{"connections":[{"account":"Trilogy-Care","login":"bot"}]}"#,
            r#"{"connections":[{"account":"Trilogy-Care","user":{"login":"bot"}}]}"#,
            r#"{"connections":[{"account":"Trilogy-Care","githubLogin":"bot"}]}"#,
            r#"{"connections":[{"account":{"login":"Trilogy-Care"},"as":"bot"}]}"#,
            r#"{"connections":[{"owner":"Trilogy-Care","as":"bot"}]}"#,
            r#"{"connections":[{"org":"Trilogy-Care","as":"bot"}]}"#,
            r#"{"connections":[{"organization":"Trilogy-Care","as":"bot"}]}"#,
            r#"{"account":"Trilogy-Care","login":"bot"}"#,
            r#"{"owner":"Trilogy-Care","login":"bot"}"#,
            r#"{"org":"Trilogy-Care","login":"bot"}"#,
            r#"{"organization":"Trilogy-Care","user":{"login":"bot"}}"#,
            r#"{"account":{"login":"Trilogy-Care"},"login":"bot"}"#,
            r#"{"login":"tomkaczocha"}"#,
            r#"{"user":{"login":"tomkaczocha"}}"#,
            r#"{"user":{"login":"tomkaczocha","id":7},"scope":"repo"}"#,
            r#"{}"#,
        ] {
            let fake = FakeVims::new();
            fake.on("github", Reply::ok(enveloped(answer)));
            let error = fake.github().unwrap_err();
            assert!(matches!(error, VimsError::Unknown { .. }), "{answer}");
        }
    }

    #[test]
    fn the_builder_github_answer_names_each_connection() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(fake::real::github(&[
                ("Trilogy-Care", "bot"),
                ("rawphp", "me"),
            ])),
        );
        let links = fake.github().unwrap();
        assert!(links.names("trilogy-care/app", "bot"));
        assert!(links.names("rawphp/app", "me"));
        assert!(!links.names("rawphp/app", "bot"));
    }

    #[test]
    fn a_profile_answer_without_a_top_level_manifest_is_unreadable() {
        let data: serde_json::Value = serde_json::from_str(fake::real::PROFILE).unwrap();
        let data = data["data"].clone();
        let skills = fake::real::edited(fake::real::PROFILE, |data| {
            data.as_object_mut().unwrap().remove("manifest");
            data["skills"] = serde_json::json!(["factory-build"]);
        });
        let array = fake::real::edited(fake::real::PROFILE, |data| {
            data["manifest"] = serde_json::json!(["claude/skills/factory-build/SKILL.md"]);
        });
        for answer in [
            skills,
            enveloped(&serde_json::json!({"profile": data}).to_string()),
            enveloped(&serde_json::json!({"claude": {"skills": ["factory-build"]}}).to_string()),
            array,
            enveloped("{}"),
        ] {
            let fake = FakeVims::new();
            fake.on("profile show", Reply::ok(answer.clone()));
            let error = fake.profile_has_skill("factory-build").unwrap_err();
            assert!(matches!(error, VimsError::Unknown { .. }), "{answer}");
        }
    }

    #[test]
    fn a_profile_that_names_the_skill_only_in_another_file_does_not_hold_it() {
        let skill_file = "claude/skills/factory-build/SKILL.md";
        let without_skill_file = fake::real::edited(fake::real::PROFILE, |data| {
            data["manifest"].as_object_mut().unwrap().remove(skill_file);
        });
        let only = |key: &str| {
            fake::real::edited(fake::real::PROFILE, |data| {
                let entry = data["manifest"][skill_file].clone();
                data["manifest"] = serde_json::json!({ key: entry });
            })
        };
        for answer in [
            without_skill_file,
            only("claude/skills/factory-build-old/SKILL.md"),
            only("claude/agents/factory-build.md"),
        ] {
            let fake = FakeVims::new();
            fake.on("profile show", Reply::ok(answer.clone()));
            assert!(
                !fake.profile_has_skill("factory-build").unwrap(),
                "{answer}"
            );
        }
    }

    #[test]
    fn a_skill_named_outside_the_manifest_is_not_held() {
        for skills in [
            serde_json::json!([{"name": "factory-build"}]),
            serde_json::json!([{"id": "factory-build"}]),
            serde_json::json!(["factory-build"]),
        ] {
            let answer = fake::real::edited(fake::real::PROFILE, |data| {
                data["manifest"] = serde_json::json!({});
                data["skills"] = skills.clone();
            });
            let fake = FakeVims::new();
            fake.on("profile show", Reply::ok(answer.clone()));
            assert!(
                !fake.profile_has_skill("factory-build").unwrap(),
                "{answer}"
            );
        }
    }

    #[test]
    fn the_builder_profile_holds_exactly_its_skills() {
        let fake = FakeVims::new();
        fake.on(
            "profile show",
            Reply::ok(fake::real::profile(&["factory-build", "dw"])),
        )
        .on("profile show", Reply::ok(fake::real::profile(&["dw"])));
        assert!(fake.profile_has_skill("factory-build").unwrap());
        assert!(!fake.profile_has_skill("factory-build").unwrap());
    }

    #[test]
    fn the_builder_template_gives_what_it_was_built_with() {
        let fake = FakeVims::new();
        let built = fake::real::template("t", Some("golden:k"), &[("a/b", "/w/b")], Some(2));
        fake.on("templates show", Reply::ok(built.clone()))
            .on("templates show", Reply::ok(fake::real::retired(&built)))
            .on(
                "templates show",
                Reply::ok(fake::real::template("t", None, &[], None)),
            );
        let template = fake.template("t").unwrap();
        assert_eq!(template.source_key.as_deref(), Some("golden:k"));
        assert_eq!(template.vcpu, Some(2));
        assert_eq!(template.sources[0].repo.as_deref(), Some("a/b"));
        assert!(!template.retired);
        assert!(fake.template("t").unwrap().retired);
        let bare = fake.template("t").unwrap();
        assert_eq!(
            (bare.source_key, bare.vcpu, bare.sources),
            (None, None, vec![])
        );
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_unknown_and_names_the_command() {
        let fake = FakeVims::new();
        fake.on("operation show", Reply::ok("not json"))
            .on("new", Reply::ok(r#"{"status":"running"}"#));
        let error = fake.operation("op_1").unwrap_err();
        assert!(matches!(error, VimsError::Unknown { .. }), "{error:?}");
        assert!(
            error
                .to_string()
                .contains("vims operation show op_1 --json"),
            "{error}"
        );
        assert!(matches!(
            fake.new_workspace("golden:abc", Egress::Open, "foundry:test:k1"),
            Err(VimsError::Unknown { .. })
        ));
    }
    mod show_state {
        use super::*;

        const AWAKE: &str = include_str!("../../fixtures/vims/show-awake.json");
        const WOKEN: &str = include_str!("../../fixtures/vims/show-woken.json");

        #[test]
        fn an_awake_workspace_shown_by_vims_reads_as_running_whether_or_not_it_slept() {
            for fixture in [AWAKE, WOKEN] {
                let fake = FakeVims::new();
                fake.on("show", Reply::ok(fixture));
                let workspace = fake.show("wsp_01M8WM7A34HVNK2R3VWJFTFB53").unwrap();
                assert_eq!(workspace.id, "wsp_01M8WM7A34HVNK2R3VWJFTFB53");
                assert_eq!(workspace.name.as_deref(), Some("fixture-awake"));
                assert_eq!(workspace.state, WorkspaceState::Running, "{fixture}");
            }
        }

        #[test]
        fn the_nested_state_is_read_before_a_top_level_one() {
            let shown = Workspace::read(
                r#"{"id":"wsp_1","state":"stopped","status":{"state":"ready","reason":"READY"}}"#,
            )
            .unwrap();
            assert_eq!(shown.state, WorkspaceState::Running);
        }

        #[test]
        fn a_workspace_vims_put_to_sleep_reads_as_paused() {
            let shown = Workspace::read(
                r#"{"id":"wsp_1","status":{"state":"paused","reason":"AUTO_SLEEP"}}"#,
            )
            .unwrap();
            assert_eq!(shown.state, WorkspaceState::Paused);
        }

        #[test]
        fn a_flat_status_or_state_string_is_still_read() {
            for answer in [
                r#"{"id":"wsp_1","status":"stopped"}"#,
                r#"{"id":"wsp_1","state":"stopped"}"#,
            ] {
                assert_eq!(
                    Workspace::read(answer).unwrap().state,
                    WorkspaceState::Stopped,
                    "{answer}"
                );
            }
        }
    }

    mod listing {
        use foundry_proto::factory::Power;

        use super::*;

        #[test]
        fn list_asks_vims_ls_for_json() {
            let fake = FakeVims::new();
            fake.on("ls", Reply::ok(fake::real::LIST));
            fake.list().unwrap();
            assert_eq!(argv(&fake), strings(&["ls", "--json"]));
            assert_eq!(fake.calls()[0].key(), None);
        }

        #[test]
        fn the_real_listing_parses_and_each_listed_state_maps_to_its_power() {
            let fake = FakeVims::new();
            fake.on("ls", Reply::ok(fake::real::LIST));
            let listed = fake.list().unwrap();
            assert_eq!(
                listed,
                [
                    Listed {
                        vims_id: "wsp_01M8WM7A34HVNK2R3VWJFTFB53".into(),
                        name: Some("fixture-awake".into()),
                        power: Power::Running,
                        created: Some("2026-12-03T00:17:45.060Z".into()),
                    },
                    Listed {
                        vims_id: "wsp_01M8WM7JH3XA65H70R627KZ34C".into(),
                        name: Some("fixture-asleep".into()),
                        power: Power::Asleep,
                        created: Some("2026-12-03T00:17:53.699Z".into()),
                    },
                    Listed {
                        vims_id: "wsp_01M8WM7RYJZWBXFSS4EW62BGVZ".into(),
                        name: Some("fixture-paused".into()),
                        power: Power::Paused,
                        created: Some("2026-12-03T00:18:00.274Z".into()),
                    },
                ]
            );
        }

        #[test]
        fn a_paused_workspace_is_asleep_only_for_auto_sleep_and_a_state_not_known_is_unknown() {
            let fake = FakeVims::new();
            fake.on(
                "ls",
                Reply::ok(fake::real::list(&[
                    ("wsp_a", "a", "ready", "READY"),
                    ("wsp_b", "b", "running", "READY"),
                    ("wsp_c", "c", "paused", "AUTO_SLEEP"),
                    ("wsp_d", "d", "paused", "LOW_CREDIT"),
                    ("wsp_e", "e", "paused", ""),
                    ("wsp_f", "f", "stopped", "USER_STOPPED"),
                    ("wsp_g", "g", "creating", "PROVISIONING"),
                    ("wsp_h", "h", "PAUSED", "auto_sleep"),
                    ("wsp_i", "i", "Ready", "READY"),
                ])),
            );
            let powers: Vec<(String, Power)> = fake
                .list()
                .unwrap()
                .into_iter()
                .map(|listed| (listed.vims_id, listed.power))
                .collect();
            assert_eq!(
                powers,
                [
                    ("wsp_a".to_owned(), Power::Running),
                    ("wsp_b".to_owned(), Power::Running),
                    ("wsp_c".to_owned(), Power::Asleep),
                    ("wsp_d".to_owned(), Power::Paused),
                    ("wsp_e".to_owned(), Power::Paused),
                    ("wsp_f".to_owned(), Power::Stopped),
                    ("wsp_g".to_owned(), Power::Unknown),
                    ("wsp_h".to_owned(), Power::Asleep),
                    ("wsp_i".to_owned(), Power::Running),
                ]
            );
        }

        #[test]
        fn an_empty_listing_is_no_workspaces_and_one_with_no_items_cannot_be_read() {
            let fake = FakeVims::new();
            fake.on("ls", Reply::ok(fake::real::list(&[])))
                .on("ls", Reply::ok(r#"{"page":{"limit":50}}"#));
            assert_eq!(fake.list().unwrap(), []);
            assert!(matches!(fake.list(), Err(VimsError::Unknown { .. })));
        }

        fn page(items: &[(&str, &str, &str, &str)], next: Option<&str>) -> String {
            fake::real::edited(&fake::real::list(items), |data| {
                data["page"]["nextCursor"] = serde_json::json!(next);
            })
        }

        #[test]
        fn list_follows_each_next_cursor_until_vims_gives_none() {
            let fake = FakeVims::new();
            fake.on(
                "ls",
                Reply::ok(page(&[("wsp_a", "a", "ready", "READY")], Some("c2"))),
            )
            .on(
                "ls",
                Reply::ok(page(&[("wsp_b", "b", "paused", "AUTO_SLEEP")], Some("c3"))),
            )
            .on(
                "ls",
                Reply::ok(page(&[("wsp_c", "c", "stopped", "USER_STOPPED")], None)),
            );
            let ids: Vec<String> = fake
                .list()
                .unwrap()
                .into_iter()
                .map(|listed| listed.vims_id)
                .collect();
            assert_eq!(ids, ["wsp_a", "wsp_b", "wsp_c"]);
            let argvs: Vec<Vec<String>> = fake.calls().iter().map(Call::argv).collect();
            assert_eq!(
                argvs,
                [
                    strings(&["ls", "--json"]),
                    strings(&["ls", "--cursor", "c2", "--json"]),
                    strings(&["ls", "--cursor", "c3", "--json"]),
                ]
            );
        }

        #[test]
        fn a_listing_whose_later_page_cannot_be_read_is_no_listing() {
            let fake = FakeVims::new();
            fake.on(
                "ls",
                Reply::ok(page(&[("wsp_a", "a", "ready", "READY")], Some("c2"))),
            )
            .on("ls", Reply::ok("not json"));
            assert!(matches!(fake.list(), Err(VimsError::Unknown { .. })));
        }

        #[test]
        fn a_cursor_vims_gives_twice_ends_the_listing_as_unreadable() {
            let fake = FakeVims::new();
            fake.on(
                "ls",
                Reply::ok(page(&[("wsp_a", "a", "ready", "READY")], Some("c2"))),
            )
            .on(
                "ls",
                Reply::ok(page(&[("wsp_b", "b", "ready", "READY")], Some("c2"))),
            )
            .on(
                "ls",
                Reply::ok(page(&[("wsp_c", "c", "ready", "READY")], None)),
            );
            assert!(matches!(fake.list(), Err(VimsError::Unknown { .. })));
            assert_eq!(fake.calls().len(), 2);
        }

        #[test]
        fn a_listed_workspace_with_no_alias_is_named_by_its_name() {
            let fake = FakeVims::new();
            fake.on(
                "ls",
                Reply::ok(fake::real::edited(fake::real::LIST, |data| {
                    let item = data["items"][0].as_object_mut().expect("an item");
                    item.remove("alias");
                    item.insert("name".into(), "named".into());
                })),
            );
            assert_eq!(fake.list().unwrap()[0].name.as_deref(), Some("named"));
        }

        #[test]
        fn a_listed_workspace_with_no_id_is_left_out() {
            let fake = FakeVims::new();
            fake.on(
                "ls",
                Reply::ok(fake::real::edited(fake::real::LIST, |data| {
                    data["items"][1]
                        .as_object_mut()
                        .expect("an item")
                        .remove("id");
                })),
            );
            let ids: Vec<String> = fake
                .list()
                .unwrap()
                .into_iter()
                .map(|listed| listed.vims_id)
                .collect();
            assert_eq!(
                ids,
                [
                    "wsp_01M8WM7A34HVNK2R3VWJFTFB53",
                    "wsp_01M8WM7RYJZWBXFSS4EW62BGVZ"
                ]
            );
        }
    }

    mod vims_0_1_samples {
        use super::*;
        use crate::factory::vims::fake::real;

        const CREATE_OP: &str = "op_01M9CG47N4EDR1TH91W5X87DPB";
        const EXEC_OP: &str = "op_01M9CG4CM79S01XR57FQ1RWNES";
        const WAITED_OP: &str = "op_01M9CG4DT5845JB323V05V3N4R";
        const WORKSPACE: &str = "wsp_01M9CG47KFTVM5FRNX0HVZTWM5";

        fn operation(id: &str, state: OpState, exit_code: Option<i32>) -> Operation {
            Operation {
                id: id.to_owned(),
                state,
                exit_code,
                error: None,
                error_message: None,
                workspace: Some(WORKSPACE.to_owned()),
            }
        }

        fn exec(no_wait: bool, script: &str) -> Exec {
            Exec {
                cwd: None,
                timeout_seconds: Some(60),
                no_wait,
                argv: strings(&["bash", "-lc", script]),
                stdin: Vec::new(),
            }
        }

        #[test]
        fn new_asks_for_its_operation_at_once_and_reads_the_one_vims_prints() {
            let fake = FakeVims::new();
            fake.on("new", Reply::ok(real::NEW));
            let made = fake
                .new_workspace("foundry", Egress::Open, "foundry:test:k1")
                .unwrap();
            assert_eq!(
                argv(&fake),
                strings(&[
                    "new",
                    "foundry",
                    "--no-wait",
                    "--idempotency-key",
                    "foundry:test:k1",
                    "--json"
                ])
            );
            assert_eq!(made, operation(CREATE_OP, OpState::Running, None));
        }

        #[test]
        fn operation_show_of_a_create_is_read_one_data_deeper() {
            let fake = FakeVims::new();
            fake.on("operation show", Reply::ok(real::OPERATION_CREATE));
            assert_eq!(
                fake.operation(CREATE_OP).unwrap(),
                operation(CREATE_OP, OpState::Finished, None)
            );
        }

        #[test]
        fn exec_with_no_wait_is_read_as_the_operation_it_prints() {
            let fake = FakeVims::new();
            fake.on("exec", Reply::ok(real::EXEC));
            let script = "echo hello; echo err >&2; exit 3";
            assert_eq!(
                fake.exec(WORKSPACE, &exec(true, script), "foundry:test:k1")
                    .unwrap(),
                operation(EXEC_OP, OpState::Running, None)
            );
        }

        #[test]
        fn operation_show_of_an_exec_gives_its_host_exit_code() {
            let fake = FakeVims::new();
            fake.on("operation show", Reply::ok(real::OPERATION_EXEC));
            assert_eq!(
                fake.operation(EXEC_OP).unwrap(),
                operation(EXEC_OP, OpState::Finished, Some(3))
            );
        }

        #[test]
        fn operation_logs_are_what_the_command_printed_on_stdout_and_stderr_in_order() {
            let fake = FakeVims::new();
            fake.on("operation logs", Reply::ok(real::LOGS));
            assert_eq!(fake.operation_logs(EXEC_OP).unwrap(), "hello\nerr\n");
        }

        #[test]
        fn operation_stdout_is_what_the_command_printed_on_stdout() {
            let fake = FakeVims::new();
            fake.on("operation logs", Reply::ok(real::LOGS));
            assert_eq!(fake.operation_stdout(EXEC_OP).unwrap(), "hello\n");
        }

        #[test]
        fn operation_stdout_leaves_out_what_the_command_printed_on_stderr_before_its_stdout() {
            let event = |kind: &str, data: &str| {
                format!(
                    r#"{{"version":"cv.cli.event/v0.1","type":"{kind}","dataBase64":"{data}"}}"#
                )
            };
            let logs = [
                event("stderr", "c2V0bG9jYWxlOiBMQ19BTEwK"),
                event("stdout", "eyJ0IjoxfQo="),
                event("stderr", "d2FybmluZwo="),
                event("stdout", "eyJ0IjoyfQo="),
                r#"{"version":"cv.cli.event/v0.1","type":"exit","exitCode":0}"#.to_owned(),
            ]
            .join("\n");
            let fake = FakeVims::new();
            fake.on("operation logs", Reply::ok(logs.clone()))
                .on("operation logs", Reply::ok(logs));
            assert_eq!(
                fake.operation_stdout(EXEC_OP).unwrap(),
                "{\"t\":1}\n{\"t\":2}\n"
            );
            assert_eq!(
                fake.operation_logs(EXEC_OP).unwrap(),
                "setlocale: LC_ALL\n{\"t\":1}\nwarning\n{\"t\":2}\n"
            );
        }

        fn workspaces_answer(command: &str, api_version: &str, data: serde_json::Value) -> String {
            serde_json::json!({
                "version": "cv.cli/v0.1",
                "ok": true,
                "command": command,
                "data": {"apiVersion": api_version, "requestId": "req_1", "data": data},
            })
            .to_string()
        }

        #[test]
        fn a_change_vims_answers_inside_its_workspaces_api_envelope_is_read_inside_it() {
            let shown: serde_json::Value = serde_json::from_str(real::OPERATION_CREATE).unwrap();
            let op = shown["data"]["data"].clone();
            let fake = FakeVims::new();
            fake.on(
                "start",
                Reply::ok(workspaces_answer("start", "cv.workspaces/v0.1", op)),
            );
            assert_eq!(
                fake.start(WORKSPACE, "foundry:test:k1").unwrap(),
                Change::Operation(operation(CREATE_OP, OpState::Finished, None))
            );
        }

        #[test]
        fn a_workspace_vims_answers_inside_its_workspaces_api_envelope_is_read_inside_it() {
            let fake = FakeVims::new();
            fake.on(
                "show",
                Reply::ok(workspaces_answer(
                    "show",
                    "cv.workspaces/v0.1",
                    serde_json::json!({"id": WORKSPACE, "state": "ready"}),
                )),
            );
            let shown = fake.show(WORKSPACE).unwrap();
            assert_eq!(shown.id, WORKSPACE);
            assert_eq!(shown.state, WorkspaceState::Running);
        }

        #[test]
        fn data_under_another_api_version_is_not_stepped_into() {
            let fake = FakeVims::new();
            fake.on(
                "operation show",
                Reply::ok(workspaces_answer(
                    "operation",
                    "cv.other/v0.1",
                    serde_json::json!({"id": CREATE_OP, "state": "pending"}),
                )),
            );
            assert!(fake.operation(CREATE_OP).is_err());
        }

        #[test]
        fn an_operation_with_no_id_of_its_own_is_not_looked_for_under_its_data() {
            let fake = FakeVims::new();
            fake.on(
                "operation show",
                Reply::ok(
                    serde_json::json!({"data": {"id": CREATE_OP, "state": "pending"}}).to_string(),
                ),
            );
            assert!(fake.operation(CREATE_OP).is_err());
        }

        #[test]
        fn an_exec_that_waits_is_read_as_the_operation_on_its_last_line() {
            let fake = FakeVims::new();
            fake.on("exec", Reply::ok(real::EXEC_ATTACHED));
            assert_eq!(
                fake.run(WORKSPACE, &exec(false, "echo hi")).unwrap(),
                operation(WAITED_OP, OpState::Finished, Some(0))
            );
        }

        #[test]
        fn a_deleted_answer_to_any_call_but_remove_is_not_taken_as_made() {
            let fake = FakeVims::new();
            fake.on("start", Reply::ok(real::REMOVE));
            fake.on("operation cancel", Reply::ok(real::REMOVE));
            fake.on("workspace turn-grant put", Reply::ok(real::REMOVE));
            assert!(fake.start(WORKSPACE, "foundry:test:k1").is_err());
            assert!(fake.cancel(CREATE_OP, "foundry:test:k2").is_err());
            assert!(
                fake.grant(WORKSPACE, "t1", "github", "push", "foundry:test:k3")
                    .is_err()
            );
        }

        #[test]
        fn a_target_that_is_no_workspace_is_not_read_as_the_workspace() {
            let golden = |keep_result: bool| {
                real::edited(real::OPERATION_CREATE, |answer| {
                    answer["data"]["target"] = serde_json::json!({"kind": "Golden", "id": "gld_x"});
                    if !keep_result {
                        answer["data"]
                            .as_object_mut()
                            .expect("an operation")
                            .remove("result");
                    }
                })
            };
            let fake = FakeVims::new();
            fake.on("operation show", Reply::ok(golden(true)));
            fake.on("operation show", Reply::ok(golden(false)));
            assert_eq!(
                fake.operation(CREATE_OP).unwrap().workspace.as_deref(),
                Some(WORKSPACE)
            );
            assert_eq!(fake.operation(CREATE_OP).unwrap().workspace, None);
        }

        #[test]
        fn operation_logs_of_a_command_that_printed_nothing_are_empty() {
            let started_and_exit: String = real::LOGS
                .lines()
                .filter(|line| {
                    line.contains(r#""type":"started""#) || line.contains(r#""type":"exit""#)
                })
                .map(|line| format!("{line}\n"))
                .collect();
            let fake = FakeVims::new();
            fake.on("operation logs", Reply::ok(started_and_exit));
            assert_eq!(fake.operation_logs(EXEC_OP).unwrap(), "");
        }

        #[test]
        fn operation_logs_with_an_event_that_does_not_decode_are_given_as_printed() {
            let broken = real::LOGS.replace("aGVsbG8K", "not base64!");
            let fake = FakeVims::new();
            fake.on("operation logs", Reply::ok(broken.clone()));
            assert_eq!(fake.operation_logs(EXEC_OP).unwrap(), broken);
        }

        #[test]
        fn remove_answered_with_the_deleted_workspace_is_done() {
            let fake = FakeVims::new();
            fake.on("remove", Reply::ok(real::REMOVE));
            assert_eq!(
                fake.remove(WORKSPACE, "foundry:test:k1").unwrap(),
                Change::Done
            );
        }

        #[test]
        fn remove_answered_deleted_with_an_error_is_not_done() {
            let fake = FakeVims::new();
            let failed = real::REMOVE.replace(
                r#""state":"deleted""#,
                r#""state":"deleted","error":{"code":"PRECONDITION_FAILED"}"#,
            );
            assert_ne!(failed, real::REMOVE);
            fake.on("remove", Reply::ok(&failed));
            assert!(!matches!(
                fake.remove(WORKSPACE, "foundry:test:k1"),
                Ok(Change::Done)
            ));
        }

        #[test]
        fn remove_answered_deleted_with_a_null_error_is_done() {
            let fake = FakeVims::new();
            let answered =
                real::REMOVE.replace(r#""state":"deleted""#, r#""state":"deleted","error":null"#);
            assert_ne!(answered, real::REMOVE);
            fake.on("remove", Reply::ok(&answered));
            assert_eq!(
                fake.remove(WORKSPACE, "foundry:test:k1").unwrap(),
                Change::Done
            );
        }

        #[test]
        fn remove_answered_with_an_operation_in_any_other_state_is_that_operation() {
            for state in ["pending", "failed"] {
                let fake = FakeVims::new();
                fake.on("remove", Reply::ok(real::new_op("op_rm", WORKSPACE, state)));
                assert!(
                    matches!(
                        fake.remove(WORKSPACE, "foundry:test:k1"),
                        Ok(Change::Operation(ref op)) if op.id == "op_rm"
                    ),
                    "{state}"
                );
            }
        }
    }

    mod long_arguments {
        use std::io::Write;
        use std::process::{Command, Stdio};

        use foundry_proto::ids::{MachineId, SessionId};
        use uuid::Uuid;

        use super::*;
        use crate::factory::vims::relay::scripts::{
            Access, Caller, Kind, Launch, Owner, attach_exec, capture_exec, check_exec, fence_exec,
            kill_exec, launch_exec, prompt_exec, read_exec, seed_exec, send_exec,
        };
        use crate::factory::vims::turns;
        use crate::skills::deliver::vims_exec;

        const WS: &str = "wsp_1";

        fn caller() -> Caller {
            Caller::new(
                SessionId(Uuid::from_u128(1)),
                Owner {
                    generation: 1,
                    machine: MachineId(Uuid::from_u128(3)),
                },
            )
        }

        fn after_dashes(argv: &[String]) -> Vec<String> {
            let at = argv.iter().position(|arg| arg == "--").expect("a --");
            argv[at + 1..].to_vec()
        }

        fn long_script() -> String {
            let mut script = String::from(
                "# foundry:test-split\n\
                 cleanup() { echo \"cleanup $1\"; }\n\
                 trap 'echo trapped \"$0\" \"$#\"' EXIT\n\
                 cat <<'EOF'\n\
                 heredoc line one\n\
                 heredoc $not_expanded 日本\n\
                 EOF\n\
                 read -r first\n\
                 echo \"read $first\"\n",
            );
            let lead = "v='";
            let pad = 4095 - script.len() - lead.len();
            script.push_str(lead);
            script.push_str(&"p".repeat(pad));
            assert_eq!(script.len(), 4095);
            script.push_str("é'\n");
            assert!(!script.is_char_boundary(4096), "é straddles byte 4096");
            script.push_str("echo \"$v\"\ncleanup \"$1\"\n");
            while script.len() < 9000 {
                script.push_str(&format!("# {}\n", "z".repeat(70)));
            }
            script.push_str("echo \"$0\" \"$@\"\nexit 3\n");
            script
        }

        fn run(argv: &[String], stdin: &[u8]) -> (String, Option<i32>) {
            let mut child = Command::new(&argv[0])
                .args(&argv[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("bash starts");
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(stdin)
                .expect("stdin written");
            let output = child.wait_with_output().expect("bash ends");
            (
                String::from_utf8(output.stdout).expect("utf-8 output"),
                output.status.code(),
            )
        }

        #[test]
        fn a_long_script_split_and_joined_behaves_as_the_whole_script_does_under_real_bash() {
            let script = long_script();
            assert!(script.len() > 8192);
            let exec = Exec::script_with_stdin(
                &script,
                "foundry-test",
                ["first arg".to_owned()],
                b"typed\n".to_vec(),
                ["second".to_owned(), "third one".to_owned()],
            );
            let whole = run(&exec.argv, &exec.stdin);
            assert_eq!(whole.1, Some(3), "{}", whole.0);
            assert!(whole.0.contains("read typed"), "{}", whole.0);
            let wire = after_dashes(&exec_call(WS, &exec).unwrap().argv());
            assert_ne!(wire, exec.argv);
            for arg in &wire {
                assert!(
                    !arg.is_empty() && arg.len() <= ARGUMENT_LIMIT,
                    "{}",
                    arg.len()
                );
            }
            assert_eq!(run(&wire, &exec.stdin), whole);
        }

        #[test]
        fn a_script_of_exactly_4096_bytes_is_sent_whole_and_one_byte_more_is_split() {
            let whole = Exec::shell(&":".repeat(ARGUMENT_LIMIT));
            assert_eq!(
                after_dashes(&exec_call(WS, &whole).unwrap().argv()),
                whole.argv
            );
            let more = Exec::shell(&":".repeat(ARGUMENT_LIMIT + 1));
            let wire = after_dashes(&exec_call(WS, &more).unwrap().argv());
            assert_eq!(wire[..2], ["bash", "-c"]);
            assert_eq!(wire[2], bootstrap(2));
            assert_eq!(wire[3], SPLIT_NAME);
            assert_eq!(wire[4..].concat(), more.argv[2]);
        }

        #[test]
        fn a_piece_never_cuts_a_character() {
            let script = format!("{}日本{}", "a".repeat(4094), "b".repeat(10));
            let wire = after_dashes(&exec_call(WS, &Exec::shell(&script)).unwrap().argv());
            assert_eq!(wire[4].len(), 4094);
            assert_eq!(wire[4..].concat(), script);
        }

        #[test]
        fn the_bootstrap_joins_every_piece_and_hands_on_the_rest() {
            assert_eq!(bootstrap(2), r#"exec bash -lc "${1}${2}" "${@:3}""#);
            assert_eq!(bootstrap(3), r#"exec bash -lc "${1}${2}${3}" "${@:4}""#);
        }

        #[test]
        fn an_argument_that_is_not_a_script_and_is_over_the_limit_fails_before_the_call() {
            let exec = Exec::script("true", "n", ["x".repeat(ARGUMENT_LIMIT + 1)]);
            let error = exec_call(WS, &exec).unwrap_err();
            assert_usage(&error);
            assert!(!error.to_string().contains("xxxxxxxx"), "{error}");
            let fake = FakeVims::new();
            let error = fake.exec(WS, &exec, "foundry:test:k1").unwrap_err();
            assert_usage(&error);
            assert!(fake.calls().is_empty());
        }

        fn assert_usage(error: &VimsError) {
            let refusal = error.refusal().unwrap_or_else(|| panic!("{error:?}"));
            assert_eq!(refusal.code, "USAGE", "{error}");
            assert!(refusal.message.contains("4096"), "{error}");
        }

        #[test]
        fn an_empty_argument_fails_before_the_call() {
            let exec = Exec::script("true", "n", [String::new()]);
            let error = exec_call(WS, &exec).unwrap_err();
            assert_usage(&error);
            let fake = FakeVims::new();
            let error = fake.run(WS, &exec).unwrap_err();
            assert_usage(&error);
            assert!(fake.calls().is_empty());
            let error = fake.exec(WS, &exec, "foundry:test:k1").unwrap_err();
            assert_usage(&error);
            assert!(fake.calls().is_empty());
        }

        #[test]
        fn an_empty_shell_script_is_refused_naming_its_place() {
            let exec = Exec::shell("");
            let error = exec_call(WS, &exec).unwrap_err();
            assert_usage(&error);
            assert!(error.to_string().contains("Argument 2 "), "{error}");
        }

        #[test]
        fn a_long_third_argument_that_is_not_a_bash_script_is_refused_not_split() {
            for (shell, flag) in [("python3", "-c"), ("sh", "-lc"), ("bash", "-c")] {
                let exec = Exec::of(vec![shell.into(), flag.into(), "x".repeat(5000)]);
                let error = exec_call(WS, &exec).unwrap_err();
                assert_usage(&error);
                assert!(
                    error.to_string().contains("Argument 2 "),
                    "{shell} {flag}: {error}"
                );
                assert!(wire(WS, &exec.argv).is_err(), "{shell} {flag}");
            }
        }

        #[test]
        fn the_argument_named_is_its_place_in_the_exec_not_in_the_split_call() {
            let exec = Exec::script(&"#".repeat(5000), "name", [String::new()]);
            assert_eq!(exec.argv.len(), 5);
            let error = exec_call(WS, &exec).unwrap_err();
            assert_usage(&error);
            assert!(error.to_string().contains("Argument 4 "), "{error}");
        }

        #[test]
        fn unsplit_gives_back_the_argv_wire_split_and_none_for_one_sent_whole() {
            let long = Exec::script(
                &format!("{}日本", "é".repeat(3000)),
                "n",
                ["a b".to_owned()],
            );
            let sent = wire(WS, &long.argv).unwrap();
            assert_ne!(sent, long.argv);
            assert_eq!(unsplit(&sent), Some(long.argv.clone()));
            let short = Exec::script("true", "n", ["a".to_owned()]);
            assert_eq!(unsplit(&wire(WS, &short.argv).unwrap()), None);
        }

        fn builders() -> Vec<(&'static str, Exec)> {
            let me = caller();
            let launch = |kind| Launch {
                checkout: "/workspace/repo".into(),
                model: "opus".into(),
                resume: Some("abc".into()),
                kind,
                hooks: r#"{"hooks":{}}"#.into(),
            };
            let dir = "/workspace/.foundry/s";
            vec![
                ("relay fence", fence_exec(&me)),
                ("relay launch", launch_exec(&me, &launch(Kind::Manual))),
                (
                    "relay factory launch",
                    launch_exec(
                        &me,
                        &launch(Kind::Factory {
                            effort: "high".into(),
                            extra: vec!["--flag".into()],
                        }),
                    ),
                ),
                ("relay prompt", prompt_exec(&me, "go")),
                ("relay send", send_exec(&me, 1, 1, "next", Some("body"))),
                ("relay attach", attach_exec(&me, Access::ReadWrite)),
                ("relay capture", capture_exec(&me)),
                ("relay seed", seed_exec(&me)),
                ("relay kill", kill_exec(&me)),
                ("relay read", read_exec(&me, 0)),
                ("relay check", check_exec(&me, "/workspace/repo", "fac/1-1")),
                ("turn body", turns::body_exec(dir, 1, "body")),
                (
                    "turn launch",
                    turns::launch_exec(dir, 2, "/workspace/repo", "opus", "high", Some("id"), "go"),
                ),
                ("turn probe", turns::probe_exec(dir, 1)),
                ("turn harvest", turns::harvest_exec(dir)),
                ("turn read", turns::read_exec(dir, 1)),
                ("turn end", turns::end_exec(dir, 1)),
                (
                    "skills delivery",
                    vims_exec("/workspace/.foundry/skills", "skills-1", b"tar".to_vec()),
                ),
            ]
        }

        #[test]
        fn every_production_script_goes_on_the_wire_with_no_argument_empty_or_over_the_limit() {
            for (what, exec) in builders() {
                let call = exec_call(WS, &exec).unwrap_or_else(|error| panic!("{what}: {error}"));
                for arg in call.argv() {
                    assert!(
                        !arg.is_empty() && arg.len() <= ARGUMENT_LIMIT,
                        "{what}: an argument of {} bytes",
                        arg.len()
                    );
                }
                let tty = tty_args(WS, &exec).unwrap_or_else(|error| panic!("{what}: {error}"));
                for arg in tty {
                    assert!(
                        !arg.is_empty() && arg.len() <= ARGUMENT_LIMIT,
                        "{what} on a terminal: an argument of {} bytes",
                        arg.len()
                    );
                }
            }
        }
    }

    mod stdin_reaches_the_command {
        use foundry_proto::ids::{MachineId, SessionId};
        use uuid::Uuid;

        use super::*;
        use crate::factory::vims::fake::real;
        use crate::factory::vims::relay::scripts::{
            Caller, Kind, Launch, Owner, fence_exec, launch_exec, prompt_exec, send_exec,
        };
        use crate::factory::vims::turns;
        use crate::skills::deliver::vims_exec;

        const WS: &str = "wsp_1";
        const KEY: &str = "foundry:test:k1";

        fn caller() -> Caller {
            Caller::new(
                SessionId(Uuid::from_u128(1)),
                Owner {
                    generation: 1,
                    machine: MachineId(Uuid::from_u128(3)),
                },
            )
        }

        fn carrying_stdin() -> Vec<(&'static str, Exec)> {
            let me = caller();
            let launch = Launch {
                checkout: "/workspace/repo".into(),
                model: "opus".into(),
                resume: None,
                kind: Kind::Manual,
                hooks: r#"{"hooks":{}}"#.into(),
            };
            let dir = "/workspace/.foundry/s";
            vec![
                ("the relay launch", launch_exec(&me, &launch)),
                ("the relay prompt", prompt_exec(&me, "go")),
                (
                    "the relay send",
                    send_exec(&me, 1, 1, "next", Some("the body")),
                ),
                ("the turn body", turns::body_exec(dir, 1, "the body")),
                (
                    "the turn launch",
                    turns::launch_exec(
                        dir,
                        1,
                        "/workspace/repo",
                        "opus",
                        "high",
                        None,
                        "/factory-build acme/widgets#7",
                    ),
                ),
                (
                    "the skills delivery",
                    vims_exec("/workspace/.foundry/skills", "skills-1", b"tar".to_vec()),
                ),
            ]
        }

        #[test]
        fn an_exec_that_carries_stdin_is_sent_without_no_wait_and_keeps_its_timeout_and_key() {
            for (what, exec) in carrying_stdin() {
                assert!(!exec.stdin.is_empty(), "{what}");
                assert!(!exec.no_wait, "{what}");
                let call = exec_call(WS, &exec).unwrap().keyed(KEY);
                let argv = call.argv();
                assert!(
                    !argv.iter().any(|arg| arg == "--no-wait"),
                    "{what}: {argv:?}"
                );
                let seconds = exec.timeout_seconds.expect("a timeout").to_string();
                assert!(
                    argv.windows(2)
                        .any(|pair| pair == ["--timeout", seconds.as_str()]),
                    "{what}: {argv:?}"
                );
                assert!(
                    argv.windows(2)
                        .any(|pair| pair == ["--idempotency-key", KEY]),
                    "{what}: {argv:?}"
                );
                assert_eq!(call.stdin(), exec.stdin.as_slice(), "{what}");
            }
        }

        #[test]
        fn an_exec_with_stdin_is_never_sent_with_no_wait_however_it_was_built() {
            let literal = Exec {
                cwd: None,
                timeout_seconds: Some(30),
                no_wait: true,
                argv: vec!["cat".to_owned()],
                stdin: b"x".to_vec(),
            };
            let chained = Exec::script_with_stdin("s", "n", Vec::new(), b"x".to_vec(), Vec::new())
                .no_wait(true);
            for exec in [literal, chained] {
                let argv = exec_call(WS, &exec).unwrap().keyed(KEY).argv();
                assert!(!argv.iter().any(|arg| arg == "--no-wait"), "{argv:?}");
            }
        }

        #[test]
        fn an_exec_with_no_stdin_that_asks_not_to_wait_is_still_sent_with_no_wait() {
            let exec = fence_exec(&caller());
            assert!(exec.stdin.is_empty() && exec.no_wait);
            let argv = exec_call(WS, &exec).unwrap().argv();
            assert!(argv.iter().any(|arg| arg == "--no-wait"), "{argv:?}");
        }

        #[test]
        fn every_exec_that_carries_stdin_reaches_its_command_and_is_read_as_the_operation_it_streams()
         {
            for (what, exec) in carrying_stdin() {
                for code in [0, 3] {
                    let fake = FakeVims::new();
                    let streamed = real::exec_streamed("op_waited", WS, "out\n", code);
                    fake.on("exec", Reply::exit(code, streamed, ""));
                    let operation = fake.exec(WS, &exec, KEY).unwrap_or_else(|error| {
                        panic!("{what} exiting {code}: {error}");
                    });
                    assert_eq!(operation.id, "op_waited", "{what} exiting {code}");
                    assert_eq!(operation.state, OpState::Finished, "{what} exiting {code}");
                    assert_eq!(operation.exit_code, Some(code), "{what} exiting {code}");
                }
            }
        }

        #[test]
        fn a_refusal_of_an_exec_that_carries_stdin_is_still_vims_s_refusal() {
            for (what, exec) in carrying_stdin() {
                let fake = FakeVims::new();
                fake.on(
                    "exec",
                    Reply::refused(PRECONDITION_FAILED, "workspace is paused"),
                );
                let refused = fake.exec(WS, &exec, KEY);
                assert!(
                    matches!(&refused, Err(VimsError::Refused { refusal, .. }) if refusal.code == PRECONDITION_FAILED),
                    "{what}: {refused:?}"
                );
            }
        }

        #[test]
        fn an_exec_that_carries_stdin_and_streams_only_its_start_is_no_answer() {
            let streamed = real::exec_streamed("op_started", WS, "out\n", 0);
            let started = streamed.lines().next().expect("a started event");
            for (what, exec) in carrying_stdin() {
                for code in [0, 1] {
                    let fake = FakeVims::new();
                    fake.on("exec", Reply::exit(code, format!("{started}\n"), ""));
                    let failed = fake.exec(WS, &exec, KEY);
                    assert!(
                        matches!(&failed, Err(VimsError::Unknown { .. })),
                        "{what} exiting {code}: {failed:?}"
                    );
                }
            }
        }

        #[test]
        fn an_exec_that_carries_stdin_and_streams_a_timed_out_operation_is_read_as_that_failure() {
            for (what, exec) in carrying_stdin() {
                let fake = FakeVims::new();
                let streamed = real::exec_streamed_failed("op_late", WS, "HOST_COMMAND_TIMEOUT");
                fake.on("exec", Reply::exit(1, streamed, ""));
                let operation = fake
                    .exec(WS, &exec, KEY)
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
                assert_eq!(operation.id, "op_late", "{what}");
                assert_eq!(operation.state, OpState::Failed, "{what}");
                assert_eq!(
                    operation.error.as_deref(),
                    Some("HOST_COMMAND_TIMEOUT"),
                    "{what}"
                );
                assert_eq!(operation.exit_code, None, "{what}");
            }
        }

        #[test]
        fn a_stream_of_only_its_operation_event_is_read_as_that_operation() {
            let streamed = real::exec_streamed("op_waited", WS, "out\n", 3);
            let event = streamed.lines().last().expect("an operation event");
            let operation = Operation::read(event).expect("the operation");
            assert_eq!(operation.id, "op_waited");
            assert_eq!(operation.state, OpState::Finished);
            assert_eq!(operation.exit_code, Some(3));
        }

        #[test]
        fn an_exec_that_carries_stdin_and_fails_with_no_operation_is_no_answer() {
            for (what, exec) in carrying_stdin() {
                let fake = FakeVims::new();
                fake.on("exec", Reply::exit(1, "", "connection reset"));
                let failed = fake.exec(WS, &exec, KEY);
                assert!(
                    matches!(&failed, Err(VimsError::Unknown { .. })),
                    "{what}: {failed:?}"
                );
            }
        }
    }
}
