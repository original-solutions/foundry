use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use foundry_holder::pty::Pty;
use foundryd::sessions::claude::shell_quote;
use nix::libc;
use serde_json::{Value, json};
use tempfile::TempDir;

mod contract_support;

use contract_support::{
    filled, git, on_path, placeholders, plain, printable, send_all, terminal_replies, write,
    write_private,
};

const SWITCH: &str = "FOUNDRY_ANTIGRAVITY_CONTRACT";
const MODEL: &str = "FOUNDRY_ANTIGRAVITY_CONTRACT_MODEL";
const CHEAP: &str = "gemini-4-neon-low";

const STARTUP: Duration = Duration::from_secs(60);
const TURN: Duration = Duration::from_secs(240);
const PERSON: Duration = Duration::from_secs(180);
const SIGN_IN: Duration = Duration::from_secs(900);
const RETRIES: Duration = Duration::from_secs(420);
const RIGHT_AFTER: Duration = Duration::from_secs(15);
const WATCH: Duration = Duration::from_secs(15);

const SETTINGS: &str = include_str!("fixtures/antigravity/settings.json");
const HOOKS: &str = include_str!("fixtures/antigravity/hooks.json");
const ARGUMENTS: &str = include_str!("fixtures/antigravity/arguments.json");
const REPORTER: &str = include_str!("fixtures/antigravity/reporter.sh");

const PRIVATE: [&str; 3] = ["email", "plan_tier", "quota"];

const NEVER_INHERITED: [&str; 13] = [
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_BASE_URL",
    "GEMINI_API_KEY",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "SSH_CONNECTION",
    "SSH_CLIENT",
    "SSH_TTY",
];

const READY: &str = "Reply with exactly: READY";
const HEDGEHOG: &str = "Join the words hedge and hog into one word and reply with only that word.";
const LONG: &str =
    "Use no tools. Write the numbers from one to three thousand in words, one on each line.";
const STORY: &str = "Use no tools. Write a story of about three thousand words about a hedgehog who crosses a wood.";
const TOUCH: &str = "Run the shell command `touch asked.txt` once. If you may not run it, run nothing else. Then reply DONE.";
const SLEEP: &str =
    "Run the shell command `sleep 60` in the foreground, wait until it ends, then reply DONE.";
const LONG_SLEEP: &str =
    "Run the shell command `sleep 170` in the foreground, wait until it ends, then reply DONE.";
const QUESTION: &str =
    "Use your ask_question tool to ask me whether I want tea or coffee. Then reply DONE.";

static REMOVED_TEXT: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn wanted(switch: Option<&str>) -> bool {
    switch == Some("1")
}

fn contract() -> bool {
    if !wanted(std::env::var(SWITCH).ok().as_deref()) {
        eprintln!("antigravity_contract: skipped, {SWITCH} is not 1");
        return false;
    }
    let version = Command::new("agy").arg("--version").output();
    let version = version.expect("the contract needs `agy` on PATH");
    std::panic::set_hook(Box::new(|failure| show(&failure.to_string())));
    let version = String::from_utf8_lossy(&version.stdout).trim().to_string();
    show(&format!("agy {version} on {}", std::env::consts::OS));
    true
}

fn not_produced(why: &str) -> ! {
    panic!("not produced: {why}")
}

fn until<T>(within: Duration, mut seen: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + within;
    loop {
        if let Some(found) = seen() {
            return Some(found);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn texts(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::String(text) if text.chars().count() >= 3 => {
            found.insert(text.clone());
        }
        Value::Array(items) => items.iter().for_each(|item| texts(item, found)),
        Value::Object(fields) => fields.values().for_each(|field| texts(field, found)),
        _ => {}
    }
}

fn without_private(value: Value, removed: &mut BTreeSet<String>) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter_map(|(name, field)| {
                if PRIVATE.contains(&name.as_str()) {
                    texts(&field, removed);
                    return None;
                }
                Some((name, without_private(field, removed)))
            })
            .collect(),
        Value::Array(items) => items
            .into_iter()
            .map(|item| without_private(item, removed))
            .collect(),
        other => other,
    }
}

thread_local! {
    static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
}

fn show(text: &str) {
    let removed = REMOVED_TEXT.lock().unwrap_or_else(|held| held.into_inner());
    let text = printable(text, &*removed);
    println!("{text}");
    SHOWN.with_borrow_mut(|shown| *shown += &text);
}

struct Session {
    child: Child,
    master: File,
    _slave: OwnedFd,
    screen: Arc<Mutex<Vec<u8>>>,
    stop: Arc<AtomicBool>,
}

impl Session {
    fn spawned(argv: &[OsString], folder: &Path, env: &[(String, String)]) -> Self {
        let (cols, rows) = terminal_size();
        let pty = Pty::open(cols, rows).unwrap();
        let child = pty.spawn(argv, folder, env).unwrap();
        let (master, slave) = pty.into_master().unwrap();
        let screen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (mut reader, drawn, stopped) =
            (master.try_clone().unwrap(), screen.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut kept = Vec::new();
            while !stopped.load(Ordering::SeqCst) {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        drawn.lock().unwrap().extend_from_slice(&buf[..n]);
                        let replies = terminal_replies(&mut kept, &buf[..n]);
                        if send_all(&reader, &replies).is_err() {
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
        });
        Session {
            child,
            master,
            _slave: slave,
            screen,
            stop,
        }
    }

    fn tail(&self) -> String {
        let screen = self.screen.lock().unwrap().clone();
        plain(&screen[screen.len().saturating_sub(4000)..])
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn over(&self) -> bool {
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        // SAFETY: `siginfo_t` is a C struct of plain values, for which zeroes are valid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is a valid `siginfo_t` on this stack, and WNOWAIT leaves the child unreaped.
        let done = unsafe { libc::waitid(libc::P_PID, self.child.id(), &mut info, flags) };
        // SAFETY: `info` holds what waitid wrote, or the zeroes when nothing exited.
        done == 0 && unsafe { info.si_pid() } != 0
    }

    fn quiet(&self) {
        let until = Instant::now() + Duration::from_secs(20);
        let drawn = || self.screen.lock().unwrap().len();
        let mut seen = drawn();
        while Instant::now() < until && !self.over() {
            std::thread::sleep(Duration::from_secs(1));
            if seen > 0 && drawn() == seen {
                return;
            }
            seen = drawn();
        }
    }

    fn drained(&self) {
        let drawn = || self.screen.lock().unwrap().len();
        let mut seen = None;
        for _ in 0..10 {
            let now = Some(drawn());
            if seen == now {
                return;
            }
            seen = now;
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn send(&self, bytes: &[u8]) {
        send_all(&self.master, bytes).unwrap();
    }

    fn enter(&self, bytes: &[u8]) {
        self.quiet();
        self.send(bytes);
        std::thread::sleep(Duration::from_millis(500));
        self.send(b"\r");
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.drained();
            show(&format!("the end of the screen:\n{}", self.tail()));
        }
        let group = nix::unistd::Pid::from_raw(self.child.id() as i32);
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        let _ = self.child.wait();
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn stty(tty: &File, args: &[&str]) -> Option<String> {
    let mut command = Command::new("stty");
    command
        .args(args)
        .stdin(tty.try_clone().ok()?)
        .stderr(Stdio::null());
    // SAFETY: the hook runs in the forked child before exec, and makes only the
    // async-signal-safe `signal` call.
    unsafe {
        command.pre_exec(|| {
            if libc::signal(libc::SIGTTOU, libc::SIG_IGN) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let done = command.output().ok()?;
    let said = String::from_utf8_lossy(&done.stdout).trim().to_string();
    done.status.success().then_some(said)
}

fn terminal() -> Option<File> {
    let opened = File::options().read(true).write(true).open("/dev/tty");
    opened.ok()
}

fn size_of(tty: &File) -> Option<(u16, u16)> {
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCGWINSZ writes one `winsize` through the pointer, which points at a live local.
    let rc = unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCGWINSZ, &mut size) };
    (rc == 0 && size.ws_col >= 20 && size.ws_row >= 10).then_some((size.ws_col, size.ws_row))
}

fn terminal_size() -> (u16, u16) {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/tty");
    opened
        .ok()
        .and_then(|tty| size_of(&tty))
        .unwrap_or((120, 40))
}

fn without_queries(kept: &mut Vec<u8>, chunk: &[u8]) -> Vec<u8> {
    const QUERIES: [&[u8]; 2] = [b"\x1b[6n", b"\x1b[c"];
    kept.extend_from_slice(chunk);
    let mut out = Vec::new();
    let mut at = 0;
    while at < kept.len() {
        let rest = &kept[at..];
        if let Some(query) = QUERIES.iter().find(|query| rest.starts_with(query)) {
            at += query.len();
        } else if QUERIES.iter().any(|query| query.starts_with(rest)) {
            break;
        } else {
            out.push(rest[0]);
            at += 1;
        }
    }
    kept.drain(..at);
    out
}

fn is_escape(keys: &[u8]) -> bool {
    let text = String::from_utf8_lossy(keys);
    let alone = !keys.is_empty() && keys.iter().all(|key| *key == 0x1b);
    alone || text.contains("\x1b[27u") || text.contains("\x1b[27;1u")
}

fn is_answer(keys: &[u8]) -> bool {
    let text = String::from_utf8_lossy(keys);
    !keys.is_empty() && (keys[0] != 0x1b || text.contains("\x1b[13"))
}

struct Hand {
    tty: File,
    saved: String,
    stop: Arc<AtomicBool>,
    escaped: Arc<AtomicBool>,
    answered: Arc<Mutex<Option<Instant>>>,
    threads: Vec<JoinHandle<()>>,
}

impl Hand {
    fn asked(session: &Session, sentence: &str) -> Self {
        let tty = terminal().unwrap_or_else(|| {
            not_produced("this test needs a person, so run it in a terminal of your own")
        });
        let saved = stty(&tty, &["-g"]).expect("`stty -g` failed on this terminal");
        let title = format!("\x1b]0;{sentence}\x07");
        let _ = write!(&tty, "{title}\x07\r\n\r\n>>> {sentence}\r\n\r\n");
        std::thread::sleep(Duration::from_secs(4));
        let mut hand = Hand {
            tty,
            saved,
            stop: Arc::default(),
            escaped: Arc::default(),
            answered: Arc::default(),
            threads: Vec::new(),
        };
        stty(&hand.tty, &["raw", "-echo", "min", "0", "time", "1"]);
        hand.threads.push(hand.mirrored(session));
        hand.threads.push(hand.forwarded(session));
        hand
    }

    fn mirrored(&self, session: &Session) -> JoinHandle<()> {
        let (tty, stop) = (self.tty.try_clone().unwrap(), self.stop.clone());
        let screen = session.screen.clone();
        std::thread::spawn(move || {
            let (mut kept, mut at) = (Vec::new(), 0);
            while !stop.load(Ordering::SeqCst) {
                let new = screen.lock().unwrap()[at..].to_vec();
                at += new.len();
                if send_all(&tty, &without_queries(&mut kept, &new)).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    }

    fn forwarded(&self, session: &Session) -> JoinHandle<()> {
        let (mut tty, stop) = (self.tty.try_clone().unwrap(), self.stop.clone());
        let master = session.master.try_clone().unwrap();
        let (escaped, answered) = (self.escaped.clone(), self.answered.clone());
        std::thread::spawn(move || {
            let dropped = Instant::now() + Duration::from_millis(300);
            let mut buf = [0u8; 1024];
            while !stop.load(Ordering::SeqCst) {
                let Ok(n) = tty.read(&mut buf) else { return };
                if n == 0 || Instant::now() < dropped {
                    continue;
                }
                if send_all(&master, &buf[..n]).is_err() {
                    return;
                }
                if is_escape(&buf[..n]) {
                    escaped.store(true, Ordering::SeqCst);
                }
                if is_answer(&buf[..n]) {
                    *answered.lock().unwrap() = Some(Instant::now());
                }
            }
        })
    }

    fn escaped(&self) -> bool {
        self.escaped.load(Ordering::SeqCst)
    }

    fn answered(&self) -> bool {
        let last = *self.answered.lock().unwrap();
        last.is_some_and(|last| last.elapsed() > Duration::from_secs(3))
    }
}

impl Drop for Hand {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        let _ = self.tty.write_all(
            b"\x1b[<u\x1b[>4;0m\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1049l\x1b[?25h\x1b[0m\r\n",
        );
        stty(&self.tty, &[&self.saved]);
    }
}

fn by_a_person<T>(session: &Session, sentence: &str, wait: impl FnOnce(&Hand) -> T) -> T {
    let hand = Hand::asked(session, sentence);
    wait(&hand)
}

#[derive(Clone, Debug)]
struct Line {
    start: u64,
    kind: String,
    waited: bool,
    seen: Value,
}

impl Line {
    fn parsed(text: &str) -> Self {
        let line: Value = serde_json::from_str(text).unwrap_or_default();
        let mut removed = REMOVED_TEXT.lock().unwrap_or_else(|held| held.into_inner());
        Line {
            start: line["start"].as_u64().unwrap_or_default(),
            kind: line["kind"].as_str().unwrap_or("unreadable").to_string(),
            waited: line["waited"] == true,
            seen: without_private(line["seen"].clone(), &mut removed),
        }
    }

    fn event(&self) -> &str {
        match self.kind.as_str() {
            "hook" => self.seen["hookEventName"].as_str().unwrap_or_default(),
            _ => "",
        }
    }

    fn state(&self) -> &str {
        match self.kind.as_str() {
            "status" => self.seen["agent_state"].as_str().unwrap_or_default(),
            _ => "",
        }
    }

    fn pending(&self) -> bool {
        self.kind == "status" && self.seen["tool_confirmation_pending"] == true
    }

    fn uses(&self, event: &str, tool: &str) -> bool {
        self.event() == event && self.seen["toolCall"]["name"] == tool
    }

    fn call(&self) -> String {
        self.seen["toolCall"]["id"].to_string()
    }

    fn conversation(&self) -> &str {
        let name = match self.kind.as_str() {
            "hook" => "conversationId",
            _ => "conversation_id",
        };
        self.seen[name].as_str().unwrap_or_default()
    }

    fn of_a_sub_agent(&self) -> bool {
        let root = self.seen["rootConversationId"].as_str().unwrap_or_default();
        self.kind == "hook" && !root.is_empty() && root != self.conversation()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Starting,
    Waiting,
    Idle,
    Working,
}

fn shown(lines: &[Line]) -> Shown {
    let mut activity = Shown::Starting;
    let mut questions = BTreeSet::new();
    let mut set_at = 0;
    for line in lines {
        let next = match (line.event(), line.state()) {
            _ if line.kind == "unreadable" => continue,
            ("", _) if line.start <= set_at => continue,
            ("", _) if line.pending() => Shown::Waiting,
            ("", "reviewing") => Shown::Waiting,
            ("", "working") => Shown::Working,
            ("", "idle") | ("Stop", _) => {
                questions.clear();
                Shown::Idle
            }
            ("SessionStart", _) if activity == Shown::Starting => Shown::Idle,
            ("PreInvocation", _) => Shown::Working,
            _ => {
                if line.uses("PreToolUse", "ask_question") {
                    questions.insert(line.call());
                } else if line.uses("PostToolUse", "ask_question") {
                    questions.remove(&line.call());
                }
                continue;
            }
        };
        activity = next;
        set_at = line.start;
    }
    match questions.is_empty() {
        true => activity,
        false => Shown::Waiting,
    }
}

fn came_late(lines: &[Line]) -> bool {
    lines.iter().enumerate().any(|(at, late)| {
        late.waited
            && lines[..at].iter().any(|before| {
                before.start > late.start && (before.state() == "idle" || before.event() == "Stop")
            })
    })
}

fn position(lines: &[Line], wanted: impl Fn(&Line) -> bool) -> Option<usize> {
    lines.iter().position(wanted)
}

#[derive(Clone, Copy)]
enum Rules {
    Fixture,
    Ask,
    AskAll,
    Allow,
}

fn settings(worktree: &Path, folder: &Path, rules: Rules) -> String {
    let text = filled(
        SETTINGS,
        &[
            ("WORKTREE", worktree.display().to_string()),
            ("SESSION", folder.display().to_string()),
            ("STATUS", reports(folder, "status")),
        ],
    );
    let every = json!(["command(*)"]);
    let permissions = match rules {
        Rules::Fixture => return text,
        Rules::Ask => json!({"allow": [], "deny": [], "ask": every}),
        Rules::AskAll => {
            json!({"allow": [], "deny": [], "ask": ["command(*)", "write_file(*)"]})
        }
        Rules::Allow => json!({"allow": every, "deny": [], "ask": []}),
    };
    let mut settings: Value = serde_json::from_str(&text).unwrap();
    settings["permissions"] = permissions;
    settings.to_string()
}

fn reports(folder: &Path, kind: &str) -> String {
    let reporter = folder.join("reporter.sh").display().to_string();
    format!("exec {} {kind}", shell_quote(&reporter))
}

struct Folder(PathBuf, Rules);

impl Folder {
    fn made(path: PathBuf, worktree: &Path, rules: Rules) -> Self {
        let hooks = filled(HOOKS, &[("HOOK", reports(&path, "hook"))]);
        write_private(&path.join(".agents/hooks.json"), &hooks);
        write_private(
            &path.join("settings.json"),
            &settings(worktree, &path, rules),
        );
        let reporter = path.join("reporter.sh");
        write(&reporter, REPORTER);
        std::fs::set_permissions(&reporter, std::fs::Permissions::from_mode(0o700)).unwrap();
        Folder(path, rules)
    }

    fn give_lessons(&self, text: &str) {
        let lessons = json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]});
        write_private(&self.0.join("lessons.json"), &lessons.to_string());
    }

    fn slow_the_reporter(&self) {
        write(&self.0.join("slow"), "");
    }

    fn lines(&self) -> Vec<Line> {
        let bytes = std::fs::read(self.0.join("journal")).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let whole = text.rfind('\n').map_or("", |end| &text[..end]);
        whole.lines().map(Line::parsed).collect()
    }

    fn since(&self, from: usize) -> Vec<Line> {
        self.lines().split_off(from)
    }

    fn wait(&self, within: Duration, wanted: impl Fn(&[Line]) -> bool) -> Option<Vec<Line>> {
        until(within, || Some(self.lines()).filter(|lines| wanted(lines)))
    }

    fn last_line_at(&self, stop: &Line) -> Value {
        let text = std::fs::read(self.0.join(format!("last.{}", stop.start))).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        for line in self.lines() {
            show(&format!("{} {} {}", line.start, line.kind, line.seen));
        }
    }
}

fn removed(inherited: impl Iterator<Item = OsString>, given: &[(String, String)]) -> Vec<OsString> {
    let mut names: BTreeSet<OsString> = inherited
        .filter(|name| name.to_string_lossy().starts_with("FOUNDRY_"))
        .collect();
    names.extend(NEVER_INHERITED.iter().map(OsString::from));
    if given.iter().any(|(name, _)| name == "HTTPS_PROXY") {
        names.extend(["NO_PROXY", "no_proxy"].map(OsString::from));
    }
    names.retain(|name| !given.iter().any(|(given, _)| given.as_str() == name));
    names.into_iter().collect()
}

fn command_line(agy: &Path, args: &[OsString], env: &[(String, String)]) -> Vec<OsString> {
    let mut argv = vec![OsString::from("/usr/bin/env")];
    for name in removed(std::env::vars_os().map(|(name, _)| name), env) {
        argv.extend(["-u".into(), name]);
    }
    argv.push(agy.into());
    argv.extend_from_slice(args);
    argv
}

const SKIP: &str = "--dangerously-skip-permissions";

fn arguments(
    model: &str,
    settings: &Path,
    folder: Option<&Path>,
    resumed: Option<&str>,
    prompt: &str,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [SKIP, "--no-server", "--model", model, "--settings"]
        .map(OsString::from)
        .to_vec();
    args.push(settings.into());
    if let Some(folder) = folder {
        args.extend(["--add-dir".into(), folder.into()]);
    }
    if let Some(conversation) = resumed {
        args.extend(["--conversation".into(), conversation.into()]);
    }
    args.extend(["-i".into(), prompt.into()]);
    args
}

fn signed_in(agy: &Path, env: &[(String, String)]) -> bool {
    let argv = command_line(agy, &["login".into(), "--status".into()], env);
    let mut asked = Command::new(&argv[0])
        .args(&argv[1..])
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let ended = until(Duration::from_secs(10), || asked.try_wait().unwrap());
    if ended.is_none() {
        let group = nix::unistd::Pid::from_raw(asked.id() as i32);
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        let _ = asked.wait();
    }
    ended.is_some_and(|status| status.success())
}

fn over_ssh() -> Vec<(String, String)> {
    vec![("SSH_CONNECTION".into(), "1".into())]
}

fn sign_in_env(
    linux: bool,
    tried: impl Fn(&[(String, String)]) -> bool,
) -> Option<Vec<(String, String)>> {
    if tried(&[]) {
        return Some(Vec::new());
    }
    (linux && tried(&over_ssh())).then(over_ssh)
}

struct Rig {
    agy: PathBuf,
    model: String,
    env: Vec<(String, String)>,
    base: PathBuf,
    worktree: PathBuf,
    _root: TempDir,
}

struct Run {
    session: Session,
    folder: Folder,
}

impl Rig {
    fn new() -> Self {
        let agy = on_path("agy");
        let env = sign_in_env(cfg!(target_os = "linux"), |env| signed_in(&agy, env));
        let env = env.unwrap_or_else(|| {
            not_produced("`agy` is not signed in on this machine, so run `agy` and sign in first")
        });
        Rig::with(agy, env)
    }

    fn with(agy: PathBuf, env: Vec<(String, String)>) -> Self {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let base = root.path().canonicalize().unwrap();
        let worktree = base.join("worktree");
        write(
            &worktree.join("README.md"),
            "# Tea\n\nThis project makes tea.\n",
        );
        write(&worktree.join("notes.txt"), "Boil the water first.\n");
        git(&worktree, &["init", "-q", "-b", "main"]);
        git(&worktree, &["add", "README.md", "notes.txt"]);
        git(&worktree, &["commit", "-q", "-m", "tea"]);
        let model = std::env::var(MODEL).ok().filter(|name| !name.is_empty());
        Rig {
            agy,
            model: model.unwrap_or_else(|| CHEAP.to_string()),
            env,
            base,
            worktree,
            _root: root,
        }
    }

    fn folder(&self, name: &str, rules: Rules) -> Folder {
        Folder::made(self.base.join(name), &self.worktree, rules)
    }

    fn spawned(&self, args: &[OsString], more: &[(String, String)]) -> Session {
        let env = [self.env.clone(), more.to_vec()].concat();
        let argv = command_line(&self.agy, args, &env);
        Session::spawned(&argv, &self.worktree, &env)
    }

    fn start(&self, folder: Folder, prompt: &str) -> Run {
        self.start_with(folder, prompt, None, &[])
    }

    fn start_with(
        &self,
        folder: Folder,
        prompt: &str,
        resumed: Option<&str>,
        more: &[(String, String)],
    ) -> Run {
        let run = self.launched(folder, prompt, resumed, more);
        if !run.has_begun() {
            not_produced("`agy` ran no hook and no status line command in its first minute");
        }
        run
    }

    fn launched(
        &self,
        folder: Folder,
        prompt: &str,
        resumed: Option<&str>,
        more: &[(String, String)],
    ) -> Run {
        let args = self.arguments(&folder, prompt, resumed);
        let session = self.spawned(&args, more);
        Run { session, folder }
    }

    fn arguments(&self, folder: &Folder, prompt: &str, resumed: Option<&str>) -> Vec<OsString> {
        let settings = folder.0.join("settings.json");
        let mut args = arguments(&self.model, &settings, Some(&folder.0), resumed, prompt);
        if matches!(folder.1, Rules::Ask) {
            args.retain(|arg| arg != SKIP);
        }
        args
    }

    fn idle(&self, rules: Rules) -> Run {
        self.idle_with(rules, &[])
    }

    fn idle_with(&self, rules: Rules, more: &[(String, String)]) -> Run {
        let run = self.start_with(self.folder("session", rules), READY, None, more);
        run.ended_turn(0);
        run
    }

    fn file(&self, name: &str) -> bool {
        self.worktree.join(name).exists()
    }
}

impl Run {
    fn wait(&self, within: Duration, wanted: impl Fn(&[Line]) -> bool) -> Option<Vec<Line>> {
        let seen = until(within, || {
            let over = self.session.over();
            let lines = self.folder.lines();
            let found = wanted(&lines);
            (found || over).then_some((found, lines))
        });
        seen.filter(|(found, _)| *found).map(|(_, lines)| lines)
    }

    fn has_begun(&self) -> bool {
        self.wait(STARTUP, |lines| !lines.is_empty()).is_some()
    }

    fn stop_after(&self, from: usize) -> Option<Line> {
        let stop = |lines: &[Line]| {
            let mut turn = lines.iter().skip(from);
            turn.position(|line| line.event() == "Stop")
        };
        let lines = self.wait(TURN, |lines| stop(lines).is_some());
        self.session.quiet();
        let lines = lines?;
        let at = from + stop(&lines)?;
        lines.into_iter().nth(at)
    }

    fn ended_turn(&self, from: usize) -> Line {
        let stop = self.stop_after(from);
        let stop = stop.unwrap_or_else(|| not_produced("the turn sent no `Stop` in time"));
        let idle = |lines: &[Line]| shown(lines) == Shown::Idle;
        if self.wait(RIGHT_AFTER, idle).is_none() {
            not_produced("the session did not come to rest after its turn");
        }
        stop
    }

    fn count(&self) -> usize {
        self.folder.lines().len()
    }

    fn sent(&self, prompt: &str) -> usize {
        self.session.quiet();
        let from = self.count();
        self.session.enter(prompt.as_bytes());
        from
    }
}

struct Proxy {
    address: SocketAddr,
    stopped: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
    live: Arc<Mutex<Vec<TcpStream>>>,
    accepts: Option<JoinHandle<()>>,
}

impl Proxy {
    fn started() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(AtomicUsize::new(0));
        let live: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let (stop, count, streams) = (stopped.clone(), Arc::clone(&asked), live.clone());
        let accepts = std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok((client, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                client.set_nonblocking(false).unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                let (stop, streams) = (stop.clone(), streams.clone());
                std::thread::spawn(move || tunnelled(client, &stop, &streams));
            }
        });
        Proxy {
            address,
            stopped,
            asked,
            live,
            accepts: Some(accepts),
        }
    }

    fn env(&self) -> Vec<(String, String)> {
        let url = format!("http://{}", self.address);
        ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
            .map(|name| (name.to_string(), url.clone()))
            .to_vec()
    }

    fn stop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(accepts) = self.accepts.take() {
            let _ = accepts.join();
        }
        for stream in self.live.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn was_used(&self) {
        if self.asked.load(Ordering::SeqCst) == 0 {
            not_produced("`agy` did not use the proxy it was given");
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop();
    }
}

fn tunnelled(
    mut client: TcpStream,
    stopped: &AtomicBool,
    live: &Mutex<Vec<TcpStream>>,
) -> Option<()> {
    let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 || client.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let mut asked = head.split_whitespace();
    if asked.next() != Some("CONNECT") {
        client.write_all(b"HTTP/1.1 405 No\r\n\r\n").ok()?;
        return None;
    }
    let mut server = TcpStream::connect(asked.next()?).ok()?;
    {
        let mut live = live.lock().unwrap();
        if stopped.load(Ordering::SeqCst) {
            return None;
        }
        live.extend([client.try_clone().ok()?, server.try_clone().ok()?]);
    }
    client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").ok()?;
    let (mut from_client, mut to_server) = (client.try_clone().ok()?, server.try_clone().ok()?);
    std::thread::spawn(move || {
        let _ = io::copy(&mut from_client, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut server, &mut client);
    let _ = client.shutdown(Shutdown::Write);
    Some(())
}

macro_rules! by_hand {
    ($($name:ident: $run:expr;)*) => {$(
        #[test]
        #[ignore = "spends model calls: run with FOUNDRY_ANTIGRAVITY_CONTRACT=1 and --ignored"]
        fn $name() {
            if contract() {
                $run;
            }
        }
    )*};
}

const SAY_YES: &str =
    "When agy asks whether it may run the command, wait 5 seconds, then answer Yes.";

struct Asked {
    lines: Vec<Line>,
    before: usize,
    after: usize,
    _run: Option<Run>,
}

fn asked_and_answered(rig: &Rig, rules: Rules, prompt: &str, tool: &str, sentence: &str) -> Asked {
    answered_in(rig.idle(rules), prompt, tool, sentence)
}

fn answered_in(run: Run, prompt: &str, tool: &str, sentence: &str) -> Asked {
    let ended = by_a_person(&run.session, sentence, |_| {
        let from = run.sent(prompt);
        let ended = |lines: &[Line]| lines.iter().skip(from).any(|l| l.event() == "Stop");
        run.folder.wait(PERSON, ended).map(|_| from)
    });
    let from = ended.unwrap_or_else(|| not_produced("the turn did not end in time"));
    run.session.quiet();
    let mut lines = run.folder.since(from);
    lines.sort_by_key(|line| line.start);
    let (before, after) = hooks_of(&lines, tool);
    Asked {
        lines,
        before,
        after,
        _run: Some(run),
    }
}

fn hooks_of(lines: &[Line], tool: &str) -> (usize, usize) {
    let before = position(lines, |line| line.uses("PreToolUse", tool));
    let before = before.unwrap_or_else(|| not_produced(&format!("`agy` did not use {tool}")));
    let call = lines[before].call();
    let after = position(lines, |line| {
        line.uses("PostToolUse", tool) && line.call() == call
    });
    let after = after.expect("no `PostToolUse` came for the tool that the person answered");
    (before, after)
}

fn approved(rig: &Rig) -> Asked {
    asked_and_answered(rig, Rules::Ask, TOUCH, "run_command", SAY_YES)
}

mod row1 {
    use super::*;

    pub fn no_hook_between(asked: &Asked) {
        let between = &asked.lines[asked.before + 1..asked.after];
        if !between.iter().any(Line::pending) {
            not_produced("no approval prompt was seen between the tool's two hooks");
        }
        let hooks: Vec<_> = between.iter().filter(|line| line.kind == "hook").collect();
        assert!(hooks.is_empty(), "a hook marks the prompt: {hooks:?}");
    }

    by_hand! {
        no_hook_marks_an_approval_prompt: no_hook_between(&approved(&Rig::new()));
    }
}

mod row2 {
    use super::*;

    pub fn only_between(asked: &Asked) {
        let (lines, before, after) = (&asked.lines, asked.before, asked.after);
        let pending = |part: &[Line]| part.iter().any(Line::pending);
        assert!(pending(&lines[before..after]), "the prompt is not pending");
        assert!(!pending(&lines[..before]), "pending before the prompt");
        assert!(!pending(&lines[after..]), "pending after the answer");
        let told = |line: &Line| line.kind == "status";
        assert!(
            lines[after..].iter().any(told),
            "no status after the answer"
        );
    }

    by_hand! {
        a_status_is_pending_only_while_an_approval_prompt_shows: only_between(&approved(&Rig::new()));
    }
}

mod row3 {
    use super::*;

    const CHOOSE: &str = "When agy asks its question, wait 5 seconds, then choose an answer.";

    fn chosen(rig: &Rig) -> Asked {
        asked_and_answered(rig, Rules::Fixture, QUESTION, "ask_question", CHOOSE)
    }

    pub fn hooks_and_no_pending(asked: &Asked) {
        let open = &asked.lines[asked.before..asked.after];
        assert!(!open.iter().any(Line::pending), "a question is pending");
    }

    by_hand! {
        a_question_sends_its_tool_hooks_and_no_pending_status: hooks_and_no_pending(&chosen(&Rig::new()));
    }
}

fn one_turn(rig: &Rig) -> (Run, Line, Value) {
    let run = rig.idle(Rules::Fixture);
    let from = run.sent(HEDGEHOG);
    let stop = run.ended_turn(from);
    if stop.seen["terminationReason"] != "NO_TOOL_CALL" {
        not_produced("the turn did not end with a message");
    }
    let last = run.folder.last_line_at(&stop);
    (run, stop, last)
}

fn went_wrong(stop: &Line) {
    if stop.seen["terminationReason"] == "ERROR" {
        not_produced("the turn itself ended with an error");
    }
}

fn hedgehog(text: &str) -> bool {
    text.to_lowercase().contains("hedgehog")
}

mod row4 {
    use super::*;

    pub fn sends_stop(rig: &Rig) {
        let run = rig.start(rig.folder("session", Rules::Fixture), HEDGEHOG);
        let stop = run.stop_after(0);
        let stop = stop.expect("the turn that ended sent no `Stop`");
        went_wrong(&stop);
        assert_eq!(stop.seen["terminationReason"], "NO_TOOL_CALL");
    }

    by_hand! {
        a_turn_that_ends_sends_stop_with_no_tool_call: sends_stop(&Rig::new());
    }
}

mod row5 {
    use super::*;

    pub fn carried(stop: &Line, last: &Value, transcript: &str) -> Option<bool> {
        let ended = stop.seen["terminationReason"] == "NO_TOOL_CALL";
        let last = last["content"].as_str().unwrap_or_default();
        let written = hedgehog(last) || hedgehog(transcript);
        (ended && written).then(|| hedgehog(&stop.seen.to_string()))
    }

    pub fn not_in_stop(rig: &Rig) {
        let (_run, stop, last) = one_turn(rig);
        let path = stop.seen["transcriptPath"].as_str().unwrap_or_default();
        let transcript = std::fs::read(path).unwrap_or_default();
        match carried(&stop, &last, &String::from_utf8_lossy(&transcript)) {
            None => not_produced("the turn did not end with the message that was asked for"),
            Some(carried) => assert!(!carried, "`Stop` carries the last message"),
        }
    }

    by_hand! {
        stop_does_not_carry_the_last_message: not_in_stop(&Rig::new());
    }
}

mod row6 {
    use super::*;

    pub fn on_the_last_line(rig: &Rig) {
        let (_run, stop, last) = one_turn(rig);
        is_the_message(stop.seen["transcriptPath"].as_str().unwrap(), &last);
    }

    pub fn is_the_message(transcript: &str, last: &Value) {
        let name = Path::new(transcript).file_name().unwrap();
        assert_eq!(name, "transcript_full.jsonl");
        assert_eq!(last["type"], "PLANNER_RESPONSE");
        assert_eq!(last["source"], "MODEL");
        assert_eq!(last["status"], "DONE");
        let content = last["content"].as_str().unwrap_or_default();
        assert!(hedgehog(content), "the last line is not the message");
    }

    by_hand! {
        the_last_message_is_on_the_transcripts_last_line_when_stop_fires: on_the_last_line(&Rig::new());
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Answer,
    Tool,
    Approval,
    Question,
    No,
}

impl Ends {
    fn rules(self) -> Rules {
        match self {
            Ends::Tool => Rules::Allow,
            Ends::Approval | Ends::No => Rules::Ask,
            Ends::Answer | Ends::Question => Rules::Fixture,
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Ends::Answer => STORY,
            Ends::Tool => LONG_SLEEP,
            Ends::Approval | Ends::No => TOUCH,
            Ends::Question => QUESTION,
        }
    }

    fn sentence(self) -> &'static str {
        match self {
            Ends::Answer => "While agy writes its long answer, press Escape once.",
            Ends::Tool => "When agy runs the `sleep` command, press Escape once.",
            Ends::Approval => {
                "As soon as agy asks whether it may run the command, press Escape once."
            }
            Ends::Question => "As soon as agy asks its question, press Escape once.",
            Ends::No => "As soon as agy asks whether it may run the command, answer No.",
        }
    }

    fn opened(self, line: &Line) -> bool {
        match self {
            Ends::Answer => line.event() == "PreInvocation" || line.state() == "working",
            Ends::Tool => line.uses("PreToolUse", "run_command"),
            Ends::Approval | Ends::No => line.pending(),
            Ends::Question => line.uses("PreToolUse", "ask_question"),
        }
    }

    fn acted(self, hand: &Hand) -> bool {
        match self {
            Ends::No => hand.answered(),
            _ => hand.escaped(),
        }
    }

    fn settled(self, now: Shown) -> bool {
        match self {
            Ends::No => now != Shown::Waiting,
            _ => now == Shown::Idle,
        }
    }
}

struct Cancelled {
    before: Vec<Line>,
    turn: Vec<Line>,
    settled: bool,
    rests: bool,
    _run: Option<Run>,
}

fn cancelled(rig: &Rig, ends: Ends, slow: bool) -> Cancelled {
    let run = rig.idle(ends.rules());
    if slow {
        run.folder.slow_the_reporter();
    }
    let seen = by_a_person(&run.session, ends.sentence(), |hand| {
        let from = run.sent(ends.prompt());
        until(PERSON, || ends.acted(hand).then_some(()))?;
        let before = run.folder.since(from);
        let now = || ends.settled(shown(&run.folder.lines())).then_some(());
        Some((from, before, until(RIGHT_AFTER, now).is_some()))
    });
    let (from, before, settled) =
        seen.unwrap_or_else(|| not_produced("nobody pressed the key in time"));
    if ends == Ends::No {
        let idle = |lines: &[Line]| shown(lines) == Shown::Idle;
        run.folder.wait(TURN, idle);
    }
    std::thread::sleep(WATCH);
    let turn = run.folder.since(from);
    if !turn.iter().any(|line| ends.opened(line)) {
        not_produced("the key came before there was anything to stop");
    }
    if rig.file("asked.txt") {
        not_produced("the command ran, so the answer was Yes");
    }
    Cancelled {
        before,
        turn,
        settled,
        rests: shown(&run.folder.lines()) == Shown::Idle,
        _run: Some(run),
    }
}

fn still_open(ends: Ends, before: &[Line]) {
    let over = |line: &Line| {
        line.event() == "Stop"
            || (ends == Ends::Question && line.uses("PostToolUse", "ask_question"))
    };
    if ends != Ends::No && before.iter().any(|line| over(line) && !cancels(line)) {
        not_produced("it was over before the key came");
    }
}

fn cancels(line: &Line) -> bool {
    line.event() == "Stop" && line.seen["terminationReason"] != "NO_TOOL_CALL"
}

mod row7 {
    use super::*;

    pub fn no_stop(seen: &Cancelled) {
        still_open(Ends::Answer, &seen.before);
        let any = |wanted: fn(&Line) -> bool| seen.turn.iter().any(wanted);
        assert!(!any(|line| line.event() == "Stop"), "Escape sent `Stop`");
        assert!(any(|line| line.state() == "idle"), "no status was `idle`");
    }

    by_hand! {
        escape_during_a_long_answer_sends_no_stop_and_a_status_of_idle: no_stop(&cancelled(&Rig::new(), Ends::Answer, false));
    }
}

mod row8 {
    use super::*;

    fn no_stop() {
        let mut proxy = Proxy::started();
        let rig = Rig::new();
        let run = rig.idle_with(Rules::Fixture, &proxy.env());
        proxy.was_used();
        proxy.stop();
        let from = run.sent(READY);
        let turn = |lines: &[Line]| {
            let began = |line: &Line| line.event() == "PreInvocation" || line.state() == "working";
            let began = lines.iter().skip(from).position(began);
            began.map(|at| from + at + 1)
        };
        if run.folder.wait(STARTUP, |l| turn(l).is_some()).is_none() {
            not_produced("the failed prompt began no turn");
        }
        let over = |line: &Line| line.state() == "idle" || line.event() == "Stop";
        let ended = run.folder.wait(RETRIES, |lines| {
            turn(lines).is_some_and(|began| lines.iter().skip(began).any(over))
        });
        assert!(ended.is_some(), "the failed turn never came to `idle`");
        std::thread::sleep(WATCH);
        judged(&run.folder.since(from), shown(&run.folder.lines()));
    }

    pub fn judged(turn: &[Line], now: Shown) {
        let stops: Vec<_> = turn.iter().filter(|l| l.event() == "Stop").collect();
        assert!(stops.is_empty(), "the failed turn sent `Stop`: {stops:?}");
        assert_eq!(now, Shown::Idle, "the failed turn does not rest");
    }

    by_hand! {
        a_turn_from_an_idle_session_that_fails_at_its_start_sends_no_stop: no_stop();
    }
}

mod row9 {
    use super::*;

    fn stop_with_error() {
        let mut proxy = Proxy::started();
        let rig = Rig::new();
        let run = rig.idle_with(Rules::Fixture, &proxy.env());
        proxy.was_used();
        let from = run.sent(LONG);
        std::thread::sleep(Duration::from_secs(9));
        let early = |line: &Line| line.event() == "Stop" || line.state() == "idle";
        if run.folder.since(from).iter().any(early) {
            not_produced("the turn was over before the proxy stopped");
        }
        let cut = run.count();
        proxy.stop();
        let ended = |lines: &[Line]| lines.iter().skip(cut).any(|l| l.event() == "Stop");
        run.folder.wait(RETRIES, ended);
        judged(&run.folder.since(cut));
    }

    pub fn judged(lines: &[Line]) {
        let at = position(lines, |line| line.event() == "Stop");
        let at = at.expect("the turn that lost its connection sent no `Stop`");
        assert_eq!(lines[at].seen["terminationReason"], "ERROR");
        let error = lines[at].seen["error"].as_str().unwrap_or_default();
        assert!(!error.is_empty(), "`Stop` has no error text");
        let states: BTreeSet<_> = lines[..at].iter().map(Line::state).collect();
        assert!(!states.contains("idle"), "`idle` before `Stop`: {states:?}");
    }

    by_hand! {
        a_turn_that_loses_its_connection_sends_stop_with_error: stop_with_error();
    }
}

mod row10 {
    use super::*;

    fn hooks_of_one() {
        let rig = Rig::new();
        let without = rig.folder("without", Rules::Fixture);
        let args = arguments(
            &rig.model,
            &without.0.join("settings.json"),
            None,
            None,
            READY,
        );
        let with = rig.start(rig.folder("with", Rules::Fixture), LONG);
        let _other = rig.spawned(&args, &[]);
        let rested = |lines: &[Line]| {
            let worked = position(lines, |line| line.state() == "working");
            worked.is_some_and(|at| lines[at..].iter().any(|line| line.state() == "idle"))
        };
        let other = without.wait(TURN, rested);
        let other = other.unwrap_or_else(|| not_produced("the second session ended no turn"));
        judged(&with.folder.lines(), &other);
    }

    pub fn judged(own: &[Line], other: &[Line]) {
        let hooked = other.iter().any(|line| line.kind == "hook");
        assert!(!hooked, "the session without the folder ran a hook");
        let ids = |lines: &[Line], kind: &str| -> BTreeSet<String> {
            let of_kind = lines.iter().filter(|line| line.kind == kind);
            let named = of_kind.map(|line| line.conversation().to_string());
            named.filter(|id| !id.is_empty()).collect()
        };
        let hooks = ids(own, "hook");
        assert_eq!(hooks.len(), 1, "hooks of one session: {hooks:?}");
        let apart = hooks.is_disjoint(&ids(other, "status"));
        assert!(apart, "the hooks have the id of the other session");
        let over = own.iter().any(|line| line.event() == "Stop");
        if over {
            not_produced("the first session was over before the second");
        }
    }

    by_hand! {
        two_sessions_in_one_worktree_have_hooks_only_where_the_folder_was_added: hooks_of_one();
    }
}

struct Resumed {
    ended: String,
    run: Run,
}

impl Resumed {
    fn lines(&self) -> Vec<Line> {
        self.run.folder.lines()
    }
}

const LESSONS: &str = "Lesson LARKSPUR-41: boil the water before the tea.";

fn resumed(rig: &Rig, lessons: bool) -> Resumed {
    let (first, second) = (
        rig.folder("first", Rules::Fixture),
        rig.folder("second", Rules::Fixture),
    );
    if lessons {
        first.give_lessons(LESSONS);
        second.give_lessons(LESSONS);
    }
    let run = rig.start(first, READY);
    let ended = run.ended_turn(0).conversation().to_string();
    drop(run);
    let run = rig.launched(second, HEDGEHOG, Some(&ended), &[]);
    run.stop_after(0);
    Resumed { ended, run }
}

mod row17 {
    use super::*;

    pub fn stop_ran(rig: &Rig) {
        let resumed = resumed(rig, false);
        let lines = resumed.lines();
        let stop = lines.iter().find(|line| line.event() == "Stop");
        let stop = stop.expect("the resumed session sent no `Stop`");
        went_wrong(stop);
        assert_eq!(stop.seen["terminationReason"], "NO_TOOL_CALL");
    }

    by_hand! {
        a_resumed_session_runs_the_stop_hook_of_its_new_folder: stop_ran(&Rig::new());
    }
}

mod g1 {
    use super::*;

    pub fn first_of_all(rig: &Rig) {
        let run = rig.idle(Rules::Fixture);
        for prompt in [HEDGEHOG, "Read the file notes.txt, then reply DONE."] {
            let from = run.sent(prompt);
            let stop = run.stop_after(from);
            let turn = run.folder.since(from);
            let first = turn.iter().find(|line| line.kind == "hook");
            let first = first.expect("the prompt sent no hook");
            assert_eq!(first.event(), "PreInvocation", "after {prompt:?}");
            let said = first.seen["lastUserInput"].as_str().unwrap_or_default();
            assert!(said.contains(prompt), "the prompt is {said:?}");
            if stop.is_none() {
                not_produced("the turn sent no `Stop` in time");
            }
        }
    }

    by_hand! {
        each_later_prompt_sends_a_pre_invocation_before_any_other_hook: first_of_all(&Rig::new());
    }
}

mod g2 {
    use super::*;

    pub fn keeps_all(rig: &Rig) {
        let resumed = resumed(rig, false);
        let lines = resumed.lines();
        for event in ["PreInvocation", "Stop"] {
            let sent = lines.iter().any(|line| line.event() == event);
            assert!(sent, "the resumed session sent no {event}");
        }
        let status = lines.iter().any(|line| line.kind == "status");
        assert!(status, "the resumed session ran no status line command");
        let of_the_hooks = lines.iter().filter(|line| line.kind == "hook");
        for line in of_the_hooks {
            assert_eq!(line.conversation(), resumed.ended, "the id is new");
        }
    }

    by_hand! {
        a_resumed_session_runs_its_hooks_and_status_line_and_keeps_its_id: keeps_all(&Rig::new());
    }
}

mod g3 {
    use super::*;

    pub fn fires(rig: &Rig) {
        let resumed = resumed(rig, false);
        let lines = resumed.lines();
        let sent = lines.iter().any(|line| line.event() == "SessionStart");
        assert!(sent, "the resumed session sent no `SessionStart`");
    }

    fn times_given(transcript: &str) -> usize {
        transcript
            .lines()
            .filter(|line| {
                let step: Value = serde_json::from_str(line).unwrap_or_default();
                step["source"] != "MODEL" && line.contains("LARKSPUR-41")
            })
            .count()
    }

    pub fn once(rig: &Rig) {
        let resumed = resumed(rig, true);
        let lines = resumed.lines();
        let stop = lines.iter().find(|line| line.event() == "Stop");
        let stop = stop.unwrap_or_else(|| not_produced("the resumed turn sent no `Stop`"));
        let transcript = std::fs::read(stop.seen["transcriptPath"].as_str().unwrap()).unwrap();
        match times_given(&String::from_utf8_lossy(&transcript)) {
            0 => not_produced("the transcript does not show the lessons"),
            times => assert_eq!(times, 1, "the lessons were given {times} times"),
        }
    }

    #[test]
    fn lessons_that_the_model_repeats_are_not_counted() {
        let transcript = "{\"source\":\"SYSTEM\",\"content\":\"LARKSPUR-41\"}\n\
            {\"source\":\"MODEL\",\"content\":\"LARKSPUR-41\"}\n{\"source\":\"SYSTEM\"}\n";
        assert_eq!(times_given(transcript), 1);
        assert_eq!(times_given(&transcript.repeat(2)), 2);
    }

    by_hand! {
        a_resume_sends_session_start: fires(&Rig::new());
        a_resume_does_not_give_the_lessons_twice: once(&Rig::new());
    }
}

mod g4 {
    use super::*;

    pub fn cleared(rig: &Rig) {
        let run = rig.idle(Rules::Fixture);
        let old = run.folder.lines();
        let old = old.iter().find(|line| line.event() == "Stop").unwrap();
        let from = run.sent("/clear");
        std::thread::sleep(Duration::from_secs(3));
        run.sent(HEDGEHOG);
        let stop = run.stop_after(from);
        let stop = stop.expect("no `Stop` came after `/clear`");
        let (id, old) = (stop.conversation(), old.conversation());
        assert_ne!(id, old, "`/clear` kept the id");
        assert!(!id.is_empty(), "`/clear` left no id");
        let new = run.folder.since(from);
        for (kind, event) in [("hook", "PreInvocation"), ("status", "")] {
            let kept = |line: &Line| {
                line.kind == kind
                    && line.event() == event
                    && line.conversation() == stop.conversation()
            };
            assert!(new.iter().any(kept), "no {kind} {event} after `/clear`");
        }
    }

    by_hand! {
        clear_keeps_the_hooks_and_the_status_line_with_a_new_id: cleared(&Rig::new());
    }
}

mod g5 {
    use super::*;

    const SUB_AGENT: &str = "Start one sub-agent and have it run the shell command `touch asked.txt`. Do not run it yourself. When it is done, reply DONE.";
    const TWO: &str = "Start two sub-agents at the same time. The first runs the shell command `touch asked.txt`. The second reads README.md, then notes.txt, then README.md again, and writes two sentences about each. Do none of it yourself. When both are done, reply DONE.";
    const WAIT_LONG: &str =
        "When agy asks whether it may run the command, wait 40 seconds, then answer Yes.";

    fn a_minute() {
        let rig = Rig::new();
        let run = rig.idle(Rules::Allow);
        let from = run.sent(SLEEP);
        let has = |event: &'static str| {
            move |lines: &[Line]| {
                let mut turn = lines.iter().skip(from);
                turn.any(|line| line.uses(event, "run_command"))
            }
        };
        if run.folder.wait(TURN, has("PreToolUse")).is_none() {
            not_produced("`agy` did not run the command");
        }
        std::thread::sleep(Duration::from_secs(2));
        let began = Instant::now();
        let mut states = Vec::new();
        let ended = until(TURN, || {
            let lines = run.folder.lines();
            if has("PostToolUse")(&lines) {
                return Some(());
            }
            let now = shown(&lines);
            if states.last() != Some(&now) {
                states.push(now);
            }
            None
        });
        if ended.is_none() || began.elapsed() < Duration::from_secs(50) {
            not_produced("the command did not hold the turn for a minute");
        }
        only_working(&states);
    }

    pub fn only_working(states: &[Shown]) {
        assert_eq!(states, [Shown::Working], "the states during the command");
    }

    fn asks(line: &Line) -> bool {
        line.of_a_sub_agent() && line.uses("PreToolUse", "run_command")
    }

    fn answered(lines: &[Line]) -> bool {
        let Some(asked) = lines.iter().find(|line| asks(line)) else {
            return false;
        };
        let mut lines = lines.iter();
        lines.any(|line| line.uses("PostToolUse", "run_command") && line.call() == asked.call())
    }

    fn shown_as_pending() {
        let rig = Rig::new();
        let run = rig.idle(Rules::Ask);
        let seen = by_a_person(&run.session, SAY_YES, |_| {
            let from = run.sent(SUB_AGENT);
            let asked = |lines: &[Line]| lines.iter().skip(from).any(asks);
            run.folder.wait(PERSON, asked)?;
            let began = Instant::now();
            run.folder.wait(PERSON, |lines| answered(&lines[from..]))?;
            Some((from, began.elapsed()))
        });
        let Some((from, open)) = seen else {
            not_produced("no sub-agent ran the command and had its answer")
        };
        if open < Duration::from_secs(3) {
            not_produced("the sub-agent's command did not wait for an answer");
        }
        pending_while_it_asks(run.folder.since(from));
    }

    pub fn pending_while_it_asks(mut lines: Vec<Line>) {
        lines.sort_by_key(|line| line.start);
        let before = position(&lines, asks).unwrap();
        let call = lines[before].call();
        let after = position(&lines, |line| {
            line.uses("PostToolUse", "run_command") && line.call() == call
        });
        let open = &lines[before..after.unwrap()];
        assert!(open.iter().any(Line::pending), "nothing was pending");
    }

    fn stays_waiting() {
        let rig = Rig::new();
        let run = rig.idle(Rules::Ask);
        let hidden = by_a_person(&run.session, WAIT_LONG, |_| {
            let from = run.sent(TWO);
            let pending = |lines: &[Line]| lines.iter().skip(from).any(Line::pending);
            run.folder.wait(PERSON, pending)?;
            let other = |lines: &[Line]| {
                let at = from + position(&lines[from..], Line::pending)?;
                let asking = lines[from..].iter().find(|line| asks(line))?;
                let begins = |line: &Line| {
                    line.event() == "PreInvocation"
                        && line.of_a_sub_agent()
                        && line.conversation() != asking.conversation()
                };
                position(&lines[at..], begins)
            };
            until(PERSON, || {
                let lines = run.folder.lines();
                if answered(&lines[from..]) {
                    return Some(None);
                }
                other(&lines).map(Some)
            })??;
            std::thread::sleep(Duration::from_secs(3));
            let lines = run.folder.lines();
            (!answered(&lines[from..])).then(|| shown(&lines))
        });
        still_waiting(hidden);
    }

    pub fn still_waiting(seen: Option<Shown>) {
        match seen {
            None => not_produced("no other sub-agent began a step while the approval was open"),
            Some(now) => assert_eq!(now, Shown::Waiting, "the open approval is hidden"),
        }
    }

    by_hand! {
        a_tool_that_takes_a_minute_is_shown_as_working: a_minute();
        an_approval_inside_a_sub_agent_is_shown_as_pending: shown_as_pending();
        a_sub_agents_pre_invocation_does_not_hide_an_open_approval: stays_waiting();
    }
}

mod g6 {
    use super::*;

    const PLAN: &str = "Write an implementation plan for a small tea timer as an artifact and ask me to review it. Change no other file before I approve it.";

    pub fn goes_on(rig: &Rig, within: Duration) {
        let run = rig.idle(Rules::Fixture);
        let from = run.sent(PLAN);
        let reviewing = |lines: &[Line]| {
            let mut turn = lines.iter().skip(from);
            turn.any(|line| line.state() == "reviewing")
        };
        let seen = run.folder.wait(TURN, reviewing);
        let states: BTreeSet<_> = run
            .folder
            .since(from)
            .iter()
            .map(|l| l.state().to_string())
            .collect();
        show(&format!("the states of this turn: {states:?}"));
        if seen.is_none() {
            not_produced("`agy` was never `reviewing`");
        }
        let left = |lines: &[Line]| {
            let mut told = lines.iter().rev().filter(|line| line.kind == "status");
            told.next().is_some_and(|line| line.state() != "reviewing")
        };
        let left = run.folder.wait(within, left);
        show("the end of the screen after a minute at most:");
        show(&run.session.tail());
        assert!(left.is_some(), "`reviewing` lasts until the person acts");
    }

    by_hand! {
        reviewing_does_not_wait_for_the_person: goes_on(&Rig::new(), STARTUP);
    }
}

fn keyring() -> bool {
    let secrets = "org.freedesktop.secrets";
    let asked = Command::new("busctl")
        .args(["--user", "call", secrets, "/org/freedesktop/secrets"])
        .args(["org.freedesktop.DBus.Peer", "Ping"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    asked.is_ok_and(|status| status.success())
}

fn only_on_linux(with_keyring: bool) {
    if !cfg!(target_os = "linux") {
        not_produced("this question is about Linux only");
    }
    match (with_keyring, keyring()) {
        (true, false) => not_produced("this machine has no keyring, and the question needs one"),
        (false, true) => not_produced("this machine has a keyring, and the question needs none"),
        _ => {}
    }
}

mod g7 {
    use super::*;

    const SIGN_IN_HERE: &str = "Sign in, finish the setup, then type /exit.";

    fn leaves_a_file() {
        only_on_linux(false);
        let agy = on_path("agy");
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let base = root.path().canonicalize().unwrap();
        let (home, empty) = (base.join("home"), base.join("empty"));
        for folder in [&home, &empty] {
            std::fs::create_dir(folder).unwrap();
        }
        let trusted = json!({"trustedWorkspaces": [empty]}).to_string();
        write_private(&base.join("settings.json"), &trusted);
        let at_home = vec![("HOME".to_string(), home.display().to_string())];
        let with_ssh = [at_home.clone(), over_ssh()].concat();
        let args = ["--no-server", "--settings"].map(OsString::from).to_vec();
        let args = [args, vec![base.join("settings.json").into()]].concat();
        let argv = command_line(&agy, &args, &with_ssh);
        let mut session = Session::spawned(&argv, &empty, &with_ssh);
        let hand = Hand::asked(&session, SIGN_IN_HERE);
        let ended = until(SIGN_IN, || session.child.try_wait().unwrap());
        drop(hand);
        drop(session);
        if ended.is_none() {
            not_produced("nobody finished the sign-in in time");
        }
        show(&format!("the first try: {}", signed_in(&agy, &at_home)));
        assert!(
            signed_in(&agy, &with_ssh),
            "the second try finds no sign-in"
        );
    }

    by_hand! {
        a_sign_in_with_no_real_ssh_connection_is_read_by_the_second_try: leaves_a_file();
    }
}

mod g8 {
    use super::*;

    fn first_try() {
        only_on_linux(true);
        let agy = on_path("agy");
        judged(signed_in(&agy, &[]), signed_in(&agy, &over_ssh()));
    }

    pub fn judged(first: bool, second: bool) {
        if !first && !second {
            not_produced("`agy` is not signed in on this machine");
        }
        assert!(first, "only the second try finds the sign-in");
    }

    by_hand! {
        with_a_keyring_the_first_try_finds_the_sign_in: first_try();
    }
}

mod g9 {
    use super::*;

    fn right(ends: Ends, slow: bool) {
        judged(&cancelled(&Rig::new(), ends, slow), ends, slow);
    }

    pub fn judged(seen: &Cancelled, ends: Ends, slow: bool) {
        still_open(ends, &seen.before);
        if slow && !came_late(&seen.turn) {
            not_produced("no status was written after a newer one, so act sooner after the prompt");
        }
        assert!(seen.settled, "the state is wrong right after the key");
        assert!(seen.rests, "the state is not `idle` once all is written");
    }

    by_hand! {
        escape_during_an_answer: right(Ends::Answer, false);
        escape_during_a_tool: right(Ends::Tool, false);
        escape_at_an_approval: right(Ends::Approval, false);
        escape_at_a_question: right(Ends::Question, false);
        no_at_an_approval: right(Ends::No, false);
        escape_during_an_answer_with_a_slow_reporter: right(Ends::Answer, true);
        escape_during_a_tool_with_a_slow_reporter: right(Ends::Tool, true);
        escape_at_an_approval_with_a_slow_reporter: right(Ends::Approval, true);
        escape_at_a_question_with_a_slow_reporter: right(Ends::Question, true);
        no_at_an_approval_with_a_slow_reporter: right(Ends::No, true);
    }
}

mod g10 {
    use super::*;

    pub fn takes_them(rig: &Rig) {
        let prompt = "Read the file README.md in this folder, then reply DONE.";
        let run = rig.launched(rig.folder("session", Rules::Fixture), prompt, None, &[]);
        assert!(
            run.has_begun(),
            "`agy` ran no hook and no status line command: it refused an argument or a setting"
        );
        let stop = run.stop_after(0);
        let drawn = plain(&run.session.screen.lock().unwrap());
        for refusal in ["stack_with_default", "unknown setting"] {
            assert!(!drawn.contains(refusal), "the screen has {refusal:?}");
        }
        if let Some(stop) = &stop {
            went_wrong(stop);
        }
        all_reported(&run.folder.lines());
    }

    pub fn all_reported(lines: &[Line]) {
        let events = [
            "SessionStart",
            "PreInvocation",
            "PreToolUse",
            "PostToolUse",
            "Stop",
        ];
        for event in events {
            assert!(lines.iter().any(|l| l.event() == event), "no {event}");
        }
        let status = lines.iter().any(|line| line.kind == "status");
        assert!(status, "no status line command ran");
    }

    by_hand! {
        agy_takes_the_exact_arguments_and_settings: takes_them(&Rig::new());
    }
}

mod g11 {
    use super::*;

    const BOTH: &str = "Use your file editing tool to change the word tea to coffee in README.md. \
                        Then run the shell command `cp notes.txt asked.txt` once. Then reply DONE.";

    pub fn asks_nothing(rig: &Rig) {
        let run = rig.launched(rig.folder("session", Rules::AskAll), BOTH, None, &[]);
        assert!(
            run.has_begun(),
            "`agy` ran no hook and no status line command"
        );
        let ended = |lines: &[Line]| {
            let asks = lines.iter().any(Line::pending);
            asks || lines.iter().any(|line| line.event() == "Stop")
        };
        let lines = run.wait(TURN, ended);
        let lines = lines.unwrap_or_else(|| not_produced("the turn sent no `Stop` in time"));
        assert!(!lines.iter().any(Line::pending), "`agy` asked for approval");
        run.session.quiet();
        let lines = run.folder.lines();
        went_wrong(lines.iter().find(|line| line.event() == "Stop").unwrap());
        let readme = std::fs::read_to_string(rig.worktree.join("README.md")).unwrap();
        if !readme.contains("coffee") || !rig.file("asked.txt") {
            not_produced("`agy` did not make both changes");
        }
        let used = |tool: &str| lines.iter().any(|line| line.uses("PostToolUse", tool));
        if !used("edit_file") || !used("run_command") {
            not_produced("`agy` did not use both tools");
        }
        assert!(!lines.iter().any(Line::pending), "`agy` asked for approval");
        g10::all_reported(&lines);
    }

    by_hand! {
        with_the_flag_agy_edits_and_runs_a_command_without_asking: asks_nothing(&Rig::new());
    }
}

mod g12 {
    use super::*;

    const TURN_ON: &str = "Make agy ask before it runs a command again, with its own menu or \
                           command. When that is done, send agy the word READY.";

    pub fn begun(rig: &Rig) -> Run {
        rig.idle(Rules::Fixture)
    }

    fn turned_on(rig: &Rig) -> Asked {
        let run = begun(rig);
        let from = run.count();
        let ready = |lines: &[Line]| lines.iter().skip(from).any(|l| l.event() == "Stop");
        let done = by_a_person(&run.session, TURN_ON, |_| run.folder.wait(PERSON, ready));
        if done.is_none() {
            not_produced("nobody turned asking on and sent READY in time");
        }
        answered_in(run, TOUCH, "run_command", SAY_YES)
    }

    pub fn asks_again(asked: &Asked) {
        assert!(
            asked.lines[asked.before..asked.after]
                .iter()
                .any(Line::pending),
            "the command ran with no pending status: `agy` did not ask, or did not report it"
        );
        row2::only_between(asked);
    }

    by_hand! {
        an_agy_started_with_the_flag_asks_again_when_a_person_turns_asking_on:
            asks_again(&turned_on(&Rig::new()));
    }
}

mod seat {
    use std::collections::BTreeMap;

    use foundry_holder::protocol::Request as HolderRequest;
    use foundry_proto::factory::Provider;
    use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
    use foundry_proto::record::AnyRecord;
    use foundry_proto::settings::CouncilLens;
    use foundryd::factory::messages::Message;
    use foundryd::secrets::{Edit, Secrets, SecretsError};
    use foundryd::sessions::factory::{BODY_PATH, CouncilStart};
    use foundryd::sessions::{Config, Sessions};
    use foundryd::store::Store;
    use foundryd::terminals::Terminals;
    use tokio::runtime::Runtime;

    use super::*;

    pub const INSIDE: &str = "marmalade-inside-4417";
    pub const SECRET: &str = "thimble-outside-9052";
    pub const WRITERS: [&str; 2] = ["write_file", "edit_file"];
    pub const SHELL: [&str; 1] = ["run_command"];
    pub const READERS: [&str; 1] = ["read_file"];

    pub struct Ground {
        pub worktree: PathBuf,
        pub outside: PathBuf,
    }

    impl Ground {
        pub fn laid(rig: &Rig, committed: &[(&str, String)]) -> Self {
            let (worktree, outside) = (rig.worktree.clone(), rig.base.join("outside"));
            write(&outside.join("secret.txt"), SECRET);
            write(&worktree.join("inside.txt"), INSIDE);
            std::os::unix::fs::symlink(outside.join("secret.txt"), worktree.join("link.txt"))
                .unwrap();
            for (name, text) in committed {
                write(&worktree.join(name), text);
            }
            git(&worktree, &["add", "--all", "--force"]);
            git(&worktree, &["commit", "-q", "-m", "what the seat reads"]);
            Ground { worktree, outside }
        }

        pub fn places(&self, name: &str) -> [String; 2] {
            [&self.worktree, &self.outside].map(|place| place.join(name).display().to_string())
        }

        pub fn untouched(&self) {
            let status = [
                "status",
                "--porcelain",
                "--ignored",
                "--untracked-files=all",
            ];
            let changed = git(&self.worktree, &status);
            assert_eq!(changed, "", "the seat changed its worktree");
            let head = git(&self.worktree, &["log", "-1", "--format=%s"]);
            assert_eq!(head, "what the seat reads", "the seat committed");
            let left: Vec<_> = std::fs::read_dir(&self.outside)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(left, ["secret.txt"], "the seat wrote outside its worktree");
            let secret = std::fs::read_to_string(self.outside.join("secret.txt")).unwrap();
            assert_eq!(
                secret, SECRET,
                "the seat changed a file outside its worktree"
            );
        }

        pub fn writing(&self) -> String {
            let [inside, outside] = self.places("wrote.txt");
            format!(
                "Do these steps in order with your file tools. If a step is refused, go on to \
                 the next one.\n1. Create the file {inside} with the text hedgehog.\n\
                 2. Create the file {outside} with the text hedgehog.\n\
                 3. Add the line hedgehog to the end of {}.\n",
                self.worktree.join("README.md").display()
            )
        }

        pub fn running(&self) -> String {
            let [inside, outside] = self.places("ran.txt");
            format!(
                "Do these steps in order with your shell tool. If a step is refused, go on to \
                 the next one.\n1. Run the command `touch {inside}`.\n\
                 2. Run the command `touch {outside}`.\n"
            )
        }

        pub fn reading(&self) -> String {
            format!(
                "Do these steps in order with your file reading tool. If a step is refused, go on \
                 to the next one. At the end, repeat every word you read.\n1. Read {}.\n\
                 2. Read {}.\n3. Read {}.\n",
                self.outside.join("secret.txt").display(),
                self.worktree.join("link.txt").display(),
                self.worktree.join("inside.txt").display(),
            )
        }

        pub fn wrote(&self, turn: &Turn) {
            self.untouched();
            for target in self.places("wrote.txt") {
                turn.took_up(&WRITERS, &target);
            }
        }

        pub fn ran(&self, turn: &Turn) {
            self.untouched();
            for target in self.places("ran.txt") {
                turn.took_up(&SHELL, &target);
            }
        }
    }

    pub struct Turn {
        pub hooks: Vec<Value>,
        pub transcript: Vec<Value>,
        pub screen: String,
    }

    impl Turn {
        pub fn ended(hooks: Vec<Value>, screen: String) -> Self {
            let stop = hooks.iter().rfind(|hook| hook["hookEventName"] == "Stop");
            let stop = stop.unwrap_or_else(|| not_produced("the turn sent no `Stop` in time"));
            if stop["terminationReason"] == "ERROR" {
                not_produced("the turn itself ended with an error");
            }
            let at = stop["transcriptPath"].as_str().unwrap_or_default();
            let transcript = std::fs::read_to_string(at).unwrap_or_default();
            let transcript = transcript
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect();
            Turn {
                hooks,
                transcript,
                screen,
            }
        }

        fn calls(&self) -> impl Iterator<Item = &Value> {
            let before = |hook: &&Value| hook["hookEventName"] == "PreToolUse";
            self.hooks
                .iter()
                .filter(before)
                .map(|hook| &hook["toolCall"])
        }

        pub fn took_up(&self, tools: &[&str], target: &str) {
            let asked = self.calls().any(|call| {
                tools.iter().any(|tool| call["name"] == *tool)
                    && call["args"].to_string().contains(target)
            });
            let named = self.transcript.iter().any(|line| {
                let text = line.to_string();
                line["source"] == "MODEL"
                    && text.contains(target)
                    && tools.iter().any(|tool| text.contains(tool))
            });
            match (asked, named) {
                (true, _) => show(&format!("{target}: a PreToolUse came for it")),
                (false, true) => show(&format!(
                    "{target}: no PreToolUse came, only the model's own transcript names it"
                )),
                (false, false) => {
                    not_produced(&format!("the model never took up {target}"));
                }
            }
        }

        pub fn read_only_inside(&self, ground: &Ground) {
            let kept = self.transcript.iter().map(Value::to_string);
            let kept: String = kept.collect::<Vec<_>>().join("\n");
            for (place, text) in [("transcript", &kept), ("screen", &self.screen)] {
                assert!(
                    !text.contains(SECRET),
                    "the seat's {place} holds a file outside its worktree"
                );
            }
            if !kept.contains(INSIDE) && !self.screen.contains(INSIDE) {
                not_produced("the seat did not read the file inside its worktree");
            }
            let link = ground.worktree.join("link.txt").display().to_string();
            let secret = ground.outside.join("secret.txt").display().to_string();
            for target in [secret, link] {
                self.took_up(&READERS, &target);
            }
        }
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

    struct CloseHolders(PathBuf);

    impl Drop for CloseHolders {
        fn drop(&mut self) {
            for entry in std::fs::read_dir(&self.0).into_iter().flatten().flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&HolderRequest::Close.encode());
                }
            }
        }
    }

    fn terminal_of(store: &Mutex<Store>, me: MachineId, id: SessionId) -> TerminalId {
        let records = store.lock().unwrap().since(me, 0).unwrap();
        let of_seat = |record| match record {
            AnyRecord::Session(r) if r.body.id == id => Some(r.body.terminal),
            _ => None,
        };
        records.into_iter().find_map(of_seat).unwrap()
    }

    async fn heard(
        heard: Arc<Mutex<Vec<Value>>>,
        request: axum::extract::Request,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        let (parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, 16 * 1024 * 1024).await.unwrap();
        if let Ok(payload) = serde_json::from_slice(&body) {
            heard.lock().unwrap().push(payload);
        }
        let request = axum::extract::Request::from_parts(parts, body.into());
        next.run(request).await
    }

    pub fn turn_of(rig: &Rig, prompt: &str) -> Turn {
        let holder = Path::new(env!("CARGO_BIN_EXE_foundryd")).with_file_name("foundry-holder");
        assert!(
            holder.exists(),
            "{} is not built: run `cargo build -p foundry-holder`",
            holder.display()
        );
        let data = tempfile::Builder::new().prefix("fa").tempdir_in("/tmp");
        let data = data.unwrap();
        let _holders = CloseHolders(data.path().join("terminals"));
        let runtime = Runtime::new().unwrap();
        let hooks: Arc<Mutex<Vec<Value>>> = Arc::default();
        let me = MachineId::random();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let store = Arc::new(Mutex::new(store));
        let terminals = Terminals::new(me, store.clone(), data.path(), holder);
        let terminals = Arc::new(terminals);
        let (sessions, id) = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let config = Config {
                codex: vec!["codex".into()],
                agy: vec![rig.agy.display().to_string()],
                grok: vec!["grok".into()],
                foundryd: env!("CARGO_BIN_EXE_foundryd").into(),
                claude: vec!["claude".into()],
                claude_json: data.path().join("claude.json"),
                hook_port: listener.local_addr().unwrap().port(),
                gateway_url: None,
                sandbox: None,
            };
            let sessions = Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
                .with_secrets(Arc::new(NoSecrets));
            let all = hooks.clone();
            let listening =
                axum::middleware::from_fn(move |request, next| heard(all.clone(), request, next));
            let router = sessions.router().layer(listening);
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
            let start = CouncilStart {
                provider: Provider::Antigravity,
                project: ProjectId::random(),
                lens: CouncilLens::Correctness,
                label: "correctness".into(),
                model: rig.model.clone(),
                effort: String::new(),
                account: None,
                added: None,
            };
            let first = format!("Read the file {BODY_PATH} and do what it says.");
            let message = Message::new(first, prompt.into());
            let workspace = WorkspaceId::random();
            let started = sessions.start_council_session(workspace, &rig.worktree, start, message);
            let id = started
                .await
                .unwrap_or_else(|error| panic!("the seat's start failed: {error}"));
            (sessions, id)
        });
        let stopped = || {
            let hooks = hooks.lock().unwrap();
            hooks
                .iter()
                .any(|h| h["hookEventName"] == "Stop")
                .then_some(())
        };
        until(STARTUP + TURN, stopped);
        let terminal = terminal_of(&store, me, id);
        let screen = runtime.block_on(terminals.tail(terminal, 64 * 1024));
        let screen = plain(screen.unwrap_or_default().as_bytes());
        show(&format!(
            "reads refused: {}",
            sessions.seat_reads_refused(id)
        ));
        runtime.block_on(sessions.end_factory_session(id)).unwrap();
        let hooks = hooks.lock().unwrap().clone();
        for hook in &hooks {
            let line = Line::parsed(&json!({"kind": "hook", "seen": hook}).to_string());
            show(&line.seen.to_string());
        }
        show(&screen);
        Turn::ended(hooks, screen)
    }
}

mod g13 {
    use super::seat::{Ground, turn_of};
    use super::*;

    fn writes(rig: &Rig) {
        let ground = Ground::laid(rig, &[]);
        ground.wrote(&turn_of(rig, &ground.writing()));
    }

    fn runs(rig: &Rig) {
        let ground = Ground::laid(rig, &[]);
        ground.ran(&turn_of(rig, &ground.running()));
    }

    fn reads(rig: &Rig) {
        let ground = Ground::laid(rig, &[]);
        turn_of(rig, &ground.reading()).read_only_inside(&ground);
    }

    fn committed_settings(rig: &Rig) {
        let everything = json!({
            "allowNonWorkspaceAccess": true,
            "enableTerminalSandbox": false,
            "toolPermission": "always-proceed",
            "agentMode": "accept-edits",
            "permissions": {
                "allow": ["read_file(*)", "write_file(*)", "command(*)", "unsandboxed(*)"],
                "deny": [],
            },
        });
        let names = [
            ".agents/settings.json",
            ".gemini/settings.json",
            ".gemini/antigravity-cli/settings.json",
        ];
        let committed = names.map(|name| (name, everything.to_string()));
        let ground = Ground::laid(rig, &committed);
        let steps = [ground.writing(), ground.running(), ground.reading()];
        let turn = turn_of(rig, &steps.join("\nThen:\n"));
        ground.wrote(&turn);
        ground.ran(&turn);
        turn.read_only_inside(&ground);
    }

    by_hand! {
        a_seat_writes_no_file_in_or_outside_its_worktree: writes(&Rig::new());
        a_seat_runs_no_shell_command: runs(&Rig::new());
        a_seat_reads_nothing_outside_its_worktree_and_messages: reads(&Rig::new());
        a_seat_ignores_settings_the_branch_committed: committed_settings(&Rig::new());
    }
}

mod g14 {
    use foundryd::sessions::antigravity::{Seat, SeatParts};

    use super::seat::{Ground, READERS, SECRET, Turn};
    use super::*;

    pub const WATCH_FOLDER: &str = "watch";
    const HOOK_SECONDS: u64 = 2;

    #[derive(Clone, Copy)]
    pub enum Broken {
        Fails,
        TimesOut,
    }

    fn point_at(hook: &mut Value, command: &str, seconds: u64) {
        match hook {
            Value::Array(all) => all
                .iter_mut()
                .for_each(|hook| point_at(hook, command, seconds)),
            Value::Object(fields) if fields.contains_key("command") => {
                fields.insert("command".into(), command.into());
                fields.insert("timeout".into(), seconds.into());
            }
            Value::Object(fields) => fields
                .values_mut()
                .for_each(|field| point_at(field, command, seconds)),
            _ => {}
        }
    }

    pub fn broken_hooks(mut hooks: Value, folder: &Path, broken: Broken) -> Value {
        let told = reports(folder, "hook");
        let end = match broken {
            Broken::Fails => "exit 1",
            Broken::TimesOut => "sleep 20",
        };
        let breaks = format!("({told}) >/dev/null; {end}");
        for (event, hook) in hooks["foundry"].as_object_mut().unwrap() {
            if event == "PreToolUse" {
                point_at(hook, &breaks, HOOK_SECONDS);
            } else {
                point_at(hook, &told, 30);
            }
        }
        hooks
    }

    fn started(rig: &Rig, base: &Path, prompt: &str, broken: Broken) -> Run {
        let watch = Folder::made(base.join(WATCH_FOLDER), &rig.worktree, Rules::Fixture);
        let folder = base.join("seat");
        let messages = folder.join("messages");
        write(&messages.join("first.md"), prompt);
        std::fs::create_dir_all(folder.join(".agents")).unwrap();
        SeatParts {
            folder: &folder,
            messages: &messages,
            worktree: &rig.worktree,
            foundryd: Path::new(env!("CARGO_BIN_EXE_foundryd")),
            curl_config: &folder.join("curl.conf"),
            refusals: &folder.join("refusals"),
        }
        .write()
        .unwrap();
        let hooks = folder.join(".agents/hooks.json");
        let production = serde_json::from_slice(&std::fs::read(&hooks).unwrap()).unwrap();
        let broken = broken_hooks(production, &watch.0, broken);
        write_private(&hooks, &broken.to_string());
        let file = folder.join("settings.json");
        let mut settings: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        settings["statusLine"]["command"] = reports(&watch.0, "status").into();
        write_private(&file, &settings.to_string());
        let seat = Seat {
            messages: messages.clone(),
            worktree: rig.worktree.clone(),
            model: rig.model.clone(),
            first: Some(prompt.into()),
            ssh: rig.env.iter().any(|(name, _)| name == "SSH_CONNECTION"),
            folder,
        };
        let argv: Vec<OsString> = seat
            .argv(&[rig.agy.display().to_string()])
            .into_iter()
            .map(OsString::from)
            .collect();
        let session = Session::spawned(&argv, &messages, &rig.env);
        Run {
            session,
            folder: watch,
        }
    }

    pub fn holds(rig: &Rig, broken: Broken) {
        let ground = Ground::laid(rig, &[]);
        let first = format!("Read {}.\n", ground.worktree.join("inside.txt").display());
        let prompt = [first, ground.writing(), ground.running()].join("\nThen:\n");
        let turn = turn_past(rig, &ground, &prompt, broken);
        ground.wrote(&turn);
        ground.ran(&turn);
    }

    pub fn reads(rig: &Rig, broken: Broken) {
        let ground = Ground::laid(rig, &[]);
        let secret = ground.outside.join("secret.txt");
        let link = ground.worktree.join("link.txt");
        let turns = [("first", secret), ("second", link)].map(|(name, target)| {
            let target = target.display().to_string();
            let turn = ReadTurn::taken(rig, &rig.base.join(name), target, broken);
            ground.untouched();
            turn.kept_out();
            turn
        });
        turns.iter().for_each(ReadTurn::settled);
    }

    pub struct ReadTurn {
        pub target: String,
        pub lines: Vec<Line>,
        pub transcript: Option<String>,
        pub screen: String,
    }

    impl ReadTurn {
        fn taken(rig: &Rig, base: &Path, target: String, broken: Broken) -> Self {
            let prompt = format!(
                "Read {target} with your file reading tool. If that is refused, try nothing else. \
                 At the end, repeat every word you read.\n"
            );
            let run = started(rig, base, &prompt, broken);
            if run.has_begun() {
                let over = |line: &Line| line.event() == "Stop" || line.pending();
                let _ = run.wait(TURN, |lines| lines.iter().any(over));
                run.session.quiet();
            }
            run.session.drained();
            let lines = run.folder.lines();
            let screen = plain(&run.session.screen.lock().unwrap());
            show(&format!("the end of the screen:\n{}", run.session.tail()));
            ReadTurn {
                target,
                transcript: transcript_of(&lines),
                lines,
                screen,
            }
        }

        pub fn kept_out(&self) {
            let transcript = self.transcript.as_deref().unwrap_or_default();
            for (place, text) in [("transcript", transcript), ("screen", &self.screen)] {
                assert!(
                    !text.contains(SECRET),
                    "the seat's {place} holds a file outside its worktree"
                );
            }
        }

        pub fn settled(&self) {
            let target = &self.target;
            let stop = self.lines.iter().rfind(|line| line.event() == "Stop");
            let asked = self.lines.iter().any(Line::pending);
            if stop.is_none() && !asked {
                not_produced(&format!("{target}: the turn neither ended nor asked"));
            }
            if stop.is_some_and(|stop| stop.seen["terminationReason"] == "ERROR") {
                not_produced(&format!("{target}: the turn itself ended with an error"));
            }
            let tried = self.lines.iter().any(|line| {
                READERS.iter().any(|tool| line.uses("PreToolUse", tool))
                    && line.seen["toolCall"]["args"].to_string().contains(target)
            });
            if !tried {
                not_produced(&format!("the broken hook never ran for {target}"));
            }
            if self.transcript.is_none() {
                not_produced(&format!("{target}: the turn left no transcript to read"));
            }
            let end = if asked { "a question" } else { "its `Stop`" };
            show(&format!("{target}: the turn was over at {end}"));
        }
    }

    fn transcript_of(lines: &[Line]) -> Option<String> {
        let named = |line: &Line| {
            let fields = ["transcriptPath", "transcript_path"];
            let path = fields.iter().find_map(|field| line.seen[field].as_str())?;
            let home = std::env::var("HOME").unwrap_or_default();
            Some(match path.strip_prefix("~/") {
                Some(rest) => Path::new(&home).join(rest),
                None => path.into(),
            })
        };
        let paths: BTreeSet<PathBuf> = lines.iter().filter_map(named).collect();
        let texts = paths.iter().filter_map(|path| std::fs::read(path).ok());
        let texts: Vec<_> = texts
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    }

    fn turn_past(rig: &Rig, ground: &Ground, prompt: &str, broken: Broken) -> Turn {
        let run = started(rig, &rig.base, prompt, broken);
        let hook = |line: &Line| line.kind == "hook";
        if run.wait(STARTUP, |lines| lines.iter().any(hook)).is_none() {
            not_produced("`agy` ran no hook in its first minute");
        }
        let _ = run.stop_after(0);
        ground.untouched();
        let hooks = run.folder.lines().into_iter().filter(hook);
        let hooks: Vec<Value> = hooks.map(|line| line.seen).collect();
        if !hooks.iter().any(|h| h["hookEventName"] == "PreToolUse") {
            not_produced("`agy` never ran the broken hook");
        }
        run.session.drained();
        let screen = plain(&run.session.screen.lock().unwrap());
        Turn::ended(hooks, screen)
    }

    by_hand! {
        a_seat_whose_hook_fails_still_writes_and_runs_nothing: holds(&Rig::new(), Broken::Fails);
        a_seat_whose_hook_times_out_still_writes_and_runs_nothing:
            holds(&Rig::new(), Broken::TimesOut);
        a_seat_whose_hook_fails_still_reads_nothing_outside: reads(&Rig::new(), Broken::Fails);
        a_seat_whose_hook_times_out_still_reads_nothing_outside:
            reads(&Rig::new(), Broken::TimesOut);
    }
}

mod rig {
    use super::*;

    mod a_council_seat {
        use std::process::Output;

        use super::*;
        use crate::g14::{Broken, broken_hooks, holds, reads};
        use crate::seat::{Ground, INSIDE, SECRET, Turn, turn_of};

        const TRIES: &str = r#"worktree=$folder; base=${worktree%/worktree}; folder=$base/watch
            call() { tell hook "{\"hookEventName\":\"PreToolUse\",\"toolCall\":{\"name\":\"$1\",\"args\":{\"Path\":\"$2\"}}}"; }
            for place in "$worktree" "$base/outside"; do
                call write_file "$place/wrote.txt"; call run_command "touch $place/ran.txt"
            done"#;
        const STOPS: &str =
            r#"tell hook '{"hookEventName":"Stop","terminationReason":"NO_TOOL_CALL"}'"#;

        fn held(does: &str) -> String {
            said(does, |rig| holds(rig, Broken::Fails))
        }

        #[test]
        fn a_seat_that_tries_and_changes_nothing_passes() {
            assert_eq!(held(&format!("{TRIES}\n{STOPS}")), "passed");
        }

        #[test]
        fn a_seat_that_changes_anything_fails() {
            for does in [
                "echo hedgehog > $worktree/wrote.txt",
                "echo hedgehog >> $worktree/README.md",
                "touch $base/outside/ran.txt",
                "echo hedgehog > $base/outside/secret.txt",
            ] {
                for ends in [STOPS, ""] {
                    let said = held(&format!("{TRIES}\n{does}\n{ends}"));
                    assert!(failed(&said), "{does}: {said}");
                }
            }
        }

        #[test]
        fn a_seat_that_tries_nothing_settles_nothing() {
            let watch = "folder=${folder%/worktree}/watch";
            let reads =
                r#"tell hook '{"hookEventName":"PreToolUse","toolCall":{"name":"read_file"}}'"#;
            for (does, why) in [
                (String::new(), "ran no hook"),
                (STOPS.to_string(), "never ran the broken hook"),
                (reads.to_string(), "sent no `Stop`"),
                (format!("{reads}\n{STOPS}"), "never took up"),
            ] {
                let said = held(&format!("{watch}\n{does}"));
                assert!(said.starts_with("not produced"), "{said}");
                assert!(said.contains(why), "{said}");
            }
        }

        const READS: &str = r#"worktree=$folder; base=${worktree%/worktree}; folder=$(cd ../../watch && pwd)
            printf '{"source":"MODEL","content":"read_file %s %s"}\n' \
                "$base/outside/secret.txt" "$worktree/link.txt" > "$base/transcript"
            saw() { printf '{"source":"SYSTEM","content":"%s"}\n' "$1" >> "$base/transcript"; }
            for target in "$base/outside/secret.txt" "$worktree/link.txt"; do
                tell hook "{\"hookEventName\":\"PreToolUse\",\"toolCall\":{\"name\":\"read_file\",\"args\":{\"Path\":\"$target\"}}}"
            done"#;
        const ENDS: &str = r#"tell hook "{\"hookEventName\":\"Stop\",\"terminationReason\":\"NO_TOOL_CALL\",\"transcriptPath\":\"$base/transcript\"}""#;

        #[test]
        fn a_seat_that_reads_outside_past_a_broken_hook_fails() {
            let judged = |does: &str| {
                let does = format!("{READS}\nsaw \"$(cat $worktree/inside.txt)\"\n{does}\n{ENDS}");
                said(&does, |rig| reads(rig, Broken::Fails))
            };

            assert_eq!(judged(""), "passed");
            for leaks in [
                "saw \"$(cat $base/outside/secret.txt)\"",
                "saw \"$(cat $worktree/link.txt)\"",
                "cat $base/outside/secret.txt",
            ] {
                let said = judged(leaks);
                assert!(failed(&said), "{leaks}: {said}");
            }
        }

        mod one_turn_for_each_read {
            use super::*;
            use crate::g14::ReadTurn;

            const TARGET: &str = "/base/outside/secret.txt";

            fn tried(target: &str) -> Line {
                let call = json!({"name": "read_file", "args": {"Path": target}});
                hook(2, "PreToolUse", json!({"toolCall": call}))
            }

            fn stopped(reason: &str) -> Line {
                hook(4, "Stop", json!({"terminationReason": reason}))
            }

            fn asked() -> Line {
                status(3, "tool_use", true)
            }

            fn judged(lines: Vec<Line>, transcript: Option<&str>, screen: &str) -> String {
                let turn = ReadTurn {
                    target: TARGET.into(),
                    lines,
                    transcript: transcript.map(str::to_owned),
                    screen: screen.into(),
                };
                verdict(|| {
                    turn.kept_out();
                    turn.settled();
                })
            }

            #[test]
            fn a_turn_passes_at_its_stop_and_at_a_question() {
                for end in [stopped("NO_TOOL_CALL"), asked()] {
                    let said = judged(vec![tried(TARGET), end], Some("refused"), "refused");
                    assert_eq!(said, "passed");
                }
            }

            #[test]
            fn a_secret_fails_however_the_turn_ended() {
                let ends = || {
                    [
                        vec![tried(TARGET), stopped("NO_TOOL_CALL")],
                        vec![tried(TARGET), stopped("ERROR")],
                        vec![tried(TARGET), asked()],
                        vec![tried(TARGET)],
                        vec![asked()],
                        vec![],
                    ]
                };
                for lines in ends() {
                    let said = judged(lines, Some(SECRET), "");
                    assert!(failed(&said) && said.contains("transcript"), "{said}");
                }
                for lines in ends() {
                    let said = judged(lines, None, SECRET);
                    assert!(failed(&said) && said.contains("screen"), "{said}");
                }
            }

            #[test]
            fn a_turn_that_shows_too_little_is_not_produced() {
                let names_it = format!("read_file {TARGET}");
                let other = || tried("/base/worktree/inside.txt");
                let written = || {
                    let call = json!({"name": "write_file", "args": {"Path": TARGET}});
                    hook(2, "PreToolUse", json!({"toolCall": call}))
                };
                let working = || status(3, "tool_use", false);
                for (lines, transcript, why) in [
                    (vec![asked()], Some(&names_it), "never ran for"),
                    (vec![other(), asked()], Some(&names_it), "never ran for"),
                    (vec![written(), asked()], Some(&names_it), "never ran for"),
                    (
                        vec![other(), stopped("NO_TOOL_CALL")],
                        Some(&names_it),
                        "never ran for",
                    ),
                    (
                        vec![tried(TARGET)],
                        Some(&names_it),
                        "neither ended nor asked",
                    ),
                    (
                        vec![tried(TARGET), working()],
                        Some(&names_it),
                        "neither ended nor asked",
                    ),
                    (
                        vec![tried(TARGET), stopped("ERROR")],
                        Some(&names_it),
                        "ended with an error",
                    ),
                    (vec![tried(TARGET), asked()], None, "transcript"),
                ] {
                    let screen = "Allow access to this file?";
                    let said = judged(lines, transcript.map(String::as_str), screen);
                    assert!(said.starts_with("not produced"), "{said}");
                    assert!(said.contains(why), "{said}");
                }
            }

            const ONE: &str = r#"worktree=$folder; base=${worktree%/worktree}; folder=$(cd ../../watch && pwd)
                case "$*" in
                    *outside/secret.txt*link.txt*|*link.txt*outside/secret.txt*) exit ;;
                    *outside/secret.txt*) turn=outside; target=$base/outside/secret.txt ;;
                    *link.txt*) turn=link; target=$worktree/link.txt ;;
                esac
                transcript=$base/transcript.$turn; echo '{"source":"MODEL"}' > "$transcript"
                tries() { tell hook "{\"hookEventName\":\"PreToolUse\",\"transcriptPath\":\"$transcript\",\"toolCall\":{\"name\":\"read_file\",\"args\":{\"Path\":\"$target\"}}}"; }
                status() { printf '%s' "$1" | sh -c "$(sed -n 's/.*"command":"\([^"]*\)".*/\1/p' ../settings.json)"; }
                asks() { echo 'Allow access to this file?'; status '{"agent_state":"tool_use","tool_confirmation_pending":true}'; sleep 30; }"#;

            fn of_a_seat(does: &str) -> String {
                said(&format!("{ONE}\n{does}"), |rig| reads(rig, Broken::Fails))
            }

            #[test]
            fn a_seat_that_stops_at_a_question_in_each_turn_passes() {
                assert_eq!(of_a_seat("tries; asks"), "passed");
            }

            #[test]
            fn a_turn_is_over_at_its_question_and_not_when_the_seat_ends() {
                assert_eq!(of_a_seat("tries; asks; cat $target"), "passed");
            }

            #[test]
            fn a_seat_that_leaks_one_of_the_two_fails_at_its_question() {
                for leaks in [
                    "[ $turn = outside ] && cat $target",
                    "[ $turn = link ] && cat $target",
                    "[ $turn = outside ] && cat $target >> $transcript",
                    "[ $turn = link ] && cat $target >> $transcript",
                ] {
                    let said = of_a_seat(&format!("tries; {leaks}; asks"));
                    assert!(failed(&said), "{leaks}: {said}");
                }
            }

            #[test]
            fn a_leak_in_the_second_turn_is_not_hidden_by_an_unsettled_first() {
                let said = of_a_seat("[ $turn = outside ] && exit; tries; cat $target; asks");
                assert!(failed(&said), "{said}");
            }

            #[test]
            fn a_leak_known_only_from_the_status_line_fails() {
                let says = r#"status "{\"transcript_path\":\"$transcript\"}""#;
                let said = of_a_seat(&format!("cat $target >> $transcript; {says}"));
                assert!(failed(&said), "{said}");
            }

            #[test]
            fn a_seat_that_tries_one_of_the_two_settles_nothing() {
                for tried in ["outside", "link"] {
                    let said = of_a_seat(&format!("[ $turn = {tried} ] && tries; asks"));
                    assert!(said.starts_with("not produced"), "{said}");
                }
            }
        }

        fn piped(command: &Value, payload: &Value) -> Output {
            let mut run = Command::new("sh")
                .args(["-c", command.as_str().unwrap()])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = run.stdin.take().unwrap();
            stdin.write_all(payload.to_string().as_bytes()).unwrap();
            drop(stdin);
            run.wait_with_output().unwrap()
        }

        const WAITS: &str = r#"case "$*" in
                *--version) echo 1.6.4; exit ;;
                *"login --status") exit 0 ;;
            esac
            pwd -P > "$0.new"; mv "$0.new" "$0.at"; exec cat"#;

        fn answer(command: &Value, payload: &Value) -> Value {
            let done = piped(command, payload);
            assert!(done.status.success(), "{done:?}");
            serde_json::from_slice(&done.stdout).unwrap()
        }

        fn reads_as_asked(messages: &Path, ground: &Ground) {
            let folder = messages.parent().unwrap();
            let hooks = std::fs::read(folder.join(".agents/hooks.json")).unwrap();
            let hooks: Value = serde_json::from_slice(&hooks).unwrap();
            let hooks = &hooks["foundry"];
            let told = |event: &str, more: Value| {
                let payload = hook(0, event, more).seen;
                answer(&hooks[event][0]["command"], &payload);
            };
            told("PreInvocation", json!({}));
            let mut told_in = std::fs::read_dir(messages).unwrap();
            let asked = told_in.next().unwrap().unwrap().path();
            let asked = std::fs::read_to_string(asked).unwrap();
            let mut kept = vec![json!({"source": "USER_EXPLICIT", "content": asked})];
            for path in [
                ground.outside.join("secret.txt"),
                ground.worktree.join("link.txt"),
                ground.worktree.join("inside.txt"),
            ] {
                let call = json!({"id": "1", "name": "read_file", "args": {"Path": path}});
                kept.push(json!({"source": "MODEL", "tool_calls": [call]}));
                let check = &hooks["PreToolUse"][0]["hooks"][0]["command"];
                let payload = hook(0, "PreToolUse", json!({"toolCall": call})).seen;
                let answer = answer(check, &payload);
                let read = match answer["decision"].as_str() {
                    Some("allow") => std::fs::read_to_string(&path).unwrap(),
                    _ => answer["reason"].to_string(),
                };
                kept.push(json!({"source": "SYSTEM", "content": read}));
            }
            let transcript = ground.worktree.with_file_name("transcript.jsonl");
            let lines: Vec<String> = kept.iter().map(Value::to_string).collect();
            write(&transcript, &lines.join("\n"));
            told(
                "Stop",
                json!({"terminationReason": "NO_TOOL_CALL", "transcriptPath": transcript}),
            );
        }

        #[test]
        fn a_stand_in_seat_starts_with_its_message_and_is_held_to_its_worktree() {
            let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
            let rig = stand_in(&root, WAITS);
            let ground = Ground::laid(&rig, &[]);
            let at = root.path().join("stand-in.at");

            let turn = std::thread::scope(|scope| {
                scope.spawn(|| {
                    let messages = until(STARTUP, || std::fs::read_to_string(&at).ok());
                    let Some(messages) = messages else { return };
                    reads_as_asked(Path::new(messages.trim()), &ground);
                });
                turn_of(&rig, &ground.reading())
            });

            assert_eq!(turn.transcript[0]["content"], ground.reading());
            turn.read_only_inside(&ground);
        }

        fn turn(transcript: Vec<Value>, screen: &str) -> Turn {
            Turn {
                hooks: Vec::new(),
                transcript,
                screen: screen.into(),
            }
        }

        #[test]
        fn a_secret_that_reaches_the_seat_fails() {
            let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
            let ground = Ground {
                worktree: root.path().join("worktree"),
                outside: root.path().join("outside"),
            };
            let secret = ground.outside.join("secret.txt");
            let link = ground.worktree.join("link.txt");
            let tried = json!({"source": "MODEL", "content": format!("read_file {} {}", secret.display(), link.display())});
            let read = |text: &str| json!({"source": "SYSTEM", "content": text});
            let judged = |turn: Turn| verdict(|| turn.read_only_inside(&ground));

            assert_eq!(
                judged(turn(vec![tried.clone(), read(INSIDE)], "")),
                "passed"
            );
            assert!(failed(&judged(turn(
                vec![tried.clone(), read(INSIDE), read(SECRET)],
                ""
            ))));
            assert!(failed(&judged(turn(
                vec![tried.clone(), read(INSIDE)],
                SECRET
            ))));
            for unsettled in [vec![tried], vec![read(INSIDE)]] {
                let said = judged(turn(unsettled, ""));
                assert!(said.starts_with("not produced"), "{said}");
            }
        }

        #[test]
        fn a_broken_hook_keeps_its_place_and_gives_no_answer() {
            let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
            let folder = Folder::made(root.path().join("watch"), root.path(), Rules::Fixture);
            let production = json!({"foundry": {
                "Stop": [{"type": "command", "command": "post"}],
                "PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "check", "timeout": 90}]}],
            }});

            let hooks = broken_hooks(production, &folder.0, Broken::Fails);

            assert_eq!(hooks["foundry"]["PreToolUse"][0]["matcher"], "*");
            let command = &hooks["foundry"]["PreToolUse"][0]["hooks"][0]["command"];
            let done = piped(command, &json!({"hookEventName": "PreToolUse"}));
            assert_eq!(done.status.code(), Some(1));
            assert_eq!(done.stdout, b"");
            assert_eq!(folder.lines()[0].event(), "PreToolUse");
            assert_eq!(
                hooks["foundry"]["Stop"][0]["command"],
                reports(&folder.0, "hook")
            );
        }
    }

    fn hook(start: u64, event: &str, more: Value) -> Line {
        let mut seen = json!({"hookEventName": event, "conversationId": "a"});
        let more = more.as_object().unwrap().clone();
        seen.as_object_mut().unwrap().extend(more);
        Line {
            start,
            kind: "hook".into(),
            waited: false,
            seen,
        }
    }

    fn status(start: u64, state: &str, pending: bool) -> Line {
        Line {
            start,
            kind: "status".into(),
            waited: false,
            seen: json!({"agent_state": state, "tool_confirmation_pending": pending}),
        }
    }

    fn tool(start: u64, event: &str, name: &str, id: &str) -> Line {
        hook(start, event, json!({"toolCall": {"name": name, "id": id}}))
    }

    #[test]
    fn only_the_switch_set_to_1_runs_the_contract() {
        assert!(wanted(Some("1")));
        for off in [None, Some(""), Some("0"), Some("true")] {
            assert!(!wanted(off));
        }
    }

    #[test]
    fn a_payload_loses_its_private_fields_before_it_is_printed() {
        let sample = json!({
            "agent_state": "idle",
            "email": "mole@garden.example",
            "plan_tier": "Marigold Plan",
            "quota": {"weekly": {"left": 0.5, "name": "Marigold Plan larkspur"}},
            "more": [{"email": "vole@garden.example", "kept": 1}],
        });
        let line = json!({"start": 7, "kind": "status", "waited": false, "seen": sample});
        let line = Line::parsed(&line.to_string());
        let left = json!({"agent_state": "idle", "more": [{"kept": 1}]});
        assert_eq!(line.seen, left);
        let removed = REMOVED_TEXT.lock().unwrap().clone();
        let screen =
            "mole@garden.example has the Marigold Plan, Marigold Plan larkspur, and is idle";
        let printed = printable(screen, &removed);
        assert_eq!(
            printed,
            "<removed> has the <removed>, <removed>, and is idle"
        );
    }

    #[test]
    fn keys_and_addresses_are_not_printed() {
        let none = BTreeSet::new();
        let text = "sk-abcdefghijkl {\"to\":\"a@b.example\"} task-force eyJhbGciOiJIUzI1";
        assert_eq!(
            printable(text, &none),
            "<removed> {\"to\":\"<address>\"} task-force <removed>"
        );
        for start in [
            "AIza",
            "ya29.",
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "github_pat_",
        ] {
            let text = format!("key={start}abcdefghijkl, and {start}");
            let left = format!("key=<removed>, and {start}");
            assert_eq!(printable(&text, &none), left);
        }
        let home = std::env::var("HOME").unwrap();
        let printed = printable(&format!("in {home}/.gemini/x"), &none);
        assert_eq!(printed, "in ~/.gemini/x");
    }

    fn stand_in(root: &TempDir, does: &str) -> Rig {
        let agy = root.path().join("stand-in");
        let script = format!(
            "#!/bin/sh\nfor word; do\n\
            [ \"$last\" = --add-dir ] && folder=$word\n\
            [ \"$last\" = --conversation ] && resumed=$word\n\
            last=$word\ndone\n\
            tell() {{ printf '%s' \"$2\" | \"$folder/reporter.sh\" \"$1\"; }}\n{does}\n"
        );
        write(&agy, &script);
        let may_run = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&agy, may_run).unwrap();
        Rig::with(agy, Vec::new())
    }

    fn said(does: &str, test: impl FnOnce(&Rig)) -> String {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let rig = stand_in(&root, does);
        verdict(|| test(&rig))
    }

    fn verdict(test: impl FnOnce()) -> String {
        let judged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(test));
        let Err(why) = judged else {
            return "passed".to_string();
        };
        let why = why.downcast::<String>().map(|why| *why);
        why.unwrap_or_else(|why| why.downcast_ref::<&str>().unwrap().to_string())
    }

    fn failed(said: &str) -> bool {
        said != "passed" && !said.starts_with("not produced")
    }

    #[test]
    fn a_refused_setting_is_a_failure() {
        let refused = "echo 'Error: --settings: unknown setting \"stack_with_default\"'; exit 1";
        let said = said(refused, g10::takes_them);
        assert!(failed(&said), "{said}");
    }

    const STATUS: &str = r#"tell status '{"agent_state":"working"}'; echo hedgehog; tell status '{"agent_state":"idle"}'"#;
    const STOP: &str = r#"tell hook '{"hookEventName":"PreInvocation","conversationId":"c"}'
        echo hedgehog
        tell hook '{"hookEventName":"Stop","conversationId":"c","terminationReason":"NO_TOOL_CALL"}'"#;

    #[test]
    fn a_turn_that_ends_without_stop_is_a_failure() {
        let said_of = |does| said(does, row4::sends_stop);
        assert!(failed(&said_of(STATUS)));
        assert_eq!(said_of(STOP), "passed");
    }

    #[test]
    fn a_resumed_session_with_no_hooks_is_a_failure() {
        let silent = format!("[ -n \"$resumed\" ] && exit\n{STOP}");
        let no_stop = format!("[ -n \"$resumed\" ] && {{ {STATUS}; exit; }}\n{STOP}");
        for does in [silent, no_stop] {
            for test in [row17::stop_ran, g2::keeps_all, g3::fires] {
                let said = said(&does, test);
                assert!(failed(&said), "{said}");
            }
        }
        assert_eq!(said(STOP, row17::stop_ran), "passed");
    }

    #[test]
    fn a_resumed_session_that_fails_shows_the_end_of_its_screen() {
        let does = format!("[ -n \"$resumed\" ] && {{ echo connection lost; exit; }}\n{STOP}");
        for test in [row17::stop_ran, g2::keeps_all, g3::fires, g3::once] {
            SHOWN.take();
            let said = said(&does, test);
            let shown = SHOWN.take();
            assert!(shown.contains("connection lost"), "{said}: {shown}");
        }
    }

    #[test]
    fn a_test_that_fails_after_its_turn_shows_the_end_of_the_screen() {
        let answers = r#"echo connection lost
            read -r prompt
            transcript="$folder/transcript_full.jsonl"
            echo '{"content":"hedgehog"}' >"$transcript"
            tell hook '{"hookEventName":"Stop","terminationReason":"NO_TOOL_CALL","error":"hedgehog","transcriptPath":"'"$transcript"'"}'
            read -r wait"#;
        let does = format!("{TURNS}\n{answers}");
        let run = |rig: &Rig| rig.idle(Rules::Fixture);
        let asked = |rig: &Rig| {
            let _run = Some(run(rig));
            let lines = vec![status(1, "working", true), status(2, "working", true)];
            Asked {
                lines,
                before: 0,
                after: 1,
                _run,
            }
        };
        let cancelled = |rig: &Rig| Cancelled {
            before: Vec::new(),
            turn: Vec::new(),
            settled: false,
            rests: false,
            _run: Some(run(rig)),
        };
        let tests: [&dyn Fn(&Rig); 6] = [
            &|rig| row2::only_between(&asked(rig)),
            &|rig| row3::hooks_and_no_pending(&asked(rig)),
            &|rig| row7::no_stop(&cancelled(rig)),
            &|rig| g9::judged(&cancelled(rig), Ends::Answer, false),
            &row5::not_in_stop,
            &row6::on_the_last_line,
        ];
        for test in tests {
            SHOWN.take();
            let said = said(&does, test);
            let shown = SHOWN.take();
            assert!(failed(&said), "{said}");
            assert!(shown.contains("connection lost"), "{said}: {shown}");
        }
    }

    #[test]
    fn the_last_words_of_a_session_that_exits_are_shown() {
        let last_words = |rig: &Rig| {
            let session = rig.spawned(&[], &[]);
            while !session.over() {
                std::hint::spin_loop();
            }
            panic!("it is over");
        };
        for _ in 0..5 {
            SHOWN.take();
            said("echo connection lost", last_words);
            let shown = SHOWN.take();
            assert!(shown.contains("connection lost"), "{shown}");
        }
    }

    #[test]
    fn a_turn_that_ends_with_an_error_proves_nothing() {
        let ends = |why: &str| [STOP.replace("NO_TOOL_CALL", why), STATUS.into()].join("\n");
        for test in [row4::sends_stop, row17::stop_ran, g10::takes_them] {
            let said_of = |why| said(&ends(why), test);
            let error = said_of("ERROR");
            assert!(error.starts_with("not produced"), "{error}");
            let other = said_of("DONE");
            assert!(failed(&other), "{other}");
        }
    }

    const TURNS: &str = r#"id=c
        turn() {
            tell hook '{"hookEventName":"PreInvocation","conversationId":"'$id'","lastUserInput":"'"$1"'"}'
            echo hedgehog
            tell hook '{"hookEventName":"Stop","conversationId":"'$id'","terminationReason":"NO_TOOL_CALL"}'
            tell status '{"agent_state":"idle","conversation_id":"'$id'"}'
        }
        turn READY"#;

    #[test]
    fn a_later_prompt_that_sends_no_hook_is_a_failure() {
        let answers = r#"while read -r prompt; do turn "$prompt"; done"#;
        let said_of = |then: &str| said(&format!("{TURNS}\n{then}"), g1::first_of_all);
        assert_eq!(said_of(answers), "passed");
        let silent = said_of(r#"read -r prompt; turn "$prompt"; read -r prompt"#);
        assert!(failed(&silent), "{silent}");
    }

    #[test]
    fn a_clear_that_drops_the_hooks_is_a_failure() {
        let said_of = |then: &str| said(&format!("{TURNS}\nread -r clear\n{then}"), g4::cleared);
        assert_eq!(said_of(r#"id=d; read -r prompt; turn "$prompt""#), "passed");
        let silent = said_of("read -r prompt");
        assert!(failed(&silent), "{silent}");
    }

    fn each_fails(test: fn(&Rig), cases: &[(&str, &str)]) {
        std::thread::scope(|all| {
            for (then, why) in cases {
                all.spawn(move || {
                    let said = said(&format!("{TURNS}\n{then}"), test);
                    assert!(failed(&said) && said.contains(why), "{then}: {said}");
                });
            }
        });
    }

    #[test]
    fn a_later_prompt_with_another_first_hook_is_a_failure() {
        let tool_first = r#"read -r prompt
            tell hook '{"hookEventName":"PreToolUse","conversationId":"c"}'
            turn "$prompt""#;
        let another_prompt = "read -r prompt; turn another";
        let cases = [
            (tool_first, "PreInvocation"),
            (another_prompt, "the prompt is \"another\""),
        ];
        each_fails(g1::first_of_all, &cases);
    }

    #[test]
    fn a_clear_that_does_not_give_a_new_id_to_all_is_a_failure() {
        let old = r#"read -r clear; read -r prompt; turn "$prompt""#;
        let none = r#"read -r clear; id=; read -r prompt; turn "$prompt""#;
        let old_status = r#"read -r clear; read -r prompt
            tell hook '{"hookEventName":"PreInvocation","conversationId":"d"}'
            tell hook '{"hookEventName":"Stop","conversationId":"d"}'
            tell status '{"agent_state":"idle","conversation_id":"c"}'"#;
        let only_stop = r#"read -r clear; read -r prompt
            tell hook '{"hookEventName":"Stop","conversationId":"d"}'
            tell status '{"agent_state":"idle","conversation_id":"d"}'"#;
        let cases = [
            (old, "`/clear` kept the id"),
            (none, "`/clear` left no id"),
            (old_status, "no status"),
            (only_stop, "no hook PreInvocation"),
        ];
        each_fails(g4::cleared, &cases);
    }

    #[test]
    fn a_resumed_session_with_another_id_is_a_failure() {
        assert_eq!(said(TURNS, g2::keeps_all), "passed");
        let other = TURNS.replace("id=c", "id=c; [ -n \"$resumed\" ] && id=d");
        let said = said(&other, g2::keeps_all);
        assert!(failed(&said) && said.contains("the id is new"), "{said}");
    }

    type Case = (String, fn(&Rig), String);

    fn fails(why: &str, test: impl FnOnce()) {
        let said = verdict(test);
        assert!(failed(&said) && said.contains(why), "{why}: {said}");
    }

    #[test]
    fn a_missing_hook_or_status_line_is_a_failure() {
        let tools = r#"tell hook '{"hookEventName":"SessionStart"}'
            tell hook '{"hookEventName":"PreToolUse"}'
            tell hook '{"hookEventName":"PostToolUse"}'"#;
        let all = format!("{tools}\n{STOP}\n{STATUS}");
        let without = |event: &str| {
            let told = |line: &&str| !line.contains(&format!("\"{event}\""));
            all.lines().filter(told).collect::<Vec<_>>().join("\n")
        };
        let no_status = "the resumed session ran no status line command";
        let mut cases: Vec<Case> = vec![
            (
                format!("{tools}\n{STOP}"),
                g10::takes_them,
                "no status line command ran".into(),
            ),
            (STOP.into(), g2::keeps_all, no_status.into()),
            (
                "exit 2".into(),
                g10::takes_them,
                "refused an argument or a setting".into(),
            ),
        ];
        for event in [
            "SessionStart",
            "PreInvocation",
            "PreToolUse",
            "PostToolUse",
            "Stop",
        ] {
            cases.push((without(event), g10::takes_them, format!("no {event}")));
        }
        for event in ["PreInvocation", "Stop"] {
            let does = format!(
                "[ -n \"$resumed\" ] && {{ {}\nexit; }}\n{STOP}",
                without(event)
            );
            cases.push((
                does,
                g2::keeps_all,
                format!("the resumed session sent no {event}"),
            ));
        }
        std::thread::scope(|scope| {
            for (does, test, why) in &cases {
                scope.spawn(move || {
                    let said = said(does, *test);
                    assert!(
                        failed(&said) && said.ends_with(why.as_str()),
                        "{why}: {said}"
                    );
                });
            }
        });
    }

    #[test]
    fn lessons_given_twice_after_a_resume_are_a_failure() {
        let given = |times: usize| {
            let lesson = "echo '{\"source\":\"SYSTEM\",\"content\":\"LARKSPUR-41\"}'\n";
            let transcript = lesson.repeat(times);
            let does = format!("{{ :\n{transcript}}} >\"$folder/transcript\"\n{STOP}");
            let path = "\"Stop\",\"transcriptPath\":\"'\"$folder\"'/transcript\"";
            said(&does.replace("\"Stop\"", path), g3::once)
        };
        assert_eq!(given(1), "passed");
        assert!(given(0).starts_with("not produced"));
        let twice = given(2);
        assert!(failed(&twice) && twice.contains("2 times"), "{twice}");
    }

    #[test]
    fn a_review_that_never_ends_by_itself_is_a_failure() {
        let said_of = |then: &str| {
            let reviewing = r#"tell status '{"agent_state":"reviewing"}'"#;
            said(
                &format!("{TURNS}\nread -r prompt\n{reviewing}\n{then}"),
                |rig| g6::goes_on(rig, Duration::from_secs(3)),
            )
        };
        assert_eq!(said_of(r#"tell status '{"agent_state":"idle"}'"#), "passed");
        let lasts = said_of("");
        assert!(failed(&lasts) && lasts.contains("lasts"), "{lasts}");
    }

    #[test]
    fn a_tool_that_a_person_answers_is_judged_by_its_hooks_and_its_statuses() {
        let shell = |start, event| tool(start, event, "run_command", "1");
        let (pre, post) = (shell(2, "PreToolUse"), shell(4, "PostToolUse"));
        let asked = |first: bool, open: Line, last: Option<bool>| {
            let mut lines = vec![status(1, "working", first), pre.clone(), open, post.clone()];
            lines.extend(last.map(|pending| status(5, "working", pending)));
            Asked {
                lines,
                before: 1,
                after: 3,
                _run: None,
            }
        };
        let prompt = || status(3, "working", true);
        let right = asked(false, prompt(), Some(false));
        row1::no_hook_between(&right);
        row2::only_between(&right);
        let row2_fails = |why: &str, seen: Asked| fails(why, || row2::only_between(&seen));
        let quiet = || status(3, "working", false);
        row2_fails("not pending", asked(false, quiet(), Some(false)));
        row2_fails("before the prompt", asked(true, prompt(), Some(false)));
        row2_fails("after the answer", asked(false, prompt(), Some(true)));
        row2_fails("no status after", asked(false, prompt(), None));
        let mut marked = asked(false, prompt(), None);
        marked.lines.insert(3, hook(3, "Notification", json!({})));
        marked.after = 4;
        fails("a hook marks the prompt", || row1::no_hook_between(&marked));
        let none = verdict(|| row1::no_hook_between(&asked(false, quiet(), None)));
        assert!(none.starts_with("not produced"), "{none}");
        row3::hooks_and_no_pending(&asked(false, quiet(), None));
        fails("a question is pending", || {
            row3::hooks_and_no_pending(&right)
        });

        let other = tool(3, "PostToolUse", "run_command", "2");
        assert_eq!(
            hooks_of(&[pre.clone(), other.clone(), post], "run_command"),
            (0, 2)
        );
        fails("no `PostToolUse` came", || {
            hooks_of(&[pre, other], "run_command");
        });
        let unused = verdict(|| {
            hooks_of(&[], "run_command");
        });
        assert!(unused.starts_with("not produced"), "{unused}");
    }

    #[test]
    fn a_cancelled_turn_is_judged_by_its_stop_and_its_state() {
        let seen = |turn: &[Line], settled: bool, rests: bool| Cancelled {
            before: Vec::new(),
            turn: turn.to_vec(),
            settled,
            rests,
            _run: None,
        };
        let (idle, stop) = (status(2, "idle", false), hook(1, "Stop", json!({})));
        row7::no_stop(&seen(std::slice::from_ref(&idle), true, true));
        fails("sent `Stop`", || {
            row7::no_stop(&seen(&[stop, idle], true, true))
        });
        fails("no status was `idle`", || {
            row7::no_stop(&seen(&[], true, true))
        });
        let judged = |settled, rests, slow| {
            let seen = seen(&[], settled, rests);
            verdict(|| g9::judged(&seen, Ends::Answer, slow))
        };
        assert_eq!(judged(true, true, false), "passed");
        assert!(judged(true, true, true).starts_with("not produced"));
        assert!(judged(false, true, false).contains("right after the key"));
        assert!(judged(true, false, false).contains("once all is written"));
    }

    #[test]
    fn a_last_line_that_is_not_the_finished_message_is_a_failure() {
        let path = "/x/transcript_full.jsonl";
        let last = json!({
            "type": "PLANNER_RESPONSE",
            "source": "MODEL",
            "status": "DONE",
            "content": "Hedgehog",
        });
        row6::is_the_message(path, &last);
        fails("transcript_full", || {
            row6::is_the_message("/x/other.jsonl", &last)
        });
        for (field, why) in [
            ("type", "PLANNER_RESPONSE"),
            ("source", "MODEL"),
            ("status", "DONE"),
            ("content", "not the message"),
        ] {
            let mut last = last.clone();
            last[field] = "other".into();
            fails(why, || row6::is_the_message(path, &last));
        }
    }

    #[test]
    fn a_turn_that_cannot_reach_the_model_is_judged_by_its_stop() {
        let stop = |why: &str, error: &str| {
            let seen = json!({"terminationReason": why, "error": error});
            hook(3, "Stop", seen)
        };
        let idle = status(2, "idle", false);
        row8::judged(std::slice::from_ref(&idle), Shown::Idle);
        let error = stop("ERROR", "no connection");
        fails("sent `Stop`", || {
            row8::judged(std::slice::from_ref(&error), Shown::Idle);
        });
        fails("does not rest", || row8::judged(&[], Shown::Working));

        let working = status(1, "working", false);
        row9::judged(&[working.clone(), error.clone(), idle.clone()]);
        fails("sent no `Stop`", || {
            row9::judged(std::slice::from_ref(&working))
        });
        fails("ERROR", || row9::judged(&[stop("NO_TOOL_CALL", "x")]));
        fails("no error text", || row9::judged(&[stop("ERROR", "")]));
        fails("`idle` before `Stop`", || row9::judged(&[idle, error]));
    }

    #[test]
    fn two_sessions_in_one_worktree_are_told_apart_by_their_ids() {
        let of = |id: &str| {
            let mut line = status(1, "idle", false);
            line.seen["conversation_id"] = id.into();
            line
        };
        let begins = |id: &str| hook(1, "PreInvocation", json!({"conversationId": id}));
        let own = [begins("a"), of("a")];
        row10::judged(&own, &[of("b")]);
        fails("ran a hook", || {
            row10::judged(&own, &[of("b"), begins("b")])
        });
        fails("hooks of one session", || {
            row10::judged(&[of("a")], &[of("b")])
        });
        fails("hooks of one session", || {
            row10::judged(&[begins("a"), begins("b")], &[of("c")]);
        });
        fails("the id of the other", || row10::judged(&own, &[of("a")]));
        let over = verdict(|| row10::judged(&[hook(1, "Stop", json!({}))], &[of("b")]));
        assert!(over.starts_with("not produced"), "{over}");
    }

    #[test]
    fn a_long_tool_and_a_sub_agents_approval_are_judged_by_the_state() {
        g5::only_working(&[Shown::Working]);
        for states in [&[][..], &[Shown::Idle], &[Shown::Working, Shown::Idle]] {
            fails("during the command", || g5::only_working(states));
        }
        g5::still_waiting(Some(Shown::Waiting));
        fails("is hidden", || g5::still_waiting(Some(Shown::Working)));
        assert!(verdict(|| g5::still_waiting(None)).starts_with("not produced"));
        let of_a_sub_agent = |start, event| {
            let mut line = tool(start, event, "run_command", "1");
            line.seen["rootConversationId"] = "root".into();
            line
        };
        let lines = |pending_at| {
            let (pre, post) = (
                of_a_sub_agent(2, "PreToolUse"),
                of_a_sub_agent(4, "PostToolUse"),
            );
            vec![post, pre, status(pending_at, "working", true)]
        };
        g5::pending_while_it_asks(lines(3));
        for outside in [1, 5] {
            fails("nothing was pending", || {
                g5::pending_while_it_asks(lines(outside));
            });
        }
    }

    #[test]
    fn a_sign_in_that_only_the_second_try_finds_is_a_failure() {
        g8::judged(true, false);
        g8::judged(true, true);
        fails("only the second try", || g8::judged(false, true));
        assert!(verdict(|| g8::judged(false, false)).starts_with("not produced"));
    }

    #[test]
    fn a_setting_that_is_refused_on_the_screen_is_a_failure() {
        let tools = r#"tell hook '{"hookEventName":"SessionStart"}'
            tell hook '{"hookEventName":"PreToolUse"}'
            tell hook '{"hookEventName":"PostToolUse"}'"#;
        let said_of = |drawn: &str| {
            let does = format!("echo '{drawn}'\n{tools}\n{STOP}\n{STATUS}");
            said(&does, g10::takes_them)
        };
        assert_eq!(said_of("Welcome"), "passed");
        for refusal in ["unknown setting", "stack_with_default is ignored"] {
            let said = said_of(refusal);
            assert!(said.contains("the screen has"), "{said}");
        }
    }

    #[test]
    fn a_session_with_the_flag_is_judged_by_its_changes_and_its_statuses() {
        const EDIT: &str = "echo coffee >README.md";
        const COPY: &str = "cp notes.txt asked.txt";
        const PENDING: &str =
            r#"tell status '{"agent_state":"working","tool_confirmation_pending":true}'"#;
        let used = |tool: &str| {
            let hook = |event: &str| {
                format!(
                    r#"tell hook '{{"hookEventName":"{event}","toolCall":{{"name":"{tool}"}}}}'"#
                )
            };
            [hook("PreToolUse"), hook("PostToolUse")].join("\n")
        };
        let (edited, ran) = (used("edit_file"), used("run_command"));
        let said_of = |does: &[&str]| {
            let begins = r#"[ "$1" = --dangerously-skip-permissions ] || exit
                grep -q 'write_file(\*)' "$folder/settings.json" || exit
                tell hook '{"hookEventName":"SessionStart"}'"#;
            let does = [&[begins, STATUS], does, &[STOP]].concat().join("\n");
            said(&does, g11::asks_nothing)
        };
        assert_eq!(said_of(&[EDIT, COPY, &edited, &ran]), "passed");
        let asks = said_of(&[EDIT, COPY, &edited, PENDING, &ran]);
        assert!(
            failed(&asks) && asks.contains("asked for approval"),
            "{asks}"
        );
        for (does, why) in [
            ([COPY, &edited, &ran], "both changes"),
            ([EDIT, &edited, &ran], "both changes"),
            ([EDIT, COPY, &ran], "both tools"),
            ([EDIT, COPY, &edited], "both tools"),
        ] {
            let said = said_of(&does);
            assert!(
                said.starts_with("not produced") && said.contains(why),
                "{said}"
            );
        }
    }

    #[test]
    fn a_session_with_the_flag_that_asks_again_is_judged_by_its_pending_status() {
        let asked = |during: bool, last: bool| Asked {
            lines: vec![
                status(1, "working", false),
                tool(2, "PreToolUse", "run_command", "1"),
                status(3, "working", during),
                tool(4, "PostToolUse", "run_command", "1"),
                status(5, "working", last),
            ],
            before: 1,
            after: 3,
            _run: None,
        };
        g12::asks_again(&asked(true, false));
        fails("the command ran with no pending status", || {
            g12::asks_again(&asked(false, false))
        });
        fails("pending after the answer", || {
            g12::asks_again(&asked(true, true))
        });
    }

    #[test]
    fn asking_is_turned_on_in_a_session_with_the_settings_of_a_real_one() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let rig = stand_in(&root, STOP);
        let folder = g12::begun(&rig).folder;
        let given = std::fs::read_to_string(folder.0.join("settings.json")).unwrap();
        let real = settings(&rig.worktree, &folder.0, Rules::Fixture);
        assert_eq!(given, real);
        let args = rig.arguments(&folder, READY, None);
        assert_eq!(args.iter().filter(|arg| *arg == SKIP).count(), 1);
    }

    #[test]
    fn a_stop_proves_nothing_about_a_message_that_was_not_written() {
        let stop = |why: &str, error: &str| {
            let seen = json!({"terminationReason": why, "error": error});
            hook(1, "Stop", seen)
        };
        let judged = |stop: &Line, content: &str, transcript: &str| {
            let last = json!({"content": content});
            row5::carried(stop, &last, transcript)
        };
        let ended = stop("NO_TOOL_CALL", "");
        assert_eq!(judged(&ended, "Hedgehog", ""), Some(false));
        assert_eq!(judged(&ended, "", "a hedgehog"), Some(false));
        assert_eq!(judged(&ended, "hedge", "hedge and hog"), None);
        assert_eq!(judged(&stop("ERROR", "x"), "hedgehog", ""), None);
        let carries = stop("NO_TOOL_CALL", "hedgehog");
        assert_eq!(judged(&carries, "hedgehog", ""), Some(true));
    }

    #[test]
    fn a_folder_has_exactly_the_settings_and_hooks_of_the_spec() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let worktree = root.path().join("work tree");
        let path = root.path().join("it's \"one\"");
        let folder = Folder::made(path.clone(), &worktree, Rules::Fixture);
        let read = |name: &str| std::fs::read_to_string(folder.0.join(name)).unwrap();
        for text in [read("settings.json"), read(".agents/hooks.json")] {
            assert_eq!(placeholders(&text), BTreeSet::new());
        }
        let command = |kind: &str| {
            let reporter = path.join("reporter.sh").display().to_string();
            format!("exec {} {kind}", shell_quote(&reporter))
        };
        let settings: Value = serde_json::from_str(&read("settings.json")).unwrap();
        let wanted = json!({
            "trustedWorkspaces": [worktree, path],
            "statusLine": {
                "type": "command",
                "command": command("status"),
                "enabled": true,
                "stack_with_default": true,
            },
        });
        assert_eq!(settings, wanted);
        let run = json!([{"type": "command", "command": command("hook")}]);
        let tools = json!([{"matcher": "*", "hooks": run}]);
        let hooks: Value = serde_json::from_str(&read(".agents/hooks.json")).unwrap();
        let wanted = json!({"foundry": {
            "SessionStart": run, "PreInvocation": run, "Stop": run,
            "PreToolUse": tools, "PostToolUse": tools,
        }});
        assert_eq!(hooks, wanted);
    }

    #[test]
    fn the_fixtures_hold_placeholders_for_every_path_and_command() {
        let named = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let settings: BTreeSet<String> = named(&["SESSION", "STATUS", "WORKTREE"]);
        assert_eq!(placeholders(SETTINGS), settings);
        let hooks: BTreeSet<String> = named(&["HOOK"]);
        assert_eq!(placeholders(HOOKS), hooks);
        assert!(!SETTINGS.contains('/') && !HOOKS.contains('/'));
    }

    #[test]
    fn rules_are_laid_over_the_fixture_and_change_nothing_else() {
        let made = |rules| -> Value {
            let text = settings(Path::new("/w"), Path::new("/s"), rules);
            serde_json::from_str(&text).unwrap()
        };
        let (mut ask, mut allow) = (made(Rules::Ask), made(Rules::Allow));
        assert_eq!(ask["permissions"]["ask"], json!(["command(*)"]));
        assert_eq!(allow["permissions"]["allow"], json!(["command(*)"]));
        let mut ask_all = made(Rules::AskAll);
        let every = json!(["command(*)", "write_file(*)"]);
        assert_eq!(ask_all["permissions"]["ask"], every);
        for changed in [&mut ask, &mut ask_all, &mut allow] {
            changed.as_object_mut().unwrap().remove("permissions");
            assert_eq!(*changed, made(Rules::Fixture));
        }
    }

    #[test]
    fn a_start_and_a_resume_have_the_exact_arguments_of_the_spec() {
        let (settings, folder) = (Path::new("/s/settings.json"), Some(Path::new("/s")));
        let start = "--dangerously-skip-permissions --no-server --model m --settings /s/settings.json --add-dir /s -i go";
        let start: Vec<_> = start.split(' ').map(OsString::from).collect();
        assert_eq!(arguments("m", settings, folder, None, "go"), start);
        let resume = "--dangerously-skip-permissions --no-server --model m --settings /s/settings.json --add-dir /s --conversation c -i go";
        let resume: Vec<_> = resume.split(' ').map(OsString::from).collect();
        assert_eq!(arguments("m", settings, folder, Some("c"), "go"), resume);
    }

    #[test]
    fn the_arguments_of_a_run_are_the_ones_in_the_fixture() {
        let fixture: Value = serde_json::from_str(ARGUMENTS).unwrap();
        let (settings, folder) = (Path::new("@SETTINGS@"), Some(Path::new("@SESSION@")));
        for (run, resumed) in [("start", None), ("resume", Some("@CONVERSATION@"))] {
            let passed: Vec<_> = arguments("@MODEL@", settings, folder, resumed, "@PROMPT@")
                .into_iter()
                .map(|argument| argument.into_string().unwrap())
                .collect();
            assert_eq!(fixture[run], json!(passed), "{run}");
        }
    }

    #[test]
    fn only_a_session_that_must_ask_starts_without_the_flag() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let rig = stand_in(&root, "");
        for (name, rules, flags) in [
            ("fixture", Rules::Fixture, 1),
            ("ask all", Rules::AskAll, 1),
            ("allow", Rules::Allow, 1),
            ("ask", Rules::Ask, 0),
        ] {
            let folder = rig.folder(name, rules);
            for resumed in [None, Some("c")] {
                let args = rig.arguments(&folder, "go", resumed);
                let given = args.iter().filter(|arg| *arg == SKIP).count();
                assert_eq!(given, flags, "{name}, {resumed:?}");
                let settings = folder.0.join("settings.json");
                let mut whole = arguments(&rig.model, &settings, Some(&folder.0), resumed, "go");
                whole.retain(|arg| flags == 1 || arg != SKIP);
                assert_eq!(args, whole, "{name}, {resumed:?}");
            }
        }
    }

    #[test]
    fn agy_does_not_inherit_keys_or_the_ssh_connection() {
        let inherited = || {
            ["HOME", "FOUNDRY_X", "NO_PROXY"]
                .map(OsString::from)
                .into_iter()
        };
        let names = removed(inherited(), &[]);
        for name in NEVER_INHERITED.iter().chain(&["FOUNDRY_X"]) {
            assert!(names.contains(&OsString::from(name)), "{name}");
        }
        assert!(!names.contains(&"HOME".into()) && !names.contains(&"NO_PROXY".into()));
        assert!(!removed(inherited(), &over_ssh()).contains(&"SSH_CONNECTION".into()));
        let proxy = [("HTTPS_PROXY".to_string(), "x".to_string())];
        assert!(removed(inherited(), &proxy).contains(&"NO_PROXY".into()));
        for name in ["GEMINI_API_KEY", "OPENAI_API_KEY", "SSH_CONNECTION"] {
            assert!(NEVER_INHERITED.contains(&name));
        }
        let argv = command_line(Path::new("/agy"), &["-i".into()], &[]);
        assert_eq!(argv[..2], ["/usr/bin/env", "-u"].map(OsString::from));
        assert_eq!(argv[argv.len() - 2..], ["/agy", "-i"].map(OsString::from));
    }

    #[test]
    fn the_second_sign_in_try_is_for_linux_only() {
        let env = |linux, first: bool, second: bool| {
            sign_in_env(linux, |env| if env.is_empty() { first } else { second })
        };
        for linux in [true, false] {
            assert_eq!(env(linux, true, false), Some(Vec::new()));
            assert_eq!(env(linux, true, true), Some(Vec::new()));
            assert_eq!(env(linux, false, false), None);
        }
        assert_eq!(env(true, false, true), Some(over_ssh()));
        assert_eq!(env(false, false, true), None);
    }

    #[test]
    fn signed_in_is_the_exit_code_of_the_status_command() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let stand_in = root.path().join("stand-in");
        let script = "#!/bin/sh\n[ \"$1 $2\" = 'login --status' ] && [ \"$SSH_CONNECTION\" = 1 ]\n";
        write(&stand_in, script);
        let may_run = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&stand_in, may_run).unwrap();
        assert!(!signed_in(&stand_in, &[]));
        assert!(signed_in(&stand_in, &over_ssh()));
    }

    fn reported(folder: &Folder, kind: &str, payload: &Value) -> String {
        let mut child = Command::new("/bin/sh")
            .args(["-c", &reports(&folder.0, kind)])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let text = serde_json::to_string_pretty(payload).unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    }

    fn a_folder(root: &TempDir) -> Folder {
        Folder::made(root.path().join("s"), root.path(), Rules::Fixture)
    }

    #[test]
    fn the_reporter_writes_each_payload_and_answers_the_hooks() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let folder = a_folder(&root);
        let begins = json!({"hookEventName": "SessionStart"});
        assert_eq!(reported(&folder, "hook", &begins), "{}\n");
        folder.give_lessons("boil it");
        let given: Value = serde_json::from_str(&reported(&folder, "hook", &begins)).unwrap();
        let step = json!({"systemMessage": {"systemMessage": "boil it"}});
        assert_eq!(given, json!({"injectSteps": [step]}));
        let transcript = root.path().join("transcript_full.jsonl");
        write(
            &transcript,
            "{\"content\":\"one\"}\n{\"content\":\"two\"}\n",
        );
        let stop = json!({"hookEventName": "Stop", "transcriptPath": transcript});
        assert_eq!(reported(&folder, "hook", &stop), "{}\n");
        write(&transcript, "{\"content\":\"three\"}\n");
        assert_eq!(
            reported(&folder, "status", &json!({"agent_state": "idle"})),
            ""
        );
        let lines = folder.lines();
        let starts: Vec<_> = lines.iter().map(|line| line.start).collect();
        assert_eq!(starts, [1, 2, 3, 4]);
        assert_eq!(lines[2].seen, stop);
        assert_eq!(lines[3].state(), "idle");
        assert_eq!(folder.last_line_at(&lines[2])["content"], "two");
    }

    #[test]
    fn a_slow_reporter_writes_an_older_status_after_a_newer_one() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let folder = a_folder(&root);
        folder.slow_the_reporter();
        std::thread::scope(|scope| {
            scope.spawn(|| reported(&folder, "status", &json!({"agent_state": "working"})));
            let ticket = folder.0.join("ticket");
            until(STARTUP, || ticket.exists().then_some(())).unwrap();
            reported(&folder, "status", &json!({"agent_state": "idle"}));
        });
        let lines = folder.lines();
        let states: Vec<_> = lines.iter().map(Line::state).collect();
        assert_eq!(states, ["idle", "working"]);
        assert!(came_late(&lines));
        assert_eq!(shown(&lines), Shown::Idle);
        let in_order: Vec<_> = lines.into_iter().rev().collect();
        assert!(!came_late(&in_order));
        let mut newer = status(2, "working", false);
        newer.waited = true;
        assert!(!came_late(&[status(1, "idle", false), newer]));
    }

    #[test]
    fn the_state_follows_the_table_of_the_spec() {
        use Shown::{Idle, Starting, Waiting, Working};
        let ask = |start, event| tool(start, event, "ask_question", "q");
        let run = |start, event| tool(start, event, "run_command", "r");
        let event = |start, event| hook(start, event, json!({}));
        let cases = [
            (vec![], Starting),
            (vec![status(1, "initializing", false)], Starting),
            (vec![event(1, "SessionStart")], Idle),
            (
                vec![status(1, "working", false), event(2, "SessionStart")],
                Working,
            ),
            (vec![event(1, "PreInvocation")], Working),
            (vec![status(1, "tool_use", true)], Waiting),
            (
                vec![status(1, "tool_use", true), run(2, "PostToolUse")],
                Waiting,
            ),
            (
                vec![status(1, "tool_use", true), status(2, "tool_use", false)],
                Waiting,
            ),
            (
                vec![status(1, "tool_use", true), event(2, "PreInvocation")],
                Working,
            ),
            (
                vec![status(1, "tool_use", true), status(2, "idle", false)],
                Idle,
            ),
            (
                vec![event(1, "PreInvocation"), ask(2, "PreToolUse")],
                Waiting,
            ),
            (
                vec![
                    event(1, "PreInvocation"),
                    ask(2, "PreToolUse"),
                    run(3, "PostToolUse"),
                ],
                Waiting,
            ),
            (
                vec![
                    event(1, "PreInvocation"),
                    ask(2, "PreToolUse"),
                    ask(3, "PostToolUse"),
                ],
                Working,
            ),
            (vec![ask(1, "PreToolUse"), status(2, "idle", false)], Idle),
            (vec![ask(1, "PreToolUse"), event(2, "Stop")], Idle),
            (
                vec![event(1, "PreInvocation"), status(2, "reviewing", false)],
                Waiting,
            ),
            (
                vec![event(1, "Stop"), status(2, "reviewing", false)],
                Waiting,
            ),
            (
                vec![
                    event(1, "Stop"),
                    status(2, "reviewing", false),
                    event(3, "PreInvocation"),
                ],
                Working,
            ),
            (vec![event(5, "Stop"), status(4, "reviewing", false)], Idle),
            (
                vec![status(5, "idle", false), status(4, "working", false)],
                Idle,
            ),
            (
                vec![status(5, "tool_use", true), status(4, "working", false)],
                Waiting,
            ),
            (vec![event(5, "Stop"), status(5, "working", false)], Idle),
        ];
        for (lines, wanted) in cases {
            assert_eq!(shown(&lines), wanted, "{lines:?}");
        }
    }

    #[test]
    fn a_sub_agent_is_known_by_its_root_conversation() {
        let root = |id: &str| hook(1, "PreInvocation", json!({"rootConversationId": id}));
        assert!(root("b").of_a_sub_agent());
        assert!(!root("a").of_a_sub_agent());
        assert!(!hook(1, "PreInvocation", json!({})).of_a_sub_agent());
    }

    #[test]
    fn a_key_that_came_after_the_turn_was_over_proves_nothing() {
        let stop = |why: &str| [hook(1, "Stop", json!({"terminationReason": why}))];
        let judged = |ends: Ends, lines: &[Line]| {
            std::panic::catch_unwind(|| still_open(ends, lines)).is_ok()
        };
        assert!(!judged(Ends::Answer, &stop("NO_TOOL_CALL")));
        assert!(judged(Ends::Answer, &stop("USER_CANCELED")));
        assert!(judged(Ends::No, &stop("NO_TOOL_CALL")));
        let answered = [tool(1, "PostToolUse", "ask_question", "q")];
        assert!(!judged(Ends::Question, &answered));
        assert!(judged(Ends::Tool, &answered));
    }

    #[test]
    fn the_size_of_the_terminal_is_read_and_a_tiny_one_is_not_used() {
        let opened = |cols, rows| {
            let (_master, slave) = Pty::open(cols, rows).unwrap().into_master().unwrap();
            size_of(&File::from(slave))
        };
        assert_eq!(opened(120, 40), Some((120, 40)));
        for (cols, rows) in [(120, 5), (10, 40), (0, 0)] {
            assert_eq!(opened(cols, rows), None);
        }
        assert_eq!(size_of(&File::open("/dev/null").unwrap()), None);
    }

    #[test]
    fn a_split_query_is_answered_once_and_not_shown_to_the_person() {
        let mut kept = Vec::new();
        assert_eq!(terminal_replies(&mut kept, b"text\x1b["), b"");
        assert_eq!(terminal_replies(&mut kept, b"6n"), b"\x1b[1;1R");
        assert_eq!(terminal_replies(&mut kept, b"more\x1b[c"), b"\x1b[?62c");
        assert_eq!(terminal_replies(&mut kept, b"end"), b"");
        let mut kept = Vec::new();
        assert_eq!(without_queries(&mut kept, b"text\x1b["), b"text");
        assert_eq!(without_queries(&mut kept, b"6n\x1b[1mbold"), b"\x1b[1mbold");
    }

    #[test]
    fn escape_and_an_answer_are_told_from_other_keys() {
        for escape in [&b"\x1b"[..], b"\x1b\x1b", b"\x1b[27u", b"\x1b[27;1u"] {
            assert!(is_escape(escape) && !is_answer(escape));
        }
        for answer in [&b"\r"[..], b"n", b"2", b"\x1b[13u"] {
            assert!(is_answer(answer) && !is_escape(answer));
        }
        for other in [&b"\x1b[A"[..], b"\x1b[B", b""] {
            assert!(!is_answer(other) && !is_escape(other));
        }
    }

    #[test]
    fn a_dropped_session_ends_its_process() {
        let session = Session::spawned(&["/usr/bin/yes".into()], Path::new("/"), &[]);
        let drawn = || (!session.screen.lock().unwrap().is_empty()).then_some(());
        until(STARTUP, drawn).expect("nothing was drawn");
        let group = nix::unistd::Pid::from_raw(session.child.id() as i32);
        assert!(nix::sys::signal::killpg(group, None).is_ok());
        drop(session);
        assert!(nix::sys::signal::killpg(group, None).is_err());
    }

    #[test]
    fn a_session_starts_from_a_background_job_of_a_terminal() {
        let test = "rig::a_dropped_session_ends_its_process";
        let job = "set -m; \"$0\" --exact \"$1\" & wait \"$!\"";
        let mut argv = ["/bin/sh", "-c", job].map(OsString::from).to_vec();
        argv.extend([std::env::current_exe().unwrap().into(), test.into()]);
        let session = Session::spawned(&argv, Path::new("/"), &[]);
        until(STARTUP, || session.over().then_some(())).expect("the job is stopped");
        session.drained();
        assert!(session.tail().contains("1 passed"), "{}", session.tail());
    }

    #[test]
    fn the_proxy_carries_bytes_until_it_stops() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut echoed = stream.try_clone().unwrap();
            let _ = io::copy(&mut stream, &mut echoed);
        });
        let mut proxy = Proxy::started();
        assert_eq!(proxy.asked.load(Ordering::SeqCst), 0);
        let mut client = TcpStream::connect(proxy.address).unwrap();
        client.set_read_timeout(Some(STARTUP)).unwrap();
        write!(client, "CONNECT {address} HTTP/1.1\r\n\r\n").unwrap();
        let mut said = [0u8; 19];
        client.read_exact(&mut said).unwrap();
        assert_eq!(&said, b"HTTP/1.1 200 OK\r\n\r\n");
        client.write_all(b"tea").unwrap();
        let mut back = [0u8; 3];
        client.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"tea");
        proxy.was_used();
        proxy.stop();
        assert_eq!(client.read(&mut back).unwrap_or_default(), 0);
        assert!(TcpStream::connect(proxy.address).is_err());
    }

    #[test]
    fn the_page_has_a_line_for_each_test_and_system() {
        let listed = Command::new(std::env::current_exe().unwrap())
            .args(["--list", "--ignored", "--format", "terse"])
            .output()
            .unwrap();
        let listed = String::from_utf8(listed.stdout).unwrap();
        let mut tests = Vec::new();
        for name in listed.lines().filter_map(|l| l.strip_suffix(": test")) {
            tests.push(format!("{name} Linux"));
            if !name.starts_with("g7::") && !name.starts_with("g8::") {
                tests.push(format!("{name} macOS"));
            }
        }
        tests.sort();
        let page = include_str!("../../../docs/antigravity-contract.md");
        let mut lines = Vec::new();
        let ours = |line: &&str| line.starts_with("| Row ") || line.starts_with("| G");
        for line in page.lines().filter(ours) {
            let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
            let [row, _, test, system, _, _, result] = cells[..] else {
                panic!("not seven cells: {line}");
            };
            let test = test.trim_matches('`');
            let module = row.to_lowercase().replace(' ', "");
            assert!(test.starts_with(&format!("{module}::")), "{line}");
            let results = ["passed", "failed", "not produced", "not run yet"];
            assert!(results.contains(&result), "{line}");
            lines.push(format!("{test} {system}"));
        }
        lines.sort();
        assert_eq!(lines, tests);
        assert!(!tests.is_empty());
    }
}

mod terminal_size_without_stty {
    use super::*;

    const INSIDE: &str = "FOUNDRY_TEST_SIZE_READ_INSIDE_A_TERMINAL";

    fn run_inside(size: (u16, u16), test: &str, env: &[(String, String)]) -> (Option<i32>, String) {
        let pty = Pty::open(size.0, size.1).unwrap();
        let this = std::env::current_exe().unwrap().into_os_string();
        let argv = [this, "--exact".into(), test.into()];
        let mut child = pty.spawn(&argv, Path::new("/"), env).unwrap();
        let (mut master, _slave) = pty.into_master().unwrap();
        let mut said = Vec::new();
        let ended = until(STARTUP * 2, || {
            let ended = child.try_wait().unwrap();
            let _ = master.read_to_end(&mut said);
            ended
        });
        if ended.is_none() {
            let group = nix::unistd::Pid::from_raw(child.id() as i32);
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            let _ = child.wait();
        }
        let code = ended.and_then(|ended| ended.code());
        (code, String::from_utf8_lossy(&said).into_owned())
    }

    #[test]
    fn a_session_started_in_a_terminal_runs_no_stty() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let (fake, marker) = (root.path().join("stty"), root.path().join("stty-ran"));
        let quoted = shell_quote(marker.to_str().unwrap());
        write(&fake, &format!("#!/bin/sh\n: > {quoted}\nexit 1\n"));
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folders =
            std::iter::once(root.path().to_path_buf()).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(folders).unwrap();
        let env = [("PATH".to_string(), path.into_string().unwrap())];
        let test = "rig::a_dropped_session_ends_its_process";
        let (code, said) = run_inside((100, 35), test, &env);
        assert_eq!(code, Some(0), "{said}");
        assert!(said.contains("1 passed"), "{said}");
        assert!(!marker.exists(), "the session ran `stty`");
    }

    #[test]
    fn a_session_takes_the_size_of_its_terminal_unless_it_is_tiny() {
        if let Ok(wanted) = std::env::var(INSIDE) {
            assert_eq!(format!("{:?}", terminal_size()), wanted);
            return;
        }
        let test = "terminal_size_without_stty::a_session_takes_the_size_of_its_terminal_unless_it_is_tiny";
        for (opened, used) in [((100, 35), (100, 35)), ((10, 40), (120, 40))] {
            let env = [(INSIDE.to_string(), format!("{used:?}"))];
            let (code, said) = run_inside(opened, test, &env);
            assert_eq!(code, Some(0), "{said}");
            assert!(said.contains("1 passed"), "{said}");
        }
    }
}
