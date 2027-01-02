use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use foundry_proto::state::SessionState;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::state::{Hook, INTERRUPT};
use crate::plain_file::{Access, identity, open_plain};
use crate::secrets::redact;

pub const JOURNAL: &str = "events.jsonl";
pub const LESSONS: &str = "lessons.json";
const TRANSCRIPT: &str = "transcript_full.jsonl";
const TEXT_AT_MOST: usize = 4 * 1024;
const ERROR_AT_MOST: usize = 200;
const WRITTEN_AT_MOST: usize = 1024 * 1024;
const LINE_AT_MOST: u64 = 4 * 1024 * 1024;
const LESSONS_AT_MOST: u64 = 4 * 1024 * 1024;
const TRANSCRIPT_TAIL: u64 = 256 * 1024;
const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_RETRY: Duration = Duration::from_millis(10);
const QUESTION: &str = "ask_question";
const PRE_INVOCATION: &str = "PreInvocation";
const STARTED: &str = "started";
const ASKED_IN_A_SEAT: &str = "Antigravity asked for permission, and nobody answers in a seat.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Source {
    Hook,
    Status,
}

pub fn command(session_dir: &Path, curl: &Path, source: Source) -> ExitCode {
    Reporter {
        session_dir,
        curl,
        source,
        started: start_time(std::process::id()),
    }
    .run(io::stdin().lock(), io::stdout().lock());
    ExitCode::SUCCESS
}

pub fn started_command(pid: u32) -> ExitCode {
    let Some(payload) = stamped(io::stdin().lock(), pid) else {
        return ExitCode::FAILURE;
    };
    let printed = io::stdout().write_all(payload.to_string().as_bytes());
    ExitCode::from(u8::from(printed.is_err()))
}

fn stamped(input: impl Read, pid: u32) -> Option<Value> {
    let mut payload = payload_in(input)?;
    payload.insert(STARTED.to_owned(), start_time(pid)?.into());
    Some(payload.into())
}

struct Reporter<'a> {
    session_dir: &'a Path,
    curl: &'a Path,
    source: Source,
    started: Option<u64>,
}

impl Reporter<'_> {
    fn run(&self, input: impl Read, mut output: impl Write) {
        let payload = payload_in(input);
        let line = payload.as_ref().and_then(|payload| match self.source {
            Source::Hook => hook_line(payload, self.started),
            Source::Status => status_line(payload, self.started),
        });
        if line.is_some_and(|line| self.append(line).is_ok()) {
            self.post();
        }
        if self.source == Source::Status {
            return;
        }
        let lessons = payload
            .filter(|payload| event_in(payload) == Some(Hook::SessionStart))
            .and_then(|_| lessons_in(&self.session_dir.join(LESSONS)))
            .unwrap_or_else(|| "{}".to_owned());
        let _ = output
            .write_all(lessons.as_bytes())
            .and_then(|()| output.flush());
    }

    fn append(&self, mut line: Map<String, Value>) -> io::Result<()> {
        let mut written = serde_json::to_vec(&line)?;
        if written.len() > WRITTEN_AT_MOST {
            line.remove("tool_input");
            written = serde_json::to_vec(&line)?;
        }
        written.push(b'\n');
        let mut journal = locked(journal_to_write(&self.session_dir.join(JOURNAL))?)?;
        if !ends_a_line(&mut journal)? {
            written.insert(0, b'\n');
        }
        journal.write_all(&written)
    }

    fn post(&self) {
        let _ = Command::new("curl")
            .args(["-q", "-sS", "-m", "2", "-K"])
            .arg(self.curl)
            .args(["-X", "POST", "--data-binary", "{}"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn journal_to_write(path: &Path) -> io::Result<File> {
    match open_plain(path, Access::Append) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            open_plain(path, Access::Append)
        }
        opened => opened,
    }
}

fn locked(mut file: File) -> io::Result<Flock<File>> {
    let gives_up = Instant::now() + LOCK_WAIT;
    loop {
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(locked) => return Ok(locked),
            Err((held, Errno::EWOULDBLOCK | Errno::EINTR)) if Instant::now() < gives_up => {
                file = held;
                std::thread::sleep(LOCK_RETRY);
            }
            Err((_, errno)) => return Err(errno.into()),
        }
    }
}

fn ends_a_line(journal: &mut File) -> io::Result<bool> {
    if journal.metadata()?.len() == 0 {
        return Ok(true);
    }
    let mut last = [0];
    journal.seek(SeekFrom::End(-1))?;
    journal.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

fn payload_in(mut input: impl Read) -> Option<Map<String, Value>> {
    let mut held = Vec::new();
    input.read_to_end(&mut held).ok()?;
    serde_json::from_slice(&held).ok()
}

fn hook_line(payload: &Map<String, Value>, started: Option<u64>) -> Option<Map<String, Value>> {
    let event = text(payload.get("hookEventName"))?;
    let tool = payload.get("toolCall").and_then(Value::as_object);
    let of_tool = |name: &str| text(tool.and_then(|tool| tool.get(name)));
    let prompt = (event == PRE_INVOCATION)
        .then(|| text(payload.get("lastUserInput")))
        .flatten();
    let said = (Hook::from_name(event) == Hook::Stop)
        .then(|| text(payload.get("transcriptPath")))
        .flatten()
        .and_then(|transcript| last_message(Path::new(transcript)));
    let mut line = Map::new();
    for (name, kept) in [
        ("hook_event_name", Some(event)),
        ("session_id", text(payload.get("conversationId"))),
        ("prompt", prompt),
        ("tool_name", of_tool("name")),
        ("tool_use_id", of_tool("id")),
        ("termination_reason", text(payload.get("terminationReason"))),
        ("last_assistant_message", said.as_deref()),
    ] {
        if let Some(kept) = kept {
            line.insert(name.to_owned(), cut(kept).into());
        }
    }
    if let Some(arguments) = tool.and_then(|tool| tool.get("args")) {
        line.insert("tool_input".to_owned(), cut_inside(arguments));
    }
    if let Some(started) = started {
        line.insert("started".to_owned(), started.into());
    }
    Some(line)
}

fn status_line(payload: &Map<String, Value>, started: Option<u64>) -> Option<Map<String, Value>> {
    let started = started?;
    let mut line = Map::new();
    if let Some(state) = text(payload.get("agent_state")) {
        line.insert("agent_state".to_owned(), cut(state).into());
    }
    if let Some(pending) = payload
        .get("tool_confirmation_pending")
        .and_then(Value::as_bool)
    {
        line.insert("tool_confirmation_pending".to_owned(), pending.into());
    }
    line.insert("started".to_owned(), started.into());
    Some(line)
}

#[derive(Default)]
pub struct SeatEvents {
    turn_runs: bool,
    set_at: Option<u64>,
    stopped: Option<Map<String, Value>>,
    failed_at_a_question: bool,
}

impl SeatEvents {
    pub fn translate(&mut self, payload: Value) -> Option<(Hook, Value)> {
        let Value::Object(mut payload) = payload else {
            return None;
        };
        let started = payload.remove(STARTED).and_then(|started| started.as_u64());
        let Some(event) = text(payload.get("hookEventName")) else {
            return self.rested(&payload, started);
        };
        match Hook::from_name(event) {
            Hook::SessionStart => Some(given(Hook::SessionStart, &payload, [])),
            Hook::Other if event == PRE_INVOCATION => self.prompted(&payload, started),
            Hook::PreToolUse => Some(called(&payload)),
            Hook::Stop => self.ended(payload),
            _ => None,
        }
    }

    fn prompted(
        &mut self,
        payload: &Map<String, Value>,
        started: Option<u64>,
    ) -> Option<(Hook, Value)> {
        if of_a_subagent(payload) {
            return None;
        }
        if std::mem::replace(&mut self.turn_runs, true) {
            self.set_at = self.set_at.max(started);
            return None;
        }
        self.set_at = started;
        self.stopped = None;
        self.failed_at_a_question = false;
        let prompt = payload.get("lastUserInput").cloned();
        Some(given(Hook::UserPromptSubmit, payload, [("prompt", prompt)]))
    }

    fn ended(&mut self, payload: Map<String, Value>) -> Option<(Hook, Value)> {
        let told = self.failed_at_a_question || self.stopped.as_ref() == Some(&payload);
        if told || of_a_subagent(&payload) {
            return None;
        }
        self.turn_runs = false;
        let at_rest = ("background_tasks", Some(Value::Array(Vec::new())));
        let failed = text(payload.get("terminationReason"))
            .is_some_and(|reason| reason.eq_ignore_ascii_case("error"));
        let answer = if failed {
            let error = ("error", Some(error_of(&payload).into()));
            given(Hook::StopFailure, &payload, [error, at_rest])
        } else {
            let said = text(payload.get("transcriptPath"))
                .and_then(|transcript| last_message(Path::new(transcript)))
                .map(Value::from);
            let said = ("last_assistant_message", said);
            given(Hook::Stop, &payload, [said, at_rest])
        };
        self.stopped = Some(payload);
        Some(answer)
    }

    fn rested(
        &mut self,
        status: &Map<String, Value>,
        started: Option<u64>,
    ) -> Option<(Hook, Value)> {
        let idle = text(status.get("agent_state")) == Some("idle");
        let asks = status.get("tool_confirmation_pending") == Some(&Value::Bool(true));
        let of_this_turn = self
            .set_at
            .zip(started)
            .is_some_and(|(set_at, started)| started > set_at);
        if !(idle || asks) || !of_this_turn || !std::mem::take(&mut self.turn_runs) {
            return None;
        }
        self.failed_at_a_question = asks;
        let mut line = Map::new();
        if let Some(conversation) = text(status.get("session_id")) {
            line.insert("session_id".to_owned(), conversation.into());
        }
        if asks {
            line.insert(
                "hook_event_name".to_owned(),
                Hook::StopFailure.name().into(),
            );
            line.insert("error".to_owned(), ASKED_IN_A_SEAT.into());
            line.insert("background_tasks".to_owned(), Value::Array(Vec::new()));
            return Some((Hook::StopFailure, line.into()));
        }
        line.insert("hook_event_name".to_owned(), INTERRUPT.into());
        Some((Hook::Interrupt, line.into()))
    }
}

fn error_of(payload: &Map<String, Value>) -> String {
    let error = text(payload.get("error")).unwrap_or_default();
    let line = redact(error)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    match line.is_empty() {
        true => "unknown".to_owned(),
        false => line[..line.floor_char_boundary(ERROR_AT_MOST)].to_owned(),
    }
}

fn of_a_subagent(payload: &Map<String, Value>) -> bool {
    let root = text(payload.get("rootConversationId")).filter(|root| !root.is_empty());
    root.is_some_and(|root| text(payload.get("conversationId")) != Some(root))
}

fn called(payload: &Map<String, Value>) -> (Hook, Value) {
    let tool = payload.get("toolCall").and_then(Value::as_object);
    let of_tool = |name: &str| tool.and_then(|tool| tool.get(name)).cloned();
    given(
        Hook::PreToolUse,
        payload,
        [
            ("tool_name", of_tool("name")),
            ("tool_use_id", of_tool("id")),
            ("tool_input", of_tool("args")),
        ],
    )
}

fn given<const N: usize>(
    hook: Hook,
    payload: &Map<String, Value>,
    of_the_event: [(&str, Option<Value>); N],
) -> (Hook, Value) {
    let common = [
        ("hook_event_name", hook.name().map(Value::from)),
        ("session_id", payload.get("conversationId").cloned()),
        ("transcript_path", payload.get("transcriptPath").cloned()),
        ("cwd", payload.get("cwd").cloned()),
    ];
    let line: Map<String, Value> = common
        .into_iter()
        .chain(of_the_event)
        .filter_map(|(name, kept)| Some((name.to_owned(), kept?)))
        .collect();
    (hook, line.into())
}

fn event_in(payload: &Map<String, Value>) -> Option<Hook> {
    text(payload.get("hookEventName")).map(Hook::from_name)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn cut(text: &str) -> &str {
    &text[..text.floor_char_boundary(TEXT_AT_MOST)]
}

fn cut_inside(value: &Value) -> Value {
    match value {
        Value::String(text) => cut(text).into(),
        Value::Array(items) => items.iter().map(cut_inside).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| (cut(name).to_owned(), cut_inside(value)))
            .collect::<Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lessons {
    #[serde(rename = "injectSteps")]
    inject_steps: [Step; 1],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(rename = "systemMessage")]
    system_message: SystemMessage,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SystemMessage {
    #[serde(rename = "systemMessage")]
    system_message: String,
}

fn lessons_in(path: &Path) -> Option<String> {
    let mut held = Vec::new();
    open_plain(path, Access::Read)
        .ok()?
        .take(LESSONS_AT_MOST)
        .read_to_end(&mut held)
        .ok()?;
    let lessons: Lessons = serde_json::from_slice(&held).ok()?;
    serde_json::to_string(&lessons).ok()
}

fn last_message(transcript: &Path) -> Option<String> {
    if !transcript.is_absolute() || transcript.file_name() != Some(OsStr::new(TRANSCRIPT)) {
        return None;
    }
    let mut file = open_plain(transcript, Access::Read).ok()?;
    let from = file.metadata().ok()?.len().saturating_sub(TRANSCRIPT_TAIL);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut tail = Vec::new();
    file.take(TRANSCRIPT_TAIL).read_to_end(&mut tail).ok()?;
    let tail = tail.strip_suffix(b"\n").unwrap_or(&tail);
    let last = match tail.iter().rposition(|byte| *byte == b'\n') {
        Some(end) => &tail[end + 1..],
        None if from == 0 => tail,
        None => return None,
    };
    let last: Map<String, Value> = serde_json::from_slice(last).ok()?;
    let is = |name: &str, wanted: &str| text(last.get(name)) == Some(wanted);
    if !(is("type", "PLANNER_RESPONSE") && is("source", "MODEL") && is("status", "DONE")) {
        return None;
    }
    text(last.get("content"))
        .filter(|content| !content.is_empty())
        .map(str::to_owned)
}

#[cfg(target_os = "linux")]
fn start_time(pid: u32) -> Option<u64> {
    start_in_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

#[cfg(target_os = "linux")]
fn start_in_stat(stat: &str) -> Option<u64> {
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(target_os = "macos")]
fn start_time(pid: u32) -> Option<u64> {
    use nix::libc;
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
    let filled = usage.as_mut_ptr().cast();
    // SAFETY: `filled` is a live, writable `rusage_info_v0`, which is what `RUSAGE_INFO_V0` fills.
    let read = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, filled) };
    if read != 0 {
        return None;
    }
    // SAFETY: `usage` was zeroed, and every field of `rusage_info_v0` is an integer.
    let usage = unsafe { usage.assume_init() };
    Some(usage.ri_proc_start_abstime).filter(|started| *started > 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Asking,
    Working,
    Idle,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub activity: Option<Activity>,
    pub questions: BTreeSet<String>,
    set_at: Option<u64>,
    prompted: bool,
}

impl Facts {
    pub fn state(&self) -> SessionState {
        if !self.questions.is_empty() {
            return SessionState::WaitingForYou;
        }
        match self.activity {
            Some(Activity::Asking) => SessionState::WaitingForYou,
            Some(Activity::Idle) => SessionState::Idle,
            Some(Activity::Working) => SessionState::Working,
            None => SessionState::Starting,
        }
    }

    fn take(&mut self, line: &Value) -> Option<Value> {
        let started = line.get("started").and_then(Value::as_u64);
        let Some(event) = text(line.get("hook_event_name")) else {
            self.take_status(line, started?);
            return None;
        };
        let mut given = line.clone();
        match Hook::from_name(event) {
            Hook::SessionStart => {
                if self.activity.is_none() {
                    self.set(Activity::Idle, started);
                }
            }
            Hook::Other if event == PRE_INVOCATION => {
                self.set(Activity::Working, started);
                if std::mem::replace(&mut self.prompted, true) {
                    return None;
                }
                given["hook_event_name"] = Hook::UserPromptSubmit.name().into();
            }
            Hook::PreToolUse => {
                if let Some(question) = question_in(line) {
                    self.questions.insert(question.to_owned());
                }
            }
            Hook::PostToolUse => {
                if let Some(question) = question_in(line) {
                    self.questions.remove(question);
                }
            }
            Hook::Stop => self.rest(started),
            _ => return None,
        }
        Some(given)
    }

    fn take_status(&mut self, line: &Value, started: u64) {
        if self.set_at.is_some_and(|set_at| started <= set_at) {
            return;
        }
        if line.get("tool_confirmation_pending") == Some(&Value::Bool(true)) {
            self.set(Activity::Asking, Some(started));
            return;
        }
        match text(line.get("agent_state")) {
            Some("working") => self.set(Activity::Working, Some(started)),
            Some("reviewing") => self.set(Activity::Asking, Some(started)),
            Some("idle") => self.rest(Some(started)),
            _ => {}
        }
    }

    fn rest(&mut self, started: Option<u64>) {
        self.set(Activity::Idle, started);
        self.questions.clear();
        self.prompted = false;
    }

    fn set(&mut self, activity: Activity, started: Option<u64>) {
        self.activity = Some(activity);
        self.set_at = self.set_at.max(started);
    }
}

fn question_in(line: &Value) -> Option<&str> {
    (text(line.get("tool_name")) == Some(QUESTION))
        .then(|| text(line.get("tool_use_id")).unwrap_or_default())
}

pub fn follow(mut facts: Facts, lines: &[Value]) -> (Facts, Vec<Value>) {
    let events = lines.iter().filter_map(|line| facts.take(line)).collect();
    (facts, events)
}

#[derive(Debug, PartialEq)]
pub struct Followed {
    pub state: SessionState,
    pub events: Vec<Value>,
    pub new_lines: bool,
    pub stopped: Option<io::ErrorKind>,
}

#[derive(Clone, Copy, Default)]
struct Place {
    file: (u64, u64),
    offset: u64,
    in_a_line_too_long: bool,
}

pub struct Reader {
    journal: PathBuf,
    place: Option<Place>,
    facts: Facts,
    state: SessionState,
    read: HashMap<u64, usize>,
    read_before: HashMap<u64, usize>,
    newest_status: Option<u64>,
    status_before: Option<u64>,
}

impl Reader {
    pub fn new(session_dir: &Path) -> Self {
        Self {
            journal: session_dir.join(JOURNAL),
            place: None,
            facts: Facts::default(),
            state: SessionState::Starting,
            read: HashMap::new(),
            read_before: HashMap::new(),
            newest_status: None,
            status_before: None,
        }
    }

    pub fn read(&mut self) -> io::Result<Followed> {
        let mut journal = match open_plain(&self.journal, Access::Read) {
            Ok(journal) => journal,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.start_again();
                return Ok(self.followed(Vec::new(), false, None));
            }
            Err(error) => return Err(error),
        };
        let metadata = journal.metadata()?;
        let file = identity(&metadata);
        if self
            .place
            .is_some_and(|place| place.file != file || place.offset > metadata.len())
        {
            self.start_again();
        }
        let mut place = self.place.unwrap_or(Place {
            file,
            ..Place::default()
        });
        journal.seek(SeekFrom::Start(place.offset))?;
        let followed = self.take_lines(&mut place, BufReader::new(journal))?;
        self.place = Some(place);
        Ok(followed)
    }

    fn take_lines(&mut self, place: &mut Place, mut journal: impl BufRead) -> io::Result<Followed> {
        let from = place.offset;
        let mut events = Vec::new();
        let mut new_lines = false;
        let mut held = Vec::new();
        loop {
            held.clear();
            let read = match journal
                .by_ref()
                .take(LINE_AT_MOST)
                .read_until(b'\n', &mut held)
            {
                Ok(read) => read as u64,
                Err(error) if place.offset > from => {
                    return Ok(self.followed(events, new_lines, Some(error.kind())));
                }
                Err(error) => return Err(error),
            };
            let whole = held.ends_with(b"\n");
            if !whole && read < LINE_AT_MOST {
                return Ok(self.followed(events, new_lines, None));
            }
            place.offset += read;
            if std::mem::replace(&mut place.in_a_line_too_long, !whole) || !whole {
                continue;
            }
            let Ok(line) = serde_json::from_slice::<Map<String, Value>>(&held) else {
                continue;
            };
            let line = line.into();
            let event = self.facts.take(&line);
            if self.is_new(&held, &line) {
                new_lines = true;
                events.extend(event);
            }
        }
    }

    fn is_new(&mut self, held: &[u8], line: &Value) -> bool {
        if text(line.get("hook_event_name")).is_none() {
            let started = line.get("started").and_then(Value::as_u64);
            self.newest_status = self.newest_status.max(started);
            return self.status_before.is_none() || started > self.status_before;
        }
        let key = key_of(held);
        *self.read.entry(key).or_default() += 1;
        match self.read_before.get_mut(&key) {
            Some(times) if *times > 0 => {
                *times -= 1;
                false
            }
            _ => true,
        }
    }

    fn start_again(&mut self) {
        if self.place.take().is_some() {
            self.facts = Facts::default();
            self.read_before = std::mem::take(&mut self.read);
            self.status_before = self.newest_status;
        }
    }

    fn followed(
        &mut self,
        events: Vec<Value>,
        new_lines: bool,
        stopped: Option<io::ErrorKind>,
    ) -> Followed {
        let state = self.facts.state();
        if state != SessionState::Starting {
            self.state = state;
        }
        Followed {
            state: self.state,
            events,
            new_lines,
            stopped,
        }
    }
}

fn key_of(line: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use nix::fcntl::{Flock, FlockArg};
    use nix::sys::stat::Mode;
    use serde_json::json;

    use super::*;

    const RECORDED: &str = include_str!("../../../../docs/antigravity-contract.md");
    const PRIVATE: [&str; 6] = [
        "email",
        "plan_tier",
        "quota",
        "person@example.com",
        "tier-of-the-person",
        "quota-of-the-person",
    ];

    fn recorded() -> Vec<Value> {
        let payloads: Vec<Value> = RECORDED
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|payload: &Value| {
                payload.get("hookEventName").is_some() || payload.get("agent_state").is_some()
            })
            .collect();
        assert_eq!(payloads.len(), 9);
        payloads
    }

    fn payload(event: &str) -> Value {
        recorded()
            .into_iter()
            .find(|payload| payload["hookEventName"] == event)
            .unwrap()
    }

    fn with_private_fields(mut payload: Value) -> Value {
        payload["email"] = json!("person@example.com");
        payload["plan_tier"] = json!("tier-of-the-person");
        payload["quota"] = json!({"left": "quota-of-the-person"});
        payload
    }

    struct Folder {
        dir: tempfile::TempDir,
    }

    impl Folder {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn at(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn report_from(&self, source: Source, started: Option<u64>, input: &[u8]) -> String {
            let mut output = Vec::new();
            Reporter {
                session_dir: self.path(),
                curl: &self.at("no.curl"),
                source,
                started,
            }
            .run(input, &mut output);
            String::from_utf8(output).unwrap()
        }

        fn hook(&self, payload: &Value) -> String {
            self.report_from(Source::Hook, Some(7), payload.to_string().as_bytes())
        }

        fn journal(&self) -> String {
            std::fs::read_to_string(self.at(JOURNAL)).unwrap_or_default()
        }

        fn lines(&self) -> Vec<Value> {
            self.journal()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }

        fn write(&self, lines: &[Value]) {
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            self.append(&text);
        }

        fn append(&self, text: &str) {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.at(JOURNAL))
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }
    }

    fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, result) = mpsc::channel();
        std::thread::spawn(move || done.send(work()));
        result
            .recv_timeout(Duration::from_secs(20))
            .expect("it hangs")
    }

    mod a_council_seat {
        use super::last_message::said;
        use super::*;

        fn stop(folder: &Folder, answer: &str) -> Value {
            let transcript = folder.at(TRANSCRIPT);
            std::fs::write(&transcript, said(answer)).unwrap();
            let mut stop = payload("Stop");
            stop["transcriptPath"] = json!(transcript);
            stop
        }

        #[test]
        fn a_turn_is_one_prompt_however_often_the_model_is_called() {
            let mut events = SeatEvents::default();
            let mut first = payload(PRE_INVOCATION);
            first["lastUserInput"] = json!("Review it.");

            let (hook, given) = events.translate(first.clone()).unwrap();
            assert_eq!(hook, Hook::UserPromptSubmit);
            assert_eq!(given["hook_event_name"], "UserPromptSubmit");
            assert_eq!(given["prompt"], "Review it.");
            assert_eq!(given["session_id"], first["conversationId"]);
            assert_eq!(given["transcript_path"], first["transcriptPath"]);
            assert_eq!(events.translate(first.clone()), None);

            let folder = Folder::new();
            events.translate(stop(&folder, "done")).unwrap();
            assert_eq!(events.translate(first).unwrap().0, Hook::UserPromptSubmit);
        }

        #[test]
        fn its_whole_answer_ends_the_turn_with_nothing_left_at_work() {
            let folder = Folder::new();
            let long = "x".repeat(TEXT_AT_MOST * 4);
            let (hook, given) = SeatEvents::default()
                .translate(stop(&folder, &long))
                .unwrap();
            assert_eq!(hook, Hook::Stop);
            assert_eq!(given["hook_event_name"], "Stop");
            assert_eq!(given["last_assistant_message"], long.as_str());
            assert_eq!(given["background_tasks"], json!([]));
        }

        #[test]
        fn the_same_stop_posted_twice_ends_one_turn() {
            let folder = Folder::new();
            let mut events = SeatEvents::default();
            let one = stop(&folder, "done");
            assert!(events.translate(one.clone()).is_some());
            assert_eq!(events.translate(one.clone()), None);
            events.translate(payload(PRE_INVOCATION)).unwrap();
            assert!(events.translate(one).is_some(), "a new turn's stop counts");
        }

        #[test]
        fn a_turn_that_ends_in_an_error_failed() {
            for reason in ["ERROR", "error"] {
                let folder = Folder::new();
                let mut failed = stop(&folder, "half an answer");
                failed["terminationReason"] = json!(reason);
                let (hook, given) = SeatEvents::default().translate(failed).unwrap();
                assert_eq!(hook, Hook::StopFailure);
                assert_eq!(given["hook_event_name"], "StopFailure");
                assert_eq!(given["error"], "unknown");
                assert_eq!(given.get("last_assistant_message"), None);
            }
        }

        #[test]
        fn a_failed_turn_says_antigravitys_error_on_one_short_line_with_no_secret() {
            let told = |error: Value| {
                let mut failed = payload("Stop");
                failed["terminationReason"] = json!("ERROR");
                failed["error"] = error;
                let (_, given) = SeatEvents::default().translate(failed).unwrap();
                given["error"].as_str().unwrap().to_owned()
            };
            assert_eq!(told(json!("model\n  overloaded")), "model overloaded");
            assert_eq!(
                told(json!("dial https://me:hunter2@example.com/v1 failed")),
                "dial https://***@example.com/v1 failed"
            );
            assert_eq!(told(json!("é".repeat(5000))), "é".repeat(100));
            for none in [json!(""), json!(" \n"), json!(null), json!(7)] {
                assert_eq!(told(none), "unknown");
            }
        }

        #[test]
        fn a_tool_call_is_passed_uncut_for_the_read_check() {
            let mut call = payload("PreToolUse");
            let path = format!("/{}", "p".repeat(TEXT_AT_MOST * 2));
            call["toolCall"] = json!({"name": "read_file", "id": "call-1", "args": {"Path": path}});
            let mut events = SeatEvents::default();
            for _ in 0..2 {
                let (hook, given) = events.translate(call.clone()).unwrap();
                assert_eq!(hook, Hook::PreToolUse);
                assert_eq!(given["tool_name"], "read_file");
                assert_eq!(given["tool_use_id"], "call-1");
                assert_eq!(given["tool_input"], json!({"Path": path}));
            }
        }

        #[test]
        fn a_turn_a_person_cancels_is_over_when_the_status_line_says_idle() {
            let idle = idle_at(Some(8));
            let mut events = SeatEvents::default();
            assert_eq!(events.translate(idle.clone()), None, "no turn runs yet");
            events.translate(model_call_at(Some(7))).unwrap();
            let working = json!({"agent_state": "working", "started": 8});
            assert_eq!(events.translate(working), None);
            assert_eq!(
                events.translate(idle.clone()),
                Some((
                    Hook::Interrupt,
                    json!({"hook_event_name": "Interrupt", "session_id": "c1"})
                ))
            );
            assert_eq!(events.translate(idle), None);
        }

        fn idle_at(started: Option<u64>) -> Value {
            at(
                json!({"agent_state": "idle", "session_id": "c1", "email": "p@e.com"}),
                started,
            )
        }

        fn model_call_at(started: Option<u64>) -> Value {
            at(payload(PRE_INVOCATION), started)
        }

        fn at(mut payload: Value, started: Option<u64>) -> Value {
            if let Some(started) = started {
                payload["started"] = json!(started);
            }
            payload
        }

        #[test]
        fn an_idle_status_from_before_the_turn_that_arrives_late_does_not_end_it() {
            let folder = Folder::new();
            let mut events = SeatEvents::default();
            events.translate(model_call_at(Some(3))).unwrap();
            events.translate(stop(&folder, "turn one")).unwrap();
            events.translate(model_call_at(Some(7))).unwrap();

            for late in [Some(5), Some(7), None] {
                assert_eq!(events.translate(idle_at(late)), None, "{late:?}");
            }

            let (hook, given) = events.translate(stop(&folder, "turn two")).unwrap();
            assert_eq!(hook, Hook::Stop);
            assert_eq!(given["last_assistant_message"], "turn two");
        }

        #[test]
        fn an_idle_status_from_before_the_turns_latest_model_call_does_not_end_it() {
            let mut events = SeatEvents::default();
            events.translate(model_call_at(Some(3))).unwrap();
            assert_eq!(events.translate(model_call_at(Some(9))), None);
            assert_eq!(events.translate(model_call_at(Some(6))), None);
            assert_eq!(events.translate(idle_at(Some(8))), None);
            assert_eq!(
                events.translate(idle_at(Some(10))).unwrap().0,
                Hook::Interrupt
            );
        }

        #[test]
        fn a_status_cannot_end_a_turn_whose_start_time_is_unknown() {
            let mut events = SeatEvents::default();
            events.translate(model_call_at(Some(3))).unwrap();
            events.translate(payload("Stop")).unwrap();
            events.translate(model_call_at(None)).unwrap();
            assert_eq!(events.translate(idle_at(Some(9))), None);
        }

        #[test]
        fn the_start_time_of_the_shell_goes_into_its_payload_in_place_of_any_there() {
            let pid = std::process::id();
            let given = stamped(br#"{"agent_state":"idle","started":1}"#.as_slice(), pid);
            assert_eq!(
                given,
                Some(json!({"agent_state": "idle", "started": start_time(pid).unwrap()}))
            );
            assert_eq!(stamped(b"not json".as_slice(), pid), None);
            assert_eq!(stamped(b"{}".as_slice(), u32::MAX), None);
        }

        #[test]
        fn a_subagents_turn_is_not_the_seats() {
            let folder = Folder::new();
            let mut events = SeatEvents::default();
            for mut of_a_subagent in [payload(PRE_INVOCATION), stop(&folder, "sub")] {
                of_a_subagent["conversationId"] = json!("child");
                of_a_subagent["rootConversationId"] = json!("root");
                assert_eq!(events.translate(of_a_subagent), None);
            }
        }

        #[test]
        fn anything_else_says_nothing() {
            for other in [
                json!("text"),
                json!({}),
                json!({"hookEventName": "PostToolUse"}),
                json!({"hookEventName": "New"}),
            ] {
                assert_eq!(SeatEvents::default().translate(other), None);
            }
        }

        mod asked_for_permission {
            use super::*;

            const CAUSE: &str = "Antigravity asked for permission, and nobody answers in a seat.";

            fn pending_at(started: Option<u64>) -> Value {
                let status = json!({
                    "agent_state": "tool_use",
                    "session_id": "c1",
                    "tool_confirmation_pending": true,
                });
                at(status, started)
            }

            fn failed() -> Option<(Hook, Value)> {
                let line = json!({
                    "hook_event_name": "StopFailure",
                    "session_id": "c1",
                    "error": CAUSE,
                    "background_tasks": [],
                });
                Some((Hook::StopFailure, line))
            }

            fn in_a_turn(started: Option<u64>) -> SeatEvents {
                let mut events = SeatEvents::default();
                events.translate(model_call_at(started)).unwrap();
                events
            }

            #[test]
            fn a_question_that_starts_after_the_turns_model_call_fails_the_turn() {
                let mut events = in_a_turn(Some(7));
                assert_eq!(events.translate(pending_at(Some(8))), failed());
            }

            #[test]
            fn a_question_fails_the_turn_whatever_else_the_status_says() {
                for state in [json!("idle"), json!("working"), Value::Null] {
                    let mut asked = pending_at(Some(8));
                    asked["agent_state"] = state.clone();
                    assert_eq!(in_a_turn(Some(7)).translate(asked), failed(), "{state}");
                }
            }

            #[test]
            fn a_question_with_no_turn_running_fails_nothing() {
                let mut events = SeatEvents::default();
                assert_eq!(events.translate(pending_at(Some(8))), None);

                events.translate(model_call_at(Some(9))).unwrap();
                events.translate(payload("Stop")).unwrap();
                assert_eq!(events.translate(pending_at(Some(10))), None);
            }

            #[test]
            fn a_question_from_before_the_turns_latest_model_call_fails_nothing() {
                let mut events = in_a_turn(Some(3));
                assert_eq!(events.translate(model_call_at(Some(9))), None);
                for late in [Some(2), Some(8), Some(9), None] {
                    assert_eq!(events.translate(pending_at(late)), None, "{late:?}");
                }
                assert_eq!(events.translate(pending_at(Some(10))), failed());
            }

            #[test]
            fn a_question_in_a_turn_whose_start_is_unknown_fails_nothing() {
                assert_eq!(in_a_turn(None).translate(pending_at(Some(8))), None);
            }

            #[test]
            fn a_status_that_asks_nothing_ends_nothing() {
                let mut events = in_a_turn(Some(7));
                for asks in [json!(false), Value::Null, json!("true"), json!(1)] {
                    let mut status = pending_at(Some(8));
                    status["tool_confirmation_pending"] = asks.clone();
                    assert_eq!(events.translate(status), None, "{asks}");
                }
                let none = at(json!({"agent_state": "tool_use"}), Some(8));
                assert_eq!(events.translate(none), None);
                assert_eq!(events.translate(pending_at(Some(8))), failed());
            }

            #[test]
            fn a_stop_after_an_idle_that_asked_nothing_is_still_read() {
                let folder = Folder::new();
                let mut events = in_a_turn(Some(7));
                let (hook, _) = events.translate(idle_at(Some(8))).unwrap();
                assert_eq!(hook, Hook::Interrupt);
                let (hook, _) = events.translate(stop(&folder, "an answer")).unwrap();
                assert_eq!(hook, Hook::Stop);
            }

            #[test]
            fn one_turn_fails_once_and_the_next_is_read_as_usual() {
                let folder = Folder::new();
                let mut events = in_a_turn(Some(7));
                assert_eq!(events.translate(pending_at(Some(8))), failed());
                let late = stop(&folder, "half an answer");
                let mut in_error = late.clone();
                in_error["terminationReason"] = json!("ERROR");
                for more in [
                    pending_at(Some(8)),
                    pending_at(Some(9)),
                    idle_at(Some(10)),
                    late.clone(),
                    in_error,
                    late.clone(),
                    pending_at(Some(11)),
                ] {
                    assert_eq!(events.translate(more.clone()), None, "{more}");
                }

                let (hook, _) = events.translate(model_call_at(Some(12))).unwrap();
                assert_eq!(hook, Hook::UserPromptSubmit);
                let (hook, given) = events.translate(late).unwrap();
                assert_eq!(hook, Hook::Stop);
                assert_eq!(given["last_assistant_message"], "half an answer");

                events.translate(model_call_at(Some(13))).unwrap();
                assert_eq!(events.translate(pending_at(Some(14))), failed());
            }
        }
    }

    mod reporter {
        use super::*;

        struct Post {
            request: String,
            connections: usize,
        }

        fn posted(folder: &Folder, source: Source, input: &Value) -> (String, Post) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let curl = folder.at("session.curl");
            std::fs::write(&curl, format!("url = \"http://127.0.0.1:{port}/hook\"\n")).unwrap();
            let journal = folder.at(JOURNAL);
            let server = std::thread::spawn(move || {
                let mut request = String::new();
                let mut connections = 0;
                loop {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut held = Vec::new();
                    while !held.ends_with(b"\r\n\r\n{}") && !held.ends_with(b"over") {
                        let mut some = [0; 1024];
                        let read = stream.read(&mut some).unwrap();
                        assert!(read > 0, "the body was cut: {held:?}");
                        held.extend_from_slice(&some[..read]);
                    }
                    if held.ends_with(b"over") {
                        return Post {
                            request,
                            connections,
                        };
                    }
                    let free = File::open(&journal).unwrap();
                    Flock::lock(free, FlockArg::LockExclusiveNonblock)
                        .expect("the lock is let go before the post");
                    connections += 1;
                    request.push_str(&String::from_utf8(held).unwrap());
                    let answer = b"HTTP/1.1 503 Busy\r\ncontent-length: 4\r\n\r\nsaid";
                    stream.write_all(answer).unwrap();
                }
            });
            let mut output = Vec::new();
            Reporter {
                session_dir: folder.path(),
                curl: &curl,
                source,
                started: Some(7),
            }
            .run(input.to_string().as_bytes(), &mut output);
            std::net::TcpStream::connect(("127.0.0.1", port))
                .unwrap()
                .write_all(b"over")
                .unwrap();
            (String::from_utf8(output).unwrap(), server.join().unwrap())
        }

        #[test]
        fn a_recorded_payload_leaves_nothing_private_in_the_journal_the_post_or_the_output() {
            for payload in recorded() {
                let folder = Folder::new();
                let source = match payload.get("hookEventName") {
                    Some(_) => Source::Hook,
                    None => Source::Status,
                };

                let (output, post) = posted(&folder, source, &with_private_fields(payload));

                assert_eq!(post.connections, 1);
                assert!(post.request.starts_with("POST /hook "), "{}", post.request);
                let journal = folder.journal();
                assert_eq!(journal.lines().count(), 1);
                for private in PRIVATE {
                    assert!(!journal.contains(private), "{private}: {journal}");
                    assert!(!post.request.contains(private), "{private}");
                    assert!(!output.contains(private), "{private}");
                }
                let printed = match source {
                    Source::Hook => "{}",
                    Source::Status => "",
                };
                assert_eq!(output, printed);
            }
        }

        #[test]
        fn a_line_has_only_the_names_foundry_uses() {
            let folder = Folder::new();
            let conversation = "f464b593-34ec-44bd-9327-6dfe453f92b3";
            let asked = "Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.";
            for event in ["SessionStart", "PreInvocation", "PreToolUse", "Stop"] {
                folder.hook(&with_private_fields(payload(event)));
            }
            let status = recorded().pop().unwrap();
            folder.report_from(Source::Status, Some(8), status.to_string().as_bytes());

            assert_eq!(
                folder.lines(),
                [
                    json!({"hook_event_name": "SessionStart", "session_id": conversation, "started": 7}),
                    json!({"hook_event_name": "PreInvocation", "session_id": conversation, "prompt": asked, "started": 7}),
                    json!({
                        "hook_event_name": "PreToolUse",
                        "session_id": conversation,
                        "tool_name": "run_command",
                        "tool_use_id": "call_3981299675910926250",
                        "tool_input": {"CommandLine": "touch l.txt", "WaitMsBeforeAsync": 5000, "toolSummary": "Create l.txt file"},
                        "started": 7
                    }),
                    json!({"hook_event_name": "Stop", "session_id": conversation, "termination_reason": "NO_TOOL_CALL", "started": 7}),
                    json!({"agent_state": "tool_use", "tool_confirmation_pending": true, "started": 8}),
                ]
            );
        }

        #[test]
        fn the_text_of_an_error_or_a_result_is_dropped() {
            let folder = Folder::new();
            let mut stop = payload("Stop");
            stop["error"] = json!("dial 10.0.0.9: refused");
            folder.hook(&stop);
            folder.hook(&payload("PostToolUse"));
            let journal = folder.journal();
            assert!(!journal.contains("10.0.0.9"), "{journal}");
            assert!(!journal.contains("exited with code"), "{journal}");
        }

        #[test]
        fn a_text_over_4_kb_is_cut_wherever_it_is() {
            let folder = Folder::new();
            let long = "é".repeat(5_000);
            let mut prompt = payload("PreInvocation");
            prompt["lastUserInput"] = json!(long);
            let mut tool = payload("PreToolUse");
            tool["toolCall"]["args"] =
                json!({"files": [{"text": long, "n": 1}], long.clone(): true, "short": "kept"});
            tool["toolCall"]["name"] = json!(long);
            folder.hook(&prompt);
            folder.hook(&tool);

            let cut = "é".repeat(2_048);
            let lines = folder.lines();
            assert_eq!(lines[0]["prompt"], json!(cut));
            assert_eq!(lines[1]["tool_name"], json!(cut));
            assert_eq!(
                lines[1]["tool_input"],
                json!({"files": [{"text": cut, "n": 1}], cut.clone(): true, "short": "kept"})
            );
        }

        #[test]
        fn arguments_too_big_for_a_line_are_left_out_of_it() {
            let folder = Folder::new();
            let mut tool = payload("PreToolUse");
            let many: Vec<String> = vec!["x".repeat(4_000); 400];
            tool["toolCall"]["args"] = json!({ "many": many });
            folder.hook(&tool);
            let line = &folder.lines()[0];
            assert_eq!(line["tool_use_id"], "call_3981299675910926250");
            assert_eq!(line.get("tool_input"), None);
        }

        #[test]
        fn a_field_of_another_type_is_left_out() {
            let folder = Folder::new();
            folder.hook(&json!({
                "hookEventName": "PreInvocation",
                "conversationId": {"email": "person@example.com"},
                "lastUserInput": ["person@example.com"],
            }));
            let status = json!({"agent_state": {"email": "person@example.com"}, "tool_confirmation_pending": "person@example.com"});
            folder.report_from(Source::Status, Some(7), status.to_string().as_bytes());
            assert_eq!(
                folder.lines(),
                [
                    json!({"hook_event_name": "PreInvocation", "started": 7}),
                    json!({"started": 7}),
                ]
            );
        }

        #[test]
        fn the_journal_is_for_its_owner_alone() {
            let folder = Folder::new();
            folder.hook(&payload("SessionStart"));
            let mode = std::fs::metadata(folder.at(JOURNAL)).unwrap().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        #[test]
        fn a_line_is_added_after_the_ones_before_and_after_one_that_was_cut() {
            let folder = Folder::new();
            folder.append("{\"agent_state\":\"idle\"}\n{\"agent_st");
            folder.hook(&payload("SessionStart"));
            folder.hook(&payload("Stop"));
            let journal = folder.journal();
            let lines: Vec<&str> = journal.lines().collect();
            assert_eq!(lines.len(), 4, "{journal}");
            assert_eq!(lines[1], "{\"agent_st");
            assert!(lines[2].contains("SessionStart") && lines[3].contains("Stop"));
            assert!(journal.ends_with("}\n"));
        }

        #[test]
        fn reporters_at_once_each_add_a_whole_line() {
            let folder = Folder::new();
            std::thread::scope(|scope| {
                for _ in 0..16 {
                    scope.spawn(|| folder.hook(&payload("PreToolUse")));
                }
            });
            assert_eq!(folder.lines().len(), 16);
        }

        #[test]
        fn it_waits_for_the_lock_and_gives_up_when_the_lock_is_never_let_go() {
            let folder = Folder::new();
            folder.append("");
            let held = File::open(folder.at(JOURNAL)).unwrap();
            let held = Flock::lock(held, FlockArg::LockShared).unwrap();
            std::thread::scope(|scope| {
                let waiting = scope.spawn(|| folder.hook(&payload("Stop")));
                std::thread::sleep(Duration::from_millis(300));
                assert_eq!(folder.journal(), "");
                drop(held);
                assert_eq!(waiting.join().unwrap(), "{}");
            });
            assert_eq!(folder.lines().len(), 1);

            let held = File::open(folder.at(JOURNAL)).unwrap();
            let _held = Flock::lock(held, FlockArg::LockExclusive).unwrap();
            let asked = Instant::now();
            assert_eq!(folder.hook(&payload("Stop")), "{}");
            assert!(asked.elapsed() < Duration::from_secs(10));
            assert_eq!(folder.lines().len(), 1);
        }

        #[test]
        fn a_daemon_that_never_answers_holds_it_for_2_seconds() {
            let folder = Folder::new();
            let deaf = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = deaf.local_addr().unwrap().port();
            let curl = folder.at("session.curl");
            std::fs::write(&curl, format!("url = \"http://127.0.0.1:{port}/\"\n")).unwrap();
            let mut output = Vec::new();
            let asked = Instant::now();
            Reporter {
                session_dir: folder.path(),
                curl: &curl,
                source: Source::Hook,
                started: Some(7),
            }
            .run(payload("Stop").to_string().as_bytes(), &mut output);
            let took = asked.elapsed();
            assert!(took >= Duration::from_secs(1), "it never posted: {took:?}");
            assert!(took < Duration::from_secs(5), "{took:?}");
            assert_eq!(output, b"{}");
            assert_eq!(folder.lines().len(), 1);
        }

        #[test]
        fn input_it_cannot_read_and_a_missing_folder_leave_nothing() {
            struct Broken;
            impl Read for Broken {
                fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                    Err(io::Error::other("gone"))
                }
            }
            let folder = Folder::new();
            for input in ["", "{", "[]", "3", "{}", r#"{"hookEventName":4}"#] {
                let printed = folder.report_from(Source::Hook, Some(7), input.as_bytes());
                assert_eq!(printed, "{}", "{input}");
            }
            for input in ["", "{", "[]", "3"] {
                let printed = folder.report_from(Source::Status, Some(7), input.as_bytes());
                assert_eq!(printed, "", "{input}");
            }
            let gone = folder.at("gone");
            let mut reporter = Reporter {
                session_dir: folder.path(),
                curl: &folder.at("no.curl"),
                source: Source::Hook,
                started: Some(7),
            };
            let mut output = Vec::new();
            reporter.run(Broken, &mut output);
            assert_eq!(output, b"{}");
            assert!(!folder.at(JOURNAL).exists());

            reporter.session_dir = &gone;
            output.clear();
            reporter.run(payload("Stop").to_string().as_bytes(), &mut output);
            assert_eq!(output, b"{}");
            assert!(!gone.exists());
        }

        #[test]
        fn without_a_start_time_it_writes_a_hook_and_no_status() {
            let folder = Folder::new();
            let status = json!({"agent_state": "idle", "tool_confirmation_pending": false});
            folder.report_from(Source::Status, None, status.to_string().as_bytes());
            assert!(!folder.at(JOURNAL).exists());
            let stop = payload("Stop").to_string();
            folder.report_from(Source::Hook, None, stop.as_bytes());
            assert_eq!(folder.lines()[0].get("started"), None);
            assert_eq!(folder.lines()[0]["hook_event_name"], "Stop");
        }

        #[test]
        fn a_process_reads_the_same_start_time_each_time() {
            let first = start_time(std::process::id()).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(start_time(std::process::id()), Some(first));
            assert!(first > 0);
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_start_time_is_the_field_after_a_name_with_spaces_and_brackets() {
            let stat =
                "42 (a) b (c)) S 1 42 42 0 -1 4194304 100 0 0 0 1 2 0 0 20 0 1 0 8675309 1 2";
            assert_eq!(start_in_stat(stat), Some(8_675_309));
            assert_eq!(start_in_stat("42 (a) S 1"), None);
        }

        #[test]
        fn session_start_prints_the_lessons_only_in_their_form() {
            let lessons = r#"{"injectSteps":[{"systemMessage":{"systemMessage":"Do \"this\"."}}]}"#;
            let folder = Folder::new();
            assert_eq!(folder.hook(&payload("SessionStart")), "{}");
            std::fs::write(folder.at(LESSONS), lessons).unwrap();
            assert_eq!(folder.hook(&payload("SessionStart")), lessons);
            assert_eq!(folder.hook(&payload("PreInvocation")), "{}");
            let status = json!({"agent_state": "idle", "hookEventName": "SessionStart"});
            let printed =
                folder.report_from(Source::Status, Some(7), status.to_string().as_bytes());
            assert_eq!(printed, "");

            for other in [
                "",
                "secret",
                r#""secret""#,
                r#"{"token":"secret"}"#,
                r#"{"injectSteps":[]}"#,
                r#"{"injectSteps":[{"systemMessage":"secret"}]}"#,
                r#"{"injectSteps":[{"systemMessage":{"systemMessage":4}}]}"#,
                r#"{"injectSteps":[{"systemMessage":{"systemMessage":"a"}}],"token":"secret"}"#,
                r#"{"injectSteps":[{"systemMessage":{"systemMessage":"a","token":"secret"}}]}"#,
                r#"{"injectSteps":[{"systemMessage":{"systemMessage":"a"},"token":"secret"}]}"#,
                r#"{"injectSteps":[{"systemMessage":{"systemMessage":"a"}},{"token":"secret"}]}"#,
            ] {
                std::fs::write(folder.at(LESSONS), other).unwrap();
                assert_eq!(folder.hook(&payload("SessionStart")), "{}", "{other}");
            }
        }
    }

    mod opening {
        use super::*;
        use crate::plain_file::open_plain_after;

        const FILES: [(&str, Access); 4] = [
            (JOURNAL, Access::Append),
            (JOURNAL, Access::Read),
            (LESSONS, Access::Read),
            (TRANSCRIPT, Access::Read),
        ];
        const TRAPS: [&str; 4] = ["symbolic link", "hard link", "pipe", "folder"];

        fn trap(kind: &str, at: &Path, held: &str, mode: u32) {
            let elsewhere = at.with_file_name("sign-in");
            std::fs::write(&elsewhere, held).unwrap();
            match kind {
                "symbolic link" => symlink(&elsewhere, at).unwrap(),
                "hard link" => std::fs::hard_link(&elsewhere, at).unwrap(),
                "pipe" => nix::unistd::mkfifo(at, Mode::S_IRWXU).unwrap(),
                "folder" => std::fs::create_dir(at).unwrap(),
                other => panic!("{other}"),
            }
            std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode)).unwrap();
        }

        #[test]
        fn a_trap_at_any_of_the_files_is_refused_before_it_is_opened() {
            for (name, access) in FILES {
                for kind in TRAPS {
                    let folder = Folder::new();
                    let path = folder.at(name);
                    trap(kind, &path, "secret", 0);
                    let error = within(move || {
                        open_plain_after(&path, access, || panic!("it went on to open it"))
                            .unwrap_err()
                    });
                    assert_eq!(
                        error.kind(),
                        io::ErrorKind::InvalidInput,
                        "{kind} at {name}: {error}"
                    );
                }
            }
        }

        #[test]
        fn a_file_swapped_between_the_look_and_the_open_is_refused() {
            for (name, access) in FILES {
                for kind in [
                    "another file",
                    "symbolic link",
                    "hard link",
                    "pipe",
                    "folder",
                ] {
                    let folder = Folder::new();
                    let path = folder.at(name);
                    std::fs::write(&path, "looked at").unwrap();
                    let refused = within(move || {
                        open_plain_after(&path, access, || {
                            std::fs::rename(&path, path.with_file_name("old")).unwrap();
                            if kind == "another file" {
                                std::fs::write(&path, "secret").unwrap();
                            } else {
                                trap(kind, &path, "secret", 0o700);
                            }
                        })
                        .is_err()
                    });
                    assert!(refused, "{kind} at {name}");
                }
            }
        }

        #[test]
        fn a_file_linked_between_the_look_and_the_open_is_refused() {
            for (name, access) in FILES {
                let folder = Folder::new();
                let path = folder.at(name);
                std::fs::write(&path, "looked at").unwrap();
                let opened = open_plain_after(&path, access, || {
                    std::fs::hard_link(&path, folder.at("other")).unwrap();
                });
                assert!(opened.is_err(), "{name}");
            }
        }

        #[test]
        fn a_plain_file_is_opened_and_only_the_journal_is_made() {
            for (name, access) in FILES {
                let folder = Folder::new();
                let path = folder.at(name);
                let missing = open_plain_after(&path, access, || ());
                match access {
                    Access::Append => assert_eq!(missing.unwrap().metadata().unwrap().len(), 0),
                    Access::Read => {
                        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
                        assert!(!path.exists());
                    }
                }
                std::fs::write(&path, "held").unwrap();
                let mut held = String::new();
                open_plain_after(&path, access, || ())
                    .unwrap()
                    .read_to_string(&mut held)
                    .unwrap();
                assert_eq!(held, "held", "{name}");
            }
        }

        #[test]
        fn a_file_put_in_place_of_a_missing_journal_is_looked_at() {
            for kind in TRAPS {
                let folder = Folder::new();
                let path = folder.at(JOURNAL);
                let refused = within(move || {
                    open_plain_after(&path, Access::Append, || {
                        trap(kind, &path, "secret", 0o700);
                    })
                    .is_err()
                });
                assert!(refused, "{kind}");
            }
        }

        #[test]
        fn the_reporter_writes_to_no_trap_at_the_journal() {
            for kind in TRAPS {
                let folder = Folder::new();
                trap(kind, &folder.at(JOURNAL), "secret", 0o700);
                let (printed, folder) = within(move || (folder.hook(&payload("Stop")), folder));
                assert_eq!(printed, "{}", "{kind}");
                let held = std::fs::read_to_string(folder.at("sign-in")).unwrap();
                assert_eq!(held, "secret", "{kind}");
            }
        }

        #[test]
        fn the_reporter_prints_no_trap_at_the_lessons() {
            let lessons = r#"{"injectSteps":[{"systemMessage":{"systemMessage":"a"}}]}"#;
            for kind in TRAPS {
                let folder = Folder::new();
                trap(kind, &folder.at(LESSONS), lessons, 0o700);
                let printed = within(move || folder.hook(&payload("SessionStart")));
                assert_eq!(printed, "{}", "{kind}");
            }
        }

        #[test]
        fn the_reporter_reads_no_trap_at_the_transcript() {
            for kind in TRAPS {
                let folder = Folder::new();
                let path = folder.at(TRANSCRIPT);
                trap(kind, &path, &last_message::said("secret"), 0o700);
                assert_eq!(
                    within(move || super::super::last_message(&path)),
                    None,
                    "{kind}"
                );
            }
        }

        #[test]
        fn the_reader_reads_no_trap_at_the_journal() {
            for kind in TRAPS {
                let folder = Folder::new();
                let line = format!("{}\n", json!({"agent_state": "idle", "started": 1}));
                trap(kind, &folder.at(JOURNAL), &line, 0o700);
                let read = within(move || Reader::new(folder.path()).read());
                let error = read.unwrap_err().to_string();
                assert!(!error.contains("idle"), "{kind}: {error}");
            }
        }
    }

    mod last_message {
        use super::*;

        pub(super) fn said(content: &str) -> String {
            let line = json!({
                "type": "PLANNER_RESPONSE",
                "source": "MODEL",
                "status": "DONE",
                "content": content,
            });
            format!("{line}\n")
        }

        fn message_in(transcript: &str) -> Option<String> {
            let folder = Folder::new();
            let path = folder.at(TRANSCRIPT);
            std::fs::write(&path, transcript).unwrap();
            super::super::last_message(&path)
        }

        #[test]
        fn is_on_the_last_line_of_the_transcript() {
            let transcript = format!("{}{}", said("first"), said("PROBE-DONE"));
            assert_eq!(message_in(&transcript).as_deref(), Some("PROBE-DONE"));
            assert_eq!(
                message_in(transcript.trim_end()).as_deref(),
                Some("PROBE-DONE")
            );
        }

        #[test]
        fn is_found_after_more_than_256_kb() {
            let transcript = format!("{}{}", said(&"x".repeat(600_000)), said("PROBE-DONE"));
            assert_eq!(message_in(&transcript).as_deref(), Some("PROBE-DONE"));
        }

        #[test]
        fn is_never_taken_from_a_line_over_256_kb() {
            let last = said(&"x".repeat(300_000));
            assert_eq!(message_in(&last), None);
            assert_eq!(message_in(&format!("{}{last}", said("first"))), None);
            let spaces = " ".repeat(300_000);
            assert_eq!(message_in(&format!("no{spaces}{}", said("cut"))), None);
        }

        #[test]
        fn is_none_for_anything_else_on_the_last_line() {
            let of = |kind: &str, source: &str, status: &str| {
                let line =
                    json!({"type": kind, "source": source, "status": status, "content": "no"});
                format!("{}{line}\n", said("first"))
            };
            for transcript in [
                String::new(),
                "\n".to_owned(),
                of("NEW_KIND", "MODEL", "DONE"),
                of("PLANNER_RESPONSE", "USER", "DONE"),
                of("PLANNER_RESPONSE", "MODEL", "RUNNING"),
                format!("{}not json\n", said("first")),
                format!("{}[]\n", said("first")),
                format!("{}{}", said("first"), said("")),
                said("cut").replace(":\"cut\"", ":[\"cut\"]"),
                said("cut").replace("\"content\"", "\"text\""),
            ] {
                assert_eq!(message_in(&transcript), None, "{transcript}");
            }
        }

        #[test]
        fn is_none_for_a_missing_file_or_another_name() {
            let folder = Folder::new();
            assert_eq!(super::super::last_message(&folder.at(TRANSCRIPT)), None);
            let other = folder.at("transcript.jsonl");
            std::fs::write(&other, said("no")).unwrap();
            assert_eq!(super::super::last_message(&other), None);
        }

        #[test]
        fn is_none_for_a_path_that_is_not_whole() {
            let folder = Folder::new();
            let path = folder.at(TRANSCRIPT);
            std::fs::write(&path, said("no")).unwrap();
            let up = "../".repeat(std::env::current_dir().unwrap().components().count());
            let relative = Path::new(&up).join(path.strip_prefix("/").unwrap());
            assert!(relative.is_file());
            assert_eq!(super::super::last_message(&relative), None);
            let home = Path::new("~").join(TRANSCRIPT);
            assert_eq!(super::super::last_message(&home), None);
        }

        #[test]
        fn goes_in_the_journal_on_stop_only_and_is_cut() {
            let folder = Folder::new();
            let path = folder.at(TRANSCRIPT);
            std::fs::write(&path, said(&"y".repeat(9_000))).unwrap();
            for event in ["PreInvocation", "PostToolUse", "PostInvocation", "Stop"] {
                let mut payload = payload(event);
                payload["transcriptPath"] = json!(path);
                folder.hook(&payload);
            }
            let lines = folder.lines();
            for line in &lines[..3] {
                assert_eq!(line.get("last_assistant_message"), None);
            }
            assert_eq!(
                lines[3]["last_assistant_message"],
                json!("y".repeat(TEXT_AT_MOST))
            );
            assert!(!folder.journal().contains(TRANSCRIPT));
        }
    }

    fn status(state: &str, started: u64) -> Value {
        json!({"agent_state": state, "tool_confirmation_pending": false, "started": started})
    }

    fn asking(started: u64) -> Value {
        json!({"agent_state": "tool_use", "tool_confirmation_pending": true, "started": started})
    }

    fn hook(name: &str, started: u64) -> Value {
        json!({"hook_event_name": name, "session_id": "c", "started": started})
    }

    fn prompt(text: &str, started: u64) -> Value {
        json!({"hook_event_name": "PreInvocation", "session_id": "c", "prompt": text, "started": started})
    }

    fn tool(event: &str, name: &str, id: &str, started: u64) -> Value {
        json!({"hook_event_name": event, "tool_name": name, "tool_use_id": id, "started": started})
    }

    fn ask(id: &str, started: u64) -> Value {
        tool("PreToolUse", "ask_question", id, started)
    }

    fn answered(id: &str, started: u64) -> Value {
        tool("PostToolUse", "ask_question", id, started)
    }

    fn play(lines: &[Value]) -> (Facts, Vec<Value>) {
        let whole = follow(Facts::default(), lines);
        for cut in 0..=lines.len() {
            let (facts, mut events) = follow(Facts::default(), &lines[..cut]);
            let (facts, later) = follow(facts, &lines[cut..]);
            events.extend(later);
            assert_eq!((facts, events), whole, "read in two at {cut}");
        }
        whole
    }

    fn state_of(lines: &[Value]) -> SessionState {
        play(lines).0.state()
    }

    fn prompts_in(lines: &[Value]) -> usize {
        play(lines)
            .1
            .iter()
            .filter(|event| event["hook_event_name"] == "UserPromptSubmit")
            .count()
    }

    mod table {
        use super::*;

        fn from(activity: Option<Activity>) -> Facts {
            Facts {
                activity,
                ..Facts::default()
            }
        }

        const EACH: [Option<Activity>; 4] = [
            None,
            Some(Activity::Asking),
            Some(Activity::Working),
            Some(Activity::Idle),
        ];

        fn with_question(activity: Option<Activity>) -> Facts {
            Facts {
                questions: BTreeSet::from(["q".to_owned()]),
                ..from(activity)
            }
        }

        fn after(facts: Facts, line: Value) -> (Option<Activity>, usize) {
            let (facts, _) = follow(facts, &[line]);
            (facts.activity, facts.questions.len())
        }

        #[test]
        fn the_state_follows_from_the_activity_and_the_questions() {
            for (activity, alone, asked) in [
                (None, SessionState::Starting, SessionState::WaitingForYou),
                (
                    Some(Activity::Asking),
                    SessionState::WaitingForYou,
                    SessionState::WaitingForYou,
                ),
                (
                    Some(Activity::Working),
                    SessionState::Working,
                    SessionState::WaitingForYou,
                ),
                (
                    Some(Activity::Idle),
                    SessionState::Idle,
                    SessionState::WaitingForYou,
                ),
            ] {
                assert_eq!(from(activity).state(), alone);
                assert_eq!(with_question(activity).state(), asked);
            }
        }

        #[test]
        fn a_status_with_an_approval_pending_is_asking() {
            for before in EACH {
                for state in ["tool_use", "working", "idle", "new"] {
                    let mut line = asking(1);
                    line["agent_state"] = json!(state);
                    assert_eq!(
                        after(with_question(before), line),
                        (Some(Activity::Asking), 1)
                    );
                }
            }
        }

        #[test]
        fn a_status_working_is_working_and_keeps_the_questions() {
            for before in EACH {
                assert_eq!(
                    after(with_question(before), status("working", 1)),
                    (Some(Activity::Working), 1)
                );
            }
        }

        #[test]
        fn a_status_idle_is_idle_and_closes_the_questions() {
            for before in EACH {
                assert_eq!(
                    after(with_question(before), status("idle", 1)),
                    (Some(Activity::Idle), 0)
                );
            }
        }

        #[test]
        fn any_other_status_changes_nothing() {
            for before in EACH {
                for state in ["authenticating", "initializing", "tool_use", "error", "new"] {
                    let facts = with_question(before);
                    assert_eq!(
                        follow(facts.clone(), &[status(state, 1)]),
                        (facts, Vec::new()),
                        "{state}"
                    );
                }
            }
        }

        #[test]
        fn a_status_reviewing_is_asking_and_keeps_the_questions() {
            for before in EACH {
                assert_eq!(
                    after(with_question(before), status("reviewing", 1)),
                    (Some(Activity::Asking), 1)
                );
            }
        }

        #[test]
        fn a_plan_shown_after_the_turn_ended_waits_until_the_next_turn() {
            let ended = [prompt("plan it", 1), hook("Stop", 2)];
            assert_eq!(state_of(&ended), SessionState::Idle);

            let shown = [&ended[..], &[status("reviewing", 3)]].concat();
            assert_eq!(state_of(&shown), SessionState::WaitingForYou);

            let answered = [&shown[..], &[prompt("go on", 4)]].concat();
            assert_eq!(state_of(&answered), SessionState::Working);
        }

        #[test]
        fn a_reviewing_that_began_before_the_stop_does_not_wait() {
            let late = [prompt("a", 1), hook("Stop", 3), status("reviewing", 2)];
            assert_eq!(state_of(&late), SessionState::Idle);
        }

        #[test]
        fn a_working_that_began_before_a_reviewing_does_not_end_the_wait() {
            let late = [prompt("a", 1), status("reviewing", 3), status("working", 2)];
            assert_eq!(state_of(&late), SessionState::WaitingForYou);
        }

        #[test]
        fn session_start_is_idle_only_when_there_is_no_activity() {
            assert_eq!(
                after(from(None), hook("SessionStart", 1)),
                (Some(Activity::Idle), 0)
            );
            for before in &EACH[1..] {
                assert_eq!(
                    after(with_question(*before), hook("SessionStart", 1)),
                    (*before, 1)
                );
            }
        }

        #[test]
        fn pre_invocation_is_working() {
            for before in EACH {
                assert_eq!(
                    after(with_question(before), prompt("a", 1)),
                    (Some(Activity::Working), 1)
                );
            }
        }

        #[test]
        fn a_question_opens_and_closes_by_its_id() {
            for before in EACH {
                assert_eq!(after(from(before), ask("q", 1)), (before, 1));
                assert_eq!(after(with_question(before), answered("q", 1)), (before, 0));
                assert_eq!(
                    after(with_question(before), answered("other", 1)),
                    (before, 1)
                );
            }
        }

        #[test]
        fn any_other_tool_changes_nothing_and_goes_to_the_brief() {
            for before in EACH {
                for event in ["PreToolUse", "PostToolUse"] {
                    let line = tool(event, "run_command", "q", 1);
                    let facts = with_question(before);
                    assert_eq!(
                        follow(facts.clone(), std::slice::from_ref(&line)),
                        (facts, vec![line])
                    );
                }
            }
        }

        #[test]
        fn stop_is_idle_with_the_last_message_whatever_its_reason() {
            for before in EACH {
                for reason in ["NO_TOOL_CALL", "ERROR", "NEW_REASON"] {
                    let mut line = hook("Stop", 1);
                    line["termination_reason"] = json!(reason);
                    line["last_assistant_message"] = json!("PROBE-DONE");
                    let (facts, events) =
                        follow(with_question(before), std::slice::from_ref(&line));
                    assert_eq!(facts.activity, Some(Activity::Idle));
                    assert!(facts.questions.is_empty());
                    assert_eq!(events, [line]);
                }
            }
        }

        #[test]
        fn a_line_of_neither_kind_changes_nothing_and_is_no_event() {
            for line in [
                json!({}),
                json!(3),
                hook("PostInvocation", 1),
                hook("New", 1),
                hook("UserPromptSubmit", 1),
                json!({"tool_confirmation_pending": "yes", "started": 1}),
                json!({"hook_event_name": 3, "agent_state": 4, "started": 1}),
            ] {
                let facts = with_question(Some(Activity::Working));
                assert_eq!(
                    follow(facts.clone(), std::slice::from_ref(&line)),
                    (facts, Vec::new()),
                    "{line}"
                );
            }
        }
    }

    mod sequences {
        use super::*;

        #[test]
        fn an_approval_stays_while_another_tool_ends() {
            let lines = [
                prompt("a", 1),
                tool("PreToolUse", "run_command", "1", 2),
                tool("PreToolUse", "view_file", "2", 2),
                asking(3),
                tool("PostToolUse", "view_file", "2", 4),
                status("tool_use", 5),
            ];
            assert_eq!(state_of(&lines[..5]), SessionState::WaitingForYou);
            assert_eq!(state_of(&lines), SessionState::WaitingForYou);
            let mut granted = lines[..4].to_vec();
            granted.push(status("working", 6));
            assert_eq!(state_of(&granted), SessionState::Working);
        }

        #[test]
        fn a_question_stays_while_another_tool_ends() {
            let lines = [
                prompt("a", 1),
                ask("q", 2),
                tool("PreToolUse", "view_file", "2", 2),
                tool("PostToolUse", "view_file", "2", 3),
                status("working", 4),
                answered("q", 5),
            ];
            assert_eq!(state_of(&lines[..5]), SessionState::WaitingForYou);
            assert_eq!(state_of(&lines), SessionState::Working);
        }

        #[test]
        fn two_questions_both_need_an_answer() {
            let lines = [
                prompt("a", 1),
                ask("q", 2),
                ask("r", 2),
                answered("r", 3),
                answered("q", 4),
            ];
            assert_eq!(state_of(&lines[..3]), SessionState::WaitingForYou);
            assert_eq!(state_of(&lines[..4]), SessionState::WaitingForYou);
            assert_eq!(state_of(&lines), SessionState::Working);
        }

        #[test]
        fn a_cancel_is_idle_and_the_next_prompt_counts() {
            let lines = [
                prompt("a", 1),
                status("working", 2),
                ask("q", 3),
                status("idle", 4),
                prompt("b", 5),
            ];
            assert_eq!(state_of(&lines[..4]), SessionState::Idle);
            assert_eq!(state_of(&lines), SessionState::Working);
            assert_eq!(prompts_in(&lines), 2);
        }

        #[test]
        fn a_cancel_at_an_approval_is_idle() {
            let lines = [prompt("a", 1), asking(2), status("idle", 3)];
            assert_eq!(state_of(&lines), SessionState::Idle);
        }

        #[test]
        fn the_opening_order_gives_one_prompt() {
            let lines = [
                status("working", 1),
                hook("SessionStart", 2),
                prompt("a", 3),
                prompt("a", 4),
                prompt("a", 5),
            ];
            assert_eq!(state_of(&lines[..2]), SessionState::Working);
            assert_eq!(state_of(&lines), SessionState::Working);
            let (_, events) = play(&lines);
            let mut first = prompt("a", 3);
            first["hook_event_name"] = json!("UserPromptSubmit");
            assert_eq!(events, [hook("SessionStart", 2), first]);
        }

        #[test]
        fn a_prompt_counts_again_after_stop() {
            let lines = [
                prompt("a", 1),
                prompt("a", 2),
                hook("Stop", 3),
                prompt("b", 4),
                prompt("b", 5),
            ];
            let (_, events) = play(&lines);
            let prompts: Vec<&Value> = events
                .iter()
                .filter(|event| event["hook_event_name"] == "UserPromptSubmit")
                .map(|event| &event["prompt"])
                .collect();
            assert_eq!(prompts, ["a", "b"]);
        }

        #[test]
        fn idle_then_a_prompt_then_idle_is_idle() {
            let lines = [status("idle", 1), prompt("a", 2), status("idle", 3)];
            assert_eq!(state_of(&lines[..2]), SessionState::Working);
            assert_eq!(state_of(&lines), SessionState::Idle);
            assert_eq!(prompts_in(&lines), 1);
        }

        #[test]
        fn pending_then_a_prompt_then_pending_is_waiting() {
            let lines = [asking(1), prompt("a", 2), asking(3)];
            assert_eq!(state_of(&lines[..2]), SessionState::Working);
            assert_eq!(state_of(&lines), SessionState::WaitingForYou);
        }

        #[test]
        fn a_working_that_started_before_an_idle_or_a_pending_and_came_late_loses() {
            for (newer, state) in [
                (status("idle", 5), SessionState::Idle),
                (asking(5), SessionState::WaitingForYou),
            ] {
                let lines = [prompt("a", 1), newer, status("working", 4)];
                assert_eq!(state_of(&lines), state);
            }
        }

        #[test]
        fn an_idle_that_came_late_closes_no_question_and_opens_no_prompt() {
            let lines = [
                prompt("a", 1),
                status("working", 5),
                ask("q", 6),
                status("idle", 4),
                prompt("a", 7),
            ];
            assert_eq!(state_of(&lines), SessionState::WaitingForYou);
            assert_eq!(prompts_in(&lines), 1);
        }

        #[test]
        fn a_status_with_the_start_time_of_a_stop_loses() {
            let lines = [prompt("a", 1), hook("Stop", 5), status("working", 5)];
            assert_eq!(state_of(&lines), SessionState::Idle);
            let later = [prompt("a", 1), hook("Stop", 5), status("working", 6)];
            assert_eq!(state_of(&later), SessionState::Working);
        }

        #[test]
        fn a_stop_that_was_slow_lets_no_older_status_in() {
            let lines = [
                prompt("a", 1),
                status("idle", 9),
                hook("Stop", 5),
                status("working", 7),
            ];
            assert_eq!(state_of(&lines), SessionState::Idle);
        }

        #[test]
        fn a_hook_applies_however_old_it_is_or_without_a_start_time() {
            let mut stop = hook("Stop", 1);
            let lines = [status("working", 5), stop.clone()];
            assert_eq!(state_of(&lines), SessionState::Idle);
            stop.as_object_mut().unwrap().remove("started");
            let lines = [status("working", 5), stop, status("working", 4)];
            assert_eq!(state_of(&lines), SessionState::Idle);
        }

        #[test]
        fn a_status_without_a_start_time_changes_nothing() {
            let lines = [
                prompt("a", 1),
                json!({"agent_state": "idle", "tool_confirmation_pending": false}),
            ];
            assert_eq!(state_of(&lines), SessionState::Working);
        }

        #[test]
        fn a_session_start_and_a_tool_do_not_hold_a_status_back() {
            let lines = [
                status("working", 3),
                hook("SessionStart", 8),
                ask("q", 9),
                answered("q", 9),
                status("idle", 5),
            ];
            assert_eq!(state_of(&lines), SessionState::Idle);
            let first = [hook("SessionStart", 8), status("working", 5)];
            assert_eq!(state_of(&first), SessionState::Idle);
        }
    }

    mod reader {
        use super::*;

        fn quiet(state: SessionState) -> Followed {
            Followed {
                state,
                events: Vec::new(),
                new_lines: false,
                stopped: None,
            }
        }

        #[test]
        fn gives_each_line_once_and_the_state_each_time() {
            let folder = Folder::new();
            let mut reader = Reader::new(folder.path());
            assert_eq!(reader.read().unwrap(), quiet(SessionState::Starting));

            folder.write(&[hook("SessionStart", 1), prompt("a", 2)]);
            let first = reader.read().unwrap();
            assert_eq!(first.state, SessionState::Working);
            assert_eq!(first.events.len(), 2);
            assert!(first.new_lines);
            assert_eq!(reader.read().unwrap(), quiet(SessionState::Working));

            folder.write(&[asking(3)]);
            let approval = reader.read().unwrap();
            assert_eq!(approval.state, SessionState::WaitingForYou);
            assert!(approval.events.is_empty() && approval.new_lines);
            assert_eq!(reader.read().unwrap(), quiet(SessionState::WaitingForYou));
        }

        #[test]
        fn leaves_an_incomplete_last_line_for_the_next_read() {
            let folder = Folder::new();
            let mut reader = Reader::new(folder.path());
            let stop = hook("Stop", 2).to_string();
            let (head, tail) = stop.split_at(20);
            folder.write(&[prompt("a", 1)]);
            folder.append(head);
            assert_eq!(reader.read().unwrap().state, SessionState::Working);
            assert_eq!(reader.read().unwrap(), quiet(SessionState::Working));
            folder.append(tail);
            assert_eq!(reader.read().unwrap(), quiet(SessionState::Working));
            folder.append("\n");
            let read = reader.read().unwrap();
            assert_eq!(read.state, SessionState::Idle);
            assert_eq!(read.events, [hook("Stop", 2)]);
        }

        #[test]
        fn never_waits_for_the_lock() {
            let folder = Folder::new();
            folder.write(&[status("idle", 1)]);
            let held = File::open(folder.at(JOURNAL)).unwrap();
            let _held = Flock::lock(held, FlockArg::LockExclusive).unwrap();
            let journal = folder.path().to_owned();
            let read = within(move || Reader::new(&journal).read().unwrap());
            assert_eq!(read.state, SessionState::Idle);
        }

        #[test]
        fn skips_a_line_it_cannot_parse_and_logs_none_of_it() {
            let folder = Folder::new();
            let logged = crate::test_log::Logged::default();
            let _guard = logged.capture();
            folder.write(&[prompt("a", 1)]);
            folder.append("secret\n{\"secret\n\n[\"secret\"]\n");
            let mut bytes = std::fs::read(folder.at(JOURNAL)).unwrap();
            bytes.extend(b"\"\xff secret\"\n");
            std::fs::write(folder.at(JOURNAL), bytes).unwrap();
            folder.write(&[status("idle", 2)]);

            let read = Reader::new(folder.path()).read().unwrap();

            assert_eq!(read.state, SessionState::Idle);
            assert_eq!(read.events.len(), 1);
            assert!(!format!("{read:?}").contains("secret"));
            assert_eq!(logged.text(), "");
        }

        #[test]
        fn only_junk_is_no_new_line() {
            let folder = Folder::new();
            folder.append("junk\n");
            let mut reader = Reader::new(folder.path());
            assert_eq!(reader.read().unwrap(), quiet(SessionState::Starting));
        }

        #[test]
        fn skips_a_line_too_big_to_hold_in_one_go_and_in_two() {
            let big = "x".repeat(usize::try_from(LINE_AT_MOST).unwrap() + 10);
            for cut in [big.len(), usize::try_from(LINE_AT_MOST).unwrap() + 2] {
                let folder = Folder::new();
                let mut reader = Reader::new(folder.path());
                folder.write(&[prompt("a", 1)]);
                folder.append(&big[..cut]);
                assert_eq!(reader.read().unwrap().state, SessionState::Working);
                folder.append(&big[cut..]);
                folder.append("\n");
                folder.write(&[status("idle", 2)]);
                assert_eq!(reader.read().unwrap().state, SessionState::Idle);
            }
        }

        #[test]
        fn a_daemon_that_restarts_reads_what_came_while_it_was_away() {
            for (missed, state) in [
                (asking(3), SessionState::WaitingForYou),
                (status("idle", 3), SessionState::Idle),
                (hook("Stop", 3), SessionState::Idle),
            ] {
                let folder = Folder::new();
                folder.write(&[hook("SessionStart", 1), prompt("a", 2)]);
                let before = Reader::new(folder.path()).read().unwrap();
                assert_eq!(before.state, SessionState::Working);
                folder.write(std::slice::from_ref(&missed));

                let after = Reader::new(folder.path()).read().unwrap();

                assert_eq!(after.state, state);
                assert_eq!(after.events[..2], before.events[..]);
                let again = Reader::new(folder.path()).read().unwrap();
                assert_eq!(again, after);
            }
        }

        #[test]
        fn an_approval_or_an_idle_whose_post_was_lost_is_found_by_the_next_read() {
            for (before, lost, state) in [
                (status("working", 2), asking(3), SessionState::WaitingForYou),
                (asking(2), status("idle", 3), SessionState::Idle),
            ] {
                let folder = Folder::new();
                let mut reader = Reader::new(folder.path());
                folder.write(&[prompt("a", 1), before]);
                reader.read().unwrap();
                folder.write(&[lost]);
                let read = reader.read().unwrap();
                assert_eq!((read.state, read.new_lines), (state, true));
            }
        }

        #[test]
        fn a_journal_read_again_from_its_first_line_gives_no_event_twice() {
            let folder = Folder::new();
            let mut reader = Reader::new(folder.path());
            folder.write(&[prompt("a", 1), hook("Stop", 2), prompt("b", 3), asking(4)]);
            assert_eq!(reader.read().unwrap().events.len(), 3);

            let copy = folder.at("copy");
            std::fs::copy(folder.at(JOURNAL), &copy).unwrap();
            std::fs::rename(&copy, folder.at(JOURNAL)).unwrap();
            let again = reader.read().unwrap();
            assert_eq!(again.state, SessionState::WaitingForYou);
            assert_eq!(again.events, Vec::<Value>::new());

            folder.write(&[hook("Stop", 5)]);
            assert_eq!(reader.read().unwrap().events, [hook("Stop", 5)]);
        }

        #[test]
        fn statuses_leave_nothing_behind_in_the_reader() {
            let folder = Folder::new();
            let mut reader = Reader::new(folder.path());
            let statuses: Vec<Value> = (2..500).map(|at| status("working", at)).collect();
            folder.write(&[prompt("a", 1)]);
            folder.write(&statuses);
            assert_eq!(reader.read().unwrap().events.len(), 1);
            assert_eq!(reader.read.len(), 1);
        }

        #[test]
        fn a_status_read_again_is_not_new_and_a_later_one_is() {
            let folder = Folder::new();
            let mut reader = Reader::new(folder.path());
            folder.write(&[prompt("a", 1), status("working", 2), asking(3)]);
            assert!(reader.read().unwrap().new_lines);
            for _ in 0..2 {
                let copy = folder.at("copy");
                std::fs::copy(folder.at(JOURNAL), &copy).unwrap();
                std::fs::rename(&copy, folder.at(JOURNAL)).unwrap();
                assert_eq!(reader.read().unwrap(), quiet(SessionState::WaitingForYou));
            }
            std::fs::write(folder.at(JOURNAL), "").unwrap();
            reader.read().unwrap();
            folder.write(&[status("idle", 4)]);
            let read = reader.read().unwrap();
            assert_eq!((read.state, read.new_lines), (SessionState::Idle, true));
        }

        #[test]
        fn a_read_that_fails_half_way_loses_no_event_and_fails_the_next_time() {
            struct Broken;
            impl Read for Broken {
                fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                    Err(io::Error::other("broken"))
                }
            }
            let folder = Folder::new();
            let mut reader = Reader::new(folder.path());
            let line = format!("{}\n", prompt("a", 1));
            let mut place = Place::default();
            let half = BufReader::new(line.as_bytes().chain(Broken));

            let read = reader.take_lines(&mut place, half).unwrap();

            assert_eq!((read.events.len(), read.new_lines), (1, true));
            assert_eq!(read.stopped, Some(io::ErrorKind::Other));
            assert_eq!(place.offset, line.len() as u64);
            let rest = BufReader::new(Broken);
            assert!(reader.take_lines(&mut place, rest).is_err());
        }

        #[test]
        fn a_journal_that_was_emptied_or_removed_keeps_the_state_and_goes_on() {
            for remove in [false, true] {
                let folder = Folder::new();
                let mut reader = Reader::new(folder.path());
                folder.write(&[prompt("a", 1), hook("Stop", 2)]);
                reader.read().unwrap();
                if remove {
                    std::fs::remove_file(folder.at(JOURNAL)).unwrap();
                } else {
                    std::fs::write(folder.at(JOURNAL), "").unwrap();
                }
                assert_eq!(reader.read().unwrap().state, SessionState::Idle);
                folder.write(&[prompt("b", 3)]);
                let read = reader.read().unwrap();
                assert_eq!(read.state, SessionState::Working);
                assert_eq!(read.events.len(), 1);
                assert_eq!(read.events[0]["prompt"], "b");
            }
        }

        #[test]
        fn reads_what_the_reporter_wrote_as_the_brief_takes_it() {
            let folder = Folder::new();
            for payload in recorded() {
                let source = match payload.get("hookEventName") {
                    Some(_) => Source::Hook,
                    None => Source::Status,
                };
                folder.report_from(source, Some(7), payload.to_string().as_bytes());
            }
            let read = Reader::new(folder.path()).read().unwrap();
            let names: Vec<&str> = read
                .events
                .iter()
                .map(|event| event["hook_event_name"].as_str().unwrap())
                .collect();
            assert_eq!(
                names,
                [
                    "SessionStart",
                    "UserPromptSubmit",
                    "PreToolUse",
                    "PostToolUse",
                    "PreToolUse",
                    "PostToolUse",
                    "Stop"
                ]
            );
            assert_eq!(read.state, SessionState::Idle);
        }
    }
}
