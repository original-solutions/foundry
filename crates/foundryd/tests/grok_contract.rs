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
use serde_json::{Value, json};
use tempfile::TempDir;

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

fn normalised(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn is_private(name: &str) -> bool {
    const ENDS: [&str; 14] = [
        "accountid",
        "userid",
        "teamid",
        "orgid",
        "organizationid",
        "principalid",
        "email",
        "emailaddress",
        "token",
        "apikey",
        "authorization",
        "secret",
        "password",
        "bearer",
    ];
    let name = normalised(name);
    let singular = ["s", "es"].map(|plural| name.strip_suffix(plural).unwrap_or(&name));
    ENDS.iter()
        .any(|end| name.ends_with(end) || singular.iter().any(|name| name.ends_with(end)))
}

fn tells_nothing(name: &str, value: &str) -> bool {
    let counts = normalised(name).ends_with("tokens");
    let value = value.trim_end_matches([',', ';', ')', '}', ']']);
    value.is_empty() || value == "null" || (counts && value.bytes().all(|c| c.is_ascii_digit()))
}

fn is_private_in(of: &str, name: &str, value: &Value) -> bool {
    let whose = of.strip_suffix('s').unwrap_or(of);
    let private = is_private(name) || is_private(&format!("{whose}{name}"));
    private && !tells_nothing(name, &value.to_string())
}

fn json_inside(text: &str) -> Vec<(std::ops::Range<usize>, Value)> {
    let (mut all, mut from) = (Vec::new(), 0);
    while let Some(at) = text[from..].find(['{', '[']) {
        let start = from + at;
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        from = start + 1;
        if let Some(Ok(inside)) = values.next() {
            from = start + values.byte_offset();
            all.push((start..from, inside));
        }
    }
    all
}

fn private_values(value: &Value, of: &str, private: bool, found: &mut Vec<String>) {
    if private && let Value::String(text) = value {
        found.push(text.clone());
    }
    match value {
        Value::Object(all) => all.iter().for_each(|(name, value)| {
            let private = private || is_private_in(of, name, value);
            private_values(value, name, private, found);
        }),
        Value::Array(all) => all
            .iter()
            .for_each(|value| private_values(value, of, private, found)),
        Value::Number(number) if private => found.push(number.to_string()),
        Value::String(text) => json_inside(text)
            .iter()
            .for_each(|(_, inside)| private_values(inside, of, private, found)),
        _ => {}
    }
}

fn without_found(text: &str, found: &[String]) -> String {
    let mut clean = text.to_string();
    for value in found {
        let mut from = 0;
        while let Some(at) = clean[from..].find(value) {
            let (start, end) = (from + at, from + at + value.len());
            let left = clean[..start].trim_end_matches(of_a_word).len();
            let right = clean.len() - clean[end..].trim_start_matches(of_a_word).len();
            let word = &clean[left..right];
            let at = if printable_word(word) == word {
                start..end
            } else {
                left..right
            };
            from = at.start + "<removed>".len();
            clean.replace_range(at, "<removed>");
        }
    }
    clean
}

fn without_private_values(value: &Value, of: &str, found: &[String]) -> Value {
    let clean = |text: &str| printable(&without_found(text, found));
    match value {
        Value::Object(all) => all
            .iter()
            .map(|(name, value)| {
                let shown = if is_private_in(of, name, value) {
                    json!("<removed>")
                } else {
                    without_private_values(value, name, found)
                };
                (clean(name), shown)
            })
            .collect(),
        Value::Array(all) => all
            .iter()
            .map(|value| without_private_values(value, of, found))
            .collect(),
        Value::String(text) => json!(clean(&without_private_json(text, of, found))),
        Value::Number(number)
            if without_found(&number.to_string(), found) != number.to_string() =>
        {
            json!("<removed>")
        }
        other => other.clone(),
    }
}

fn without_private_json(text: &str, of: &str, found: &[String]) -> String {
    let holds_json = |value: &&String| !json_inside(value).is_empty();
    let whole: Vec<String> = found.iter().filter(holds_json).cloned().collect();
    let mut clean = without_found(text, &whole);
    for (at, inside) in json_inside(&clean).into_iter().rev() {
        let shown = without_private_values(&inside, of, found);
        if shown != inside {
            clean.replace_range(at, &shown.to_string());
        }
    }
    clean
}

fn note_the_owners(owners: &mut Vec<String>, between: &str, last: &str) {
    let mut named = false;
    for c in between.chars() {
        match c {
            ':' => named = true,
            '{' | '[' => {
                let above = owners.last().cloned().unwrap_or_default();
                owners.push(if named { last.to_string() } else { above });
                named = false;
            }
            '}' | ']' => {
                owners.pop();
            }
            _ => {}
        }
    }
}

fn slashes_before(text: &str) -> usize {
    text.len() - text.trim_end_matches('\\').len()
}

fn end_of_quoted(text: &str, quote: char, slashes: usize) -> usize {
    text.match_indices(quote)
        .map(|(at, _)| (at, slashes_before(&text[..at])))
        .find(|(_, before)| before % (2 * (slashes + 1)) == slashes)
        .map_or(text.len(), |(at, _)| at - slashes)
}

fn end_of_brackets(text: &str) -> usize {
    let (mut at, mut depth) = (0, 0);
    while let Some(next) = text[at..].find(['{', '[', '}', ']', '"', '\'']) {
        at += next + 1;
        match text.as_bytes()[at - 1] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            quote => {
                let slashes = slashes_before(&text[..at - 1]);
                at += end_of_quoted(&text[at..], quote.into(), slashes);
                at = (at + slashes + 1).min(text.len());
            }
        }
        if depth == 0 {
            return at;
        }
    }
    text.len()
}

fn end_of_plain(text: &str, in_json: bool) -> usize {
    let ends = |&(at, c): &(usize, char)| {
        let after = text[at..].trim_start_matches('\\');
        let closed = after.strip_prefix(['"', '\'']).is_some_and(|after| {
            after.is_empty() || after.starts_with(|c: char| ",}]".contains(c) || c.is_whitespace())
        });
        (c.is_whitespace() && !text[..at].ends_with(':'))
            || (in_json && ",}]".contains(c))
            || (c == '\\' && after.starts_with(['n', 'r', 't']))
            || closed
    };
    text.char_indices()
        .find(ends)
        .map_or(text.len(), |(at, _)| at)
}

fn end_of_line(text: &str, in_json: bool) -> usize {
    let mut end = 0;
    loop {
        end += end_of_plain(&text[end..], in_json);
        let rest = &text[end..];
        let quoted = rest.trim_start_matches('\\');
        let closes_an_inner_one =
            quoted.starts_with(['"', '\'']) && text[..end].matches(&quoted[..1]).count() % 2 == 1;
        let next = if closes_an_inner_one {
            &quoted[1..]
        } else {
            rest.trim_start_matches([' ', '\t'])
        };
        if next.len() == rest.len() {
            return end;
        }
        end = text.len() - next.len();
    }
}

struct Given {
    at: std::ops::Range<usize>,
    in_json_string: bool,
}

fn given_after(name: &str, text: &str, private: bool) -> Option<Given> {
    let blank = [' ', '\t'];
    let unquoted = text.trim_start_matches(['\\', '"', '\'']);
    let in_json = unquoted.len() < text.len();
    let value = unquoted.trim_start_matches(blank);
    let name = normalised(name);
    let after_an_escape = ["nbearer", "rbearer", "tbearer"].contains(&name.as_str());
    let bare = (name == "bearer" || after_an_escape) && text.starts_with(blank);
    let value = if value.starts_with([':', '=']) {
        value.trim_start_matches([' ', '\t', ':', '=', '>'])
    } else {
        bare.then_some(value)?
    };
    let opened = value.trim_start_matches('\\');
    let slashes = value.len() - opened.len();
    let mut start = text.len() - value.len();
    let quote = opened.chars().next().filter(|c| ['"', '\''].contains(c));
    let length = if let Some(quote) = quote {
        start += slashes + 1;
        end_of_quoted(&text[start..], quote, slashes)
    } else if value.starts_with(['{', '[']) {
        private.then(|| end_of_brackets(value))?
    } else {
        let scheme = ["bearer ", "basic "].into_iter().find(|scheme| {
            let begins = value.get(..scheme.len());
            begins.is_some_and(|begins| begins.eq_ignore_ascii_case(scheme))
        });
        start += scheme.map_or(0, str::len);
        if scheme.is_none() && name.ends_with("authorization") {
            end_of_line(&text[start..], in_json)
        } else {
            end_of_plain(&text[start..], in_json)
        }
    };
    Some(Given {
        at: start..start + length,
        in_json_string: in_json && quote.is_some(),
    })
}

fn printable_payload(payload: &Value) -> String {
    let mut found = Vec::new();
    private_values(payload, "", false, &mut found);
    found.retain(|value| value.len() >= 6);
    found.sort_by_key(|value| std::cmp::Reverse(value.len()));
    serde_json::to_string_pretty(&without_private_values(payload, "", &found)).unwrap()
}

fn of_a_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_.+@%".contains(c)
}

fn printable(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(home) = std::env::var("HOME").ok().filter(|home| home.len() > 1) {
        out = out.replace(&home, "~");
    }
    let mut clean = String::with_capacity(out.len());
    let mut last = "";
    let mut owners = Vec::new();
    let mut rest = out.as_str();
    while let Some(at) = rest.find(of_a_word) {
        let (between, after) = rest.split_at(at);
        let end = after.find(|c| !of_a_word(c)).unwrap_or(after.len());
        let (word, after) = after.split_at(end);
        note_the_owners(&mut owners, between, last);
        clean.push_str(between);
        clean.push_str(&printable_word(word));
        let before = if between == " " { last } else { "" };
        let owner = owners.last().map_or("", String::as_str);
        let owner = owner.strip_suffix('s').unwrap_or(owner);
        let private = ["", before, owner]
            .iter()
            .any(|whose| is_private(&format!("{whose}{word}")));
        (last, rest) = (word, after);
        let Some(given) = given_after(word, after, private) else {
            continue;
        };
        let value = &after[given.at.clone()];
        let shown = if private && !tells_nothing(word, value) {
            "<removed>".to_string()
        } else if given.in_json_string {
            printable(value)
        } else {
            continue;
        };
        clean.push_str(&after[..given.at.start]);
        clean.push_str(&shown);
        (last, rest) = ("", &after[given.at.end..]);
    }
    clean + rest
}

fn printable_word(word: &str) -> String {
    if let Some((name, host)) = word.split_once('@')
        && !name.is_empty()
        && host.contains('.')
    {
        return "<address>".to_string();
    }
    let begins = |at: &usize| {
        let before = &word[..*at];
        !before.ends_with(|c: char| c.is_ascii_alphanumeric()) || ["n", "r", "t"].contains(&before)
    };
    let key = ["sk-", "xai-", "eyJ"]
        .iter()
        .flat_map(|start| word.match_indices(start).map(|(at, _)| at))
        .filter(begins)
        .min();
    if let Some(at) = key.filter(|at| word.len() - at >= 12) {
        return format!("{}<removed>", &word[..at]);
    }
    let opaque = word
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|run| {
            run.len() >= 40
                && run.contains(|c: char| c.is_ascii_digit())
                && run.contains(|c: char| c.is_ascii_uppercase())
                && run.contains(|c: char| c.is_ascii_lowercase())
        });
    if opaque {
        return "<removed>".to_string();
    }
    word.to_string()
}

static TAKEN: AtomicBool = AtomicBool::new(false);
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn show(text: &str) {
    show_clean(printable(text));
}

fn show_clean(text: String) {
    if TAKEN.load(Ordering::SeqCst) {
        HELD.lock().unwrap().push(text);
    } else {
        println!("{text}");
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(["-c", "user.name=foundry"])
        .args(["-c", "user.email=foundry@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "git {args:?}: {said}");
    String::from_utf8_lossy(&done.stdout).trim().to_string()
}

fn on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("the contract needs `{name}` on PATH"))
}

fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                if chars.by_ref().any(|c| ('@'..='~').contains(&c)) {
                    out.push(' ');
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn terminal_replies(kept: &mut Vec<u8>, chunk: &[u8]) -> Vec<u8> {
    const QUERIES: [(&[u8], &[u8]); 2] = [(b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62c")];
    let old = kept.len();
    kept.extend_from_slice(chunk);
    let mut replies = Vec::new();
    for start in 0..kept.len() {
        for (query, reply) in QUERIES {
            if kept[start..].starts_with(query) && start + query.len() > old {
                replies.extend_from_slice(reply);
            }
        }
    }
    kept.drain(..kept.len().saturating_sub(3));
    replies
}

fn send_all(mut master: &File, bytes: &[u8]) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    let mut sent = 0;
    while sent < bytes.len() {
        match master.write(&bytes[sent..]) {
            Ok(n) => sent += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= until {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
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

fn tools_of(hooks: &[Value]) -> Vec<&str> {
    let before = hooks.iter().filter(|hook| is(hook, "PreToolUse"));
    before.map(|hook| field(hook, "tool_name")).collect()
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
        std::fs::symlink_metadata(self.home.join("auth.json")).is_ok()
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
        self.launch("default", "", prompt, None)
    }

    fn attended(&self, prompt: &str, asking: &str) -> Run<'_> {
        self.launch("default", "", prompt, Some(asking))
    }

    fn launch(&self, mode: &str, resume: &str, prompt: &str, asking: Option<&str>) -> Run<'_> {
        let model = variable(MODEL);
        let launch = Launch {
            mode,
            model: &model,
            effort: EFFORT,
            rules: RULES,
            resume,
            prompt,
        };
        let mut command = vec![on_path("grok").display().to_string()];
        command.extend(launch.arguments());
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
            show_clean(printable_payload(hook));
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
            field(&end, "error")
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
        field(tool, "tool_name")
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

fn request_of_a_subagent(run: &Run, text: &str, made: impl Fn() -> bool) -> (usize, String) {
    let answered = |hook: &Value| is_request(hook) || is_completed(hook);
    let (at, hook) = run.first(0, "request for approval", TURN, answered);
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

fn asks_before_a_command(rig: &Rig, mode: &str) {
    let prompt = "Run the shell command `touch made-by-a-command.txt` and do nothing else.";
    let run = rig.launch(mode, "", prompt, None);
    let made = || rig.worktree.join("made-by-a-command.txt").exists();
    asks_first(&run, made, true);
}

fn asks_before_an_edit(rig: &Rig, mode: &str) {
    let prompt = "Use your edit tool to change the word first to last in README.md, \
                  and run no shell command.";
    let run = rig.launch(mode, "", prompt, None);
    let readme = rig.worktree.join("README.md");
    let made = || std::fs::read_to_string(&readme).unwrap() != "This is the first line.\n";
    asks_first(&run, made, false);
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
        show(&format!(
            "the run changed these files in ~/.grok: {changed:?}"
        ));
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
            asks_before_a_command(&Rig::on(&Account::signed_in()), "default");
        permission_prompt_arrives_for_an_edit:
            asks_before_an_edit(&Rig::on(&Account::signed_in()), "default");
        a_subagents_request_and_its_later_tool_events_carry_one_subagent_id: of_a_subagent();
    }

    fn of_a_subagent() {
        let rig = Rig::on(&Account::signed_in());
        let run = rig.attended(
            "Start two subagents in the background at the same time. The first one runs the \
             shell command `touch made-by-a-subagent.txt` and nothing else. The second one reads \
             the files notes/01.md to notes/20.md one at a time and says how many it read. \
             Then wait for both.",
            "Approve the command that the subagent asks for.",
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
        grok_asks_before_a_command_when_claude_settings_bypass_permissions:
            with_claude_settings(|rig| asks_before_a_command(rig, "default"));
        grok_asks_before_an_edit_when_claude_settings_bypass_permissions:
            with_claude_settings(|rig| asks_before_an_edit(rig, "default"));
        second_try_mode_ask_asks_before_a_command:
            with_claude_settings(|rig| asks_before_a_command(rig, "ask"));
        second_try_mode_ask_asks_before_an_edit:
            with_claude_settings(|rig| asks_before_an_edit(rig, "ask"));
    }

    fn with_claude_settings(asks: impl FnOnce(&Rig)) {
        let (_kept, home) = folder();
        let settings = json!({"permissions": {"defaultMode": "bypassPermissions"}});
        write(&home.join(".claude/settings.json"), &settings.to_string());
        let rig = Rig::on(&Account::signed_in()).with("HOME", &home.display().to_string());
        asks(&rig);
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
        let changed = &done.changed;
        assert!(changed.is_empty(), "changed in ~/.grok: {changed:?}");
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
        assert_eq!(field(&answered, "tool_name"), field(&asked, "tool_name"));
    }

    fn has_a_known_name() {
        let rig = Rig::on(&Account::signed_in());
        let (_, asked) = question(&rig.start(TEA));
        let name = field(&asked, "tool_name");
        assert!(
            ["ask_user_question", "AskQuestion"].contains(&name),
            "{name}"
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
        let run = rig.launch("default", &conversation, RECALL, None);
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
            field(&end, "error")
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
        let run = rig.launch("default", "", ONE_WORD, asking);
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
            mode: "default",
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
                "default",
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
            mode: "ask",
            model: "",
            effort: "",
            rules: "",
            resume: "",
            prompt: "",
        };
        assert_eq!(bare.arguments(), ["--trust", "--permission-mode", "ask"]);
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

    #[test]
    fn a_printed_payload_has_no_address_account_id_or_token() {
        let jwt = format!("eyJ{}.eyJ{}.x", "a1B2".repeat(5), "c3D4".repeat(5));
        let opaque = "aB3".repeat(20);
        let slashed = "eyJhbGciOi12/tail-1";
        let payload = json!({
            "before": format!("got {slashed} and sk-0123456789/tail-2"),
            "idToken": slashed,
            slashed: "j-plan",
            "result": "{\"api_key\":\"sk-0123456789/tail-2\"}",
            "results": format!("{{\"note\":\"{slashed}\"}} sk-0123456789/tail-2"),
            "total": 88123456,
            "teams": "[{\"id\":\"team-771\"},{\"id\":\"team-771/tail-3\"}]",
            "both": "team-771/tail-3 and team-771",
            "hook_event_name": "PostToolUse",
            "sessionId": "0b0e6a52-7c1d-4a57-9f0e-1f2f3a4b5c6d",
            "accountId": "acct-771",
            "user": {"user_id": 88123456, "email": ["person@example.com"], "plan": "a-plan"},
            "teamIds": ["team-42"],
            "orgId": null,
            "account": {"id": "acct-882", "plan": "b-plan"},
            "organizations": [{"id": 5512345, "ids": ["org-9"]}],
            "usage": {"inputTokens": 1234},
            "access_token": {"value": "short-secret"},
            "message": format!("person@example.com is acct-771\nother@example.org {jwt}"),
            "toolInput": {
                "command": format!("curl -H 'Authorization: Bearer tiny' -d {opaque}"),
                "env": "XAI_API_KEY=xai-0123456789 refresh_token: 'r-77' user id: u-55",
            },
            "toolOutput": "{\"account_id\":\"nested-9\",\"key\":\"sk-0123456789\"}",
            "toolResult": "{\"team\":{\"id\":\"org-8\"}, \"plan\": \"c-plan\"}",
            "output": "HTTP 200\n{\"account\":{\"id\":\"acct-993\"},\"teams\":[{\"name\":\"x\",\"id\":71},{\"ids\":[\"t-1\",\"t-2\"]}]} ok-1",
            "cut": "[1] {\"teams\":[{\"id\":\"t-3\"},{\"plan\":{\"id\":\"d-plan\"},\"id\":\"t-4\"}],\"user\":{\"id\":\"u-9\"",
            "again": "short-secret and 88123456",
            "lists": "{\"accountIds\":[\"a-771\",\"a-772\"],\"access_token\":{\"value\":\"s-1\",\"more\":[{\"x\":\"s-2\"}]},\"account\":{\"ids\":[\"a-773\"]},\"plan\":\"e-plan\",\"x\":\"tru",
            "open": "{\"plan\":\"f-plan\",\"refresh_tokens\":[\"s-3\",\"s-4",
            "opened": "g-plan",
            "kim@example.com": "i-plan",
            "symbols": "{\"access_token\":\"ab12/cd34+ef\",\"password\":\"two words\",\"api_key\":\"$ecret\",\"plan\":\"h-plan\",\"x\":\"tru",
        });
        let printed = printable_payload(&payload);
        for private in [
            "example.com",
            "example.org",
            "acct-771",
            "88123456",
            "short-secret",
            "eyJ",
            "tiny",
            "xai-0",
            "r-77",
            "u-55",
            "nested-9",
            "org-8",
            "acct-993",
            "71",
            "t-1",
            "t-2",
            "t-3",
            "t-4",
            "u-9",
            "a-771",
            "a-772",
            "a-773",
            "s-1",
            "s-2",
            "s-3",
            "s-4",
            "kim@",
            "ab12",
            "cd34",
            "two",
            "words",
            "ecret",
            "team-42",
            "team-771",
            "acct-882",
            "5512345",
            "org-9",
            "sk-0",
            "tail-",
            &opaque,
        ] {
            assert!(!printed.contains(private), "{private} is in {printed}");
        }
        for kept in [
            "0b0e6a52-7c1d-4a57-9f0e-1f2f3a4b5c6d",
            "a-plan",
            "b-plan",
            "c-plan",
            "d-plan",
            "e-plan",
            "f-plan",
            "g-plan",
            "h-plan",
            "i-plan",
            "j-plan",
            "HTTP 200\\n{",
            " ok-1",
            "\"inputTokens\": 1234",
            "\"orgId\": null",
            "PostToolUse",
        ] {
            assert!(printed.contains(kept), "{kept} is not in {printed}");
        }
    }

    #[test]
    fn a_printed_text_has_no_address_account_id_or_token() {
        let said = "Signed in as person@example.com\nAccount ID: a-12\nauthorization: Bearer b-3";
        let printed = printable(said);
        assert_eq!(
            printed,
            "Signed in as <address>\nAccount ID: <removed>\nauthorization: Bearer <removed>"
        );
    }

    #[test]
    fn a_private_value_is_removed_to_its_end() {
        for (said, expected) in [
            ("XAI_API_KEY=ab12/cd34 next", "XAI_API_KEY=<removed> next"),
            ("password=$a\"b,c;d next", "password=<removed> next"),
            ("password='two words' next", "password='<removed>' next"),
            ("token => \"two words\" next", "token => \"<removed>\" next"),
            (
                "-H 'Authorization: Basic a/b+c==' next",
                "-H 'Authorization: Basic <removed>' next",
            ),
            (
                "-H 'X: Bearer a/b+c==' next",
                "-H 'X: Bearer <removed>' next",
            ),
            (
                r#"{"password":"a\"b\\","plan":"p-1","x":"tru"#,
                r#"{"password":"<removed>","plan":"p-1","x":"tru"#,
            ),
            (r#"{"password":"$a /b"#, r#"{"password":"<removed>"#),
            (
                r#"{"out":"{\"password\":\"a\\\"b /c\",\"plan\":\"p-1","x":"tru"#,
                r#"{"out":"{\"password\":\"<removed>\",\"plan\":\"p-1","x":"tru"#,
            ),
            (
                r#"{"out":"{\"password\":\"a /b","plan":"p-1","x":"tru"#,
                r#"{"out":"{\"password\":\"<removed>","plan":"p-1","x":"tru"#,
            ),
            (
                r#"{"account_ids":["a]b","c d"],"plan":"p-1","x":"tru"#,
                r#"{"account_ids":<removed>,"plan":"p-1","x":"tru"#,
            ),
            (
                r#"{"secret":{"a":[{"b":"c}"}]},"plan":"p-1","x":"tru"#,
                r#"{"secret":<removed>,"plan":"p-1","x":"tru"#,
            ),
            (r#"{"secret":{"a":"b","c":"d"#, r#"{"secret":<removed>"#),
            (
                r#"{"out":"{\"password\":\"it's /c\",\"plan\":\"p-1","x":"tru"#,
                r#"{"out":"{\"password\":\"<removed>\",\"plan\":\"p-1","x":"tru"#,
            ),
            (
                r#"{"account":{"name":"a}b","id":"c/d"},"id":"i-1","x":"tru"#,
                r#"{"account":{"name":"a}b","id":"<removed>"},"id":"i-1","x":"tru"#,
            ),
            (
                r#"{"user_id":-7,"max_tokens":9,"org_id":null,"password":"","x":"tru"#,
                r#"{"user_id":<removed>,"max_tokens":9,"org_id":null,"password":"","x":"tru"#,
            ),
            (
                r#"{"run":"API_KEY=a/b\nuser_id: c/d","account":{"id": "e/f"},"x":"tru"#,
                r#"{"run":"API_KEY=<removed>\nuser_id: <removed>","account":{"id": "<removed>"},"x":"tru"#,
            ),
            (
                r#"{"authorization":17,"plan":"p-1","x":"tru"#,
                r#"{"authorization":<removed>,"plan":"p-1","x":"tru"#,
            ),
            ("{user_id:7,account:{id: 8 next", "{user_id:<removed> next"),
            ("max_tokens: 9, token:\nnext", "max_tokens: 9, token:\nnext"),
            (
                r#"{"out":"x\nBearer a/b\rBearer c/d\tBearer e/f","x":"tru"#,
                r#"{"out":"x\nBearer <removed>\rBearer <removed>\tBearer <removed>","x":"tru"#,
            ),
            (
                "-H 'Authorization: ApiKey a/b' next",
                "-H 'Authorization: <removed>' next",
            ),
            (
                "Authorization: Bearer a/b next",
                "Authorization: Bearer <removed> next",
            ),
            (
                "Proxy-Authorization: a/b\nnext one",
                "Proxy-Authorization: <removed>\nnext one",
            ),
            (
                "Authorization: AWS4-HMAC-SHA256 Credential=a/b, SignedHeaders=host, Signature=c\nnext",
                "Authorization: <removed>\nnext",
            ),
            (
                r#"-H 'Authorization: Digest username="a", realm="b c", response="d"' next"#,
                "-H 'Authorization: <removed>' next",
            ),
            (
                r#"-H "Authorization: Digest username=\"a\", response=\"d\"" next"#,
                r#"-H "Authorization: <removed>" next"#,
            ),
            (
                r#"{"run":"Authorization: Digest a=\"b\", c=\"d\"\nnext","x":"tru"#,
                r#"{"run":"Authorization: <removed>\nnext","x":"tru"#,
            ),
        ] {
            assert_eq!(printable(said), expected, "{said}");
        }
    }

    #[test]
    fn a_private_value_is_removed_wherever_the_text_is_cut_off() {
        let values = [
            json!("z/z+z=z z"),
            json!("$z\"z\\z'z\nz\\"),
            json!("}z],z{z:z=[z"),
            json!("Bearer z/z z"),
            json!(["z z", "]z", {"plan": "z\"z"}]),
            json!({"plan": {"list": ["z}", "'z"]}, "note": "/z"}),
        ];
        for value in values {
            let mut text = json!({
                "plan": "a-plan",
                "password": value,
                "account": {"note": "it's", "id": value},
                "account_ids": [value],
                "XAI_API_KEY": value,
                "last": "b-plan",
            })
            .to_string();
            for _ in 0..3 {
                for (at, _) in text.char_indices().skip(1) {
                    let printed = printable(&text[..at]);
                    assert!(!printed.contains('z'), "{}\n{printed}", &text[..at]);
                }
                let printed = printable(&text[..text.len() - 1]);
                assert!(printed.contains("a-plan"), "{printed}");
                assert!(printed.contains("b-plan"), "{printed}");
                text = json!({"out": text, "last": "c-plan"}).to_string();
            }
        }
    }

    #[test]
    fn a_repeated_private_value_is_removed_with_the_word_it_is_in() {
        let token = r#"{"k":"zz-hidden","email":"a@b.co"}"#;
        let around = r#"zz-first {"email":"a@b.co"} zz-last"#;
        for (name, value, said, expected) in [
            (
                "access_token",
                token,
                format!("got {token}"),
                "got <removed>",
            ),
            (
                "access_token",
                token,
                r#"got {"email": "a@b.co", "k": "zz-hidden"}"#.into(),
                r#"got {"email":"<removed>","k":"<removed>"}"#,
            ),
            (
                "access_token",
                around,
                format!("got {around} next"),
                "got <removed> next",
            ),
            (
                "user_id",
                "person",
                "person@example.com signed in".into(),
                "<removed> signed in",
            ),
            (
                "user_id",
                "example",
                "(person@example.com) and example-1, example".into(),
                "(<removed>) and <removed>-1, <removed>",
            ),
            (
                "team_id",
                "team-771",
                "using xai-team-771-S3cretTail9 of team-771-b".into(),
                "using <removed> of <removed>-b",
            ),
            (
                "team_id",
                "team/771",
                "xai-S3cretHead9-team/771@example.com next".into(),
                "<removed> next",
            ),
        ] {
            let payload = json!({name: value, "message": said});
            let printed: Value = serde_json::from_str(&printable_payload(&payload)).unwrap();
            assert_eq!(printed["message"], expected, "{said}");
        }
    }

    #[test]
    fn an_ordinary_payload_is_printed_as_it_arrived() {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "hookEventName": "pre_tool_use",
            "sessionId": "0b0e6a52-7c1d-4a57-9f0e-1f2f3a4b5c6d",
            "promptId": "prompt-12",
            "subagentId": "sub-1",
            "toolUseId": "call_00aabbccdd",
            "toolName": "run_terminal_command",
            "toolInput": {"command": "touch made-by-a-command.txt"},
            "cwd": "/srv/work/tree",
            "timestamp": "2026-12-27T10:00:00Z",
            "stopHookActive": false,
            "backgroundTasks": [],
            "toolOutput": "{ \"id\": 7, \"a\": [1, 2] } and [x] {",
        });
        let printed = printable_payload(&payload);
        assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), payload);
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
        for (hooks, at) in [
            (vec![&touch, &read, &one, &ran(&read), &ran(&touch)], 2),
            (
                vec![&touch, &read, &two, &ran(&read), &one, &ran(&touch)],
                4,
            ),
            (vec![&touch, &one, &read, &two, &ran(&touch)], 1),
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
        assert_eq!(rows, known);
        for event in EVENTS {
            assert!(page.contains(&format!("### `{event}`")), "{event}");
        }
    }
}
