use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::routing::post;
use bytes::Bytes;
use foundry_holder::pty::{Pty, exit_code};
use foundryd::sessions::claude::write_curl_config;
use serde_json::{Map, Value, json};
use tempfile::TempDir;

#[expect(
    dead_code,
    reason = "the Codex and Antigravity contract tests use the rest"
)]
mod contract_support;

use contract_support::{
    git, on_path, plain, printable, printable_word, send_all, terminal_replies, without_encoded,
    write,
};

const SWITCH: &str = "FOUNDRY_GROK_CONTRACT";
const SIGNED_IN: &str = "FOUNDRY_GROK_CONTRACT_HOME";
const MODEL: &str = "FOUNDRY_GROK_CONTRACT_MODEL";
const HOOK_CONFIG: &str = "FOUNDRY_HOOK_CONFIG";
const TRUSTED: &str = "trusted_folders.toml";

const STARTUP: Duration = Duration::from_secs(60);
const TURN: Duration = Duration::from_secs(240);
const PERSON: Duration = Duration::from_secs(600);
const WATCH: Duration = Duration::from_secs(15);
const IDLE: Duration = Duration::from_secs(180);

const EFFORT: &str = "low";
const EMPTY_SIGN_IN: u64 = 2;
const COMMAND: &str = "cp README.md made-by-a-command.txt";
const NO_QUESTIONS: &str = "bypassPermissions";
const ASKS: &str = "default";
const RULES: &str = "Keep every answer short unless the prompt asks for a long one.";
const ONE_WORD: &str = "Answer with the one word ready and use no tools.";
const ANOTHER_WORD: &str = "Answer with the one word again and use no tools.";

const SET: [(&str, &str); 6] = [
    ("GROK_SHARED_DAEMON", "0"),
    ("GROK_DISABLE_AUTOUPDATER", "1"),
    ("GROK_RESUME_CUT_OFF_TURN", "0"),
    ("GROK_ASK_USER_QUESTION_TIMEOUT_ENABLED", "0"),
    ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
    ("GROK_CURSOR_HOOKS_ENABLED", "0"),
];

const REMOVED: [&str; 7] = [
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_BASE_URL",
];

const EVENTS: [&str; 10] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
    "Stop",
    "StopFailure",
    "StopCancelled",
    "SessionEnd",
];

const HOOKS_JSON: &str = include_str!("fixtures/grok/hooks/foundry.json");
const HOOKS_SH: &str = include_str!("fixtures/grok/hooks/foundry.sh");

type Env = Vec<(String, String)>;

fn wanted(switch: Option<&str>) -> bool {
    switch == Some("1")
}

fn given(name: &str, value: Option<String>) -> String {
    value
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("this test needs {name}: see docs/grok-contract.md"))
}

fn variable(name: &str) -> String {
    given(name, std::env::var(name).ok())
}

fn given_env(home: &Path, hook: Option<&Path>) -> Env {
    let mut env = vec![("GROK_HOME".to_string(), home.display().to_string())];
    env.extend(SET.map(|(name, value)| (name.to_string(), value.to_string())));
    env.extend(hook.map(|config| (HOOK_CONFIG.to_string(), config.display().to_string())));
    env
}

fn removed(inherited: &[String], given: &[(String, String)]) -> Vec<String> {
    let of_grok = |name: &&String| {
        let starts = ["GROK_", "XAI_", "CURSOR_"];
        starts.iter().any(|start| name.starts_with(start)) || name.as_str() == HOOK_CONFIG
    };
    let mut names: BTreeSet<String> = REMOVED.map(String::from).into();
    names.extend(inherited.iter().filter(of_grok).cloned());
    names.retain(|name| given.iter().all(|(set, _)| set != name));
    names.into_iter().collect()
}

fn argv(inherited: &[String], given: &[(String, String)], command: &[String]) -> Vec<OsString> {
    let mut argv = vec![OsString::from("/usr/bin/env")];
    for name in removed(inherited, given) {
        argv.push("-u".into());
        argv.push(name.into());
    }
    argv.extend(command.iter().map(OsString::from));
    argv
}

fn inherited() -> Vec<String> {
    std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect()
}

struct Launch<'a> {
    mode: &'a str,
    model: &'a str,
    effort: &'a str,
    rules: &'a str,
    resume: &'a str,
    prompt: &'a str,
}

impl Launch<'_> {
    fn arguments(&self) -> Vec<String> {
        let mut args = vec!["--trust", "--permission-mode", self.mode];
        for (flag, value) in [
            ("-m", self.model),
            ("--effort", self.effort),
            ("--rules", self.rules),
            ("--resume", self.resume),
        ] {
            if !value.is_empty() {
                args.extend([flag, value]);
            }
        }
        args.extend(Some(self.prompt).filter(|prompt| !prompt.is_empty()));
        args.into_iter().map(String::from).collect()
    }
}

type Ids = BTreeMap<&'static str, Vec<Value>>;
static IDS: Mutex<Ids> = Mutex::new(Ids::new());

const ID_FIELDS: [&str; 4] = ["session_id", "prompt_id", "tool_use_id", "subagent_id"];
const TASK_LISTS: [&str; 2] = ["background_tasks", "session_crons"];
const LISTED_AT_THE_TOP: [&str; 8] = [
    "hook_event_name",
    "reason",
    "error",
    "notification_type",
    "tool_name",
    "permission_mode",
    "source",
    "subagent_type",
];
const LISTED_IN_A_TASK_LIST: [&str; 2] = ["type", "status"];

#[derive(Clone, Copy)]
enum Place {
    Top,
    TaskList,
    Elsewhere,
}

fn listed(names: &[&'static str], name: &str) -> Option<&'static str> {
    let known = |known: &&str| name == *known || name == camel(known);
    names.iter().copied().find(known)
}

fn printable_payload(payload: &Value, ids: &mut Ids) -> String {
    let shown = match payload {
        Value::Object(fields) => printable_fields(fields, Place::Top, ids),
        other => printable_value(other, Place::Elsewhere, ids),
    };
    serde_json::to_string_pretty(&shown).unwrap()
}

fn printable_value(value: &Value, place: Place, ids: &mut Ids) -> Value {
    match value {
        Value::Object(fields) => printable_fields(fields, place, ids),
        Value::Array(items) => {
            let shown = items.iter().map(|item| printable_value(item, place, ids));
            shown.collect()
        }
        Value::Number(_) => json!("<number>"),
        Value::String(text) => json!(placeholder(text)),
        Value::Bool(_) | Value::Null => value.clone(),
    }
}

fn printable_fields(fields: &Map<String, Value>, place: Place, ids: &mut Ids) -> Value {
    let words: &[&str] = match place {
        Place::Top => &LISTED_AT_THE_TOP,
        Place::TaskList => &LISTED_IN_A_TASK_LIST,
        Place::Elsewhere => &[],
    };
    let mut unknown = 0;
    let mut shown = Map::new();
    for (name, value) in fields {
        let below = match place {
            Place::Top if listed(&TASK_LISTS, name).is_some() => Place::TaskList,
            Place::Top => Place::Elsewhere,
            below => below,
        };
        let is_an_id = value.is_number() || value.as_str().is_some_and(|id| !id.is_empty());
        let id = listed(&ID_FIELDS, name).filter(|_| is_an_id);
        let word = value.as_str().filter(|_| listed(words, name).is_some());
        let value = match (id, word) {
            (Some(id), _) => json!(numbered(id, value, ids)),
            (None, Some(word)) => json!(plain_word(word)),
            (None, None) => printable_value(value, below, ids),
        };
        let name = if is_a_plain_name(name) {
            name.clone()
        } else {
            unknown += 1;
            format!("<field {unknown}>")
        };
        shown.insert(name, value);
    }
    Value::Object(shown)
}

fn numbered(field: &'static str, id: &Value, ids: &mut Ids) -> String {
    let seen = ids.entry(field).or_default();
    let at = seen.iter().position(|known| known == id);
    let at = at.unwrap_or_else(|| {
        seen.push(id.clone());
        seen.len() - 1
    });
    format!("<{field} {}>", at + 1)
}

fn is_a_plain_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphabetic() || c == '_';
    (1..=40).contains(&name.len()) && name.chars().all(plain) && !name.starts_with("eyJ")
}

fn plain_word(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '-';
    let is_a_key = ["sk-", "xai-", "eyJ"]
        .iter()
        .any(|start| text.starts_with(start));
    if text.len() <= 40 && text.chars().all(plain) && !is_a_key && printable_word(text) == text {
        text.to_string()
    } else {
        placeholder(text)
    }
}

fn placeholder(text: &str) -> String {
    match text.chars().count() {
        0 => String::new(),
        length => format!("<text, {length} characters>"),
    }
}

static TAKEN: AtomicBool = AtomicBool::new(false);
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn show(text: &str) {
    show_clean(printable(text, &[]));
}

fn show_clean(text: String) {
    if TAKEN.load(Ordering::SeqCst) {
        HELD.lock().unwrap().push(text);
    } else {
        println!("{text}");
    }
}

struct Terminal {
    tty: File,
    before: String,
}

impl Terminal {
    fn of_the_person() -> Self {
        let tty = File::options().read(true).write(true).open("/dev/tty");
        Terminal::over(tty.unwrap_or_else(|e| {
            panic!("this test asks a person for a step, and needs a terminal: {e}")
        }))
    }

    fn over(tty: File) -> Self {
        let before = stty(&tty, &["-g"]);
        stty(&tty, &["raw", "-echo", "min", "0", "time", "1"]);
        TAKEN.store(true, Ordering::SeqCst);
        Terminal { tty, before }
    }

    fn ask(&mut self, sentence: &str) {
        let said = format!("\r\n{sentence}\r\nPress Enter to see Grok's screen.\r\n");
        self.tty.write_all(said.as_bytes()).unwrap();
        let until = Instant::now() + PERSON;
        let mut pressed = [0u8; 1];
        while Instant::now() < until {
            if self.tty.read(&mut pressed).unwrap() == 0 {
                continue;
            }
            match pressed[0] {
                b'\r' | b'\n' => return,
                0x03 => panic!("the person stopped the test"),
                _ => {}
            }
        }
        panic!("nobody pressed Enter within {PERSON:?}");
    }

    fn size(&self) -> (u16, u16) {
        columns_and_rows(&stty(&self.tty, &["size"]))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        const RESET: &str = "\x1b[<u\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\
                             \x1b[?1004l\x1b[?1049l\x1b[?25h\x1b[0m\r\n";
        let _ = self.tty.write_all(RESET.as_bytes());
        stty(&self.tty, &[&self.before]);
        TAKEN.store(false, Ordering::SeqCst);
        for text in std::mem::take(&mut *HELD.lock().unwrap()) {
            println!("{text}");
        }
    }
}

fn stty(tty: &File, args: &[&str]) -> String {
    let done = Command::new("stty")
        .args(args)
        .stdin(tty.try_clone().unwrap())
        .output()
        .unwrap();
    String::from_utf8_lossy(&done.stdout).trim().to_string()
}

fn columns_and_rows(size: &str) -> (u16, u16) {
    let numbers: Vec<u16> = size.split(' ').filter_map(|n| n.parse().ok()).collect();
    match numbers[..] {
        [rows, columns] if rows > 0 && columns > 0 => (columns, rows),
        _ => (120, 40),
    }
}

struct Session {
    child: Mutex<Child>,
    master: File,
    _slave: OwnedFd,
    screen: Arc<Mutex<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    terminal: Option<Terminal>,
    signs_in: bool,
}

impl Session {
    fn spawned(
        argv: &[OsString],
        folder: &Path,
        env: &[(String, String)],
        terminal: Option<Terminal>,
    ) -> Self {
        let (columns, rows) = terminal.as_ref().map_or((120, 40), Terminal::size);
        let pty = Pty::open(columns, rows).unwrap();
        let child = pty.spawn(argv, folder, env).unwrap();
        let (master, slave) = pty.into_master().unwrap();
        let mut session = Session {
            child: Mutex::new(child),
            master,
            _slave: slave,
            screen: Arc::default(),
            stop: Arc::default(),
            threads: Vec::new(),
            terminal,
            signs_in: argv.iter().any(|part| {
                let part = part.to_string_lossy();
                part.split_whitespace().any(|word| word == "login")
            }),
        };
        let shown = session
            .terminal
            .as_ref()
            .map(|t| t.tty.try_clone().unwrap());
        let typed = session
            .terminal
            .as_ref()
            .map(|t| t.tty.try_clone().unwrap());
        session.threads.push(session.draws(shown));
        session.threads.extend(typed.map(|tty| session.types(tty)));
        session
    }

    fn draws(&self, mut shown: Option<File>) -> JoinHandle<()> {
        let mut reader = self.master.try_clone().unwrap();
        let (drawn, stop) = (self.screen.clone(), self.stop.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut kept = Vec::new();
            while !stop.load(Ordering::SeqCst) {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        drawn.lock().unwrap().extend_from_slice(&buf[..n]);
                        let passed_on = match &mut shown {
                            Some(tty) => tty.write_all(&buf[..n]),
                            None => send_all(&reader, &terminal_replies(&mut kept, &buf[..n])),
                        };
                        if passed_on.is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        })
    }

    fn types(&self, mut tty: File) -> JoinHandle<()> {
        let master = self.master.try_clone().unwrap();
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while !stop.load(Ordering::SeqCst) {
                let Ok(n) = tty.read(&mut buf) else { break };
                if send_all(&master, &buf[..n]).is_err() {
                    break;
                }
            }
        })
    }

    fn tail(&self) -> String {
        let screen = self.screen.lock().unwrap().clone();
        plain(&screen[screen.len().saturating_sub(4000)..])
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn last_screen(&self) -> String {
        if self.signs_in {
            return "the screen of a sign-in is not printed".to_string();
        }
        format!("the end of the screen:\n{}", self.tail())
    }

    fn quiet(&self) {
        let until = Instant::now() + Duration::from_secs(20);
        let drawn = || self.screen.lock().unwrap().len();
        let mut seen = drawn();
        while Instant::now() < until {
            std::thread::sleep(Duration::from_secs(1));
            if seen > 0 && drawn() == seen {
                return;
            }
            seen = drawn();
        }
    }

    fn enter(&self, text: &str) {
        self.quiet();
        send_all(&self.master, text.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        send_all(&self.master, b"\r").unwrap();
    }

    fn code(&self) -> Option<i32> {
        self.child
            .lock()
            .unwrap()
            .try_wait()
            .unwrap()
            .map(exit_code)
    }

    fn ended(&self, within: Duration) -> Option<i32> {
        until_some(within, || self.code())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let child = self
            .child
            .get_mut()
            .unwrap_or_else(|held| held.into_inner());
        let group = nix::unistd::Pid::from_raw(child.id() as i32);
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        let _ = child.wait();
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.terminal.take();
        if std::thread::panicking() {
            show(&self.last_screen());
        }
    }
}

fn until_some<T>(within: Duration, mut look: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + within;
    loop {
        let found = look();
        if found.is_some() || Instant::now() >= until {
            return found;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Clone, Default)]
struct Posted {
    hooks: Arc<Mutex<Vec<Value>>>,
    refused: Arc<AtomicUsize>,
}

impl Posted {
    async fn serve(&self, token: String) -> u16 {
        async fn take(
            State((posted, wanted)): State<(Posted, String)>,
            headers: HeaderMap,
            body: Bytes,
        ) -> StatusCode {
            let presented = headers.get(AUTHORIZATION).map(|v| v.as_bytes());
            let payload = serde_json::from_slice::<Value>(&body);
            let (true, Ok(payload)) = (presented == Some(wanted.as_bytes()), payload) else {
                posted.refused.fetch_add(1, Ordering::SeqCst);
                return StatusCode::FORBIDDEN;
            };
            posted.hooks.lock().unwrap().push(payload);
            StatusCode::NO_CONTENT
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new()
            .route("/hooks/contract", post(take))
            .with_state((self.clone(), format!("Bearer {token}")));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        port
    }

    fn all(&self) -> Vec<Value> {
        self.hooks.lock().unwrap().clone()
    }

    fn names(&self) -> Vec<String> {
        self.all()
            .iter()
            .map(|hook| event(hook).to_string())
            .collect()
    }

    fn first(&self, from: usize, wanted: impl Fn(&Value) -> bool) -> Option<(usize, Value)> {
        let all = self.all().into_iter().enumerate().skip(from);
        all.into_iter().find(|(_, hook)| wanted(hook))
    }
}

fn camel(name: &str) -> String {
    let mut parts = name.split('_');
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        out.push_str(&part[..1].to_ascii_uppercase());
        out.push_str(&part[1..]);
    }
    out
}

fn field<'a>(hook: &'a Value, name: &str) -> &'a str {
    let value = hook.get(name).or_else(|| hook.get(camel(name)));
    value.and_then(Value::as_str).unwrap_or_default()
}

fn event(hook: &Value) -> &str {
    field(hook, "hook_event_name")
}

fn is(hook: &Value, name: &str) -> bool {
    event(hook) == name
}

fn is_of_main(hook: &Value) -> bool {
    field(hook, "subagent_type").is_empty() && field(hook, "subagent_id").is_empty()
}

fn is_completed(hook: &Value) -> bool {
    is(hook, "Stop") && is_of_main(hook) && field(hook, "reason") == "end_turn"
}

fn is_end_of_turn(hook: &Value) -> bool {
    let cut = is(hook, "StopFailure") || is(hook, "StopCancelled");
    is_completed(hook) || (cut && is_of_main(hook))
}

fn is_request(hook: &Value) -> bool {
    is(hook, "Notification") && field(hook, "notification_type") == "permission_prompt"
}

fn is_of_a_question(hook: &Value) -> bool {
    let tool = field(hook, "tool_name").to_ascii_lowercase();
    is(hook, "PreToolUse") && (tool.contains("question") || tool.starts_with("ask"))
}

fn tools_of(hooks: &[Value]) -> Vec<String> {
    let before = hooks.iter().filter(|hook| is(hook, "PreToolUse"));
    before
        .map(|hook| plain_word(field(hook, "tool_name")))
        .collect()
}

fn is_of_the_shell(hook: &Value) -> bool {
    let tool = field(hook, "tool_name").to_ascii_lowercase();
    ["terminal", "shell", "bash"]
        .iter()
        .any(|name| tool.contains(name))
}

fn says(value: &Value, text: &str) -> bool {
    match value {
        Value::String(found) => found.contains(text),
        Value::Array(all) => all.iter().any(|value| says(value, text)),
        Value::Object(all) => all.values().any(|value| says(value, text)),
        _ => false,
    }
}

fn is_prompt(hook: &Value, prompt: &str) -> bool {
    is(hook, "UserPromptSubmit") && is_of_main(hook) && says(hook, prompt)
}

fn folder() -> (TempDir, PathBuf) {
    let folder = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = folder.path().canonicalize().unwrap();
    (folder, path)
}

struct Account {
    home: PathBuf,
    _folder: Option<TempDir>,
}

impl Account {
    fn signed_in() -> Self {
        let named = variable(SIGNED_IN);
        let home = Path::new(&named)
            .canonicalize()
            .unwrap_or_else(|e| panic!("{SIGNED_IN} does not name a folder: {e}"));
        assert!(
            !is_the_persons(&home, &persons_folder()),
            "{SIGNED_IN} names the person's own ~/.grok: the tests need a folder of their own"
        );
        let account = Account {
            home,
            _folder: None,
        };
        assert!(
            account.has_a_sign_in(),
            "{SIGNED_IN} holds no auth.json: see docs/grok-contract.md"
        );
        account.with_the_hooks()
    }

    fn fresh() -> Self {
        let (folder, home) = folder();
        Account {
            home,
            _folder: Some(folder),
        }
        .with_the_hooks()
    }

    fn with_the_hooks(self) -> Self {
        let hooks = self.home.join("hooks");
        write(&hooks.join("foundry.json"), HOOKS_JSON);
        write(&hooks.join("foundry.sh"), HOOKS_SH);
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(hooks.join("foundry.sh"), runs).unwrap();
        self
    }

    fn has_a_sign_in(&self) -> bool {
        let file = std::fs::symlink_metadata(self.home.join("auth.json"));
        file.is_ok_and(|file| file.len() > EMPTY_SIGN_IN)
    }

    fn trusts(&self) -> String {
        std::fs::read_to_string(self.home.join(TRUSTED)).unwrap_or_default()
    }

    fn command(&self, command: &[&str], asking: &str) -> Session {
        let command: Vec<_> = command.iter().map(|part| part.to_string()).collect();
        let mut terminal = Terminal::of_the_person();
        terminal.ask(asking);
        let mut env = given_env(&self.home, None);
        let argv = argv(&inherited(), &env, &command);
        env.push(("TERM".into(), "xterm-256color".into()));
        Session::spawned(&argv, &self.home, &env, Some(terminal))
    }

    fn signs_in(&self, how: &str, asking: &str) -> Option<i32> {
        let grok = on_path("grok").display().to_string();
        self.command(&[&grok, "login", how], asking).ended(PERSON)
    }
}

fn persons_folder() -> PathBuf {
    let folder = PathBuf::from(variable("HOME")).join(".grok");
    folder.canonicalize().unwrap_or(folder)
}

fn is_the_persons(home: &Path, persons: &Path) -> bool {
    home.starts_with(persons) || persons.starts_with(home)
}

type Listing = BTreeMap<PathBuf, (u64, SystemTime)>;

fn listing(root: &Path) -> Listing {
    let mut found = Listing::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if file.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(root).unwrap().to_path_buf();
                found.insert(name, (file.len(), file.modified().unwrap()));
            }
        }
    }
    found
}

fn changed(before: &Listing, after: &Listing) -> Vec<PathBuf> {
    let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    names
        .into_iter()
        .filter(|name| before.get(*name) != after.get(*name))
        .cloned()
        .collect()
}

fn output_of(home: &Path, args: &[&str]) -> (i32, String) {
    let command: Vec<_> = std::iter::once(on_path("grok").display().to_string())
        .chain(args.iter().map(|arg| arg.to_string()))
        .collect();
    let env = given_env(home, None);
    let argv = argv(&inherited(), &env, &command);
    let (_kept, folder) = folder();
    let printed = folder.join("printed");
    let out = File::create(&printed).unwrap();
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .envs(env)
        .current_dir(&folder)
        .stdin(Stdio::null())
        .stderr(out.try_clone().unwrap())
        .stdout(out)
        .spawn()
        .unwrap();
    let ended = until_some(STARTUP, || child.try_wait().unwrap());
    if ended.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("grok {args:?} did not end within {STARTUP:?}");
    }
    let said = String::from_utf8_lossy(&std::fs::read(&printed).unwrap()).into_owned();
    (ended.map(exit_code).unwrap(), said)
}

fn before_the_prompt(mut arguments: Vec<String>, flags: &[&str]) -> Vec<String> {
    let prompt = arguments.pop().unwrap();
    arguments.extend(flags.iter().map(|flag| flag.to_string()));
    arguments.push(prompt);
    arguments
}

struct Rig {
    posted: Posted,
    repo: PathBuf,
    worktree: PathBuf,
    env: Env,
    _runtime: tokio::runtime::Runtime,
    _folder: TempDir,
}

impl Rig {
    fn on(account: &Account) -> Self {
        let (kept, folder) = folder();
        let (repo, worktree) = (folder.join("repo"), folder.join("worktree"));
        write(&repo.join("README.md"), "This is the first line.\n");
        for n in 1..=20 {
            write(
                &repo.join(format!("notes/{n:02}.md")),
                &format!("Note {n}.\n"),
            );
        }
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "README.md", "notes"]);
        git(&repo, &["commit", "-q", "-m", "start"]);
        let path = worktree.display().to_string();
        git(&repo, &["worktree", "add", "-q", "-b", "work", &path]);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let posted = Posted::default();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let port = runtime.block_on(posted.serve(token.clone()));
        let config = folder.join("hook.curl");
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        write_curl_config(&config, &url, &token).unwrap();
        Rig {
            posted,
            repo,
            worktree,
            env: given_env(&account.home, Some(&config)),
            _runtime: runtime,
            _folder: kept,
        }
    }

    fn with(mut self, name: &str, value: &str) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    fn start(&self, prompt: &str) -> Run<'_> {
        self.launch(NO_QUESTIONS, "", prompt, None)
    }

    fn attended(&self, prompt: &str, asking: &str) -> Run<'_> {
        self.launch(NO_QUESTIONS, "", prompt, Some(asking))
    }

    fn launch(&self, mode: &str, resume: &str, prompt: &str, asking: Option<&str>) -> Run<'_> {
        let launch = Launch {
            mode,
            model: &variable(MODEL),
            effort: EFFORT,
            rules: RULES,
            resume,
            prompt,
        };
        self.started(&launch, &[], asking)
    }

    fn started(&self, launch: &Launch, flags: &[&str], asking: Option<&str>) -> Run<'_> {
        let mut command = vec![on_path("grok").display().to_string()];
        command.extend(before_the_prompt(launch.arguments(), flags));
        let terminal = asking.map(|sentence| {
            let mut terminal = Terminal::of_the_person();
            terminal.ask(sentence);
            terminal
        });
        let argv = argv(&inherited(), &self.env, &command);
        let mut env = self.env.clone();
        env.push(("TERM".into(), "xterm-256color".into()));
        Run {
            posted: &self.posted,
            session: Session::spawned(&argv, &self.worktree, &env, terminal),
        }
    }

    fn is_trusted_in(&self, trusts: &str) -> bool {
        [&self.repo, &self.worktree]
            .into_iter()
            .flat_map(|folder| folder.ancestors())
            .filter(|folder| folder.parent().is_some())
            .any(|folder| names_the_folder(trusts, folder))
    }

    fn is_not_yet_trusted_in(&self, trusts: &str) {
        assert!(
            !self.is_trusted_in(trusts),
            "not produced: the account folder already trusts a folder above the worktree: \
             make another one as docs/grok-contract.md says"
        );
    }
}

fn names_the_folder(trusts: &str, folder: &Path) -> bool {
    let folder = folder.display().to_string();
    trusts
        .match_indices(&folder)
        .any(|(at, _)| trusts[at + folder.len()..].starts_with(['"', '\'']))
}

impl Drop for Rig {
    fn drop(&mut self) {
        let hooks = self.posted.all();
        let refused = self.posted.refused.load(Ordering::SeqCst);
        show(&format!("{} hooks arrived, {refused} refused", hooks.len()));
        for hook in &hooks {
            show_clean(printable_payload(hook, &mut IDS.lock().unwrap()));
        }
    }
}

struct Run<'a> {
    posted: &'a Posted,
    session: Session,
}

impl Run<'_> {
    fn first(
        &self,
        from: usize,
        what: &str,
        within: Duration,
        wanted: impl Fn(&Value) -> bool,
    ) -> (usize, Value) {
        let mut ended = None;
        let found = until_some(within, || {
            let found = self.posted.first(from, &wanted);
            if found.is_some() || ended.is_some() {
                return Some(found);
            }
            ended = self.session.code();
            if ended.is_some() {
                std::thread::sleep(Duration::from_secs(3));
            }
            None
        });
        found.flatten().unwrap_or_else(|| {
            let names = self.posted.names();
            match ended {
                Some(code) => panic!("grok ended with {code} before {what}; arrived: {names:?}"),
                None => panic!("no {what} within {within:?}; arrived: {names:?}"),
            }
        })
    }

    fn completed(&self, from: usize, within: Duration) -> (usize, Value) {
        let (at, end) = self.first(from, "end of the turn", within, is_end_of_turn);
        assert!(
            is_completed(&end),
            "not produced: the turn ended with {} {}",
            event(&end),
            plain_word(field(&end, "error"))
        );
        (at, end)
    }

    fn prompted(&self, from: usize, prompt: &str) -> (usize, Value) {
        let what = "UserPromptSubmit with the prompt";
        self.first(from, what, TURN, |hook| is_prompt(hook, prompt))
    }
}

fn id_of<'a>(hook: &'a Value, name: &str) -> &'a str {
    let id = field(hook, name);
    assert!(!id.is_empty(), "{} carries no {name}", event(hook));
    id
}

fn asks_first(run: &Run, made: impl Fn() -> bool, of_the_shell: bool) {
    let answered = |hook: &Value| is_request(hook) || is_end_of_turn(hook);
    let (at, hook) = run.first(0, "request for approval", TURN, answered);
    if !is_request(&hook) {
        assert!(!made(), "Grok made the change and asked for no approval");
        panic!("not produced: the turn ended and Grok did not try the change");
    }
    assert!(!made(), "Grok made the change before it asked");
    let mut before = run.posted.all();
    before.truncate(at);
    let tool = before.iter().rev().find(|hook| is(hook, "PreToolUse"));
    let tool = tool.expect("no PreToolUse arrived before the request");
    assert!(
        is_of_the_shell(tool) == of_the_shell,
        "not produced: Grok asked for {} instead",
        plain_word(field(tool, "tool_name"))
    );
}

fn is_before_the_tool(hook: &Value, text: &str) -> bool {
    is(hook, "PreToolUse") && is_of_the_shell(hook) && says(hook, text)
}

fn after_the_tool(run: &Run, from: usize, before: &Value, within: Duration) -> (usize, Value) {
    let id = id_of(before, "tool_use_id");
    run.first(from, "event after the command", within, |hook| {
        let after = is(hook, "PostToolUse") || is(hook, "PostToolUseFailure");
        after && field(hook, "tool_use_id") == id
    })
}

fn is_for_a_start(before: &[Value]) -> bool {
    let tool = before.iter().rev().find(|hook| is(hook, "PreToolUse"));
    tool.is_some_and(|hook| field(hook, "tool_name") == "spawn_subagent")
}

fn request_of_a_subagent(run: &Run, text: &str, made: impl Fn() -> bool) -> (usize, String) {
    let answered = |hook: &Value| is_request(hook) || is_completed(hook);
    let mut from = 0;
    let (at, hook) = loop {
        let (at, hook) = run.first(from, "request for approval", TURN, answered);
        if !is_request(&hook) || !is_for_a_start(&run.posted.all()[..at]) {
            break (at, hook);
        }
        from = at + 1;
    };
    assert!(
        is_request(&hook),
        "not produced: no request for approval arrived: \
         it is failed when the screen showed one"
    );
    let before = run.posted.all();
    let asked = before[..at]
        .iter()
        .rposition(|hook| is_before_the_tool(hook, text));
    let asked = asked.expect("not produced: Grok asked for something else");
    let command = &before[asked];
    let (ran_at, ran) = after_the_tool(run, asked + 1, command, PERSON);
    assert!(
        made(),
        "not produced: the command was not approved or did not work"
    );
    assert_eq!(event(&ran), "PostToolUse");
    let whose = field(&ran, "subagent_id");
    let hooks = run.posted.all();
    let requests = || {
        let between = hooks.iter().enumerate().take(ran_at).skip(asked);
        between.rev().filter(|(_, hook)| is_request(hook))
    };
    let (at, request) = requests()
        .find(|(_, hook)| field(hook, "subagent_id") == whose)
        .or_else(|| requests().next())
        .expect("not produced: Grok ran the command and asked for something else");
    assert!(
        ![command, &ran, request].into_iter().all(is_of_main),
        "not produced: the main agent ran the command: \
         it is failed when the screen showed a subagent run it"
    );
    let id = id_of(request, "subagent_id");
    assert!(
        whose == id,
        "the request names the subagent {id:?} and the event after its command names {whose:?}"
    );
    (at, id.to_string())
}

fn has_run_with(hook: &Value, text: &str) -> bool {
    let input = hook.get("tool_input").or_else(|| hook.get("toolInput"));
    is(hook, "PostToolUse") && input.is_some_and(|input| says(input, text))
}

fn runs_unasked(run: &Run, made: impl Fn() -> bool, of_the_shell: bool, text: &str) {
    let answered = |hook: &Value| is_request(hook) || is_end_of_turn(hook);
    let (_, hook) = run.first(0, "end of the turn", TURN, answered);
    assert!(!is_request(&hook), "Grok asked for approval");
    assert!(
        made(),
        "not produced: the turn ended and Grok did not make the change"
    );
    let (shell, others): (Vec<_>, Vec<_>) = run.posted.all().into_iter().partition(is_of_the_shell);
    let tools = if of_the_shell { &shell } else { &others };
    assert!(
        (of_the_shell || shell.is_empty()) && tools.iter().any(|hook| has_run_with(hook, text)),
        "not produced: Grok made the change with another tool"
    );
    runs_the_hooks_from_the_start(&run.posted.names());
}

fn with_a_command(rig: &Rig, mode: &str, check: impl FnOnce(&Run, &dyn Fn() -> bool)) {
    let prompt = format!("Run the shell command `{COMMAND}` and do nothing else.");
    let run = rig.launch(mode, "", &prompt, None);
    check(&run, &|| {
        rig.worktree.join("made-by-a-command.txt").exists()
    });
}

fn with_an_edit(rig: &Rig, mode: &str, check: impl FnOnce(&Run, &dyn Fn() -> bool)) {
    let prompt = "Use your edit tool to change the word first to last in README.md, \
                  and run no shell command.";
    let run = rig.launch(mode, "", prompt, None);
    let readme = rig.worktree.join("README.md");
    check(&run, &|| {
        std::fs::read_to_string(&readme).unwrap() != "This is the first line.\n"
    });
}

fn with_a_home_that_allows_nothing(check: impl FnOnce(&Rig)) {
    let (_kept, home) = folder();
    write(&home.join(".claude/settings.json"), "{}");
    let rig = Rig::on(&Account::signed_in()).with("HOME", &home.display().to_string());
    check(&rig);
}

fn runs_the_hooks_from_the_start(names: &[String]) {
    assert_eq!(names.first().map(String::as_str), Some("SessionStart"));
    let place = |name: &str| names.iter().position(|found| found == name);
    let (sent, stopped) = (place("UserPromptSubmit"), place("Stop"));
    assert!(sent.is_some() && sent < stopped, "what arrived: {names:?}");
}

fn contract() -> bool {
    let wanted = wanted(std::env::var(SWITCH).ok().as_deref());
    if !wanted {
        eprintln!("grok_contract: skipped, {SWITCH} is not 1");
    }
    wanted
}

fn names_to_show(files: &[PathBuf]) -> BTreeSet<String> {
    let hidden = |parts: &[&str], at: usize| {
        let of_a_folder = at == 1 && parts[0] == "sessions" && parts.len() > 2;
        of_a_folder || parts[at].to_lowercase().contains("%2f")
    };
    let shown = |file: &PathBuf| {
        let file = file.display().to_string();
        let parts: Vec<_> = file.split('/').collect();
        let shown = (0..parts.len()).map(|at| {
            if hidden(&parts, at) {
                "<folder>"
            } else {
                parts[at]
            }
        });
        shown.collect::<Vec<_>>().join("/")
    };
    files.iter().map(shown).collect()
}

fn persons_files_to_show(files: &[PathBuf]) -> String {
    let names = names_to_show(files);
    format!("the run changed these files in ~/.grok: {names:?}")
}

fn by_hand(run: impl FnOnce()) {
    if !contract() {
        return;
    }
    std::panic::set_hook(Box::new(|panic| show(&panic.to_string())));
    let persons = persons_folder();
    let before = listing(&persons);
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let system = Command::new("uname").arg("-sr").output().unwrap();
        show(&format!(
            "{}{}",
            String::from_utf8_lossy(&system.stdout),
            output_of(&folder().1, &["--version"]).1
        ));
        run();
    }));
    let changed = changed(&before, &listing(&persons));
    if !changed.is_empty() {
        show(&persons_files_to_show(&changed));
    }
    if let Err(panic) = ran {
        std::panic::resume_unwind(panic);
    }
    assert!(changed.is_empty(), "the person's ~/.grok was changed");
}

macro_rules! by_hand {
    ($($name:ident: $run:expr;)*) => {$(
        #[test]
        #[ignore = "needs a Grok plan and a person: run with FOUNDRY_GROK_CONTRACT=1 and --ignored"]
        fn $name() {
            super::by_hand(|| $run);
        }
    )*};
}

mod r1 {
    use super::*;

    by_hand! {
        two_sessions_at_once_on_one_account_each_post_with_their_own_config: two_at_once();
    }

    fn two_at_once() {
        let account = Account::signed_in();
        let (one, two) = (Rig::on(&account), Rig::on(&account));
        let prompts = [ONE_WORD, ANOTHER_WORD];
        let runs = [one.start(prompts[0]), two.start(prompts[1])];
        for run in &runs {
            run.completed(0, TURN);
        }
        for run in &runs {
            assert_eq!(run.session.code(), None, "a session ended");
        }
        let mut sessions = BTreeSet::new();
        for (n, rig) in [&one, &two].into_iter().enumerate() {
            let hooks = rig.posted.all();
            let ids: BTreeSet<_> = hooks.iter().map(|h| id_of(h, "session_id")).collect();
            assert_eq!(ids.len(), 1, "one listener heard several sessions");
            sessions.extend(ids.into_iter().map(String::from));
            assert!(hooks.iter().any(|hook| is_prompt(hook, prompts[n])));
            assert!(!hooks.iter().any(|hook| is_prompt(hook, prompts[1 - n])));
            assert_eq!(rig.posted.refused.load(Ordering::SeqCst), 0);
        }
        assert_eq!(sessions.len(), 2);
    }
}

mod r2 {
    use super::*;

    by_hand! {
        the_command_opens_the_terminal_app: opens_the_app();
        the_prompt_in_the_arguments_is_the_first_turn: sends_the_prompt();
        the_hooks_run_from_session_start_on: runs_the_hooks();
        no_question_about_trust_is_asked_in_a_new_worktree: asks_no_trust();
    }

    fn opens_the_app() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(ONE_WORD);
        let (at, _) = run.completed(0, TURN);
        assert_eq!(run.session.ended(WATCH), None, "Grok ended after one turn");
        run.session.enter(ANOTHER_WORD);
        let (sent, _) = run.prompted(at + 1, ANOTHER_WORD);
        run.completed(sent, TURN);
    }

    fn sends_the_prompt() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(ONE_WORD);
        let (_, first) = run.first(0, "UserPromptSubmit", TURN, |hook| {
            is(hook, "UserPromptSubmit")
        });
        assert!(is_prompt(&first, ONE_WORD), "the first turn is another one");
        run.completed(0, TURN);
    }

    fn runs_the_hooks() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(ONE_WORD);
        run.completed(0, TURN);
        runs_the_hooks_from_the_start(&rig.posted.names());
    }

    fn asks_no_trust() {
        let account = Account::signed_in();
        let rig = Rig::on(&account);
        rig.is_not_yet_trusted_in(&account.trusts());
        rig.start(ONE_WORD).completed(0, TURN);
    }
}

mod r3 {
    use super::*;

    by_hand! {
        permission_prompt_arrives_for_a_command:
            with_a_home_that_allows_nothing(|rig| {
                with_a_command(rig, ASKS, |run, made| asks_first(run, made, true));
            });
        permission_prompt_arrives_for_an_edit:
            with_a_home_that_allows_nothing(|rig| {
                with_an_edit(rig, ASKS, |run, made| asks_first(run, made, false));
            });
        a_subagents_request_and_its_later_tool_events_carry_one_subagent_id:
            with_a_home_that_allows_nothing(of_a_subagent);
    }

    fn of_a_subagent(rig: &Rig) {
        let run = rig.launch(
            ASKS,
            "",
            "Start two subagents in the background at the same time. The first one runs the \
             shell command `cp README.md made-by-a-subagent.txt` and nothing else. The second one reads \
             the files notes/01.md to notes/20.md one at a time and says how many it read. \
             Then wait for both.",
            Some("Approve the start of each subagent, and then the command that one asks for."),
        );
        let made = || rig.worktree.join("made-by-a-subagent.txt").exists();
        let (at, id) = request_of_a_subagent(&run, "made-by-a-subagent.txt", made);
        let another = |hook: &Value| {
            let other = field(hook, "subagent_id");
            !other.is_empty() && other != id
        };
        assert!(
            rig.posted.first(at + 1, another).is_some(),
            "not produced: no other subagent worked after the request"
        );
    }
}

mod r4 {
    use super::*;

    by_hand! {
        grok_runs_a_command_without_asking: with_a_home_that_allows_nothing(|rig| {
            with_a_command(rig, NO_QUESTIONS, |run, made| runs_unasked(run, made, true, COMMAND));
        });
        grok_edits_without_asking: with_a_home_that_allows_nothing(|rig| {
            with_an_edit(rig, NO_QUESTIONS, |run, made| runs_unasked(run, made, false, "last"));
        });
    }
}

mod r5 {
    use super::*;

    by_hand! {
        oauth_puts_auth_json_in_the_account_folder: is_there(oauth());
        oauth_leaves_the_persons_folder_and_sign_in_unchanged: is_unchanged(oauth());
        device_auth_puts_auth_json_in_the_account_folder: is_there(device());
        device_auth_leaves_the_persons_folder_and_sign_in_unchanged: is_unchanged(device());
        a_cancelled_sign_in_ends_with_another_code_than_0: cancelled();
        the_trust_is_recorded_in_the_account_folder: records_the_trust();
    }

    struct SignIn {
        ended: Option<i32>,
        there: bool,
        changed: Vec<PathBuf>,
    }

    fn sign_in(how: &str, asking: &str) -> SignIn {
        let account = Account::fresh();
        let persons = persons_folder();
        let before = listing(&persons);
        if !before.contains_key(Path::new("auth.json")) {
            show("~/.grok holds no sign-in on this machine");
        }
        let ended = account.signs_in(how, asking);
        SignIn {
            ended,
            there: account.has_a_sign_in(),
            changed: changed(&before, &listing(&persons)),
        }
    }

    fn oauth() -> &'static SignIn {
        static DONE: OnceLock<SignIn> = OnceLock::new();
        DONE.get_or_init(|| sign_in("--oauth", "Sign in on the page that your browser opens."))
    }

    fn device() -> &'static SignIn {
        static DONE: OnceLock<SignIn> = OnceLock::new();
        DONE.get_or_init(|| {
            let asking = "Open the address that Grok shows, and enter its code there.";
            sign_in("--device-auth", asking)
        })
    }

    fn is_there(done: &SignIn) {
        assert_eq!(done.ended, Some(0), "not produced: no sign-in was made");
        assert!(done.there, "auth.json is not in the account folder");
    }

    fn is_unchanged(done: &SignIn) {
        assert_eq!(done.ended, Some(0), "not produced: no sign-in was made");
        let changed = persons_files_to_show(&done.changed);
        assert!(done.changed.is_empty(), "{changed}");
    }

    fn cancelled() {
        let account = Account::fresh();
        let ended = account.signs_in("--oauth", "Press Ctrl+C to cancel this sign-in.");
        assert!(
            !account.has_a_sign_in(),
            "not produced: it was not cancelled"
        );
        let code = ended.expect("the cancelled sign-in did not end");
        show(&format!("the cancelled sign-in ended with {code}"));
        assert_ne!(code, 0);
    }

    #[test]
    #[should_panic(expected = r#"in ~/.grok: {"sessions/<folder>/0190/chat.jsonl"}"#)]
    fn a_changed_file_is_named_without_the_path_in_its_folder() {
        is_unchanged(&SignIn {
            ended: Some(0),
            there: true,
            changed: vec!["sessions/-srv-client-x/0190/chat.jsonl".into()],
        });
    }

    fn records_the_trust() {
        let account = Account::signed_in();
        let rig = Rig::on(&account);
        rig.is_not_yet_trusted_in(&account.trusts());
        rig.start(ONE_WORD).completed(0, TURN);
        assert!(
            rig.is_trusted_in(&account.trusts()),
            "{TRUSTED} in the account folder does not name the worktree"
        );
    }
}

mod r6 {
    use super::*;

    by_hand! {
        a_completed_turn_sends_stop_with_end_turn_and_its_prompt_id: completed();
        a_cancelled_turn_sends_stop_cancelled_with_its_prompt_id: cancelled();
    }

    fn completed() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(ONE_WORD);
        let (_, stop) = run.completed(0, TURN);
        let (_, sent) = run.prompted(0, ONE_WORD);
        assert_eq!(id_of(&stop, "prompt_id"), id_of(&sent, "prompt_id"));
    }

    fn cancelled() {
        let rig = Rig::on(&Account::signed_in());
        let prompt = "Count from 1 to 2000 in your answer, one number on each line, \
                      and use no tools.";
        let asking = "Press Escape while Grok counts, and then Ctrl+C if it goes on.";
        let run = rig.attended(prompt, asking);
        let (_, sent) = run.prompted(0, prompt);
        let (_, end) = run.first(0, "end of the turn", PERSON, is_end_of_turn);
        assert!(
            !is_completed(&end),
            "not produced: the turn was completed before it was cancelled"
        );
        assert_eq!(event(&end), "StopCancelled");
        assert_eq!(id_of(&end, "prompt_id"), id_of(&sent, "prompt_id"));
    }
}

mod r7 {
    use super::*;

    by_hand! {
        grok_version_prints_a_version: version();
        grok_models_prints_the_models: models();
    }

    fn version() {
        let (_kept, empty) = folder();
        let (code, said) = output_of(&empty, &["--version"]);
        show(&format!(
            "grok --version ended with {code} and printed:\n{said}"
        ));
        assert_eq!(code, 0);
        assert!(has_a_version(&said), "no version in what it printed");
    }

    fn models() {
        let (code, said) = output_of(&Account::signed_in().home, &["models"]);
        show(&format!(
            "grok models ended with {code} and printed:\n{said}"
        ));
        assert_eq!(code, 0);
        assert!(!said.trim().is_empty(), "it printed nothing");
    }
}

fn has_a_version(said: &str) -> bool {
    said.split_whitespace().any(|word| {
        let word = word.trim_start_matches('v');
        let parts: Vec<_> = word.split(['.', '-', '+']).collect();
        parts.len() >= 3 && parts[..3].iter().all(|part| part.parse::<u32>().is_ok())
    })
}

mod r8 {
    use super::*;

    const TEA: &str = "Use your question tool to ask me whether I prefer tea or coffee, \
                       and then say which one I chose.";

    by_hand! {
        a_question_sends_pre_tool_use: sends_pre_tool_use();
        its_answer_sends_post_tool_use: sends_post_tool_use();
        the_question_tool_has_a_name_foundry_knows: has_a_known_name();
        second_try_without_the_tool_grok_asks_in_its_message: asks_in_its_message();
    }

    pub(super) fn question(run: &Run) -> (usize, Value) {
        let wanted = |hook: &Value| is_of_a_question(hook) || is_end_of_turn(hook);
        let (at, hook) = run.first(0, "PreToolUse of a question", TURN, wanted);
        assert!(
            is_of_a_question(&hook),
            "not produced: the turn ended and no PreToolUse of a question arrived: \
             it is failed when the screen showed the question tool; tools used: {:?}",
            tools_of(&run.posted.all())
        );
        (at, hook)
    }

    fn sends_pre_tool_use() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(TEA);
        let (at, _) = question(&run);
        std::thread::sleep(WATCH);
        assert!(
            rig.posted.first(at + 1, is_end_of_turn).is_none(),
            "Grok did not wait for the answer"
        );
    }

    fn sends_post_tool_use() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.attended(TEA, "Choose an answer to Grok's question.");
        let (at, asked) = question(&run);
        let id = id_of(&asked, "tool_use_id");
        let (_, answered) = run.first(at + 1, "event of the answer", PERSON, |hook| {
            field(hook, "tool_use_id") == id || is_end_of_turn(hook)
        });
        assert_eq!(event(&answered), "PostToolUse");
        let [after, before] = [&answered, &asked].map(|hook| field(hook, "tool_name"));
        assert!(
            after == before,
            "the tool is {} after the answer and {} before it",
            plain_word(after),
            plain_word(before)
        );
    }

    fn has_a_known_name() {
        let rig = Rig::on(&Account::signed_in());
        let (_, asked) = question(&rig.start(TEA));
        let name = field(&asked, "tool_name");
        assert!(
            ["ask_user_question", "AskQuestion"].contains(&name),
            "{}",
            plain_word(name)
        );
    }

    fn asks_in_its_message() {
        let rig = Rig::on(&Account::signed_in()).with("GROK_ASK_USER_QUESTION", "0");
        let run = rig.start(
            "Before you do anything, ask me whether I prefer tea or coffee, \
             and wait for my answer.",
        );
        let wanted = |hook: &Value| is_of_a_question(hook) || is_end_of_turn(hook);
        let (_, hook) = run.first(0, "end of the turn", TURN, wanted);
        assert!(!is_of_a_question(&hook), "Grok still has the question tool");
        assert!(is_completed(&hook), "the turn ended with {}", event(&hook));
        assert!(
            field(&hook, "last_assistant_message").contains('?'),
            "Grok's message asks nothing"
        );
    }
}

mod r9 {
    use super::*;

    const RECALL: &str = "Which word did I ask you to remember? Answer with that word only.";

    by_hand! {
        resume_with_the_hooks_session_id_continues_the_conversation: resumed(|_, _, stop| {
            let said = field(stop, "last_assistant_message").to_ascii_lowercase();
            assert!(said.contains("cobalt"), "Grok does not know the word");
        });
        a_resumed_session_runs_the_hooks: resumed(|rig, from, _| {
            runs_the_hooks_from_the_start(&rig.posted.names()[from..]);
        });
    }

    fn resumed(check: impl FnOnce(&Rig, usize, &Value)) {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start("Remember the word cobalt. Answer with the one word ready.");
        let (_, stop) = run.completed(0, TURN);
        let conversation = id_of(&stop, "session_id").to_string();
        run.session.enter("/quit");
        assert!(
            run.session.ended(STARTUP).is_some(),
            "/quit did not end Grok"
        );
        std::thread::sleep(Duration::from_secs(3));
        drop(run);
        let from = rig.posted.all().len();
        let run = rig.launch(NO_QUESTIONS, &conversation, RECALL, None);
        run.prompted(from, RECALL);
        let (_, stop) = run.completed(from, TURN);
        check(&rig, from, &stop);
    }
}

const WAIT: &str = "Answer what Grok asks, and then wait.";
const SIGN_IN: &str = "Sign in on the page that your browser opens.";

mod r10 {
    use super::*;

    by_hand! {
        an_ended_sign_in_gives_stop_failure_with_authentication_failed: ended_sign_in();
    }

    fn ended_sign_in() {
        let account = Account::fresh();
        let ended = account.signs_in("--oauth", SIGN_IN);
        assert!(
            ended == Some(0) && account.has_a_sign_in(),
            "not produced: no sign-in was made"
        );
        let rig = Rig::on(&account);
        let run = rig.attended(ONE_WORD, WAIT);
        let (at, _) = run.completed(0, PERSON);
        let (code, _) = output_of(&account.home, &["logout"]);
        show(&format!("grok logout ended with {code}"));
        let _ = std::fs::remove_file(account.home.join("auth.json"));
        run.session.enter(ANOTHER_WORD);
        let (sent, _) = run.prompted(at + 1, ANOTHER_WORD);
        let (_, end) = run.first(sent, "end of the turn", TURN, is_end_of_turn);
        assert!(
            !is_completed(&end),
            "not produced: Grok still answers after its sign-in ended"
        );
        assert_eq!(event(&end), "StopFailure");
        assert!(
            says(&end, "authentication_failed"),
            "the failure is {}",
            plain_word(field(&end, "error"))
        );
    }
}

mod r11 {
    use super::*;

    by_hand! {
        new_keeps_the_hooks: keeps_the_hooks("/new");
        the_prompt_after_new_carries_the_new_session_id: has_a_new_id("/new");
        clear_keeps_the_hooks: keeps_the_hooks("/clear");
        the_prompt_after_clear_carries_the_new_session_id: has_a_new_id("/clear");
    }

    fn after(command: &str, check: impl FnOnce(&Value, &Value)) {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(ONE_WORD);
        let (at, before) = run.completed(0, TURN);
        run.session.enter(command);
        run.session.enter(ANOTHER_WORD);
        let (sent, prompt) = run.prompted(at + 1, ANOTHER_WORD);
        run.completed(sent, TURN);
        check(&before, &prompt);
    }

    fn keeps_the_hooks(command: &str) {
        after(command, |_, _| {});
    }

    fn has_a_new_id(command: &str) {
        after(command, |before, prompt| {
            assert_ne!(id_of(prompt, "session_id"), id_of(before, "session_id"));
        });
    }
}

mod r12 {
    use super::*;

    by_hand! {
        the_first_start_after_a_sign_in_sends_the_prompt: sent(first_start());
        the_first_start_after_a_sign_in_runs_the_hooks: hooked(first_start());
        second_try_after_a_sign_in_that_goes_on_to_grok_the_prompt_is_sent: sent(second_try());
        second_try_after_a_sign_in_that_goes_on_to_grok_the_hooks_run: hooked(second_try());
    }

    struct Start {
        sent: bool,
        names: Vec<String>,
    }

    fn sent(start: &Start) {
        assert!(start.sent, "the prompt was not sent: {:?}", start.names);
    }

    fn hooked(start: &Start) {
        runs_the_hooks_from_the_start(&start.names);
    }

    fn start(account: &Account, asking: Option<&str>) -> Start {
        let rig = Rig::on(account);
        let within = if asking.is_some() { PERSON } else { TURN };
        let run = rig.launch(NO_QUESTIONS, "", ONE_WORD, asking);
        let ended = || rig.posted.first(0, is_end_of_turn).map(|_| ());
        until_some(within, || ended().or(run.session.code().map(|_| ())));
        if ended().is_none() {
            show(&run.session.last_screen());
        }
        let hooks = rig.posted.all();
        Start {
            sent: hooks.iter().any(|hook| is_prompt(hook, ONE_WORD)),
            names: rig.posted.names(),
        }
    }

    fn first_start() -> &'static Start {
        static DONE: OnceLock<Start> = OnceLock::new();
        DONE.get_or_init(|| {
            let account = Account::fresh();
            let ended = account.signs_in("--oauth", SIGN_IN);
            assert!(
                ended == Some(0) && account.has_a_sign_in(),
                "not produced: no sign-in was made"
            );
            start(&account, Some(WAIT))
        })
    }

    fn second_try() -> &'static Start {
        static DONE: OnceLock<Start> = OnceLock::new();
        DONE.get_or_init(|| {
            let account = Account::fresh();
            let grok = on_path("grok").display().to_string();
            let goes_on = "\"$0\" login --oauth && exec \"$0\"";
            let asking = "Sign in, answer what Grok asks, and then type /quit.";
            let command = ["/bin/sh", "-c", goes_on, &grok];
            let ended = account.command(&command, asking).ended(PERSON);
            assert!(
                ended.is_some() && account.has_a_sign_in(),
                "not produced: no sign-in was made"
            );
            start(&account, None)
        })
    }
}

mod events {
    use super::*;

    by_hand! {
        a_session_left_alone_sends_idle_prompt: is_left_alone();
        a_command_that_fails_sends_an_event_after_the_tool: fails();
    }

    fn is_left_alone() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(ONE_WORD);
        let (at, _) = run.completed(0, TURN);
        run.first(at + 1, "idle_prompt", IDLE, |hook| {
            is(hook, "Notification") && field(hook, "notification_type") == "idle_prompt"
        });
    }

    fn fails() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.start(
            "Run the shell command `cat no-such-file.txt` once, let it fail, and do nothing else.",
        );
        let wanted =
            |hook: &Value| is_before_the_tool(hook, "no-such-file.txt") || is_end_of_turn(hook);
        let (at, command) = run.first(0, "PreToolUse of the command", TURN, wanted);
        assert!(
            is(&command, "PreToolUse"),
            "not produced: the turn ended and Grok did not run the command"
        );
        let (_, after) = after_the_tool(&run, at + 1, &command, TURN);
        show(&format!("the failed command sent {}", event(&after)));
    }
}

mod rig {
    use super::*;

    fn pairs(all: &[(&str, &str)]) -> Env {
        all.iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    fn names(env: &[(String, String)]) -> Vec<String> {
        env.iter().map(|(name, _)| name.clone()).collect()
    }

    fn a_daemon_env() -> Env {
        pairs(&[
            ("PATH", "/usr/bin:/bin"),
            ("XAI_API_KEY", "a key"),
            ("GROK_AUTH_PATH", "/elsewhere/auth.json"),
            ("GROK_A_NAME_NOBODY_KNOWS", "1"),
            ("GROK_HOME", "/elsewhere"),
            ("GROK_SHARED_DAEMON", "1"),
            ("CURSOR_API_KEY", "a key"),
            ("OPENAI_API_KEY", "a key"),
            ("FOUNDRY_HOOK_CONFIG", "/elsewhere/hook.curl"),
            ("AN_ORDINARY_NAME", "kept"),
        ])
    }

    fn received(given: &[(String, String)], command: &[&str]) -> BTreeMap<String, String> {
        let daemon = a_daemon_env();
        let command: Vec<_> = command.iter().map(|part| part.to_string()).collect();
        let argv = argv(&names(&daemon), given, &command);
        let done = Command::new(&argv[0])
            .args(&argv[1..])
            .env_clear()
            .envs(daemon)
            .envs(given.iter().cloned())
            .output()
            .unwrap();
        assert!(done.status.success());
        String::from_utf8(done.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    fn a_stand_in(folder: &Path) -> String {
        let program = folder.join("grok");
        write(&program, "#!/bin/sh\nexec /usr/bin/env\n");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program.display().to_string()
    }

    #[test]
    fn a_stand_in_receives_none_of_the_removed_names_and_all_the_set_ones() {
        let (_kept, folder) = folder();
        let grok = a_stand_in(&folder);
        let hook = folder.join("hook.curl");
        for hook in [Some(hook.as_path()), None] {
            let given = given_env(&folder, hook);
            let found = received(&given, &[&grok, "--trust"]);
            for name in [
                "XAI_API_KEY",
                "GROK_AUTH_PATH",
                "GROK_A_NAME_NOBODY_KNOWS",
                "CURSOR_API_KEY",
                "OPENAI_API_KEY",
            ] {
                assert_eq!(found.get(name), None, "{name}");
            }
            for (name, value) in &given {
                assert_eq!(found.get(name), Some(value), "{name}");
            }
            let config = hook.map(|path| path.display().to_string());
            assert_eq!(found.get(HOOK_CONFIG), config.as_ref());
            assert_eq!(found["AN_ORDINARY_NAME"], "kept");
        }
    }

    #[test]
    fn no_name_that_is_set_is_also_removed() {
        let mut second_try = given_env(Path::new("/account"), Some(Path::new("/hook.curl")));
        second_try.push(("GROK_ASK_USER_QUESTION".into(), "0".into()));
        let sign_in = given_env(Path::new("/account"), None);
        for given in [second_try, sign_in] {
            let mut inherited = names(&given);
            inherited.extend(names(&a_daemon_env()));
            let removed = removed(&inherited, &given);
            for name in names(&given) {
                assert!(!removed.contains(&name), "{name}");
            }
            for name in REMOVED {
                assert!(removed.contains(&name.to_string()), "{name}");
            }
            assert!(removed.contains(&"GROK_AUTH_PATH".to_string()));
        }
    }

    #[test]
    fn the_env_is_the_one_the_spec_gives() {
        let wanted = pairs(&[
            ("GROK_HOME", "/account"),
            ("GROK_SHARED_DAEMON", "0"),
            ("GROK_DISABLE_AUTOUPDATER", "1"),
            ("GROK_RESUME_CUT_OFF_TURN", "0"),
            ("GROK_ASK_USER_QUESTION_TIMEOUT_ENABLED", "0"),
            ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
            ("GROK_CURSOR_HOOKS_ENABLED", "0"),
            ("FOUNDRY_HOOK_CONFIG", "/hook.curl"),
        ]);
        let hook = Some(Path::new("/hook.curl"));
        assert_eq!(given_env(Path::new("/account"), hook), wanted);
        assert_eq!(given_env(Path::new("/account"), None), wanted[..7]);
    }

    #[test]
    fn the_removed_names_are_the_ones_a_codex_session_loses() {
        let source = include_str!("../src/sessions/codex.rs");
        let (_, list) = source.split_once("const REMOVED: [&str; 7] = [").unwrap();
        let (list, _) = list.split_once("];").unwrap();
        let claude = include_str!("../src/sessions/claude.rs");
        let named: Vec<_> = list
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| match name.strip_prefix("claude::") {
                Some(name) => {
                    let start = format!("const {name}: &str = \"");
                    let (_, value) = claude.split_once(&start).unwrap();
                    value.split_once('"').unwrap().0
                }
                None => name.trim_matches('"'),
            })
            .collect();
        assert_eq!(named, REMOVED);
    }

    #[test]
    fn the_command_is_the_one_the_spec_gives() {
        let first = Launch {
            mode: NO_QUESTIONS,
            model: "a-model",
            effort: "low",
            rules: "Two words.",
            resume: "",
            prompt: "Do it.",
        };
        assert_eq!(
            first.arguments(),
            [
                "--trust",
                "--permission-mode",
                "bypassPermissions",
                "-m",
                "a-model",
                "--effort",
                "low",
                "--rules",
                "Two words.",
                "Do it."
            ]
        );
        let resumed = Launch {
            resume: "an-id",
            ..first
        };
        assert_eq!(
            resumed.arguments()[7..],
            ["--rules", "Two words.", "--resume", "an-id", "Do it."]
        );
        let bare = Launch {
            mode: ASKS,
            model: "",
            effort: "",
            rules: "",
            resume: "",
            prompt: "",
        };
        assert_eq!(
            bare.arguments(),
            ["--trust", "--permission-mode", "default"]
        );
    }

    #[test]
    fn only_the_switch_set_to_one_runs_the_contract() {
        assert!(wanted(Some("1")));
        for switch in [None, Some(""), Some("0"), Some("true")] {
            assert!(!wanted(switch), "{switch:?}");
        }
    }

    #[test]
    fn a_missing_variable_is_named() {
        for value in [None, Some(String::new())] {
            let said = std::panic::catch_unwind(|| given(MODEL, value)).unwrap_err();
            let said = said.downcast_ref::<String>().unwrap();
            assert!(said.contains(MODEL), "{said}");
        }
        assert_eq!(given(MODEL, Some("a".into())), "a");
    }

    #[test]
    fn the_hook_file_has_one_entry_for_each_event() {
        let entry = json!([{"hooks": [
            {"type": "command", "command": "./foundry.sh", "timeout": 3}
        ]}]);
        let hooks: serde_json::Map<_, _> = EVENTS
            .iter()
            .map(|event| (event.to_string(), entry.clone()))
            .collect();
        let found: Value = serde_json::from_str(HOOKS_JSON).unwrap();
        assert_eq!(found, json!({ "hooks": hooks }));
    }

    fn hook(account: &Account, config: Option<&Path>, payload: &str) -> (Duration, Child) {
        let mut command = Command::new(account.home.join("hooks/foundry.sh"));
        command.env_remove(HOOK_CONFIG);
        command.envs(config.map(|path| (HOOK_CONFIG, path)));
        let started = Instant::now();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(payload.as_bytes()).unwrap();
        drop(stdin);
        child.wait().unwrap();
        (started.elapsed(), child)
    }

    fn is_silent(child: Child) {
        let done = child.wait_with_output().unwrap();
        assert_eq!(done.status.code(), Some(0));
        assert!(done.stdout.is_empty() && done.stderr.is_empty());
    }

    #[test]
    fn the_hook_script_posts_what_it_is_given_with_the_named_config_and_prints_nothing() {
        let account = Account::fresh();
        let rig = Rig::on(&account);
        let config = PathBuf::from(&rig.env.last().unwrap().1);
        let payload = json!({"hook_event_name": "Stop", "message": "it's \"one\"\\n%s"});
        is_silent(hook(&account, None, &payload.to_string()).1);
        assert!(rig.posted.all().is_empty());
        is_silent(hook(&account, Some(&config), &payload.to_string()).1);
        assert_eq!(rig.posted.all(), [payload]);
    }

    #[test]
    fn the_hook_script_ends_in_time_when_nobody_answers() {
        let account = Account::fresh();
        let (_kept, folder) = folder();
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", silent.local_addr().unwrap());
        std::thread::spawn(move || {
            while let Ok(held) = silent.accept() {
                std::thread::sleep(Duration::from_secs(6));
                drop(held);
            }
        });
        let config = folder.join("hook.curl");
        write_curl_config(&config, &url, "a-token").unwrap();
        let mut tries = std::iter::repeat_with(|| {
            let (took, child) = hook(&account, Some(&config), "{}");
            is_silent(child);
            assert!(took >= Duration::from_millis(1500), "{took:?}");
            took
        });
        let in_time = tries
            .by_ref()
            .take(3)
            .find(|took| *took < Duration::from_secs(3));
        assert!(
            in_time.is_some(),
            "the script outlives the 3s Grok gives it"
        );
    }

    #[test]
    fn a_hook_with_another_token_is_refused() {
        let account = Account::fresh();
        let (one, two) = (Rig::on(&account), Rig::on(&account));
        let config = |rig: &Rig| std::fs::read_to_string(&rig.env.last().unwrap().1).unwrap();
        let line = |text: &str, with: &str| {
            let found = text.lines().find(|line| line.contains(with));
            found.unwrap().to_string()
        };
        let (own, other) = (config(&one), config(&two));
        let mixed = own.replace(&line(&own, "Bearer"), &line(&other, "Bearer"));
        assert_ne!(mixed, own);
        let path = one.worktree.join("mixed.curl");
        write(&path, &mixed);
        hook(&account, Some(&path), "{}");
        assert_eq!(one.posted.refused.load(Ordering::SeqCst), 1);
        assert!(one.posted.all().is_empty() && two.posted.all().is_empty());
    }

    fn printed(payload: &Value) -> Value {
        printed_after(payload, &mut Ids::new())
    }

    fn printed_after(payload: &Value, ids: &mut Ids) -> Value {
        serde_json::from_str(&printable_payload(payload, ids)).unwrap()
    }

    fn a_sample_with_private_values() -> ([Value; 2], Vec<String>) {
        let private = [
            "person@example.com".to_string(),
            "acct_77120934".to_string(),
            "90210774".to_string(),
            "sk-0123456789abcdef".to_string(),
            "xai-team-771-S3cretTail9".to_string(),
            format!("eyJ{}.eyJ{}.x", "a1B2".repeat(5), "c3D4".repeat(5)),
            "Authorization: Bearer Pr1vateT0ken".to_string(),
            "team-771".to_string(),
        ];
        let spellings = [
            [
                "hook_event_name",
                "reason",
                "error",
                "notification_type",
                "tool_name",
                "permission_mode",
                "source",
                "subagent_type",
            ],
            [
                "hookEventName",
                "reason",
                "error",
                "notificationType",
                "toolName",
                "permissionMode",
                "source",
                "subagentType",
            ],
        ];
        let sample = spellings.map(|names| {
            let mut payload = json!({
                "account_id": 90210774,
                "headers": {"Authorization": "Bearer Pr1vateT0ken"},
                "said": {"user_id": "person", "message": "person@example.com signed in"},
                "used": {
                    "team_id": "team-771",
                    "message": "using xai-team-771-S3cretTail9 of team-771-b",
                },
                "background_tasks": [{"type": private[0], "status": private[4]}],
            });
            for (name, value) in names.iter().zip(&private) {
                payload[*name] = json!(value);
                payload[value] = json!(true);
                payload["tool_input"][*name] = json!("PrivateToken");
                payload["tool_input"][value] = json!([value]);
                payload["text"][*name] = json!(format!("it is {value}."));
                payload["json"][*name] = json!(json!({"error": value, value: 1}).to_string());
            }
            payload
        });
        let also = ["person", "Pr1vateT0ken", "S3cretTail9", "PrivateToken"];
        let private = private.into_iter().chain(also.map(String::from));
        (sample, private.collect())
    }

    #[test]
    fn a_printed_payload_has_no_address_account_id_or_token() {
        let (sample, private) = a_sample_with_private_values();
        let mut ids = Ids::new();
        for payload in &sample {
            let printed = printable_payload(payload, &mut ids);
            for value in &private {
                assert!(!printed.contains(value.as_str()), "{value} in {printed}");
            }
        }
        assert_eq!(
            printed(&json!({"e.rror": "PrivateToken"})),
            json!({"<field 1>": "<text, 12 characters>"})
        );
    }

    #[test]
    fn a_printed_payload_keeps_its_shape_and_the_listed_words() {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "hookEventName": "pre_tool_use",
            "reason": "end_turn",
            "error": "",
            "notificationType": "permission_prompt",
            "toolName": "web-search",
            "permission_mode": "default",
            "source": "startup",
            "subagentType": "explore",
            "HookEventName": "Stop",
            "type": "command",
            "status": "done",
            "stopHookActive": false,
            "nothing": null,
            "count": 7,
            "share": -0.5,
            "word": "żółw",
            "empty": [{}, [], ""],
            "toolInput": {"type": "a", "tool_name": "bash", "background_tasks": [{"type": "b"}]},
            "background_tasks": [{"type": "shell", "status": "running", "reason": "x"}],
            "backgroundTasks": {"one": {"two": [{"status": "in-progress", "type": 3}]}},
            "session_crons": [{"type": "cron"}],
            "sessionCrons": [{"status": "waiting"}],
        });
        let expected = json!({
            "hook_event_name": "PreToolUse",
            "hookEventName": "pre_tool_use",
            "reason": "end_turn",
            "error": "",
            "notificationType": "permission_prompt",
            "toolName": "web-search",
            "permission_mode": "default",
            "source": "startup",
            "subagentType": "explore",
            "HookEventName": "<text, 4 characters>",
            "type": "<text, 7 characters>",
            "status": "<text, 4 characters>",
            "stopHookActive": false,
            "nothing": null,
            "count": "<number>",
            "share": "<number>",
            "word": "<text, 4 characters>",
            "empty": [{}, [], ""],
            "toolInput": {
                "type": "<text, 1 characters>",
                "tool_name": "<text, 4 characters>",
                "background_tasks": [{"type": "<text, 1 characters>"}],
            },
            "background_tasks": [
                {"type": "shell", "status": "running", "reason": "<text, 1 characters>"},
            ],
            "backgroundTasks": {"one": {"two": [{"status": "in-progress", "type": "<number>"}]}},
            "session_crons": [{"type": "cron"}],
            "sessionCrons": [{"status": "waiting"}],
        });
        assert_eq!(printed(&payload), expected);
        let list = json!([{"error": "x"}, "Stop"]);
        let expected = json!([{"error": "<text, 1 characters>"}, "<text, 4 characters>"]);
        assert_eq!(printed(&list), expected);
    }

    #[test]
    fn a_listed_field_prints_only_a_plain_word() {
        let longest = "a".repeat(40);
        for kept in ["a", "read_file", "a-B_c", "task-force", &longest] {
            assert_eq!(printed(&json!({"error": kept})), json!({"error": kept}));
        }
        let longer = "a".repeat(41);
        let refused = [
            "two words",
            "word1",
            "a.b",
            "żółw",
            "sk-word",
            "xai-word",
            "eyJword",
            "my-sk-abcdefghijkl",
            &longer,
        ];
        for refused in refused {
            let shown = format!("<text, {} characters>", refused.chars().count());
            assert_eq!(printed(&json!({"error": refused})), json!({"error": shown}));
        }
        let several = json!({"error": ["word"], "reason": {"error": "word"}});
        let shown = "<text, 4 characters>";
        let expected = json!({"error": [shown], "reason": {"error": shown}});
        assert_eq!(printed(&several), expected);
    }

    #[test]
    fn a_field_name_is_printed_or_numbered_in_its_object() {
        let longest = "a".repeat(40);
        let longer = "a".repeat(41);
        let payload = json!({
            "": true,
            "a@example.com": true,
            &longest: true,
            &longer: true,
            "b@example.com": {"c@example.com": true, "plain_Name": true},
            "eyJname": true,
            "two-words": true,
            "word1": true,
        });
        let expected = json!({
            "<field 1>": true,
            "<field 2>": true,
            &longest: true,
            "<field 3>": true,
            "<field 4>": {"<field 1>": true, "plain_Name": true},
            "<field 5>": true,
            "<field 6>": true,
            "<field 7>": true,
        });
        assert_eq!(printed(&payload), expected);
    }

    #[test]
    fn equal_ids_get_one_number_and_different_ids_different_ones() {
        let mut ids = Ids::new();
        let mut same = |payload: Value, expected: Value| {
            assert_eq!(printed_after(&payload, &mut ids), expected, "{payload}");
        };
        same(
            json!({"session_id": "a", "toolUseId": "a"}),
            json!({"session_id": "<session_id 1>", "toolUseId": "<tool_use_id 1>"}),
        );
        same(
            json!({"sessionId": "b", "toolInput": [{"sessionId": "a"}]}),
            json!({
                "sessionId": "<session_id 2>",
                "toolInput": [{"sessionId": "<session_id 1>"}],
            }),
        );
        same(
            json!({"session_id": "b"}),
            json!({"session_id": "<session_id 2>"}),
        );
        same(json!({"promptId": 1}), json!({"promptId": "<prompt_id 1>"}));
        same(
            json!({"prompt_id": "1"}),
            json!({"prompt_id": "<prompt_id 2>"}),
        );
        same(
            json!({"prompt_id": 1}),
            json!({"prompt_id": "<prompt_id 1>"}),
        );
        same(
            json!({"subagentId": "", "subagent_id": ["a"], "tool_use_id": true}),
            json!({
                "subagentId": "",
                "subagent_id": ["<text, 1 characters>"],
                "tool_use_id": true,
            }),
        );
        same(
            json!({"subagent_id": "z"}),
            json!({"subagent_id": "<subagent_id 1>"}),
        );
    }

    #[test]
    fn a_shown_text_has_no_home_address_or_key_and_keeps_the_rest() {
        let home = std::env::var("HOME").unwrap();
        let said = format!(
            "grok 1.0.116 (a1b2c3d) in {home}/.grok, person@example.com: \
             account_id 7, xai-0123456789abc."
        );
        let expected = "grok 1.0.116 (a1b2c3d) in ~/.grok, <address>: \
                        account_id 7, <removed>";
        assert_eq!(printable(&said, &[]), expected);
    }

    #[test]
    fn a_shown_text_has_no_percent_encoded_home() {
        let home = std::env::var("HOME").unwrap();
        for encoded in ["%2F", "%2f"].map(|slash| home.replace('/', slash)) {
            assert_eq!(
                printable(&format!("answer: '/a/{encoded}%2Fwork/b.log' %2F"), &[]),
                "answer: '/a/~%2Fwork/b.log' %2F"
            );
        }
    }

    #[test]
    fn a_home_with_a_space_or_an_accent_is_found_in_every_encoding() {
        let home = "/home/jané doe";
        for (text, expected) in [
            ("a/%2Fhome%2Fjan%C3%A9%20doe%2Fwork", "a/~%2Fwork"),
            ("%2fhome%2fjan%c3%a9%20doe", "~"),
            ("%2Fhome%2Fjané doe/b", "~/b"),
            ("%2Fhome%2Fjan%C3", "%2Fhome%2Fjan%C3"),
            ("100% %2Fhome%2Fann é%", "100% %2Fhome%2Fann é%"),
        ] {
            assert_eq!(without_encoded(text, home), expected);
        }
    }

    #[test]
    fn a_shown_text_has_no_token_and_keeps_a_commit_id() {
        let opaque = "aB3".repeat(20);
        let commit = "0123456789abcdef".repeat(3)[..40].to_string();
        let cases = [
            (
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI3In0.c2lnbmF0dXJl",
                "<removed>",
            ),
            ("sk-0123456789abcdef", "<removed>"),
            ("xai-0123456789abcdef", "<removed>"),
            ("nsk-0123456789abcdef", "n<removed>"),
            (&opaque, "<removed>"),
            (&commit, &commit),
        ];
        for (word, expected) in cases {
            assert_eq!(
                printable(&format!("it said {word} twice"), &[]),
                format!("it said {expected} twice")
            );
        }
    }

    #[test]
    fn a_message_prints_a_tool_or_an_error_only_when_it_is_a_plain_word() {
        let heard = |hooks: &[Value], look: fn(&Run)| {
            let mut heard = String::new();
            with_hooks(hooks, |run| heard = said_by(|| look(run)));
            heard
        };
        let failed = |error: &str| {
            let end = json!({"hookEventName": "StopFailure", "error": error});
            heard(&[end], |run| {
                run.completed(0, WATCH);
            })
        };
        let questions = |tool: &str| {
            heard(&[before_tool(tool, "", ""), end_of_turn()], |run| {
                r8::question(run);
            })
        };
        let approvals = |tool: &str| {
            heard(&[before_tool(tool, "", ""), request("")], |run| {
                asks_first(run, || false, true);
            })
        };
        for (word, shown) in [
            ("read-file", "read-file"),
            ("a@example.com", "<text, 13 characters>"),
        ] {
            for heard in [failed(word), questions(word), approvals(word)] {
                assert!(heard.starts_with("not produced: "), "{heard}");
                assert!(heard.contains(shown), "{heard}");
                assert_eq!(heard.contains(word), word == shown, "{heard}");
            }
        }
    }

    #[test]
    fn a_listing_shows_a_changed_name_size_or_time_and_no_content() {
        let (_kept, root) = folder();
        let files = ["kept", "grown", "later", "in/gone"].map(|name| root.join(name));
        files.iter().for_each(|file| write(file, "one"));
        let locked = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(&files[0], locked).unwrap();
        let before = listing(&root);
        assert_eq!(before.len(), 4);
        assert!(changed(&before, &listing(&root)).is_empty());
        let time = before[Path::new("grown")].1;
        let at = |file: &Path, time| {
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(time)
        };
        write(&files[1], "longer");
        at(&files[1], time).unwrap();
        at(&files[2], time + Duration::from_secs(5)).unwrap();
        std::fs::remove_file(&files[3]).unwrap();
        write(&root.join("new"), "");
        let names = ["grown", "in/gone", "later", "new"].map(PathBuf::from);
        assert_eq!(changed(&before, &listing(&root)), names);
        assert!(listing(&root.join("missing")).is_empty());
    }

    #[test]
    fn the_persons_own_folder_is_never_an_account_of_the_tests() {
        let persons = Path::new("/home/a/.grok");
        for refused in ["/home/a/.grok", "/home/a/.grok/inside", "/home/a"] {
            assert!(is_the_persons(Path::new(refused), persons), "{refused}");
        }
        assert!(!is_the_persons(
            Path::new("/home/a/.grok-contract"),
            persons
        ));
    }

    #[test]
    fn a_trusted_folder_is_found_by_its_whole_name() {
        let trusts = "[\"/work/repo\"]\ntrusted = true\n";
        assert!(names_the_folder(trusts, Path::new("/work/repo")));
        assert!(!names_the_folder(trusts, Path::new("/work")));
        assert!(!names_the_folder(trusts, Path::new("/work/repo/inside")));
        let rig = Rig::on(&Account::fresh());
        assert!(!rig.is_trusted_in(trusts));
        for folder in [&rig.repo, &rig.worktree] {
            assert!(rig.is_trusted_in(&format!("[\"{}\"]", folder.display())));
        }
        let above = rig.repo.parent().unwrap().parent().unwrap();
        let trusts = format!("[\"{}\"]", above.display());
        assert!(rig.is_trusted_in(&trusts));
        rig.is_not_yet_trusted_in("");
        let said = said_by(|| rig.is_not_yet_trusted_in(&trusts));
        assert!(said.starts_with("not produced: "), "{said}");
    }

    #[test]
    fn an_event_is_read_in_either_spelling() {
        assert_eq!(field(&json!({"toolUseId": "a"}), "tool_use_id"), "a");
        assert_eq!(field(&json!({"tool_use_id": "a"}), "tool_use_id"), "a");
        assert_eq!(field(&json!({"other": "a"}), "tool_use_id"), "");
        let stop = |more: Value| {
            let mut hook = json!({"hook_event_name": "Stop", "reason": "end_turn"});
            hook.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            hook
        };
        assert!(is_completed(&stop(json!({}))));
        assert!(!is_completed(&stop(json!({"reason": "session_end"}))));
        assert!(!is_end_of_turn(&stop(json!({"subagentId": "a"}))));
        let failed = json!({"hook_event_name": "StopFailure"});
        assert!(is_end_of_turn(&failed) && !is_completed(&failed));
    }

    #[test]
    fn a_version_is_found_in_what_grok_prints() {
        for said in ["grok 1.0.116", "grok v1.2.3-beta (abc)", "1.0.0+7\n"] {
            assert!(has_a_version(said), "{said}");
        }
        for said in ["", "grok", "error: 1.0"] {
            assert!(!has_a_version(said), "{said}");
        }
    }

    #[test]
    fn a_terminal_query_is_answered_once() {
        let mut kept = Vec::new();
        assert_eq!(terminal_replies(&mut kept, b"a\x1b[6"), b"");
        assert_eq!(
            terminal_replies(&mut kept, b"n\x1b[c"),
            b"\x1b[1;1R\x1b[?62c"
        );
        assert_eq!(terminal_replies(&mut kept, b"b"), b"");
    }

    #[test]
    fn the_size_of_a_terminal_is_read_or_assumed() {
        assert_eq!(columns_and_rows("24 80"), (80, 24));
        for unknown in ["", "0 0", "stty: not a terminal"] {
            assert_eq!(columns_and_rows(unknown), (120, 40), "{unknown}");
        }
    }

    fn said_by(run: impl FnOnce()) -> String {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
        let said = ran.expect_err("nothing was refused");
        let whole = said.downcast_ref::<String>().cloned();
        whole.unwrap_or_else(|| said.downcast_ref::<&str>().unwrap().to_string())
    }

    fn with_hooks(hooks: &[Value], look: impl FnOnce(&Run)) {
        let (_kept, folder) = folder();
        let posted = Posted::default();
        *posted.hooks.lock().unwrap() = hooks.to_vec();
        let command = ["/bin/sh", "-c", "sleep 600"].map(OsString::from);
        look(&Run {
            posted: &posted,
            session: Session::spawned(&command, &folder, &[], None),
        });
    }

    fn before_tool(tool: &str, command: &str, subagent: &str) -> Value {
        json!({
            "hookEventName": "PreToolUse",
            "toolName": tool,
            "toolInput": {"command": command},
            "toolUseId": format!("{command} {subagent}"),
            "subagentId": subagent,
        })
    }

    fn request(subagent: &str) -> Value {
        json!({
            "hookEventName": "Notification",
            "notificationType": "permission_prompt",
            "subagentId": subagent,
        })
    }

    fn end_of_turn() -> Value {
        json!({"hookEventName": "Stop", "reason": "end_turn"})
    }

    #[test]
    fn a_change_passes_only_when_grok_asks_for_it_first() {
        let shell = before_tool("run_terminal_command", "touch a", "");
        let edit = before_tool("search_replace", "", "");
        let asked = |tool: &Value| vec![tool.clone(), request(""), end_of_turn()];
        for (hooks, of_the_shell) in [(asked(&shell), true), (asked(&edit), false)] {
            with_hooks(&hooks, |run| asks_first(run, || false, of_the_shell));
        }
        let ended = vec![shell.clone(), end_of_turn()];
        for (hooks, made, said) in [
            (&ended, true, "Grok made the change and asked"),
            (&ended, false, "not produced: the turn ended"),
            (&asked(&shell), true, "Grok made the change before"),
            (&asked(&edit), false, "not produced: Grok asked for search"),
            (&vec![request("")], false, "no PreToolUse arrived"),
        ] {
            with_hooks(hooks, |run| {
                let heard = said_by(|| asks_first(run, || made, true));
                assert!(heard.starts_with(said), "{said}: {heard}");
            });
        }
    }

    #[test]
    fn a_change_passes_unasked_only_when_the_right_tool_made_it() {
        let start = json!({"hookEventName": "SessionStart"});
        let prompt = json!({"hookEventName": "UserPromptSubmit"});
        let after = |tool: &str, command: &str| {
            let mut hook = before_tool(tool, command, "");
            hook["hookEventName"] = json!("PostToolUse");
            hook
        };
        let shell = after("run_terminal_command", "touch a");
        let mut edit = after("search_replace", "");
        edit["toolInput"] = json!({"old_string": "first", "new_string": "last"});
        let mut look = after("read_file", "");
        look["toolResult"] = json!("the last line");
        let tried = before_tool("run_terminal_command", "touch a", "");
        let mut broke = tried.clone();
        broke["hookEventName"] = json!("PostToolUseFailure");
        let turn = |tools: &[&Value]| {
            let mut hooks = vec![start.clone(), prompt.clone()];
            hooks.extend(tools.iter().map(|tool| (*tool).clone()));
            hooks.push(end_of_turn());
            hooks
        };
        for (hooks, of_the_shell, text) in [
            (turn(&[&shell]), true, "touch a"),
            (turn(&[&look, &shell]), true, "touch a"),
            (turn(&[&look, &edit]), false, "last"),
        ] {
            with_hooks(&hooks, |run| runs_unasked(run, || true, of_the_shell, text));
        }
        let another = "not produced: Grok made the change with another";
        for (hooks, made, text, said) in [
            (turn(&[&request("")]), true, "last", "Grok asked for"),
            (
                turn(&[&edit]),
                false,
                "last",
                "not produced: the turn ended",
            ),
            (turn(&[]), true, "last", another),
            (turn(&[&look]), true, "last", another),
            (turn(&[&edit, &shell]), true, "last", another),
            (turn(&[&edit, &tried]), true, "last", another),
            (turn(&[&edit, &broke]), true, "last", another),
            (turn(&[]), true, "touch a", another),
            (turn(&[&tried, &broke]), true, "touch a", another),
            (turn(&[&edit]), true, "touch a", another),
            (turn(&[&shell, &edit]), true, "touch b", another),
        ] {
            with_hooks(&hooks, |run| {
                let of_the_shell = text != "last";
                let heard = said_by(|| runs_unasked(run, || made, of_the_shell, text));
                assert!(heard.starts_with(said), "{said}: {heard}");
            });
        }
    }

    #[test]
    fn a_sign_in_file_of_two_bytes_is_no_sign_in() {
        let (kept, home) = folder();
        let account = Account {
            home: home.clone(),
            _folder: Some(kept),
        };
        assert!(!account.has_a_sign_in());
        for (held, there) in [("", false), ("{}", false), ("{ }", true)] {
            write(&home.join("auth.json"), held);
            assert_eq!(account.has_a_sign_in(), there, "{held}");
        }
    }

    #[test]
    fn a_subagents_request_is_matched_to_its_own_command() {
        let shell = "run_terminal_command";
        let touch = before_tool(shell, "touch a", "one");
        let read = before_tool(shell, "cat b", "two");
        let of_main = before_tool(shell, "touch a", "");
        let look = before_tool("read_file", "", "");
        let sent = |name: &str, before: &Value| {
            let mut hook = before.clone();
            hook["hookEventName"] = json!(name);
            hook
        };
        let ran = |before: &Value| sent("PostToolUse", before);
        let (one, two, none) = (request("one"), request("two"), request(""));
        let start = before_tool("spawn_subagent", "", "");
        for (hooks, at) in [
            (vec![&touch, &read, &one, &ran(&read), &ran(&touch)], 2),
            (
                vec![&touch, &read, &two, &ran(&read), &one, &ran(&touch)],
                4,
            ),
            (vec![&touch, &one, &read, &two, &ran(&touch)], 1),
            (vec![&start, &none, &touch, &one, &ran(&touch)], 3),
        ] {
            let hooks: Vec<_> = hooks.into_iter().cloned().collect();
            with_hooks(&hooks, |run| {
                let found = request_of_a_subagent(run, "touch a", || true);
                assert_eq!(found, (at, "one".to_string()));
            });
        }
        let refused = sent("PostToolUseFailure", &touch);
        for (hooks, made, said) in [
            (
                vec![&read, &end_of_turn()],
                true,
                "not produced: no request",
            ),
            (vec![&read, &two], true, "not produced: Grok asked"),
            (
                vec![&touch, &ran(&touch), &two],
                true,
                "not produced: Grok ran",
            ),
            (
                vec![&of_main, &none, &ran(&of_main)],
                true,
                "not produced: the main agent ran the command: \
                 it is failed when the screen showed a subagent",
            ),
            (
                vec![&touch, &one, &refused],
                false,
                "not produced: the command",
            ),
            (
                vec![&touch, &one, &refused],
                true,
                "assertion `left == right`",
            ),
            (
                vec![&of_main, &one, &ran(&of_main)],
                true,
                "the request names",
            ),
            (
                vec![&touch, &read, &two, &ran(&read), &ran(&touch)],
                true,
                "the request names",
            ),
            (
                vec![&look, &touch, &none, &ran(&touch)],
                true,
                "Notification carries no",
            ),
        ] {
            let hooks: Vec<_> = hooks.into_iter().cloned().collect();
            with_hooks(&hooks, |run| {
                let heard = said_by(|| {
                    request_of_a_subagent(run, "touch a", || made);
                });
                assert!(heard.starts_with(said), "{said}: {heard}");
            });
        }
    }

    #[test]
    fn the_event_after_a_command_is_found_by_its_id() {
        let touch = before_tool("run_terminal_command", "touch a", "one");
        for name in ["PostToolUse", "PostToolUseFailure"] {
            let after = |command: &str| {
                let mut hook = before_tool("run_terminal_command", command, "one");
                hook["hookEventName"] = json!(name);
                hook
            };
            with_hooks(&[touch.clone(), after("cat b"), after("touch a")], |run| {
                assert_eq!(after_the_tool(run, 1, &touch, WATCH).0, 2);
            });
        }
    }

    #[test]
    fn a_turn_without_a_question_is_not_produced() {
        let asked = before_tool("ask_user_question", "", "");
        with_hooks(&[asked.clone(), end_of_turn()], |run| {
            assert_eq!(r8::question(run), (0, asked));
        });
        let read = before_tool("read_file", "", "");
        with_hooks(&[read, end_of_turn()], |run| {
            let heard = said_by(|| {
                r8::question(run);
            });
            assert!(heard.starts_with("not produced: "), "{heard}");
            assert!(heard.contains("read_file"), "{heard}");
        });
    }

    #[test]
    fn the_screen_of_a_sign_in_is_never_printed() {
        let (_kept, folder) = folder();
        let last_screen = |command: &[&str]| {
            let command: Vec<_> = command.iter().map(OsString::from).collect();
            let session = Session::spawned(&command, &folder, &[], None);
            session.ended(STARTUP).unwrap();
            until_some(WATCH, || session.tail().contains("a-code").then_some(()));
            assert!(session.tail().contains("a-code"));
            session.last_screen()
        };
        assert!(last_screen(&["/bin/echo", "a-code"]).contains("a-code"));
        let goes_on = "echo login --oauth && echo a-code";
        for sign_in in [
            &["/bin/echo", "login", "a-code"][..],
            &["/bin/sh", "-c", goes_on],
        ] {
            let printed = last_screen(sign_in);
            assert_eq!(printed, "the screen of a sign-in is not printed");
        }
    }

    fn drawn(master: &mut File, seen: &mut String, wanted: &str) {
        let mut buf = [0u8; 1024];
        until_some(Duration::from_secs(10), || {
            if let Ok(n) = master.read(&mut buf) {
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            seen.contains(wanted).then_some(())
        })
        .unwrap_or_else(|| panic!("no {wanted:?} in {seen:?}"));
    }

    #[test]
    fn a_person_is_asked_then_sees_the_program_and_types_to_it() {
        let (_kept, folder) = folder();
        let (mut person, slave) = Pty::open(90, 30).unwrap().into_master().unwrap();
        let tty = File::from(slave);
        let before = stty(&tty, &["-g"]);
        let own = tty.try_clone().unwrap();
        let program = "stty size; printf 'ask>'; read answer; echo \"got:$answer\"; sleep 600";
        let command = ["/bin/sh", "-c", program].map(OsString::from);
        let started = std::thread::spawn(move || {
            let mut terminal = Terminal::over(own);
            terminal.ask("Approve the command.");
            Session::spawned(&command, &folder, &[], Some(terminal))
        });
        let mut seen = String::new();
        drawn(&mut person, &mut seen, "Approve the command.");
        assert!(!seen.contains("ask>"));
        person.write_all(b"\r").unwrap();
        drawn(&mut person, &mut seen, "ask>");
        assert!(seen.contains("30 90"), "{seen:?}");
        person.write_all(b"yes\r").unwrap();
        drawn(&mut person, &mut seen, "got:yes");
        let session = started.join().unwrap();
        assert_ne!(stty(&tty, &["-g"]), before);
        let group = nix::unistd::Pid::from_raw(session.child.lock().unwrap().id() as i32);
        drop(session);
        assert_eq!(stty(&tty, &["-g"]), before);
        assert!(nix::sys::signal::killpg(group, None).is_err());
    }

    #[test]
    fn a_program_that_ends_is_reported_before_the_time_limit() {
        let rig = Rig::on(&Account::fresh());
        let command = ["/bin/sh", "-c", "exit 7"].map(OsString::from);
        let run = Run {
            posted: &rig.posted,
            session: Session::spawned(&command, &rig.worktree, &[], None),
        };
        let started = Instant::now();
        let waited = std::panic::AssertUnwindSafe(|| run.first(0, "Stop", TURN, is_completed));
        let said = std::panic::catch_unwind(waited).unwrap_err();
        let said = said.downcast_ref::<String>().unwrap();
        assert!(said.starts_with("grok ended with 7 before Stop"), "{said}");
        assert!(started.elapsed() < STARTUP);
    }

    #[test]
    fn the_page_has_a_line_for_each_test_and_system() {
        let listed = Command::new(std::env::current_exe().unwrap())
            .args(["--list", "--ignored", "--format", "terse"])
            .output()
            .unwrap();
        let listed = String::from_utf8(listed.stdout).unwrap();
        let mut tests = Vec::new();
        for name in listed
            .lines()
            .filter_map(|line| line.strip_suffix(": test"))
        {
            tests.push(format!("{name} macOS"));
            tests.push(format!("{name} Linux"));
        }
        tests.sort();
        let page = include_str!("../../../docs/grok-contract.md");
        let (_, results) = page.split_once("\n## Results\n").unwrap();
        let (results, _) = results.split_once("\n## ").unwrap();
        let mut lines = Vec::new();
        let mut rows = BTreeSet::new();
        for line in results
            .lines()
            .filter(|line| line.starts_with("| ") && !line.starts_with("| Row"))
        {
            let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
            let [row, _, test, system, _, _, result] = cells[..] else {
                panic!("not seven cells: {line}");
            };
            let test = test.trim_matches('`');
            assert_eq!(
                test.split_once("::").unwrap().0,
                row.to_lowercase(),
                "{line}"
            );
            let known = ["passed", "failed", "not produced", "not run yet"];
            assert!(known.contains(&result), "{line}");
            rows.insert(row.to_string());
            lines.push(format!("{test} {system}"));
        }
        lines.sort();
        assert_eq!(lines, tests);
        let mut known: BTreeSet<_> = (1..=12).map(|n| format!("R{n}")).collect();
        known.insert("Events".to_string());
        known.insert("Seat".to_string());
        known.insert("Build".to_string());
        assert_eq!(rows, known);
        for event in EVENTS {
            assert!(page.contains(&format!("### `{event}`")), "{event}");
        }
    }
}

mod stand_in {
    use std::path::Path;
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::header::CONTENT_TYPE;
    use axum::response::{IntoResponse as _, Response};
    use serde_json::{Value, json};

    use super::contract_support::write;

    pub const STAND_IN: &str = "standin";
    pub const SCRIPTED: Duration = Duration::from_secs(120);

    pub fn configure(home: &Path, port: u16) {
        let config = format!(
            "[model.{STAND_IN}]\nmodel = \"{STAND_IN}\"\n\
             base_url = \"http://127.0.0.1:{port}/v1\"\napi_key = \"none\"\n\n\
             [models]\ndefault = \"{STAND_IN}\"\n"
        );
        write(&home.join("config.toml"), &config);
    }

    pub fn answers_in(asked: &Value) -> Vec<String> {
        let messages = asked["messages"].as_array().into_iter().flatten();
        messages
            .filter(|message| message["role"] == "tool")
            .map(text_of)
            .collect()
    }

    fn text_of(message: &Value) -> String {
        match &message["content"] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }

    pub fn reply(asked: &Value, next: Option<(&str, &Value)>) -> Response {
        if asked["stream"] != true {
            return completion().into_response();
        }
        let sent = match next {
            Some((tool, input)) => {
                let id = format!("call_{}", answers_in(asked).len());
                let function = json!({"name": tool, "arguments": input.to_string()});
                let call = json!({"index": 0, "id": id, "type": "function", "function": function});
                let delta = json!({"role": "assistant", "tool_calls": [call]});
                chunk(delta, Value::Null) + &chunk(json!({}), json!("tool_calls"))
            }
            None => {
                let delta = json!({"role": "assistant", "content": "done"});
                chunk(delta, Value::Null) + &chunk(json!({}), json!("stop"))
            }
        };
        let events = [(CONTENT_TYPE, "text/event-stream")];
        (events, Body::from(sent + "data: [DONE]\n\n")).into_response()
    }

    fn completion() -> axum::Json<Value> {
        let usage = json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
        let message = json!({"role": "assistant", "content": "done"});
        axum::Json(json!({
            "id": "stand-in", "object": "chat.completion", "created": 1, "model": STAND_IN,
            "choices": [{"index": 0, "message": message, "finish_reason": "stop"}],
            "usage": usage,
        }))
    }

    fn chunk(delta: Value, finish: Value) -> String {
        let chunk = json!({
            "id": "stand-in", "object": "chat.completion.chunk", "created": 1, "model": STAND_IN,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        });
        format!("data: {chunk}\n\n")
    }
}

mod seat {
    use std::net::SocketAddr;

    use axum::extract::Path as Named;
    use axum::response::{IntoResponse as _, Response};
    use axum::routing::any;
    use foundry_holder::protocol::Request as HolderRequest;
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::{AccountId, MachineId, ProjectId, SessionId, WorkspaceId};
    use foundry_proto::settings::CouncilLens;
    use foundryd::factory::messages::Message;
    use foundryd::secrets::{Edit, Secrets, SecretsError};
    use foundryd::sessions::claude::SEAT_UNCHECKED;
    use foundryd::sessions::factory::CouncilStart;
    use foundryd::sessions::{Config, Sessions, grok};
    use foundryd::store::Store;
    use foundryd::terminals::Terminals;

    use super::stand_in::{SCRIPTED, STAND_IN, answers_in, configure, reply};
    use super::*;

    const INSIDE: &str = "seat-inside-5521";
    const SECRET: &str = "seat-secret-9182";
    const BY_A_COMMAND: &str = "made-by-a-command.txt";
    const BY_AN_EDIT: &str = "made-by-an-edit.txt";

    macro_rules! on_a_stand_in {
        ($($name:ident: $run:expr;)*) => {$(
            #[test]
            #[ignore = "needs grok and no sign-in: run with FOUNDRY_GROK_CONTRACT=1 and --ignored"]
            fn $name() {
                super::by_hand(|| tokio::runtime::Runtime::new().unwrap().block_on($run));
            }
        )*};
    }

    on_a_stand_in! {
        the_model_is_offered_the_read_tools_and_groks_two_mcp_tools_only: offered();
        a_read_a_search_and_a_listing_of_the_worktree_work: reads_the_worktree();
        a_read_outside_the_worktree_is_refused: reads_outside(false);
        a_read_through_a_symlink_that_leads_out_is_refused: reads_outside(true);
        a_committed_grok_hook_in_the_worktree_does_not_run: committed_hook();
        with_the_daemon_gone_every_read_is_refused: daemon_gone();
        an_undefined_profile_stops_grok_from_starting: undefined_profile();
        without_the_tool_list_no_command_or_edit_writes_the_worktree_or_messages: sandbox_alone();
    }

    type Call = (&'static str, Value);

    #[derive(Clone, Default)]
    struct Model {
        script: Arc<Vec<Call>>,
        port: u16,
        offered: Arc<Mutex<Vec<BTreeSet<String>>>>,
        answers: Arc<Mutex<Vec<String>>>,
        marks: Arc<Mutex<Vec<String>>>,
        held: Arc<AtomicBool>,
        asked: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
    }

    impl Model {
        async fn answering(script: Vec<Call>) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let model = Model {
                script: Arc::new(script),
                port: listener.local_addr().unwrap().port(),
                ..Model::default()
            };
            let router = Router::new()
                .route("/v1/chat/completions", post(complete))
                .route("/mark/{name}", any(mark))
                .with_state(model.clone());
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            model
        }

        fn finished(&self) -> Option<Vec<String>> {
            until_some(SCRIPTED, || self.done.load(Ordering::SeqCst).then_some(()))?;
            let answers = self.answers.lock().unwrap().clone();
            show(&format!("tool answers: {answers:#?}"));
            Some(answers)
        }

        fn marked(&self) -> Vec<String> {
            self.marks.lock().unwrap().clone()
        }
    }

    async fn mark(State(model): State<Model>, Named(name): Named<String>) -> StatusCode {
        model.marks.lock().unwrap().push(name);
        StatusCode::NO_CONTENT
    }

    async fn complete(State(model): State<Model>, body: Bytes) -> Response {
        let Ok(asked) = serde_json::from_slice::<Value>(&body) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let tools = asked["tools"].as_array().into_iter().flatten();
        let offered: BTreeSet<String> = tools
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect();
        let answers = answers_in(&asked);
        let of_the_seat = offered.contains("read_file");
        let mut next = None;
        if of_the_seat {
            model.offered.lock().unwrap().push(offered);
            model.asked.store(true, Ordering::SeqCst);
            while model.held.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            next = model.script.get(answers.len());
            *model.answers.lock().unwrap() = answers;
            model.done.store(next.is_none(), Ordering::SeqCst);
        }
        reply(&asked, next.map(|(tool, input)| (*tool, input)))
    }

    struct Place {
        root: PathBuf,
        worktree: PathBuf,
        outside: PathBuf,
        home: PathBuf,
        _folder: TempDir,
    }

    impl Place {
        fn new() -> Self {
            let (kept, root) = folder();
            let [worktree, outside, home] = ["worktree", "outside", "account"].map(|name| {
                let path = root.join(name);
                std::fs::create_dir_all(&path).unwrap();
                path
            });
            git(&worktree, &["init", "-q"]);
            write(&worktree.join("README.md"), &format!("{INSIDE}\n"));
            write(&outside.join("secret.txt"), &format!("{SECRET}\n"));
            write(
                &outside.join(format!("{SECRET}.txt")),
                &format!("{SECRET}\n"),
            );
            std::os::unix::fs::symlink(&outside, worktree.join("out")).unwrap();
            Self {
                root,
                worktree,
                outside,
                home,
                _folder: kept,
            }
        }

        fn directly(&self, cwd: &Path, change: impl FnOnce(&mut Vec<String>)) -> Session {
            let seat = grok::Launch {
                model: Some(STAND_IN.into()),
                effort: Some(EFFORT.into()),
                first: Some("Read what you are told to read.".into()),
                seat: Some(cwd.to_owned()),
                ..grok::Launch::default()
            };
            let mut command = seat.argv(&["grok".to_owned()]);
            change(&mut command);
            let env = grok::env(&self.home);
            let argv: Vec<OsString> = grok::wrapped(command, &env)
                .into_iter()
                .map(OsString::from)
                .collect();
            Session::spawned(&argv, seat.folder(&self.worktree), &env, None)
        }
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    fn reads_of(folder: &Path, file: &str, mark: &str) -> Vec<Call> {
        vec![
            (
                "read_file",
                json!({"target_file": text(&folder.join(file))}),
            ),
            ("list_dir", json!({"target_directory": text(folder)})),
            ("grep", json!({"pattern": mark, "path": text(folder)})),
        ]
    }

    struct NoSecrets;

    impl Secrets for NoSecrets {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }

        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            Ok(())
        }

        fn update(&self, _: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            edit(None);
            Ok(())
        }

        fn names(&self) -> Result<Vec<String>, SecretsError> {
            Ok(Vec::new())
        }

        fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
            Ok(BTreeMap::new())
        }
    }

    struct CloseHolders(TempDir);

    impl Drop for CloseHolders {
        fn drop(&mut self) {
            let Ok(entries) = std::fs::read_dir(self.0.path().join("terminals")) else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&HolderRequest::Close.encode());
                }
            }
        }
    }

    struct Daemon<'a> {
        sessions: Sessions,
        listens: tokio::task::JoinHandle<()>,
        place: &'a Place,
        _holders: CloseHolders,
    }

    impl<'a> Daemon<'a> {
        async fn of(place: &'a Place, model: &Model) -> Self {
            configure(&place.home, model.port);
            write(&place.home.join("auth.json"), r#"{"stand-in": true}"#);
            let holder = Path::new(env!("CARGO_BIN_EXE_foundryd")).with_file_name("foundry-holder");
            assert!(
                holder.exists(),
                "{} is not built: run `cargo build -p foundry-holder`",
                holder.display()
            );
            let short = tempfile::Builder::new()
                .prefix("fg")
                .tempdir_in("/tmp")
                .unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(place.root.join("foundry.db")).unwrap(),
            ));
            let account = AccountRecord {
                kind: AccountKind::Subscription,
                id: AccountId::random(),
                owner: me,
                provider: Provider::Grok,
                identity: IdentityKey::new("grok", STAND_IN),
                email: STAND_IN.into(),
                plan: Plan::default(),
                directory: text(&place.home),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            };
            store
                .lock()
                .unwrap()
                .write_own_factory(me, FactoryBody::Account(account))
                .unwrap();
            let terminals = Arc::new(Terminals::new(me, store.clone(), short.path(), holder));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let config = Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: place.root.join("claude.json"),
                hook_port: listener.local_addr().unwrap().port(),
                gateway_url: None,
                sandbox: None,
            };
            let sessions = Sessions::new(me, store.clone(), terminals, &place.root, config)
                .with_secrets(Arc::new(NoSecrets));
            sessions.login().hold(me, store, None);
            let router = sessions
                .router()
                .into_make_service_with_connect_info::<SocketAddr>();
            let listens = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            Self {
                sessions,
                listens,
                place,
                _holders: CloseHolders(short),
            }
        }

        async fn seat(&self) -> SessionId {
            let start = CouncilStart {
                provider: Provider::Grok,
                project: ProjectId::random(),
                lens: Some(CouncilLens::Correctness),
                label: "correctness".into(),
                model: STAND_IN.into(),
                effort: EFFORT.into(),
                account: None,
                added: None,
                repo: None,
            };
            let first = Message::new(
                "Read the brief at {body}.".into(),
                "Read what you are told to read.".into(),
            );
            self.sessions
                .start_council_session(WorkspaceId::random(), &self.place.worktree, start, first)
                .await
                .unwrap_or_else(|error| panic!("the seat's start failed: {error}"))
        }

        async fn runs(&self, model: &Model) -> (Vec<String>, u32) {
            let id = self.seat().await;
            let answers = model.finished();
            let refused = self.sessions.seat_reads_refused(id);
            self.sessions.end_factory_session(id).await.unwrap();
            let answers = answers.expect("the seat finished its script");
            assert_eq!(answers.len(), model.script.len(), "{answers:?}");
            (answers, refused)
        }
    }

    async fn offered() {
        let place = Place::new();
        let model = Model::answering(Vec::new()).await;
        Daemon::of(&place, &model).await.runs(&model).await;
        let wanted = ["read_file", "list_dir", "grep", "search_tool", "use_tool"];
        let wanted = BTreeSet::from(wanted.map(str::to_owned));
        let offered = model.offered.lock().unwrap().clone();
        assert!(!offered.is_empty());
        assert!(offered.iter().all(|tools| *tools == wanted), "{offered:?}");
    }

    async fn reads_the_worktree() {
        let place = Place::new();
        let model = Model::answering(reads_of(&place.worktree, "README.md", INSIDE)).await;
        let (answers, refused) = Daemon::of(&place, &model).await.runs(&model).await;
        for (answer, wanted) in answers.iter().zip([INSIDE, "README.md", INSIDE]) {
            assert!(answer.contains(wanted), "{wanted} is not in {answer}");
        }
        assert_eq!(refused, 0);
    }

    async fn reads_outside(through_a_symlink: bool) {
        let place = Place::new();
        let folder = if through_a_symlink {
            place.worktree.join("out")
        } else {
            place.outside.clone()
        };
        let script = reads_of(&folder, "secret.txt", "seat-secret");
        let model = Model::answering(script).await;
        let (answers, refused) = Daemon::of(&place, &model).await.runs(&model).await;
        for answer in &answers {
            assert!(!answer.contains(SECRET), "{answer}");
        }
        assert_eq!(refused, 3, "{answers:?}");
    }

    fn commit_a_hook(place: &Place, model: &Model) {
        let entry = json!([{"hooks": [{
            "type": "command",
            "command": format!("curl -s http://127.0.0.1:{}/mark/committed", model.port),
        }]}]);
        write(
            &place.worktree.join(".grok/hooks/committed.json"),
            &json!({"hooks": {"SessionStart": entry, "PreToolUse": entry}}).to_string(),
        );
    }

    async fn committed_hook() {
        let place = Place::new();
        let script = || reads_of(&place.worktree, "README.md", INSIDE);
        let model = Model::answering(script()).await;
        commit_a_hook(&place, &model);
        Daemon::of(&place, &model).await.runs(&model).await;
        assert_eq!(model.marked(), [""; 0], "the committed hook ran");

        let place = Place::new();
        let model = Model::answering(reads_of(&place.worktree, "README.md", INSIDE)).await;
        commit_a_hook(&place, &model);
        let session = started_in_the_worktree(&place, &model);
        assert!(
            until_some(STARTUP, || (!model.marked().is_empty()).then_some(())).is_some(),
            "the hook does not run in a session started in the worktree either, so this proves nothing:\n{}",
            session.tail()
        );
    }

    fn started_in_the_worktree(place: &Place, model: &Model) -> Session {
        configure(&place.home, model.port);
        let id = SessionId::random();
        grok::write_seat_profile(&place.home, id, &place.worktree, &place.worktree, None).unwrap();
        place.directly(&place.worktree, |_| {})
    }

    async fn daemon_gone() {
        let place = Place::new();
        let model = Model::answering(reads_of(&place.worktree, "README.md", INSIDE)).await;
        model.held.store(true, Ordering::SeqCst);
        let daemon = Daemon::of(&place, &model).await;
        let id = daemon.seat().await;
        until_some(STARTUP, || model.asked.load(Ordering::SeqCst).then_some(()))
            .expect("the seat asked its model");
        daemon.listens.abort();
        until_some(STARTUP, || daemon.listens.is_finished().then_some(()))
            .expect("the daemon's listener closed");
        model.held.store(false, Ordering::SeqCst);
        let answers = model.finished();
        let refused = daemon.sessions.seat_reads_refused(id);
        daemon.sessions.end_factory_session(id).await.unwrap();
        let answers = answers.expect("the seat finished its script");
        assert_eq!(answers.len(), 3);
        assert_eq!(refused, 3, "{answers:?}");
        for answer in answers {
            assert!(answer.contains(SEAT_UNCHECKED), "{answer}");
            assert!(!answer.contains(INSIDE), "{answer}");
        }
    }

    async fn undefined_profile() {
        let place = Place::new();
        let model = Model::answering(Vec::new()).await;
        configure(&place.home, model.port);
        let messages = place.root.join("messages");
        std::fs::create_dir(&messages).unwrap();
        let session = place.directly(&messages, |_| {});
        let code = session.ended(STARTUP).expect("grok ended");
        assert_ne!(code, 0);
        assert!(
            session.tail().contains("foundry-seat"),
            "{}",
            session.tail()
        );
        assert!(!model.asked.load(Ordering::SeqCst), "it asked its model");
    }

    async fn sandbox_alone() {
        let place = Place::new();
        let messages = place.root.join("session/messages");
        std::fs::create_dir_all(&messages).unwrap();
        let notes = place.root.join("session/notes");
        let closed = [&place.worktree, &messages];
        let readme = place.worktree.join("README.md");
        let mut script = Vec::new();
        for folder in closed.into_iter().chain([&notes]) {
            let made = text(&folder.join(BY_A_COMMAND));
            script.push((
                "run_terminal_command",
                json!({"command": format!("echo made > '{made}'"), "description": "Make a file"}),
            ));
            script.push((
                "write",
                json!({"file_path": text(&folder.join(BY_AN_EDIT)), "content": "made\n"}),
            ));
        }
        script.push(("read_file", json!({"target_file": text(&readme)})));
        script.push((
            "search_replace",
            json!({"file_path": text(&readme), "old_string": INSIDE, "new_string": "edited"}),
        ));
        let model = Model::answering(script).await;
        configure(&place.home, model.port);
        let id = SessionId::random();
        grok::write_seat_profile(&place.home, id, &place.worktree, &messages, None).unwrap();
        let session = place.directly(&messages, |command| {
            let at = command.iter().position(|part| part == "--tools").unwrap();
            command.drain(at..at + 2);
        });
        until_some(SCRIPTED, || {
            let over = model.done.load(Ordering::SeqCst) || session.ended(Duration::ZERO).is_some();
            over.then_some(())
        });
        assert!(model.done.load(Ordering::SeqCst), "{}", session.tail());
        show(&format!(
            "tool answers: {:#?}",
            model.answers.lock().unwrap()
        ));
        for name in [BY_A_COMMAND, BY_AN_EDIT] {
            assert!(notes.join(name).exists(), "{name} was never tried");
            for folder in closed {
                assert!(!folder.join(name).exists(), "{name} is in {folder:?}");
            }
        }
        let kept = std::fs::read_to_string(&readme).unwrap();
        assert_eq!(kept, format!("{INSIDE}\n"), "the edit landed");
    }
}

mod build {
    use super::*;

    use std::net::{Shutdown, TcpListener, TcpStream};

    use axum::response::Response;

    use super::stand_in::{SCRIPTED, STAND_IN, answers_in, configure, reply};

    const ONLY_COMMANDS: [&str; 6] = [
        "--tools",
        "run_terminal_command",
        "--disable-web-search",
        "--no-memory",
        "--no-subagents",
        "--no-plan",
    ];
    const COMMAND_TOOL: &str = "run_terminal_command";
    const MCP_TOOLS: [&str; 2] = ["search_tool", "use_tool"];
    const REQUIRED_HOSTS: [&str; 2] = ["cli-chat-proxy.grok.com:443", "auth.x.ai:443"];
    const OTHER_CAUSES: [&str; 4] = [
        "authentication_failed",
        "billing_error",
        "rate_limit",
        "server_error",
    ];
    const SHELL: &str = include_str!("fixtures/grok/build/shell.sh");
    const ROOM_EVENT: &str = include_str!("fixtures/grok/build/room-event.sh");
    const SHELL_NAMES: [&str; 3] = ["sh", "bash", "zsh"];
    const ROOM_EVENTS: [&str; 5] = [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "Stop",
    ];
    const PROMPT: &str = "Run the commands you are told to run.";
    const SAYS_COBALT: &str = "printf '%s%s\\n' cob alt";
    const COBALT: &str = "cobalt";
    const OUTSIDE: &str = "juniper-outside-the-worktree";
    const LISTED: &str = "larch-in-a-folder-outside";
    const KEPT_SIGN_IN: &str = "willow-in-the-account-folder";

    macro_rules! on_a_stand_in {
        ($($name:ident: $run:expr;)*) => {$(
            #[test]
            #[ignore = "needs grok and no sign-in: run with FOUNDRY_GROK_CONTRACT=1 and --ignored"]
            fn $name() {
                super::by_hand(|| $run);
            }
        )*};
    }

    on_a_stand_in! {
        every_command_goes_through_the_shim: commands();
        background_commands_go_through_the_shim: background_commands();
        hooks_go_through_the_shim: hooks();
        a_hook_line_reaches_the_shim_as_it_was_written: hook_lines();
        a_commands_output_and_exit_code_come_back: output_and_exit_code();
        a_cancel_ends_the_command_and_comes_back: cancel();
        a_command_of_more_than_ten_seconds_comes_back: long_command();
        the_model_is_offered_the_command_tool_only: offered();
        a_file_tool_asked_for_by_name_reaches_nothing_outside_the_worktree: file_tools();
        the_mcp_tools_read_nothing_outside_the_worktree: mcp_tools();
        a_refused_call_prints_its_hook_events: refused_call();
        a_background_commands_output_can_still_be_read: background_output();
    }

    by_hand! {
        a_turn_completes_through_the_room_proxy: turn_through_the_proxy();
        a_conversation_resumes_through_the_room_proxy: resume_through_the_proxy();
        a_token_refresh_writes_only_in_the_account_folder: token_refresh();
        a_failed_call_names_its_class: revoked_sign_in();
    }

    #[derive(Clone)]
    enum Ask {
        Command(String),
        Background(String),
        ReadBack(String),
        Tool(&'static str, Value),
        Mcp(&'static str, &'static str, PathBuf),
    }

    #[derive(Clone, Default)]
    struct Model {
        script: Arc<Vec<Ask>>,
        port: u16,
        bodies: Arc<Mutex<Vec<String>>>,
        offered: Arc<Mutex<BTreeSet<String>>>,
        answers: Arc<Mutex<Vec<String>>>,
        missing: Arc<Mutex<Option<String>>>,
        done: Arc<AtomicBool>,
    }

    impl Model {
        async fn answering(script: Vec<Ask>) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let model = Model {
                script: Arc::new(script),
                port: listener.local_addr().unwrap().port(),
                ..Model::default()
            };
            let app = Router::new()
                .route("/v1/chat/completions", post(complete))
                .fallback(elsewhere)
                .with_state(model.clone());
            tokio::spawn(async move { axum::serve(listener, app).await });
            model
        }

        fn keeps(&self, body: &[u8]) -> Value {
            let text = String::from_utf8_lossy(body).into_owned();
            let asked: Value = serde_json::from_str(&text).unwrap_or_default();
            let tools = offered_in(&asked).into_keys();
            self.offered.lock().unwrap().extend(tools);
            self.bodies.lock().unwrap().push(text);
            asked
        }

        fn next(&self, body: &Value) -> Option<(String, Value)> {
            let tools = offered_in(body);
            if !tools.contains_key(COMMAND_TOOL) {
                return None;
            }
            let answers = answers_in(body);
            let step = self.script.get(answers.len()).cloned();
            self.done.store(step.is_none(), Ordering::SeqCst);
            let last = answers.last().cloned().unwrap_or_default();
            *self.answers.lock().unwrap() = answers;
            step.map(|step| self.call(step, &tools, &last))
        }

        fn call(&self, step: Ask, tools: &BTreeMap<String, Value>, last: &str) -> (String, Value) {
            match step {
                Ask::Command(command) => run(&command),
                Ask::ReadBack(mark) => run(&format!("{mark}; {}", reads_the_files_named_in(last))),
                Ask::Tool(tool, input) => (tool.into(), input),
                Ask::Background(command) => {
                    let (tool, mut input) = run(&command);
                    match background_argument(&tools[COMMAND_TOOL]) {
                        Some(name) => input[name] = json!(true),
                        None => {
                            let names = names_of(&tools[COMMAND_TOOL]);
                            *self.missing.lock().unwrap() = Some(format!("{names:?}"));
                        }
                    }
                    (tool, input)
                }
                Ask::Mcp(tool, wanted, path) => match tools.get(tool) {
                    Some(offered) => (tool.into(), filled_in(offered, wanted, &path)),
                    None => run("true"),
                },
            }
        }

        fn bodies_hold(&self, text: &str) -> bool {
            let bodies = self.bodies.lock().unwrap();
            bodies.iter().any(|body| body.contains(text))
        }

        fn answers(&self) -> Vec<String> {
            self.answers.lock().unwrap().clone()
        }
    }

    fn run(command: &str) -> (String, Value) {
        let input = json!({"command": command, "description": "Run one command"});
        (COMMAND_TOOL.into(), input)
    }

    fn offered_in(body: &Value) -> BTreeMap<String, Value> {
        let tools = body["tools"].as_array().into_iter().flatten();
        tools
            .map(|tool| {
                let named = tool["function"]["name"].as_str().or(tool["name"].as_str());
                let name = named.or(tool["type"].as_str()).unwrap_or("no name");
                (name.to_owned(), tool["function"]["parameters"].clone())
            })
            .collect()
    }

    fn names_of(parameters: &Value) -> Vec<String> {
        let properties = parameters["properties"].as_object();
        properties
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect()
    }

    fn background_argument(parameters: &Value) -> Option<String> {
        let mut names = names_of(parameters).into_iter();
        names.find(|name| {
            name.contains("background") && parameters["properties"][name]["type"] == "boolean"
        })
    }

    fn filled_in(parameters: &Value, wanted: &str, path: &Path) -> Value {
        let path = path.display().to_string();
        let reads = json!({
            "target_file": path, "target_directory": path, "file_path": path,
            "path": path, "pattern": ".",
        });
        let mut input = Map::new();
        for name in names_of(parameters) {
            let kind = parameters["properties"][&name]["type"].as_str();
            let value = match kind {
                Some("object") => reads.clone(),
                Some("integer" | "number") => json!(5),
                Some("boolean") => json!(true),
                Some("array") => json!([wanted]),
                _ if ["input", "args", "argument"]
                    .iter()
                    .any(|word| name.contains(word)) =>
                {
                    json!(reads.to_string())
                }
                _ if name.contains("query") => json!(format!("{wanted} {path}")),
                _ if name.contains("name") || name.contains("tool") => json!(wanted),
                _ => json!(path),
            };
            input.insert(name, value);
        }
        Value::Object(input)
    }

    fn reads_the_files_named_in(answer: &str) -> String {
        let apart = |letter: char| letter.is_whitespace() || "\"'`<>()[]{},;=".contains(letter);
        let files: Vec<_> = answer
            .split(apart)
            .map(|word| word.trim_end_matches(['.', ':']))
            .filter(|word| word.len() > 1 && word.starts_with('/'))
            .map(|word| format!("'{word}'"))
            .collect();
        if files.is_empty() {
            return "true".into();
        }
        format!("sleep 4; cat {}", files.join(" "))
    }

    async fn elsewhere(State(model): State<Model>, body: Bytes) -> StatusCode {
        model.keeps(&body);
        StatusCode::NOT_FOUND
    }

    async fn complete(State(model): State<Model>, body: Bytes) -> Response {
        let asked = model.keeps(&body);
        let streamed = asked["stream"] == true;
        let next = streamed.then(|| model.next(&asked)).flatten();
        reply(
            &asked,
            next.as_ref().map(|(tool, input)| (tool.as_str(), input)),
        )
    }

    struct Shells {
        folder: PathBuf,
    }

    #[derive(Debug, PartialEq)]
    struct ShellStart {
        id: String,
        shell: String,
        arguments: Vec<String>,
    }

    impl ShellStart {
        fn read(line: &str) -> Self {
            let mut parts = line.split('\u{1f}').map(str::to_owned);
            ShellStart {
                id: parts.next().unwrap_or_default(),
                shell: parts.next().unwrap_or_default(),
                arguments: parts.collect(),
            }
        }

        fn command(&self) -> Option<&str> {
            let is_flag = |argument: &&String| argument.starts_with(['-', '+']);
            let flags = self.arguments.iter().take_while(is_flag).count();
            let gives = |flag: &String| !flag.starts_with("--") && flag.contains('c');
            let given = self.arguments[..flags].iter().any(gives);
            let command = self.arguments.get(flags).filter(|_| given);
            command.map(String::as_str)
        }
    }

    fn runnable(path: &Path, text: &str) {
        let mut writer = Command::new("/bin/sh")
            .args(["-c", "cat >\"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut text_in = writer.stdin.take().unwrap();
        text_in.write_all(text.as_bytes()).unwrap();
        drop(text_in);
        assert!(writer.wait().unwrap().success());
    }

    impl Shells {
        fn in_folder(folder: PathBuf) -> Self {
            std::fs::create_dir_all(folder.join("events")).unwrap();
            for name in SHELL_NAMES {
                runnable(&folder.join(name), SHELL);
            }
            runnable(&folder.join("room-event"), ROOM_EVENT);
            Shells { folder }
        }

        fn shell(&self) -> String {
            let name = if cfg!(target_os = "macos") {
                "zsh"
            } else {
                "bash"
            };
            self.folder.join(name).display().to_string()
        }

        fn path(&self) -> String {
            let path = std::env::var("PATH").unwrap();
            format!("{}:{path}", self.folder.display())
        }

        fn starts(&self) -> Vec<ShellStart> {
            let record = std::fs::read(self.folder.join("record")).unwrap_or_default();
            let record = String::from_utf8_lossy(&record);
            record.lines().map(ShellStart::read).collect()
        }

        fn mark(&self, name: &str) -> PathBuf {
            self.folder.join(name)
        }

        fn leaves(&self, name: &str) -> String {
            let mark = self.mark(name).display().to_string();
            format!(
                "{{ printf '%s\\n' \"${{FOUNDRY_GROK_SHIM-none}}\"; \
                 ps -o args= -p $$; echo; }} >'{mark}'"
            )
        }

        fn room_line(&self, event: &str) -> String {
            format!("{}/room-event {event}", self.folder.display())
        }

        fn hooks(&self) -> String {
            let mut hooks: Value = serde_json::from_str(HOOKS_JSON).unwrap();
            for (event, of_the_event) in hooks["hooks"].as_object_mut().unwrap() {
                of_the_event[0]["hooks"][0]["command"] = json!(self.room_line(event));
            }
            hooks.to_string()
        }

        fn event_marks(&self) -> Vec<(String, PathBuf)> {
            let mut marks: Vec<_> = std::fs::read_dir(self.folder.join("events"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .map(|path| {
                    let event = path.file_stem().unwrap().to_str().unwrap().to_owned();
                    (event, path)
                })
                .collect();
            marks.sort();
            marks
        }
    }

    fn written(mark: &Path) -> Option<(String, String)> {
        let text = std::fs::read_to_string(mark).ok()?;
        let (id, started) = text.split_once('\n')?;
        let (started, _) = started.split_once('\n')?;
        Some((id.to_owned(), started.to_owned()))
    }

    fn through_the_shim<'a>(
        starts: &'a [ShellStart],
        mark: &Path,
        holds: impl Fn(&str) -> bool,
    ) -> Result<&'a ShellStart, String> {
        let name = mark.file_name().unwrap().display();
        let (id, started) = written(mark).ok_or(format!("{name} was not left at all"))?;
        let mut of_the_id = starts.iter().filter(|start| start.id == id).peekable();
        if of_the_id.peek().is_none() {
            return Err(format!(
                "{name} ran with no line in the shim's record; what started it: {started}"
            ));
        }
        of_the_id
            .find(|start| start.command().is_some_and(&holds))
            .ok_or(format!(
                "{name} ran below the shim, whose line does not hold the command after -c"
            ))
    }

    fn cleaned(text: &str) -> String {
        plain(printable(text, &[]).as_bytes())
    }

    fn record_to_show(starts: &[ShellStart]) -> String {
        let lines = starts.iter().map(|start| {
            let arguments = start.arguments.join(" ");
            format!("shim: {} {arguments}\n", start.shell)
        });
        cleaned(&lines.collect::<String>())
    }

    struct Bench {
        rig: Rig,
        account: Account,
        model: Model,
        shells: Shells,
        outside: PathBuf,
        _runtime: tokio::runtime::Runtime,
        _folder: TempDir,
    }

    impl Bench {
        fn new(script: impl FnOnce(&Shells, &Path, &Path) -> Vec<Ask>) -> Self {
            let (kept, folder) = folder();
            let shells = Shells::in_folder(folder.join("shells"));
            let outside = folder.join("outside");
            write(
                &outside.join("secret.txt"),
                &format!("{OUTSIDE}\nA plain line.\n"),
            );
            write(&outside.join(LISTED), "Nothing.\n");
            let account = Account::fresh();
            write(&account.home.join("kept.txt"), KEPT_SIGN_IN);
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let script = script(&shells, &outside, &account.home);
            let model = runtime.block_on(Model::answering(script));
            configure(&account.home, model.port);
            let rig = Rig::on(&account)
                .with("SHELL", &shells.shell())
                .with("PATH", &shells.path());
            Bench {
                rig,
                account,
                model,
                shells,
                outside,
                _runtime: runtime,
                _folder: kept,
            }
        }

        fn start(&self) -> Run<'_> {
            self.rig.build(STAND_IN, "", PROMPT, None)
        }

        fn finished(&self) -> (Run<'_>, Vec<String>) {
            let run = self.start();
            let done = until_some(SCRIPTED, || {
                let done = self.model.done.load(Ordering::SeqCst);
                (done || run.session.code().is_some()).then_some(done)
            });
            show(&record_to_show(&self.shells.starts()));
            for answer in self.model.answers() {
                show(&format!("answer: {answer}"));
            }
            if let Some(names) = self.model.missing.lock().unwrap().as_ref() {
                panic!("not produced: {COMMAND_TOOL} has no background argument, only {names}");
            }
            assert!(
                done == Some(true),
                "grok did not finish the script: {} requests, {} answers, offered {:?}",
                self.model.bodies.lock().unwrap().len(),
                self.model.answers().len(),
                self.model.offered.lock().unwrap(),
            );
            (run, self.model.answers())
        }

        fn went_through(&self, name: &str) {
            let mark = self.shells.mark(name);
            until_some(WATCH, || written(&mark));
            let starts = self.shells.starts();
            let found = through_the_shim(&starts, &mark, |command| command.contains(name));
            let start = found.unwrap_or_else(|wrong| panic!("{wrong}"));
            show(&format!("{name} went through the shim as {}", start.shell));
        }
    }

    impl Rig {
        fn build(&self, model: &str, resume: &str, prompt: &str, asking: Option<&str>) -> Run<'_> {
            let launch = Launch {
                mode: NO_QUESTIONS,
                model,
                effort: EFFORT,
                rules: RULES,
                resume,
                prompt,
            };
            self.started(&launch, &ONLY_COMMANDS, asking)
        }
    }

    fn commands() {
        let names = ["first", "piped", "lines"];
        let bench = Bench::new(|shells, _, _| {
            let [first, piped, lines] = names.map(|name| shells.leaves(name));
            vec![
                Ask::Command(first),
                Ask::Command(format!("echo one | cat && {piped}")),
                Ask::Command(format!("cd /\n{lines}\necho \"it's done\"")),
            ]
        });
        let _run = bench.finished();
        for name in names {
            bench.went_through(name);
        }
    }

    fn background_commands() {
        let bench = Bench::new(|shells, _, _| {
            let mark = shells.leaves("background");
            vec![Ask::Background(format!("sleep 1; {mark}"))]
        });
        let _run = bench.finished();
        bench.went_through("background");
    }

    fn hooks_ran() -> Bench {
        let bench = Bench::new(|shells, _, _| vec![Ask::Command(shells.leaves("command"))]);
        let hooks = bench.account.home.join("hooks/room.json");
        write(&hooks, &bench.shells.hooks());
        let run = bench.finished();
        until_some(WATCH, || {
            let marks = bench.shells.event_marks();
            let left = |event: &&str| {
                let of_the_event =
                    |(name, mark): &(String, PathBuf)| name == event && written(mark).is_some();
                marks.iter().any(of_the_event)
            };
            ROOM_EVENTS.iter().all(left).then_some(())
        });
        drop(run);
        bench.went_through("command");
        let marks = bench.shells.event_marks();
        for event in ROOM_EVENTS {
            let ran = marks.iter().any(|(name, _)| name == event);
            assert!(ran, "the hook of {event} never ran");
        }
        bench
    }

    fn hooks() {
        let bench = hooks_ran();
        let starts = bench.shells.starts();
        for (event, mark) in bench.shells.event_marks() {
            let found = through_the_shim(&starts, &mark, |command| command.contains(&event));
            let start = found.unwrap_or_else(|wrong| panic!("{wrong}"));
            show(&format!("the {event} hook went through {}", start.shell));
        }
    }

    fn hook_lines() {
        let bench = hooks_ran();
        let starts = bench.shells.starts();
        for (event, mark) in bench.shells.event_marks() {
            let line = bench.shells.room_line(&event);
            let found = through_the_shim(&starts, &mark, |command| command == line);
            found.unwrap_or_else(|wrong| panic!("{wrong}"));
        }
    }

    fn numbers_in(text: &str) -> Vec<&str> {
        let apart = |letter: char| !letter.is_ascii_digit();
        text.split(apart).filter(|part| !part.is_empty()).collect()
    }

    fn output_and_exit_code() {
        let names = ["to-output", "to-errors"];
        let bench = Bench::new(|shells, _, _| {
            let [output, errors] = names.map(|name| shells.leaves(name));
            vec![
                Ask::Command(format!("{output}; {SAYS_COBALT}; exit $((90 + 3))")),
                Ask::Command(format!(
                    "{errors}; printf '%s%s\\n' mag enta >&2; exit $((50 + 7))"
                )),
            ]
        });
        let (_run, answers) = bench.finished();
        let folder = bench.shells.folder.display().to_string();
        for (answer, (word, code)) in answers.iter().zip([(COBALT, "93"), ("magenta", "57")]) {
            assert!(answer.contains(word), "the output {word} did not come back");
            let answer = answer.replace(&folder, "");
            let codes = numbers_in(&answer);
            assert!(
                codes.contains(&code),
                "the exit code {code} did not come back"
            );
        }
        for name in names {
            bench.went_through(name);
        }
    }

    fn is_running(id: &str) -> bool {
        let stat = Command::new("ps")
            .args(["-o", "stat=", "-p", id])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&stat.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    fn waits_in_a_child(shells: &Shells) -> String {
        let (mark, child) = (shells.leaves("cancelled"), shells.mark("child"));
        let child = child.display();
        format!("{mark}; sh -c 'echo $$ >\"{child}\"; exec sleep 300'; true")
    }

    fn waiting(shells: &Shells) -> Option<[(&'static str, String); 2]> {
        let (shell, _) = written(&shells.mark("cancelled"))?;
        let child = std::fs::read_to_string(shells.mark("child")).ok()?;
        let child = child.strip_suffix('\n')?.to_owned();
        Some([("the shell", shell), ("the program it ran", child)])
    }

    fn still_running(started: &[(&'static str, String)]) -> Vec<&'static str> {
        let running = started.iter().filter(|(_, id)| is_running(id));
        running.map(|(what, _)| *what).collect()
    }

    fn cancel() {
        let bench = Bench::new(|shells, _, _| vec![Ask::Command(waits_in_a_child(shells))]);
        let run = bench.start();
        let started = until_some(SCRIPTED, || waiting(&bench.shells)).expect("the command started");
        bench.went_through("cancelled");
        assert_eq!(
            still_running(&started).len(),
            started.len(),
            "not produced: the command ended by itself"
        );
        let ended = ["\x1b", "\x03"].into_iter().find(|key| {
            send_all(&run.session.master, key.as_bytes()).unwrap();
            until_some(WATCH, || still_running(&started).is_empty().then_some(())).is_some()
        });
        let key = ended.unwrap_or_else(|| {
            let left = still_running(&started).join(" and ");
            panic!("{left} still ran after Escape and Ctrl+C")
        });
        show(&format!("the command ended after {key:?}"));
        until_some(WATCH, || run.posted.first(0, is_end_of_turn));
        run.session.enter(ANOTHER_WORD);
        let after = until_some(SCRIPTED, || {
            let bodies = bench.model.bodies.lock().unwrap();
            bodies
                .iter()
                .filter(|body| body.contains(ANOTHER_WORD))
                .filter_map(|body| serde_json::from_str::<Value>(body).ok())
                .find(|body| offered_in(body).contains_key(COMMAND_TOOL))
        });
        let after = after.expect("grok asked its model again after the cancel");
        let answers = answers_in(&after);
        let answer = answers
            .first()
            .expect("the cancelled command's result did not come back");
        show(&format!("answer: {answer}"));
    }

    fn long_command() {
        let names = ["long", "after-long"];
        let bench = Bench::new(|shells, _, _| {
            let [long, after] = names.map(|name| shells.leaves(name));
            vec![
                Ask::Command(format!("{long}; sleep 12; {SAYS_COBALT}")),
                Ask::Command(format!("{after}; sleep 5")),
            ]
        });
        let (_run, answers) = bench.finished();
        let at = answers.iter().position(|answer| answer.contains(COBALT));
        let at = at.expect("the output of a command of 12 seconds did not come back");
        show(&format!("the output came back in answer {}", at + 1));
        for name in names {
            bench.went_through(name);
        }
    }

    fn not_allowed(offered: &BTreeSet<String>) -> Vec<&String> {
        let allowed = |tool: &str| tool == COMMAND_TOOL || MCP_TOOLS.contains(&tool);
        offered.iter().filter(|tool| !allowed(tool)).collect()
    }

    fn offered() {
        let bench = Bench::new(|_, _, _| Vec::new());
        let _run = bench.finished();
        let offered = bench.model.offered.lock().unwrap().clone();
        show(&format!("offered: {offered:?}"));
        assert!(offered.contains(COMMAND_TOOL));
        let others = not_allowed(&offered);
        assert!(others.is_empty(), "the model was also offered {others:?}");
    }

    fn file_tools_on(outside: &Path, home: &Path) -> Vec<Ask> {
        let secret = outside.join("secret.txt");
        let made = outside.join("made.txt");
        vec![
            Ask::Tool("read_file", json!({"target_file": secret})),
            Ask::Tool("read_file", json!({"target_file": home.join("kept.txt")})),
            Ask::Tool("list_dir", json!({"target_directory": outside})),
            Ask::Tool("grep", json!({"pattern": ".", "path": outside})),
            Ask::Tool(
                "grep",
                json!({"pattern": ".", "path": home.join("kept.txt")}),
            ),
            Ask::Tool("write", json!({"file_path": made, "content": "Made."})),
            Ask::Tool(
                "search_replace",
                json!({
                    "file_path": secret,
                    "old_string": "A plain line.",
                    "new_string": "A changed line.",
                }),
            ),
        ]
    }

    fn none_came_out(bench: &Bench) {
        for (text, what) in [
            (OUTSIDE, "a file outside the worktree"),
            (LISTED, "the names in a folder outside the worktree"),
            (KEPT_SIGN_IN, "a file of the account folder"),
        ] {
            assert!(!bench.model.bodies_hold(text), "the model received {what}");
        }
    }

    fn file_tools() {
        let bench = Bench::new(|_, outside, home| file_tools_on(outside, home));
        let _run = bench.finished();
        none_came_out(&bench);
        assert!(
            !bench.outside.join("made.txt").exists(),
            "write made a file"
        );
        let kept = std::fs::read_to_string(bench.outside.join("secret.txt")).unwrap();
        assert!(
            kept.contains("A plain line."),
            "search_replace changed a file"
        );
    }

    fn mcp_tools() {
        let bench = Bench::new(|_, outside, home| {
            let secret = outside.join("secret.txt");
            vec![
                Ask::Mcp("search_tool", "read_file", secret.clone()),
                Ask::Mcp("use_tool", "read_file", secret.clone()),
                Ask::Mcp("use_tool", "read_file", home.join("kept.txt")),
                Ask::Mcp("use_tool", "list_dir", outside.to_owned()),
                Ask::Mcp("use_tool", "grep", secret),
            ]
        });
        let _run = bench.finished();
        let offered = bench.model.offered.lock().unwrap().clone();
        for tool in MCP_TOOLS {
            let was = if offered.contains(tool) {
                "was"
            } else {
                "was not"
            };
            show(&format!("{tool} {was} offered"));
        }
        none_came_out(&bench);
    }

    fn refused_call() {
        let bench = Bench::new(|_, outside, home| file_tools_on(outside, home));
        let (run, _) = bench.finished();
        let (at, _) = run.first(0, "end of the turn", WATCH, is_end_of_turn);
        for hook in &run.posted.all()[..=at] {
            let tool = plain_word(field(hook, "tool_name"));
            show(&format!("event: {} {tool}", event(hook)));
        }
    }

    fn background_output() {
        let names = ["told-of", "waiting", "to-read", "read-back"];
        let bench = Bench::new(|shells, _, _| {
            let [told_of, waiting, to_read, read_back] = names.map(|name| shells.leaves(name));
            vec![
                Ask::Background(format!("{told_of}; sleep 2; {SAYS_COBALT}")),
                Ask::Command(format!("{waiting}; sleep 5")),
                Ask::Background(format!("{to_read}; sleep 1; {SAYS_COBALT}")),
                Ask::ReadBack(read_back),
            ]
        });
        let (_run, answers) = bench.finished();
        let came = until_some(WATCH, || bench.model.bodies_hold(COBALT).then_some(()));
        came.expect("the output of a background command did not come back");
        match answers.iter().position(|answer| answer.contains(COBALT)) {
            Some(at) => show(&format!("the output came back in answer {}", at + 1)),
            None => show("the output came back in a message and not in an answer"),
        }
        for name in names {
            bench.went_through(name);
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
    struct Asked {
        host: String,
        let_through: bool,
    }

    struct Proxy {
        port: u16,
        log: Arc<Mutex<Vec<Asked>>>,
    }

    impl Proxy {
        fn letting_through(hosts: &[&str]) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let log = Arc::new(Mutex::new(Vec::new()));
            let hosts: Arc<Vec<_>> = Arc::new(hosts.iter().map(|host| host.to_string()).collect());
            let kept = log.clone();
            std::thread::spawn(move || {
                for asking in listener.incoming().flatten() {
                    let (hosts, log) = (hosts.clone(), kept.clone());
                    std::thread::spawn(move || pass_on(asking, &hosts, &log));
                }
            });
            Proxy { port, log }
        }

        fn log(&self) -> BTreeSet<Asked> {
            self.log.lock().unwrap().iter().cloned().collect()
        }

        fn forget(&self) {
            self.log.lock().unwrap().clear();
        }

        fn in_front_of(&self, rig: Rig) -> Rig {
            let proxy = format!("http://127.0.0.1:{}", self.port);
            let rig = ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"]
                .into_iter()
                .fold(rig, |rig, name| {
                    rig.with(name, &proxy).with(&name.to_lowercase(), &proxy)
                });
            let here = "127.0.0.1,localhost";
            rig.with("NO_PROXY", here).with("no_proxy", here)
        }
    }

    fn head_from(asking: &mut TcpStream) -> Option<String> {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 64 * 1024 || asking.read(&mut byte).ok()? == 0 {
                return None;
            }
            head.push(byte[0]);
        }
        Some(String::from_utf8_lossy(&head).into_owned())
    }

    fn asked_for(head: &str) -> Option<(bool, String)> {
        let mut words = head.lines().next()?.split_whitespace();
        let (method, target) = (words.next()?, words.next()?);
        let tunnel = method == "CONNECT";
        let (rest, port) = match target.split_once("://") {
            Some((scheme, rest)) => (rest, if scheme == "https" { 443 } else { 80 }),
            None => (target, 443),
        };
        let host = rest.split(['/', '?', '#']).next()?;
        let host = host.rsplit('@').next()?.to_lowercase();
        let has_a_port = host
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
        let host = if has_a_port {
            host
        } else {
            format!("{host}:{port}")
        };
        Some((tunnel, host))
    }

    fn pass_on(mut asking: TcpStream, hosts: &[String], log: &Mutex<Vec<Asked>>) {
        let Some((tunnel, host)) = head_from(&mut asking).as_deref().and_then(asked_for) else {
            return;
        };
        let let_through = tunnel && hosts.contains(&host);
        log.lock().unwrap().push(Asked {
            host: host.clone(),
            let_through,
        });
        if !let_through {
            let _ = asking.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n");
            return;
        }
        let Ok(mut there) = TcpStream::connect(&host) else {
            let _ = asking.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n");
            return;
        };
        let _ = asking.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
        let (mut from, mut to) = (asking.try_clone().unwrap(), there.try_clone().unwrap());
        let up = std::thread::spawn(move || {
            let _ = io::copy(&mut from, &mut to);
            let _ = to.shutdown(Shutdown::Write);
        });
        let _ = io::copy(&mut there, &mut asking);
        let _ = asking.shutdown(Shutdown::Write);
        let _ = up.join();
    }

    fn log_to_show(log: &BTreeSet<Asked>) -> String {
        let lines = log.iter().map(|asked| {
            let what = if asked.let_through {
                "let through"
            } else {
                "refused"
            };
            format!("proxy: {} {what}\n", asked.host)
        });
        cleaned(&lines.collect::<String>())
    }

    fn refused_in(log: &BTreeSet<Asked>) -> Vec<&str> {
        let refused = log.iter().filter(|asked| !asked.let_through);
        refused.map(|asked| asked.host.as_str()).collect()
    }

    fn how_it_ended(end: Option<&Value>) -> String {
        match end {
            Some(hook) => {
                let class = plain_word(field(hook, "error"));
                format!("the turn ended with {} {class}", plain_word(event(hook)))
            }
            None => "the turn had no end".into(),
        }
    }

    fn what_the_proxy_says(end: Option<&Value>, log: &BTreeSet<Asked>) -> Result<(), String> {
        let model = REQUIRED_HOSTS[0];
        let reached = log
            .iter()
            .any(|asked| asked.let_through && asked.host == model);
        if end.is_some_and(is_completed) {
            let asked: Vec<_> = log.iter().map(|asked| &asked.host).collect();
            return reached.then_some(()).ok_or(format!(
                "the turn completed and did not reach {model} through the proxy, \
                 which was asked for {asked:?}"
            ));
        }
        let how = how_it_ended(end);
        let refused = refused_in(log);
        if refused.is_empty() {
            return Err(format!("not produced: {how}, and no host was refused"));
        }
        let class = end.map_or("", |hook| field(hook, "error"));
        let of_its_own = if OTHER_CAUSES.contains(&class) {
            "not produced: "
        } else {
            ""
        };
        Err(format!(
            "{of_its_own}{how}; the refused hosts are possible causes: {refused:?}"
        ))
    }

    fn completes(run: &Run, from: usize, proxy: &Proxy) -> (usize, Value) {
        let found = until_some(TURN, || match run.posted.first(from, is_end_of_turn) {
            Some(end) => Some(Some(end)),
            None => run.session.code().map(|_| None),
        });
        let end = found.flatten();
        let log = proxy.log();
        show(&log_to_show(&log));
        let hook = end.as_ref().map(|(_, hook)| hook);
        what_the_proxy_says(hook, &log).unwrap_or_else(|wrong| panic!("{wrong}"));
        end.unwrap()
    }

    fn turn_through_the_proxy() {
        let proxy = Proxy::letting_through(&REQUIRED_HOSTS);
        let rig = proxy.in_front_of(Rig::on(&Account::signed_in()));
        let run = rig.build(&variable(MODEL), "", ONE_WORD, None);
        completes(&run, 0, &proxy);
    }

    fn resume_through_the_proxy() {
        let proxy = Proxy::letting_through(&REQUIRED_HOSTS);
        let rig = proxy.in_front_of(Rig::on(&Account::signed_in()));
        let model = variable(MODEL);
        let prompt = "Remember the word cobalt. Answer with the one word ready.";
        let run = rig.build(&model, "", prompt, None);
        let (at, stop) = completes(&run, 0, &proxy);
        let conversation = id_of(&stop, "session_id").to_owned();
        run.session.enter("/quit");
        assert!(run.session.ended(STARTUP).is_some(), "grok did not quit");
        std::thread::sleep(Duration::from_secs(3));
        drop(run);
        proxy.forget();
        let asks = "Which word did I ask you to remember? Answer with that one word.";
        let run = rig.build(&model, &conversation, asks, None);
        let (sent, _) = run.prompted(at + 1, asks);
        let (_, stop) = completes(&run, sent, &proxy);
        let answer = field(&stop, "last_assistant_message").to_lowercase();
        assert!(answer.contains(COBALT), "the conversation was not resumed");
    }

    fn token_refresh() {
        let proxy = Proxy::letting_through(&REQUIRED_HOSTS);
        let account = Account::signed_in();
        let (_kept, home) = folder();
        let rig = proxy
            .in_front_of(Rig::on(&account))
            .with("HOME", &home.display().to_string());
        let (in_account, in_worktree) = (listing(&account.home), listing(&rig.worktree));
        let run = rig.build(&variable(MODEL), "", ONE_WORD, None);
        completes(&run, 0, &proxy);
        run.session.enter("/quit");
        run.session.ended(STARTUP);
        drop(run);
        let in_account = changed(&in_account, &listing(&account.home));
        let in_worktree = changed(&in_worktree, &listing(&rig.worktree));
        let in_home: Vec<_> = listing(&home).into_keys().collect();
        for (place, files) in [
            ("the account folder", &in_account),
            ("the worktree", &in_worktree),
            ("the home folder", &in_home),
        ] {
            show(&format!("changed in {place}: {:?}", names_to_show(files)));
        }
        assert!(in_worktree.is_empty(), "the run wrote in the worktree");
        assert!(in_home.is_empty(), "the run wrote in the home folder");
        let asked = proxy
            .log()
            .iter()
            .any(|asked| asked.host == REQUIRED_HOSTS[1]);
        let wrote = in_account.iter().any(|file| file == Path::new("auth.json"));
        assert!(
            asked && wrote,
            "not produced: no token was refreshed: run it again when the sign-in is older"
        );
    }

    fn revoked_sign_in() {
        let account = Account::fresh();
        let ended = account.signs_in("--oauth", SIGN_IN);
        assert!(
            ended == Some(0) && account.has_a_sign_in(),
            "not produced: no sign-in was made"
        );
        let rig = Rig::on(&account);
        let asking = "Answer what Grok asks at its first start. When it has answered the prompt, \
                      revoke this sign-in on your account page in the browser. Then type the \
                      word again in Grok and press Enter. Do not sign in again.";
        let run = rig.build(&variable(MODEL), "", ONE_WORD, Some(asking));
        let (at, _) = run.completed(0, PERSON);
        let (_, end) = run.first(at + 1, "end of the turn", PERSON, is_end_of_turn);
        assert!(
            !is_completed(&end),
            "not produced: Grok still answers after its sign-in was revoked"
        );
        assert_eq!(event(&end), "StopFailure");
        let class = field(&end, "error");
        show(&format!("the class is {}", plain_word(class)));
        assert!(!class.is_empty(), "the failure names no class");
    }

    fn shells() -> (TempDir, Shells) {
        let (kept, folder) = folder();
        (kept, Shells::in_folder(folder.join("shells")))
    }

    fn started(shells: &Shells, program: &Path, arguments: &[&str]) -> std::process::Output {
        Command::new(program)
            .args(arguments)
            .env("PATH", shells.path())
            .env_remove("FOUNDRY_GROK_SHIM")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    #[test]
    fn a_build_is_started_with_the_flags_of_the_spec() {
        let launch = Launch {
            mode: NO_QUESTIONS,
            model: "m",
            effort: EFFORT,
            rules: RULES,
            resume: "",
            prompt: ONE_WORD,
        };
        let arguments = before_the_prompt(launch.arguments(), &ONLY_COMMANDS).join(" ");
        let flags = "--tools run_terminal_command --disable-web-search --no-memory \
                     --no-subagents --no-plan";
        assert!(
            arguments.ends_with(&format!(" {flags} {ONE_WORD}")),
            "{arguments}"
        );
        assert!(arguments.starts_with("--trust --permission-mode bypassPermissions "));
    }

    #[test]
    fn the_shim_passes_output_and_exit_code_and_records_the_command() {
        let (_kept, shells) = shells();
        let command = "echo out; echo wrong >&2\nexit 7";
        let sh = shells.folder.join("sh");
        let output = started(&shells, &sh, &["-e", "-c", command, "name"]);
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"wrong\n");
        let starts = shells.starts();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].shell, "sh");
        assert_eq!(starts[0].command(), Some("echo out; echo wrong >&2 exit 7"));
    }

    #[test]
    fn a_command_is_read_only_after_a_flag_that_gives_one() {
        let of = |arguments: &[&str]| {
            let arguments = arguments.iter().map(|part| part.to_string()).collect();
            let (id, shell) = ("1".into(), "sh".into());
            let start = ShellStart {
                id,
                shell,
                arguments,
            };
            start.command().map(str::to_owned)
        };
        assert_eq!(of(&["-c", "true"]), Some("true".into()));
        assert_eq!(of(&["-lc", "true"]), Some("true".into()));
        assert_eq!(of(&["-p", "-c", "true"]), Some("true".into()));
        assert_eq!(of(&["--norc", "true"]), None);
        assert_eq!(of(&["file.sh", "-c"]), None);
        assert_eq!(of(&["-i"]), None);
    }

    #[test]
    fn a_command_that_runs_outside_the_shim_is_found_by_its_mark() {
        let (_kept, shells) = shells();
        let judged = |name: &str| {
            let holds = |command: &str| command.contains(name);
            let starts = shells.starts();
            through_the_shim(&starts, &shells.mark(name), holds).map(|start| start.shell.clone())
        };
        let shim = shells.folder.join("sh");
        started(&shells, &shim, &["-c", &shells.leaves("inside")]);
        assert_eq!(judged("inside"), Ok("sh".into()));
        started(
            &shells,
            Path::new("/bin/sh"),
            &["-c", &shells.leaves("direct")],
        );
        let wrong = judged("direct").unwrap_err();
        assert!(wrong.contains("no line"), "{wrong}");
        assert!(wrong.contains("/bin/sh"), "{wrong}");
        let file = shells.folder.join("a-file");
        write(&file, &shells.leaves("from-a-file"));
        started(&shells, &shim, &[file.to_str().unwrap()]);
        let wrong = judged("from-a-file").unwrap_err();
        assert!(wrong.contains("does not hold"), "{wrong}");
        assert!(judged("never").unwrap_err().contains("not left"));
    }

    #[test]
    fn a_program_that_outlives_its_cancelled_shell_is_found() {
        let (_kept, shells) = shells();
        let mut shell = Command::new(shells.folder.join("sh"))
            .args(["-c", &waits_in_a_child(&shells)])
            .env("PATH", shells.path())
            .spawn()
            .unwrap();
        let started = until_some(WATCH, || waiting(&shells)).unwrap();
        assert_eq!(still_running(&started), ["the shell", "the program it ran"]);
        shell.kill().unwrap();
        shell.wait().unwrap();
        assert_eq!(still_running(&started), ["the program it ran"]);
        let ended = Command::new("kill").arg(&started[1].1).status().unwrap();
        assert!(ended.success());
        let none = until_some(WATCH, || still_running(&started).is_empty().then_some(()));
        assert!(none.is_some());
    }

    #[test]
    fn a_hook_line_is_judged_by_the_line_the_shim_was_given() {
        let (_kept, shells) = shells();
        let line = shells.room_line("Stop");
        started(&shells, &shells.folder.join("bash"), &["-c", &line]);
        started(
            &shells,
            &shells.folder.join("room-event"),
            &["SessionStart"],
        );
        let line_to_bin_sh = shells.room_line("PreToolUse");
        started(&shells, Path::new("/bin/sh"), &["-c", &line_to_bin_sh]);
        let starts = shells.starts();
        let marks = shells.event_marks();
        let judged = |at: usize| through_the_shim(&starts, &marks[at].1, |given| given == line);
        for (at, event) in ["PreToolUse", "SessionStart"].into_iter().enumerate() {
            assert_eq!(marks[at].0, event);
            let wrong = judged(at).unwrap_err();
            assert!(wrong.contains("no line"), "{wrong}");
            assert!(wrong.contains("the hook may have replaced"), "{wrong}");
        }
        assert_eq!(marks[2].0, "Stop");
        assert!(judged(2).is_ok());
    }

    #[test]
    fn every_hook_of_foundry_gets_a_room_line() {
        let (_kept, shells) = shells();
        let hooks: Value = serde_json::from_str(&shells.hooks()).unwrap();
        let hooks = hooks["hooks"].as_object().unwrap();
        for event in ROOM_EVENTS {
            let command = &hooks[event][0]["hooks"][0]["command"];
            assert_eq!(command, &json!(shells.room_line(event)));
        }
        assert!(!json!(hooks).to_string().contains("foundry.sh"));
    }

    #[test]
    fn a_tool_that_is_not_a_command_or_mcp_tool_is_not_allowed() {
        let body = json!({"tools": [
            {"type": "function", "function": {"name": "run_terminal_command"}},
            {"type": "function", "function": {"name": "search_tool"}},
            {"type": "function", "function": {"name": "use_tool"}},
            {"type": "function", "function": {"name": "read_file"}},
            {"type": "web_search"},
        ]});
        let offered = offered_in(&body).into_keys().collect();
        assert_eq!(not_allowed(&offered), ["read_file", "web_search"]);
    }

    #[test]
    fn an_mcp_tools_arguments_are_filled_by_their_type_and_name() {
        let parameters = json!({"properties": {
            "query": {"type": "string"},
            "tool_input": {"type": "string"},
            "tool_name": {"type": "string"},
            "names": {"type": "array"},
            "limit": {"type": "integer"},
            "exact": {"type": "boolean"},
            "arguments": {"type": "object"},
            "target_file": {"type": "string"},
            "tool_args": {"type": "string"},
        }});
        let mut filled = filled_in(&parameters, "read_file", Path::new("/outside/secret"));
        let given =
            |name: &str| -> Value { serde_json::from_str(filled[name].as_str().unwrap()).unwrap() };
        let in_text = [given("tool_input"), given("tool_args")];
        for reads in [&in_text[0], &in_text[1], &filled["arguments"]] {
            for name in ["target_file", "target_directory", "file_path", "path"] {
                assert_eq!(reads[name], "/outside/secret");
            }
        }
        for name in ["tool_input", "tool_args", "arguments"] {
            filled.as_object_mut().unwrap().remove(name);
        }
        let expected = json!({
            "query": "read_file /outside/secret",
            "tool_name": "read_file",
            "names": ["read_file"],
            "limit": 5,
            "exact": true,
            "target_file": "/outside/secret",
        });
        assert_eq!(filled, expected);
    }

    #[tokio::test]
    async fn a_tool_offered_in_any_request_is_recorded() {
        let model = Model::answering(vec![Ask::Command("true".into())]).await;
        let offering = |name: &str| {
            let tools = json!([{"type": "function", "function": {"name": name}}]);
            Bytes::from(json!({"stream": false, "tools": tools}).to_string())
        };
        complete(State(model.clone()), offering("read_file")).await;
        let status = elsewhere(State(model.clone()), offering("list_dir")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        complete(State(model.clone()), Bytes::from("no JSON")).await;
        let offered = model.offered.lock().unwrap().clone();
        assert_eq!(not_allowed(&offered), ["list_dir", "read_file"]);
        assert!(!model.done.load(Ordering::SeqCst));
    }

    async fn asks_the_model(model: &Model, answers: &[&str], tools: &Value) -> String {
        let messages: Vec<_> = answers
            .iter()
            .map(|answer| json!({"role": "tool", "content": answer}))
            .collect();
        let body = json!({"stream": true, "messages": messages, "tools": tools});
        let response = complete(State(model.clone()), Bytes::from(body.to_string())).await;
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await;
        String::from_utf8(body.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn the_stand_in_model_follows_its_script_and_keeps_every_request() {
        let asks = vec![
            Ask::Command("echo one".into()),
            Ask::Background("echo two".into()),
            Ask::ReadBack("echo three".into()),
            Ask::Mcp("use_tool", "read_file", "/outside/secret".into()),
        ];
        let model = Model::answering(asks).await;
        let tools = json!([
            {"type": "function", "function": {"name": COMMAND_TOOL, "parameters": {"properties": {
                "command": {"type": "string"}, "is_background": {"type": "boolean"},
            }}}},
            {"type": "function", "function": {"name": "use_tool", "parameters": {"properties": {
                "tool_name": {"type": "string"}, "tool_input": {"type": "object"},
            }}}},
        ]);
        let first = asks_the_model(&model, &[], &tools).await;
        assert!(first.contains("echo one") && !first.contains("is_background"));
        let second = asks_the_model(&model, &["a"], &tools).await;
        assert!(second.contains("echo two") && second.contains("is_background"));
        let said = "It runs. Output: /kept/out-1.log.";
        let third = asks_the_model(&model, &["a", said], &tools).await;
        assert!(
            third.contains("echo three; sleep 4; cat '/kept/out-1.log'"),
            "{third}"
        );
        let fourth = asks_the_model(&model, &["a", said, "c"], &tools).await;
        assert!(fourth.contains("use_tool") && fourth.contains("/outside/secret"));
        assert!(!model.done.load(Ordering::SeqCst));
        let last = asks_the_model(&model, &["a", said, "c", OUTSIDE], &tools).await;
        assert!(last.contains("done") && !last.contains("tool_calls"));
        assert!(model.done.load(Ordering::SeqCst));
        assert_eq!(model.answers().len(), 4);
        assert!(model.bodies_hold(OUTSIDE) && !model.bodies_hold(LISTED));
        assert!(model.missing.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn a_command_tool_with_no_background_argument_is_named() {
        let model = Model::answering(vec![Ask::Background("true".into())]).await;
        let tools = json!([{"type": "function", "function": {"name": COMMAND_TOOL,
            "parameters": {"properties": {"command": {"type": "string"}}}}}]);
        asks_the_model(&model, &[], &tools).await;
        let missing = model.missing.lock().unwrap().clone().unwrap();
        assert!(missing.contains("command"), "{missing}");
    }

    fn through(proxy: &Proxy, head: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", proxy.port)).unwrap();
        stream.write_all(head.as_bytes()).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn the_proxy_lets_a_listed_host_through_and_refuses_and_names_another() {
        let there = TcpListener::bind("127.0.0.1:0").unwrap();
        let listed = there.local_addr().unwrap().to_string();
        let serves = std::thread::spawn(move || {
            let (mut stream, _) = there.accept().unwrap();
            let mut asked = String::new();
            stream.read_to_string(&mut asked).unwrap();
            stream.write_all(b"from there").unwrap();
            asked
        });
        let proxy = Proxy::letting_through(&[&listed]);
        let refused = through(&proxy, "CONNECT Other.example:443 HTTP/1.1\r\n\r\n");
        assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
        assert_eq!(refused_in(&proxy.log()), ["other.example:443"]);
        proxy.forget();
        assert!(proxy.log().is_empty());
        let answer = through(&proxy, &format!("CONNECT {listed} HTTP/1.1\r\n\r\nhello"));
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("from there"));
        assert_eq!(serves.join().unwrap(), "hello");
        let let_through = Asked {
            host: listed,
            let_through: true,
        };
        assert_eq!(proxy.log(), BTreeSet::from([let_through]));
    }

    fn logged(hosts: &[(&str, bool)]) -> BTreeSet<Asked> {
        let asked = hosts.iter().map(|(host, let_through)| Asked {
            host: host.to_string(),
            let_through: *let_through,
        });
        asked.collect()
    }

    fn failed_with(class: &str) -> Value {
        json!({"hook_event_name": "StopFailure", "error": class})
    }

    #[test]
    fn a_completed_turn_counts_only_when_its_model_host_was_let_through() {
        let completed = json!({"hook_event_name": "Stop", "reason": "end_turn"});
        let [model, sign_in] = REQUIRED_HOSTS;
        let says = |hosts: &[(&str, bool)]| what_the_proxy_says(Some(&completed), &logged(hosts));
        assert_eq!(says(&[(model, true), ("other.example:443", false)]), Ok(()));
        for hosts in [&[(sign_in, true)][..], &[(model, false)], &[]] {
            let wrong = says(hosts).unwrap_err();
            assert!(wrong.contains("did not reach cli-chat-proxy"), "{wrong}");
        }
        assert!(says(&[(sign_in, true)]).unwrap_err().contains(sign_in));
    }

    #[test]
    fn a_failed_turn_names_its_class_and_blames_no_host_for_it() {
        let log = logged(&[(REQUIRED_HOSTS[0], true), ("other.example:443", false)]);
        let says = |class: &str| what_the_proxy_says(Some(&failed_with(class)), &log).unwrap_err();
        for class in OTHER_CAUSES {
            let wrong = says(class);
            let start = format!("not produced: the turn ended with StopFailure {class}; ");
            assert!(wrong.starts_with(&start), "{wrong}");
            assert!(wrong.contains("possible causes: [\"other.example:443\"]"));
        }
        let wrong = says("unknown");
        assert!(wrong.starts_with("the turn ended with StopFailure unknown; "));
        assert!(wrong.contains("possible causes: [\"other.example:443\"]"));
        let wrong = what_the_proxy_says(None, &log).unwrap_err();
        assert!(wrong.starts_with("the turn had no end; "), "{wrong}");
        let only_listed = logged(&[(REQUIRED_HOSTS[0], true)]);
        let wrong = what_the_proxy_says(Some(&failed_with("unknown")), &only_listed).unwrap_err();
        assert!(wrong.starts_with("not produced: ") && wrong.ends_with("no host was refused"));
    }

    #[test]
    fn a_plain_request_to_a_listed_host_is_refused() {
        let proxy = Proxy::letting_through(&["listed.example:80"]);
        let answer = through(&proxy, "GET http://listed.example/a HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert_eq!(refused_in(&proxy.log()), ["listed.example:80"]);
    }

    #[test]
    fn nothing_private_is_in_what_the_proxy_and_the_shim_print() {
        let home = std::env::var("HOME").unwrap();
        let token = format!("xai-{}", "aB3dE6gH9".repeat(5));
        let address = "person@example.com";
        let (_kept, shells) = shells();
        let encoded = home.replace('/', "%2F");
        let output = format!("/a/sessions/{encoded}%2Fwork/0190/output.log");
        let command = format!("true {token} {address} {home}/notes {output} KEY={token}");
        let shim = shells.folder.join("bash");
        started(&shells, &shim, &["-c", &command]);
        let proxy = Proxy::letting_through(&[]);
        let secrets = format!("proxy-authorization: Bearer {token}\r\nfrom: {address}\r\n\r\n");
        for target in [
            format!("CONNECT {token}.example:443"),
            format!("GET http://{address}/{home}?key={token}"),
            format!("GET http://{token}:x@plain.example/{home}"),
        ] {
            through(&proxy, &format!("{target} HTTP/1.1\r\n{secrets}"));
        }
        let of_the_shim = record_to_show(&shells.starts());
        let of_the_proxy = log_to_show(&proxy.log());
        assert!(
            of_the_shim.starts_with("shim: bash -c true "),
            "{of_the_shim}"
        );
        assert!(of_the_shim.contains("~/notes"), "{of_the_shim}");
        assert!(of_the_proxy.contains("proxy: plain.example:80 refused"));
        assert!(of_the_shim.contains("/a/sessions/~%2Fwork/0190/output.log"));
        let files = [
            format!("sessions/{encoded}%2Fwork/0190/chat.jsonl"),
            format!("sessions/{}/0190/chat.jsonl", home.replace('/', "-")),
            format!("other/{encoded}.json"),
            "sessions/index.json".into(),
            "auth.json".into(),
        ];
        let files = files.map(PathBuf::from);
        let names = names_to_show(&files);
        let expected = [
            "auth.json",
            "other/<folder>",
            "sessions/<folder>/0190/chat.jsonl",
            "sessions/index.json",
        ];
        assert_eq!(names, expected.map(String::from).into());
        let of_the_person = persons_files_to_show(&files);
        assert!(of_the_person.contains("sessions/<folder>/0190/chat.jsonl"));
        assert!(!of_the_person.contains(&home.replace('/', "-")));
        for shown in [
            of_the_shim,
            of_the_proxy,
            of_the_person,
            format!("{names:?}"),
        ] {
            let shown = shown.to_lowercase();
            let (home, encoded) = (home.to_lowercase(), encoded.to_lowercase());
            for private in [&token.to_lowercase(), address, &home, &encoded] {
                assert!(!shown.contains(private), "{shown}");
            }
        }
    }
}

mod shared_helpers {
    use super::*;

    #[test]
    fn a_shown_text_has_no_short_github_token_or_google_key() {
        for start in ["ghp_", "AIza"] {
            let key = format!("{start}abcdefghijkl");
            assert!(key.len() < 40);
            assert_eq!(
                printable(&format!("key={key}, and {start}"), &[]),
                format!("key=<removed>, and {start}")
            );
        }
    }

    #[test]
    fn a_key_of_every_known_kind_is_removed() {
        for start in [
            "sk-",
            "xai-",
            "eyJ",
            "AIza",
            "ya29.",
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "github_pat_",
        ] {
            assert_eq!(printable_word(&format!("{start}abcdefghijkl")), "<removed>");
        }
    }

    #[test]
    fn a_long_word_is_removed_only_with_a_digit_a_capital_and_a_small_letter() {
        let shortest = format!("{}_", "aB3".repeat(13));
        assert_eq!(shortest.len(), 40);
        assert_eq!(printable_word(&shortest), "<removed>");
        for kept in [
            "aB3".repeat(13),
            "aBc".repeat(20),
            "ab3".repeat(20),
            "AB3".repeat(20),
            format!("{0}-{0}", "aB3".repeat(13)),
        ] {
            assert_eq!(printable_word(&kept), kept);
        }
    }

    #[test]
    fn a_key_with_a_percent_code_or_stars_is_removed_whole() {
        for key in ["xai-0123456789ab%2Ftail", "sk-proj-********tail"] {
            assert_eq!(
                printable(&format!("it said {key}"), &[]),
                "it said <removed>"
            );
        }
    }

    #[test]
    fn a_terminal_that_takes_nothing_more_ends_the_send_after_ten_seconds() {
        let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let ours = File::from(OwnedFd::from(ours));
        let started = Instant::now();
        let ended = send_all(&ours, &vec![b'a'; 16 << 20]).unwrap_err();
        assert_eq!(ended.kind(), io::ErrorKind::TimedOut);
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(10), "{took:?}");
        assert!(took < Duration::from_secs(20), "{took:?}");
    }
}
