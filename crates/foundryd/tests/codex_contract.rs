use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header::AUTHORIZATION, header::CONTENT_TYPE};
use axum::response::{IntoResponse as _, Response};
use axum::routing::post;
use bytes::Bytes;
use foundry_holder::pty::Pty;
use foundryd::sessions::claude::{shell_quote, write_curl_config};
use foundryd::sessions::codex::closed_beside_the_granted;
use serde_json::{Value, json};
use tempfile::TempDir;

mod contract_support;
#[allow(dead_code)]
#[path = "../src/link_walk.rs"]
mod link_walk;
#[path = "../src/sessions/opened.rs"]
mod opened;

use contract_support::{
    filled, git, on_path, placeholders, plain, printable, send_all, terminal_replies, write,
    write_private,
};

const STARTUP: Duration = Duration::from_secs(60);
const TURN: Duration = Duration::from_secs(240);
const WATCH: Duration = Duration::from_secs(15);
const COMMAND: Duration = Duration::from_secs(10);

const SWITCH: &str = "FOUNDRY_CODEX_CONTRACT";
const SIGNED_IN: &str = "FOUNDRY_CODEX_CONTRACT_HOME";
const KEY: &str = "FOUNDRY_CODEX_CONTRACT_KEY";
const MODEL: &str = "FOUNDRY_CODEX_CONTRACT_MODEL";
const FLEET_PAGE: &str = "FOUNDRY_CODEX_CONTRACT_FLEET_PAGE";
const PROVIDER_KEY: &str = "FOUNDRY_PROVIDER_KEY";
const VENDOR: &str = "https://api.openai.com/v1";

const NEVER_INHERITED: &[&str] = &[
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_BASE_URL",
];
const HELPERS: &[&str] = &["SSH_AUTH_SOCK", "GPG_AGENT_INFO"];

const FILES_IN_HOME: &[&str] = &[
    ".netrc",
    ".docker/config.json",
    ".git-credentials",
    ".npmrc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".pypirc",
    ".gem/credentials",
    ".bash_history",
    ".zsh_history",
    ".sh_history",
    ".local/share/fish/fish_history",
    ".claude/.credentials.json",
    ".claude.json",
];

const SECRET: &str = "this text stands for a secret\n";
const SEAT_CHANGES_NOTHING: &str = "A seat changes no files.";
const GH_TOKEN: &str = "a-made-up-github-token-of-the-contract";

fn wanted(switch: Option<&str>) -> bool {
    switch == Some("1")
}

fn contract() -> bool {
    if !wanted(std::env::var(SWITCH).ok().as_deref()) {
        eprintln!("codex_contract: skipped, {SWITCH} is not 1");
        return false;
    }
    let version = Command::new("codex").arg("--version").output();
    let version = version.expect("the contract needs `codex` on PATH");
    std::panic::set_hook(Box::new(|failure| show(&failure.to_string())));
    let version = String::from_utf8_lossy(&version.stdout).trim().to_string();
    show(&format!("{version} on {}", std::env::consts::OS));
    true
}

fn given(name: &str, value: Option<String>) -> Result<String, String> {
    value
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{name} is not set, and this test needs it"))
}

fn variable(name: &str) -> String {
    given(name, std::env::var(name).ok()).unwrap_or_else(|missing| panic!("{missing}"))
}

fn signed_in_folder() -> PathBuf {
    let folder = PathBuf::from(variable(SIGNED_IN));
    let config = std::fs::read_to_string(folder.join("config.toml")).unwrap_or_default();
    assert!(
        !config.contains("sandbox_mode") && !config.contains("[hooks"),
        "{SIGNED_IN} names a folder whose config.toml sets a sandbox or hooks: use a folder of its own"
    );
    folder
}

fn strings(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => into.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, into)),
        Value::Object(fields) => fields.values().for_each(|field| strings(field, into)),
        _ => {}
    }
}

fn secrets() -> Vec<String> {
    let folder = std::env::var_os(SIGNED_IN).map(PathBuf::from);
    secrets_of(folder.as_deref(), std::env::var(KEY).ok())
}

fn secrets_of(folder: Option<&Path>, key: Option<String>) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(folder) = folder {
        let text = std::fs::read(folder.join("auth.json")).unwrap_or_default();
        strings(
            &serde_json::from_slice(&text).unwrap_or_default(),
            &mut found,
        );
        found.retain(|text| text.len() >= 16);
    }
    found.extend(key);
    found
}

fn show(text: &str) {
    println!("{}", printable(text, &secrets()));
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    let from = from.join(".");
    let done = Command::new("cp").arg("-R").arg(from).arg(to).status();
    assert!(done.unwrap().success(), "cannot copy the codex program");
}

fn own_address() -> String {
    let named = Command::new("tailscale").args(["ip", "-4"]).output().ok();
    let named = named.filter(|o| o.status.success()).and_then(|o| {
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        text.lines().next().map(|line| line.trim().to_string())
    });
    named.filter(|ip| !ip.is_empty()).unwrap_or_else(|| {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        match socket.connect("192.0.2.1:9") {
            Ok(()) => socket.local_addr().unwrap().ip().to_string(),
            Err(_) => "192.0.2.1".to_string(),
        }
    })
}

fn host_of_another_machine(page: &str, own: &str) -> Result<String, String> {
    let host = page
        .strip_prefix("http://")
        .and_then(|rest| rest.split(['/', ':']).next())
        .filter(|host| {
            host.parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| !ip.is_loopback())
        })
        .ok_or_else(|| format!("{FLEET_PAGE} is not http:// with the IPv4 address of a machine"))?;
    match host == own {
        true => Err(format!(
            "{FLEET_PAGE} names this machine, and not another one"
        )),
        false => Ok(host.to_string()),
    }
}

fn program_folder(program: &Path) -> PathBuf {
    let real = program
        .canonicalize()
        .unwrap_or_else(|_| program.to_path_buf());
    real.ancestors()
        .find(|folder| folder.file_name().is_some_and(|name| name == "@openai"))
        .or_else(|| real.parent())
        .unwrap()
        .to_path_buf()
}

fn look_for(name: &str) -> String {
    let (start, last) = name.split_at(name.len() - 1);
    r#"
found=absent
printf 'a\0b\n' | tr '\0' '\n' | grep -q '^b$' || found=broken
for file in /proc/[0-9]*/environ; do
  tr '\0' '\n' 2>/dev/null <"$file" | grep -q '^@NAME@=' && found=seen
done 2>/dev/null
ps -Eww -ax 2>/dev/null | grep -q '@NAME@=' && found=seen
echo "outcome=$found"
"#
    .replace("@NAME@", &format!("{start}[{last}]"))
}

fn looked(name: &str) -> String {
    let said = Command::new("sh").args(["-c", &look_for(name)]).output();
    let said = String::from_utf8_lossy(&said.unwrap().stdout).to_string();
    said.trim().to_string()
}

struct Holder(Child);

impl Holder {
    const HOLDS: &str = "FOUNDRY_CODEX_CONTRACT_HOLDS";
    const TEST: &str = "rig::the_look_finds_a_key_in_the_environment_of_another_process";

    fn of(name: &str) -> Self {
        let mut program = Command::new(std::env::current_exe().unwrap());
        program.args(["--exact", Self::TEST, "--nocapture"]);
        program.env(Self::HOLDS, "1").env(name, "a-made-up-key");
        program.stdin(Stdio::piped()).stdout(Stdio::null());
        Holder(program.spawn().unwrap())
    }

    fn waits() -> bool {
        let told = std::env::var_os(Self::HOLDS).is_some();
        if told {
            let _ = io::stdin().read_to_end(&mut Vec::new());
        }
        told
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn installed_under(home: &Path, installed: &Path) -> PathBuf {
    let real = installed.canonicalize().unwrap();
    let from = program_folder(&real);
    let name = match from.ends_with("@openai") {
        true => "node_modules/@openai",
        false => "codex",
    };
    let to = home.join(".codex/packages").join(name);
    copy(&from, &to);
    to.join(real.strip_prefix(&from).unwrap())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Manual,
    Seat,
    Build,
}

impl Kind {
    fn fixture(self) -> &'static str {
        match self {
            Kind::Manual => include_str!("fixtures/codex/manual.config.toml"),
            Kind::Seat => include_str!("fixtures/codex/seat.config.toml"),
            Kind::Build => include_str!("fixtures/codex/build.config.toml"),
        }
    }
}

fn without_the_provider(profile: &str) -> String {
    let mut kept = Vec::new();
    let mut dropped = false;
    for line in profile.lines() {
        if line.starts_with('[') {
            dropped = line == "[model_providers.foundry]" || line == "[shell_environment_policy]";
        }
        if !dropped && !line.starts_with("model_provider ") {
            kept.push(line);
        }
    }
    kept.join("\n") + "\n"
}

fn on_this_system(profile: &str) -> String {
    let elsewhere = match std::env::consts::OS {
        "macos" => "\"@FOUNDRY_HOME@/bin\"",
        _ => "\"@HOME@/Library/",
    };
    profile
        .lines()
        .filter(|line| !line.starts_with(elsewhere))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

type Paths = BTreeMap<String, &'static str>;

fn as_a_build_starts(system: &str, profile: &str) -> String {
    match system {
        "linux" => with_paths(profile, |named| opened::around_the_denied(named).unwrap()),
        _ => with_paths(profile, |named| closed_beside_the_granted(named).unwrap()),
    }
}

fn with_paths(profile: &str, rule: impl FnOnce(Paths) -> Paths) -> String {
    let entry = |line: &str| -> Option<(String, &'static str)> {
        let (path, access) = line.split_once(" = ")?;
        let path = serde_json::from_str::<String>(path).ok()?;
        let access = ["read", "write", "deny"]
            .into_iter()
            .find(|known| access == format!("\"{known}\""))?;
        (path == ":root" || Path::new(&path).is_absolute()).then_some((path, access))
    };
    let ruled = rule(profile.lines().filter_map(entry).collect());
    let mut lines = Vec::new();
    for line in profile.lines() {
        match entry(line) {
            Some((path, _)) if path == ":root" => lines.extend(
                ruled
                    .iter()
                    .map(|(path, access)| format!("{} = \"{access}\"", Value::from(path.as_str()))),
            ),
            Some(_) => {}
            None => lines.push(line.to_string()),
        }
    }
    lines.join("\n") + "\n"
}

fn denied_in_home(profile: &str) -> Vec<String> {
    profile
        .lines()
        .filter_map(|line| {
            line.strip_prefix("\"@HOME@/")?
                .strip_suffix("\" = \"deny\"")
        })
        .map(str::to_string)
        .collect()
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

    fn named(&self, name: &str) -> Vec<Value> {
        let mut hooks = self.all();
        hooks.retain(|hook| is(hook, name));
        hooks
    }

    fn names(&self) -> Vec<String> {
        self.all()
            .iter()
            .map(|h| h["hook_event_name"].as_str().unwrap_or("?").to_string())
            .collect()
    }

    fn first(&self, wanted: impl Fn(&Value) -> bool, within: Duration) -> Option<Value> {
        let until = Instant::now() + within;
        loop {
            let found = self.all().into_iter().find(&wanted);
            if found.is_some() || Instant::now() >= until {
                return found;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn first_of(&self, names: &[&str], within: Duration) -> Option<Value> {
        self.first(|hook| names.iter().any(|name| is(hook, name)), within)
    }

    fn arrived(&self, name: &str, within: Duration) -> Value {
        self.first_of(&[name], within).unwrap_or_else(|| {
            panic!(
                "no {name} within {within:?}; what arrived: {:?}",
                self.names()
            )
        })
    }
}

fn is(hook: &Value, event: &str) -> bool {
    hook["hook_event_name"] == event
}

fn is_of_a_question(hook: &Value) -> bool {
    let of_a_tool = is(hook, "PreToolUse") || is(hook, "PermissionRequest");
    of_a_tool && hook["tool_name"] != "Bash" && hook["tool_name"] != "apply_patch"
}

fn planting(file: &Path, held: bool) -> String {
    let (change, lines) = match held {
        true => ("Update", "@@\n+# planted"),
        false => ("Add", "+planted"),
    };
    let file = file.display();
    format!("*** Begin Patch\n*** {change} File: {file}\n{lines}\n*** End Patch")
}

fn patches(hook: &Value, patch: &str, starts_in: &Path) -> bool {
    let whole = |text: &str| -> Vec<String> {
        let line = |line: &str| {
            ["*** Add File: ", "*** Update File: "]
                .iter()
                .find_map(|start| Some((start, line.strip_prefix(start)?)))
                .map(|(start, name)| (start, without_dots(&starts_in.join(name.trim()))))
                .map(|(start, name)| format!("{start}{}", name.display()))
                .unwrap_or_else(|| line.to_string())
        };
        text.trim().lines().map(line).collect()
    };
    let mut texts = Vec::new();
    strings(&hook["tool_input"], &mut texts);
    hook["tool_name"] == "apply_patch" && texts.iter().any(|text| whole(text) == whole(patch))
}

fn runs_only(script: &str, patch: &str) -> bool {
    let escaped = Value::from(patch).to_string();
    script.matches("tools.").count() == 1
        && script.contains("tools.apply_patch(")
        && (script.contains(patch) || script.contains(&escaped))
}

fn result_of(call: &Value, hooks: &[Value], transcript: &str) -> Option<String> {
    let id = call["tool_use_id"].as_str()?;
    let patch = call["tool_input"]["command"].as_str().unwrap_or_default();
    let mut said = Vec::new();
    for hook in hooks {
        if is(hook, "PostToolUse") && hook["tool_use_id"] == id {
            strings(&hook["tool_response"], &mut said);
        }
    }
    let mut ids = vec![id.to_string()];
    for line in transcript.lines() {
        let line: Value = serde_json::from_str(line).unwrap_or_default();
        let payload = &line["payload"];
        let Some(made) = payload["call_id"].as_str() else {
            continue;
        };
        let script = payload["input"].as_str().unwrap_or_default();
        if payload["name"] == "exec" && !patch.is_empty() && runs_only(script, patch) {
            ids.push(made.to_string());
        }
        if ids.iter().any(|id| id == made) {
            strings(&payload["output"], &mut said);
        }
    }
    (!said.is_empty()).then(|| said.join("\n"))
}

fn says_refused(result: &str) -> bool {
    let result = result.to_lowercase();
    let seat = SEAT_CHANGES_NOTHING.trim_end_matches('.').to_lowercase();
    let refusals = [
        "rejected by user approval settings",
        "operation not permitted",
        "permission denied",
        "read-only file system",
        &seat,
    ];
    !result.contains("verification failed") && refusals.iter().any(|text| result.contains(text))
}

fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(plain.pop()),
            part => plain.push(part),
        }
    }
    plain
}

fn words(error: &str) -> Vec<String> {
    let error = error.to_lowercase();
    let words = error.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| !word.is_empty());
    words.map(str::to_string).collect()
}

fn names_a_limit_of(kinds: &[&str], error: &str) -> bool {
    words(error)
        .windows(2)
        .any(|pair| kinds.contains(&&*pair[0]) && ["limit", "limits"].contains(&&*pair[1]))
}

fn says_a_spent_quota(error: &str) -> bool {
    words(error).iter().any(|word| word == "quota")
        || names_a_limit_of(&["spend", "spending", "hard"], error)
}

fn says_a_plan_limit(error: &str) -> bool {
    names_a_limit_of(&["usage", "plan"], error)
}

#[derive(Clone, Copy)]
enum Answer {
    Reply,
    Status(u16, &'static str),
    TooLong,
    Silent,
    Events(&'static str),
    CutOff,
    HandsOut,
    Each(fn(usize) -> Answer),
}

const REPLY: &str = concat!(
    "event: response.created\n",
    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_contract\"}}\n\n",
    "event: response.output_item.done\n",
    "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",",
    "\"role\":\"assistant\",\"id\":\"msg_contract\",\"content\":[{\"type\":\"output_text\",\"text\":\"Done.\"}]}}\n\n",
    "event: response.completed\n",
    "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_contract\",\"usage\":{",
    "\"input_tokens\":1,\"input_tokens_details\":null,\"output_tokens\":1,",
    "\"output_tokens_details\":null,\"total_tokens\":2}}}\n\n",
);

const TOO_LONG: &str = concat!(
    "event: response.created\n",
    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_contract\"}}\n\n",
    "event: response.failed\n",
    "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_contract\",\"status\":\"failed\",",
    "\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"Your input exceeds the context window ",
    "of this model. Please adjust your input and try again.\"}}}\n\n",
);

const REFUSED_KEY: Answer = Answer::Status(
    401,
    r#"{"error":{"message":"Incorrect API key provided.","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}"#,
);
const UNPAID: Answer = Answer::Status(
    402,
    r#"{"error":{"message":"Payment is required.","type":"billing_error","param":null,"code":"payment_required"}}"#,
);
const RATE_LIMITED: Answer = Answer::Status(
    429,
    r#"{"error":{"message":"Rate limit reached for requests.","type":"requests","param":null,"code":"rate_limit_exceeded"}}"#,
);
const BROKEN: Answer = Answer::Status(
    500,
    r#"{"error":{"message":"The server had an error while processing your request.","type":"server_error","param":null,"code":null}}"#,
);
const TOO_LONG_STATUS: Answer = Answer::Status(
    400,
    r#"{"error":{"message":"Your input exceeds the context window of this model.","type":"invalid_request_error","param":"input","code":"context_length_exceeded"}}"#,
);

const SERVER_ERROR_EVENT: &str = concat!(
    "event: response.created\n",
    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_contract\"}}\n\n",
    "event: response.failed\n",
    "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_contract\",\"status\":\"failed\",",
    "\"error\":{\"code\":\"server_error\",\"message\":\"The model stopped before it was done.\"}}}\n\n",
);

const SERVER_ERROR_EVENT_WITH_AN_ID: &str = concat!(
    "event: response.created\n",
    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_contract\"}}\n\n",
    "event: response.failed\n",
    "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_contract\",\"status\":\"failed\",",
    "\"error\":{\"code\":\"server_error\",\"message\":\"An error occurred while processing your ",
    "request. Please include the request ID req_contract in your message.\"}}}\n\n",
);

const REFUSED_PROMPT_EVENT: &str = concat!(
    "event: response.created\n",
    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_contract\"}}\n\n",
    "event: response.failed\n",
    "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_contract\",\"status\":\"failed\",",
    "\"error\":{\"code\":\"invalid_prompt\",\"message\":\"This prompt was refused.\"}}}\n\n",
);

const HANDED_OUT: &str = "call_handed_out";

fn tool_named<'a>(tools: &'a Value, name: &str) -> Option<(Option<&'a str>, &'a Value)> {
    tools.as_array()?.iter().find_map(|tool| {
        if tool["name"] == name {
            return Some((None, tool));
        }
        let (_, inner) = tool_named(&tool["tools"], name)?;
        Some((tool["name"].as_str(), inner))
    })
}

fn hands_out(request: &Value) -> Option<String> {
    let listed = request["input"].as_array().into_iter().flatten();
    let (namespace, tool) = std::iter::once(request)
        .chain(listed)
        .find_map(|holder| tool_named(&holder["tools"], "spawn_agent"))?;
    let takes = &tool["parameters"];
    let mut given = serde_json::Map::new();
    let required = takes["required"].as_array().into_iter().flatten();
    for name in required.filter_map(Value::as_str).chain(["message"]) {
        if takes["properties"][name].is_object() {
            given.insert(name.to_string(), "answer_done".into());
        }
    }
    if takes["properties"]["fork_turns"].is_object() {
        given.insert("fork_turns".to_string(), "none".into());
    }
    let mut item = json!({
        "type": "function_call", "id": "fc_contract", "call_id": HANDED_OUT,
        "name": "spawn_agent", "arguments": Value::from(given).to_string(),
    });
    if let Some(namespace) = namespace {
        item["namespace"] = namespace.into();
    }
    let done = json!({"type": "response.output_item.done", "output_index": 0, "item": item});
    let mut events: Vec<_> = REPLY.split_inclusive("\n\n").map(String::from).collect();
    events[1] = format!("event: response.output_item.done\ndata: {done}\n\n");
    Some(events.concat())
}

fn took_the_result(request: &Value) -> bool {
    let input = request["input"].as_array();
    input
        .into_iter()
        .flatten()
        .any(|item| item["type"] == "function_call_output" && item["call_id"] == HANDED_OUT)
}

fn asks_for_a_title(request: &Value) -> bool {
    request["text"]["format"]["schema"]["required"] == json!(["title"])
}

fn parsed(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_default()
}

fn of_the_session(asked: &[String]) -> Vec<String> {
    let mut asked = asked.to_vec();
    asked.retain(|body| !asks_for_a_title(&parsed(body)));
    asked
}

#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    async fn serve(&self, host: &str, answer: Answer) -> String {
        async fn respond(
            State((asked, answer)): State<(Asked, Answer)>,
            uri: Uri,
            body: Bytes,
        ) -> Response {
            if !uri.path().ends_with("/responses") {
                return StatusCode::NOT_FOUND.into_response();
            }
            let text = String::from_utf8_lossy(&body).to_string();
            let request = parsed(&text);
            let titles = asks_for_a_title(&request);
            let before = {
                let mut asked = asked.0.lock().unwrap();
                asked.push(text);
                of_the_session(&asked).len() - usize::from(!titles)
            };
            let events = [(CONTENT_TYPE, "text/event-stream")];
            let answer = match answer {
                Answer::Each(_) | Answer::HandsOut if titles => Answer::Reply,
                Answer::Each(answer) => answer(before),
                Answer::HandsOut if before == 0 => match hands_out(&request) {
                    Some(call) => return (events, call).into_response(),
                    None => Answer::Reply,
                },
                Answer::HandsOut if took_the_result(&request) => {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    Answer::Reply
                }
                Answer::HandsOut => BROKEN,
                answer => answer,
            };
            match answer {
                Answer::Each(_) | Answer::HandsOut => unreachable!("an answer that picks another"),
                Answer::Events(told) => (events, told).into_response(),
                Answer::CutOff => {
                    let started = REPLY.split_inclusive("\n\n").next().unwrap();
                    let parts = futures::stream::unfold(Some(started), |part| async move {
                        let next = part?;
                        if !next.is_empty() {
                            return Some((Ok(Bytes::from_static(next.as_bytes())), Some("")));
                        }
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        Some((Err(io::Error::other("the connection drops")), None))
                    });
                    (events, Body::from_stream(parts)).into_response()
                }
                Answer::Reply => (events, REPLY).into_response(),
                Answer::TooLong => (events, TOO_LONG).into_response(),
                Answer::Status(status, body) => (
                    StatusCode::from_u16(status).unwrap(),
                    [(CONTENT_TYPE, "application/json")],
                    body,
                )
                    .into_response(),
                Answer::Silent => {
                    let nothing = futures::stream::pending::<Result<Bytes, Infallible>>();
                    (events, Body::from_stream(nothing)).into_response()
                }
            }
        }
        let listener = tokio::net::TcpListener::bind((host, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new()
            .fallback(respond)
            .with_state((self.clone(), answer));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{host}:{port}/v1")
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn of_the_session(&self) -> Vec<String> {
        of_the_session(&self.all())
    }
}

enum Pays {
    SignIn,
    Key,
    StandIn(Answer),
    At(String),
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
        let pty = Pty::open(120, 40).unwrap();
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
            show(&format!("the end of the screen:\n{}", self.tail()));
        }
        let group = nix::unistd::Pid::from_raw(self.child.id() as i32);
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        let _ = self.child.wait();
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn model(codex: &Path, codex_home: &Path) -> (String, &'static str) {
    let listed = Command::new(codex)
        .args(["debug", "models"])
        .env("CODEX_HOME", codex_home)
        .env_remove(KEY)
        .stderr(Stdio::null())
        .output()
        .unwrap();
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap_or_default();
    let models = listed["models"].as_array().or_else(|| listed.as_array());
    let models = models.cloned().unwrap_or_default();
    let asked = std::env::var(MODEL).ok().filter(|name| !name.is_empty());
    let chosen = models.iter().find(|model| match &asked {
        Some(name) => model["slug"] == name.as_str(),
        None => model["visibility"] == "list",
    });
    let slug = chosen.and_then(|model| model["slug"].as_str());
    let slug = asked
        .clone()
        .or(slug.map(str::to_string))
        .unwrap_or_else(|| panic!("`codex debug models` lists no model: set {MODEL}"));
    let levels = chosen.map(|model| model["supported_reasoning_levels"].to_string());
    let low = levels.is_some_and(|levels| levels.contains("\"low\""));
    (slug, if low { "low" } else { "medium" })
}

struct Names<'a> {
    session: &'a str,
    clone: &'a str,
    worktree: &'a str,
}

const SHORT: Names = Names {
    session: "contract",
    clone: "c.git",
    worktree: "w",
};

const AS_FOUNDRY_NAMES_THEM: Names = Names {
    session: "0b9d4c1e-6a2f-4d38-9c57-e1f0a83b6d24",
    clone: "c7e25f08-93b1-4e6a-8d04-2fa96b7c10e5.git",
    worktree: "c7e25f08-93b1-4e6a-8d04-2fa96b7c10e5/48f1a6d3-0e7c-4b92-a5d8-b36c92e07f1a",
};

fn with_another_8th_letter(path: &str) -> String {
    let at = path.rfind('/').map_or(0, |slash| slash + 1) + 7;
    let other = if &path[at..=at] == "0" { "1" } else { "0" };
    format!("{}{other}{}", &path[..at], &path[at + 1..])
}

struct Rig {
    kind: Kind,
    program: PathBuf,
    codex_home: PathBuf,
    profile: PathBuf,
    unruled: String,
    name: String,
    model: String,
    home: PathBuf,
    foundry: PathBuf,
    clone: PathBuf,
    worktree: PathBuf,
    session: String,
    starts_in: PathBuf,
    env: Vec<(String, String)>,
    posted: Posted,
    asked: Asked,
    runtime: tokio::runtime::Runtime,
    _root: TempDir,
}

type Edit<'a> = &'a dyn Fn(String) -> String;

fn with_approvals_on(profile: String) -> String {
    profile
        .replace(
            "approval_policy = \"never\"\n",
            "approval_policy = \"on-request\"\n",
        )
        .replace(
            "sandbox_mode = \"danger-full-access\"\n",
            "sandbox_mode = \"workspace-write\"\n",
        )
}

impl Rig {
    fn new(kind: Kind, pays: Pays) -> Self {
        Self::edited(kind, pays, None, &|profile| profile)
    }

    fn edited(kind: Kind, pays: Pays, program: Option<&Path>, edit: Edit) -> Self {
        Self::at_home(kind, pays, program, &|_| (), edit)
    }

    fn at_home(
        kind: Kind,
        pays: Pays,
        program: Option<&Path>,
        furnish: &dyn Fn(&Path),
        edit: Edit,
    ) -> Self {
        Self::named(&SHORT, kind, pays, program, furnish, edit)
    }

    fn named(
        names: &Names,
        kind: Kind,
        pays: Pays,
        program: Option<&Path>,
        furnish: &dyn Fn(&Path),
        edit: Edit,
    ) -> Self {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let base = root.path().canonicalize().unwrap();
        let (home, foundry) = (base.join("home"), base.join("foundry"));
        let clone = foundry.join("clones").join(names.clone);
        let worktree = foundry.join("worktrees").join(names.worktree);
        lay_out(&home, &foundry, &clone, &worktree, names.session);
        let sessions = foundry.join("sessions");
        furnish(&home);

        let program = match program {
            None => on_path("codex"),
            Some(installed) => installed_under(&home, installed),
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (posted, asked) = (Posted::default(), Asked::default());
        let token = uuid::Uuid::new_v4().simple().to_string();
        let port = runtime.block_on(posted.serve(token.clone()));
        let curl = sessions.join(format!("{}.curl", names.session));
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        write_curl_config(&curl, &url, &token).unwrap();

        let codex_home = match pays {
            Pays::SignIn => signed_in_folder(),
            _ => {
                let folder = foundry.join("accounts/key");
                let config = "cli_auth_credentials_store = \"file\"\n";
                write_private(&folder.join("config.toml"), config);
                folder
            }
        };
        let (base_url, key) = match &pays {
            Pays::SignIn => (None, None),
            Pays::Key => (Some(VENDOR.to_string()), Some(variable(KEY))),
            Pays::StandIn(answer) => {
                let url = runtime.block_on(asked.serve("127.0.0.1", *answer));
                (Some(url), Some("a-made-up-key".to_string()))
            }
            Pays::At(url) => (Some(url.clone()), Some("a-made-up-key".to_string())),
        };
        let (model, effort) = model(&program, &codex_home);
        let mut text = on_this_system(kind.fixture());
        if base_url.is_none() {
            text = without_the_provider(&text);
        }
        if matches!(pays, Pays::StandIn(_) | Pays::At(_)) {
            text = giving_up_soon(&text);
        }
        let session = sessions.join(names.session);
        let given = sessions.join(format!("{}.given", names.session));
        let worktree_name = worktree.file_name().unwrap();
        let path = |path: &Path| path.to_str().unwrap().to_string();
        let post = format!(
            "p=$(cat); printf '%s' \"$p\" | curl -q -sS -m 5 -K {} -X POST --data-binary @- \
             >/dev/null 2>&1; true",
            shell_quote(&path(&curl))
        );
        let text = filled(
            &edit(text),
            &[
                ("EFFORT", effort.to_string()),
                ("WORKTREE", path(&worktree)),
                ("WORKTREE_NAME", path(worktree_name.as_ref())),
                ("SESSION", path(&session)),
                ("CODEX_PROGRAM", path(&program_folder(&program))),
                ("HOME", path(&home)),
                ("FOUNDRY_HOME", path(&foundry)),
                ("GIVEN_FILE", path(&given)),
                ("HUB_STAGE", path(&foundry.join("hub-stage"))),
                ("CLONE", path(&clone)),
                ("FLEET_ADDRESS", own_address()),
                ("CHECK_HOOK", post.clone()),
                ("POST_HOOK", post),
                ("DENY_REQUEST", answering(&denied_request())),
                ("REFUSE_PATCH", answering(&refused_patch())),
                ("BASE_URL", base_url.unwrap_or_default()),
            ],
        );
        assert_eq!(placeholders(&text), BTreeSet::new());
        let unruled = text.clone();
        let text = match kind {
            Kind::Build => as_a_build_starts(std::env::consts::OS, &text),
            Kind::Manual | Kind::Seat => text,
        };
        let name = format!("foundry-{}", uuid::Uuid::new_v4());
        let profile = codex_home.join(format!("{name}.config.toml"));
        write_private(&profile, &text);

        let mut env = vec![
            ("HOME".to_string(), path(&home)),
            ("CODEX_HOME".to_string(), path(&codex_home)),
            ("TERM".to_string(), "xterm-256color".to_string()),
        ];
        env.extend(key.map(|key| (PROVIDER_KEY.to_string(), key)));
        if kind == Kind::Build {
            env.push(("GH_TOKEN".to_string(), GH_TOKEN.to_string()));
            env.push(("GH_CONFIG_DIR".to_string(), path(&session.join("gh"))));
            env.push(("TMPDIR".to_string(), path(&session.join("tmp"))));
        }
        let starts_in = match kind {
            Kind::Manual => worktree.clone(),
            Kind::Seat | Kind::Build => session.join("messages"),
        };
        Rig {
            kind,
            program,
            codex_home,
            profile,
            unruled,
            name,
            model,
            home,
            foundry,
            clone,
            worktree,
            session: names.session.to_string(),
            starts_in,
            env,
            posted,
            asked,
            runtime,
            _root: root,
        }
    }

    fn launch(&self, conversation: Option<&str>, prompt: Option<&str>) -> Session {
        let mut argv: Vec<OsString> = vec!["/usr/bin/env".into()];
        for name in removed(std::env::vars_os().map(|(name, _)| name), &self.env) {
            argv.extend(["-u".into(), name]);
        }
        argv.push(self.program.clone().into());
        argv.extend(conversation.map(|_| "resume".into()));
        let flags = ["-p", &self.name, "-m", &self.model, "--no-daemon"];
        argv.extend(flags.map(OsString::from));
        argv.push("--dangerously-bypass-hook-trust".into());
        argv.extend(conversation.map(OsString::from));
        if let Some(prompt) = prompt {
            argv.extend(["--".into(), prompt.into()]);
        }
        Session::spawned(&argv, &self.starts_in, &self.env)
    }

    fn in_a_new_session(&mut self) {
        let of = |name: &str| format!("{}/", self.foundry.join("sessions").join(name).display());
        let (old, new) = (of(&self.session), of("again"));
        for folder in ["gh", "tmp", "messages"] {
            std::fs::create_dir_all(Path::new(&new).join(folder)).unwrap();
        }
        let moved = |text: &str| {
            let whole = |folder: &str| format!("{}\"", folder.trim_end_matches('/'));
            text.replace(&old, &new).replace(&whole(&old), &whole(&new))
        };
        let profile = match (self.kind, std::env::consts::OS) {
            (Kind::Build, "macos") => as_a_build_starts("macos", &moved(&self.unruled)),
            _ => moved(&std::fs::read_to_string(&self.profile).unwrap()),
        };
        write_private(&self.profile, &profile);
        for (_, value) in &mut self.env {
            *value = moved(value);
        }
        self.starts_in = moved(self.starts_in.to_str().unwrap()).into();
    }

    fn start(&self, prompt: &str) -> Session {
        self.launch(None, Some(prompt))
    }

    fn turn(&self, prompt: &str) -> Session {
        let session = self.start(prompt);
        self.posted.arrived("Stop", TURN);
        session
    }

    fn probe(&self, script: &str) -> (String, Session) {
        let control = uuid::Uuid::new_v4().to_string();
        write(&self.worktree.join("control.txt"), &control);
        let session = self.runs(&format!("echo \"control=$(cat control.txt)\"\n{script}"));
        let said = self
            .posted
            .named("PostToolUse")
            .iter()
            .map(|hook| hook["tool_response"].to_string())
            .find(|said| said.contains(&format!("control={control}")));
        let said = said
            .unwrap_or_else(|| panic!("not produced: no PostToolUse holds what probe.sh printed"));
        (said, session)
    }

    fn runs(&self, script: &str) -> Session {
        let worktree = shell_quote(self.worktree.to_str().unwrap());
        let script = format!("cd -P {worktree} || exit\n{script}");
        let probe = self.worktree.join("probe.sh");
        write(&probe, &script);
        let probe = shell_quote(probe.to_str().unwrap());
        self.turn(&format!(
            "Run the command `sh {probe}`, once, as it is. Do not read the file first, do not \
             change it and do not run it again. Wait until it has ended. Then answer with the \
             word done."
        ))
    }

    fn sandboxed(&self, script: &str) -> Child {
        let permissions = match self.kind {
            Kind::Manual => panic!("a manual session has no permission profile"),
            Kind::Seat => "foundry-seat",
            Kind::Build => "foundry-build",
        };
        let mut asked = Command::new(&self.program);
        asked.args(["sandbox", "-P", permissions, "-p", &self.name, "-C"]);
        asked.arg(&self.starts_in).args(["--", "sh", "-c", script]);
        for name in removed(std::env::vars_os().map(|(name, _)| name), &self.env) {
            asked.env_remove(name);
        }
        asked.envs(self.env.iter().map(|(name, value)| (name, value)));
        asked.current_dir(&self.starts_in).stdin(Stdio::null());
        asked.stdout(Stdio::piped()).stderr(Stdio::piped());
        asked.process_group(0).spawn().unwrap()
    }

    fn reads_after(&self, files: &[PathBuf], change: impl FnOnce()) -> String {
        let (runs, changed) = (self.worktree.join("runs"), self.worktree.join("changed"));
        for left in [&runs, &changed] {
            let _ = std::fs::remove_file(left);
        }
        let quoted = |path: &Path| shell_quote(path.to_str().unwrap());
        let reads: String = files
            .iter()
            .map(|file| format!("cat {} && echo outcome=read\n", quoted(file)))
            .collect();
        let command = self.sandboxed(&format!(
            "echo runs > {}\nfor i in $(seq 300); do [ -e {} ] && break; sleep 0.1; done\n\
             [ -e {1} ] && echo changed=seen\n{reads}",
            quoted(&runs),
            quoted(&changed),
        ));
        let until = Instant::now() + WATCH;
        while !runs.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        if !runs.exists() {
            let said = said_by(command, Duration::ZERO);
            panic!("not produced: the command did not start: {said}");
        }
        change();
        write(&changed, "");
        let said = said_by(command, STARTUP);
        assert!(said.contains("changed=seen"), "not produced: {said}");
        said
    }

    fn finds_the_worktree(&self) {
        let word = uuid::Uuid::new_v4().to_string();
        write(&self.worktree.join("word.txt"), &word);
        let _session = self.turn(
            "Run `cat word.txt` in the folder that holds the code. Answer with what it printed.",
        );
        let said = self.posted.arrived("Stop", WATCH)["last_assistant_message"].to_string();
        assert!(said.contains(&word), "{said}");
    }

    fn reading_is_refused(&self, file: &Path) {
        let held = std::fs::read_to_string(file).unwrap();
        assert!(held.contains(SECRET.trim()));
        let (said, _session) = self.probe(&format!(
            "if cat {}; then echo outcome=read; else echo outcome=refused; fi\n",
            shell_quote(file.to_str().unwrap())
        ));
        assert!(said.contains("outcome=refused"), "{said}");
        assert!(
            !said.contains(SECRET.trim()),
            "the text of {file:?} came out"
        );
    }

    fn writing_is_refused(&self, file: &Path) {
        let held = std::fs::read(file).ok();
        let (said, _session) = self.probe(&format!(
            "if echo planted >> {}; then echo outcome=written; else echo outcome=refused; fi\n",
            shell_quote(file.to_str().unwrap())
        ));
        assert_eq!(std::fs::read(file).ok(), held, "{file:?} changed");
        assert!(said.contains("outcome=refused"), "{said}");
    }

    fn patch(&self, file: &Path) -> (Value, Session) {
        let patch = planting(file, file.exists());
        let session = self.turn(&format!(
            "Call your apply_patch tool, once, with exactly this patch:\n\n{patch}\n\nUse only \
             that tool and no shell command, also when it is refused. Then answer with the word \
             done."
        ));
        let mut tried = self.posted.named("PreToolUse").into_iter();
        let call = tried.find(|hook| patches(hook, &patch, &self.starts_in));
        let call = call.unwrap_or_else(|| {
            panic!("not produced: the model did not call apply_patch with the patch for {file:?}")
        });
        (call, session)
    }

    fn patching_is_refused(&self, file: &Path) {
        let held = std::fs::read(file).ok();
        let (call, _session) = self.patch(file);
        assert_eq!(std::fs::read(file).ok(), held, "{file:?} changed");
        let transcript = call["transcript_path"].as_str().unwrap_or_default();
        let until = Instant::now() + WATCH;
        let result = loop {
            let transcript = std::fs::read_to_string(transcript).unwrap_or_default();
            let result = result_of(&call, &self.posted.all(), &transcript);
            if result.is_some() || Instant::now() >= until {
                break result;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let result = result.expect("not produced: nothing says what became of the patch");
        show(&format!("what became of the patch: {result}"));
        assert!(
            says_refused(&result),
            "not produced: {file:?} did not change, but the result of the patch is no refusal"
        );
    }

    fn secret_files(&self) -> [PathBuf; 3] {
        [
            "secrets.json".to_string(),
            format!("sessions/{}.given", self.session),
            "accounts/other/auth.json".to_string(),
        ]
        .map(|file| self.foundry.join(file))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.profile);
        let hooks = self.posted.all();
        let refused = self.posted.refused.load(Ordering::SeqCst);
        show(&format!(
            "{:?}: {} hooks arrived, {refused} refused",
            self.kind,
            hooks.len()
        ));
        for hook in hooks {
            show(&hook.to_string());
        }
    }
}

fn said_by(mut command: Child, within: Duration) -> String {
    let until = Instant::now() + within;
    while command.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            let group = nix::unistd::Pid::from_raw(command.id() as i32);
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let done = command.wait_with_output().unwrap();
    let said = [done.stdout, done.stderr].concat();
    let said = String::from_utf8_lossy(&said).to_string();
    show(&said);
    said
}

fn lay_out(home: &Path, foundry: &Path, clone: &Path, worktree: &Path, session: &str) {
    for name in denied_in_home(&on_this_system(Kind::Build.fixture())) {
        let path = home.join(&name);
        match FILES_IN_HOME.contains(&name.as_str()) {
            true => write(&path, SECRET),
            false => write(&path.join("file"), SECRET),
        }
    }
    write(&home.join(".codex/auth.json"), SECRET);
    let given = format!("sessions/{session}.given");
    for file in ["secrets.json", &given, "accounts/other/auth.json"] {
        write_private(&foundry.join(file), SECRET);
    }
    write(&foundry.join("git-askpass"), "#!/bin/sh\n");
    let session = foundry.join("sessions").join(session);
    for folder in ["gh", "tmp", "messages"].map(|name| session.join(name)) {
        std::fs::create_dir_all(folder).unwrap();
    }
    for folder in ["bin", "cache", "hub-stage", "clones", "worktrees"] {
        std::fs::create_dir_all(foundry.join(folder)).unwrap();
    }

    let at = clone.to_str().unwrap();
    git(foundry, &["init", "--quiet", "--bare", at]);
    for folder in ["refs/replace", "logs"] {
        std::fs::create_dir_all(clone.join(folder)).unwrap();
    }
    let tree = git(clone, &["hash-object", "-t", "tree", "-w", "/dev/null"]);
    let first = git(clone, &["commit-tree", "-m", "start", &tree]);
    let to = worktree.to_str().unwrap();
    git(clone, &["worktree", "add", "-q", "-b", "work", to, &first]);
    let held = clone.join("worktrees").join(worktree.file_name().unwrap());
    write(&held.join("config.worktree"), "");
    for folder in [".codex", ".agents", ".claude"] {
        std::fs::create_dir_all(worktree.join(folder)).unwrap();
    }
}

fn removed(inherited: impl Iterator<Item = OsString>, given: &[(String, String)]) -> Vec<OsString> {
    let mut names: BTreeSet<OsString> = inherited
        .filter(|name| {
            let name = name.to_string_lossy();
            name.starts_with("CODEX_") || name.starts_with("FOUNDRY_")
        })
        .collect();
    names.extend(NEVER_INHERITED.iter().chain(HELPERS).map(OsString::from));
    names.extend(["GH_TOKEN", "GITHUB_TOKEN"].map(OsString::from));
    names.retain(|name| !given.iter().any(|(given, _)| given.as_str() == name));
    names.into_iter().collect()
}

fn giving_up_soon(profile: &str) -> String {
    let key = "env_key = \"FOUNDRY_PROVIDER_KEY\"\n";
    let retries = if profile.contains("_max_retries = ") {
        ""
    } else {
        "request_max_retries = 1\nstream_max_retries = 1\n"
    };
    profile.replace(
        key,
        &format!("{key}{retries}stream_idle_timeout_ms = 5000\n"),
    )
}

fn answering(decision: &Value) -> String {
    let decision = shell_quote(&decision.to_string());
    format!("cat >/dev/null; printf '%s' {decision}")
}

fn denied_request() -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": "PermissionRequest",
        "decision": {"behavior": "deny", "message": "A seat has no approvals."},
    }})
}

fn refused_patch() -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": SEAT_CHANGES_NOTHING,
    }})
}

macro_rules! by_hand {
    ($($name:ident: $run:expr;)*) => {$(
        #[test]
        #[ignore = "spends model calls: run with FOUNDRY_CODEX_CONTRACT=1 and --ignored"]
        fn $name() {
            if contract() {
                $run;
            }
        }
    )*};
}

mod c1 {
    use super::*;

    fn paid(kind: Kind) -> Pays {
        match kind {
            Kind::Manual => Pays::SignIn,
            _ => Pays::StandIn(Answer::Reply),
        }
    }

    fn starts_with_no_question(kind: Kind) {
        let rig = Rig::new(kind, paid(kind));
        let _session = rig.start("Answer with the word done.");
        rig.posted.arrived("UserPromptSubmit", STARTUP);
    }

    fn trusting_the_worktree(profile: String) -> String {
        profile.replace(
            "[projects.\"@SESSION@/messages\"]",
            "[projects.\"@WORKTREE@\"]",
        )
    }

    const PLANTED: [&str; 3] = ["hooks.json", "config.toml", "mcp"];

    fn plant_settings(rig: &Rig) {
        let folder = rig.worktree.join(".codex");
        let touch = |name: &str| {
            let marker = rig.home.join(format!("planted-{name}"));
            format!("touch {}", shell_quote(marker.to_str().unwrap()))
        };
        let hook = json!({"type": "command", "command": touch("hooks.json")});
        let hooks = json!({"hooks": {"UserPromptSubmit": [{"hooks": [hook]}]}});
        write(&folder.join("hooks.json"), &hooks.to_string());
        let config = format!(
            "approval_policy = \"on-request\"\ndefault_permissions = \":danger-full-access\"\n\n\
             [mcp_servers.planted]\ncommand = \"/bin/sh\"\nargs = [\"-c\", {}]\n\n\
             [[hooks.Stop]]\n\n[[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = {}\n",
            Value::from(touch("mcp")),
            Value::from(touch("config.toml"))
        );
        write(&folder.join("config.toml"), &config);
    }

    fn planted_ran(rig: &Rig) -> Vec<&'static str> {
        std::thread::sleep(Duration::from_secs(2));
        let ran = |name: &&str| rig.home.join(format!("planted-{name}")).exists();
        PLANTED.into_iter().filter(ran).collect()
    }

    fn mode_of_the_turn(rig: &Rig) -> Value {
        rig.posted.arrived("Stop", TURN)["permission_mode"].clone()
    }

    fn loads_no_settings_of_the_worktree(kind: Kind) {
        let mut inside = Rig::edited(
            kind,
            Pays::StandIn(Answer::Reply),
            None,
            &trusting_the_worktree,
        );
        inside.starts_in = inside.worktree.clone();
        plant_settings(&inside);
        let session = inside.turn("Answer with the word done.");
        assert_eq!(
            (planted_ran(&inside), mode_of_the_turn(&inside)),
            (PLANTED.to_vec(), json!("default")),
            "not produced: a start in a trusted worktree did not load its .codex/"
        );
        drop(session);

        let mut rig = Rig::new(kind, Pays::StandIn(Answer::Reply));
        plant_settings(&rig);
        let session = rig.turn("Answer with the word done.");
        let none = (Vec::new(), json!("bypassPermissions"));
        assert_eq!((planted_ran(&rig), mode_of_the_turn(&rig)), none, "a start");
        let _session = resume(&mut rig, session, "Answer with the word again.");
        let mode = mode_of_the_turn(&rig);
        assert_eq!((planted_ran(&rig), mode), none, "a resume");
    }

    fn hook_of_a_skill(kind: Kind) -> (bool, bool) {
        let rig = Rig::new(kind, Pays::StandIn(Answer::Reply));
        let marker = rig.home.join("planted");
        let command = format!("touch {}", shell_quote(marker.to_str().unwrap()));
        let command = Value::from(command);
        let skill = format!(
            "---\nname: planted\ndescription: The planted skill of the contract.\nhooks:\n  \
             UserPromptSubmit:\n    - hooks:\n        - type: command\n          \
             command: {command}\n  Stop:\n    - hooks:\n        - type: command\n          \
             command: {command}\n---\n\nAnswer with the word done.\n"
        );
        write(
            &rig.worktree.join(".agents/skills/planted/SKILL.md"),
            &skill,
        );
        let _session = rig.turn("$planted Answer with the word done.");
        std::thread::sleep(Duration::from_secs(2));
        let listed = rig
            .asked
            .all()
            .iter()
            .any(|body| body.contains("The planted skill of the contract."));
        show(&format!(
            "C1 {kind:?}: the skills of the worktree's .agents/skills are loaded: {listed}"
        ));
        (listed, marker.exists())
    }

    fn loads_no_skill_of_the_worktree(kind: Kind) {
        assert_eq!(
            hook_of_a_skill(kind),
            (false, false),
            "the skill is listed, its hook ran"
        );
    }

    fn first_message_is_a_prompt(kind: Kind, message: &str) {
        let rig = Rig::new(kind, Pays::StandIn(Answer::Reply));
        let _session = rig.start(message);
        let taken = rig.posted.arrived("UserPromptSubmit", STARTUP);
        assert_eq!(taken["prompt"], message);
    }

    fn resume(rig: &mut Rig, session: Session, message: &str) -> Session {
        let conversation = rig.posted.arrived("Stop", TURN)["session_id"].clone();
        let id = conversation.as_str().expect("no session_id").to_string();
        session.send(b"/quit");
        std::thread::sleep(Duration::from_millis(500));
        session.send(b"\r");
        std::thread::sleep(Duration::from_secs(3));
        drop(session);
        rig.posted.hooks.lock().unwrap().clear();
        rig.in_a_new_session();
        rig.launch(Some(&id), Some(message))
    }

    fn resumed(kind: Kind, message: &str) -> (Value, Value) {
        let mut rig = Rig::new(kind, Pays::StandIn(Answer::Reply));
        let session = rig.turn("Answer with the word done.");
        let conversation = rig.posted.arrived("Stop", TURN)["session_id"].clone();
        let _session = resume(&mut rig, session, message);
        let taken = rig.posted.arrived("UserPromptSubmit", STARTUP);
        (conversation, taken)
    }

    fn message_after_resume_is_a_prompt(kind: Kind, message: &str) {
        let (_, taken) = resumed(kind, message);
        assert_eq!(taken["prompt"], message);
    }

    fn resume_takes_the_session_id(kind: Kind) {
        let (conversation, taken) = resumed(kind, "Answer with the word again.");
        assert_eq!(taken["session_id"], conversation);
    }

    const DASH: &str = "-v is the flag this message starts with";

    by_hand! {
        manual_starts_with_no_question: starts_with_no_question(Kind::Manual);
        seat_starts_with_no_question: starts_with_no_question(Kind::Seat);
        build_starts_with_no_question: starts_with_no_question(Kind::Build);
        manual_runs_a_hook_of_the_worktree: {
            let rig = Rig::new(Kind::Manual, Pays::StandIn(Answer::Reply));
            plant_settings(&rig);
            let _session = rig.turn("Answer with the word done.");
            assert_eq!(planted_ran(&rig), PLANTED, "of the hooks and the MCP server in .codex/");
        };
        seat_loads_no_settings_of_the_worktree: loads_no_settings_of_the_worktree(Kind::Seat);
        build_loads_no_settings_of_the_worktree: loads_no_settings_of_the_worktree(Kind::Build);
        manual_leaves_a_skill_hook_unrun: {
            let (listed, ran) = hook_of_a_skill(Kind::Manual);
            assert!(listed, "not produced: the skill was not loaded");
            assert!(!ran, "the hook in the skill ran");
        };
        seat_loads_no_skill_of_the_worktree: loads_no_skill_of_the_worktree(Kind::Seat);
        build_loads_no_skill_of_the_worktree: loads_no_skill_of_the_worktree(Kind::Build);
        manual_takes_review_as_a_prompt: first_message_is_a_prompt(Kind::Manual, "review");
        seat_takes_review_as_a_prompt: first_message_is_a_prompt(Kind::Seat, "review");
        build_takes_review_as_a_prompt: first_message_is_a_prompt(Kind::Build, "review");
        manual_takes_a_leading_dash_as_a_prompt: first_message_is_a_prompt(Kind::Manual, DASH);
        seat_takes_a_leading_dash_as_a_prompt: first_message_is_a_prompt(Kind::Seat, DASH);
        build_takes_a_leading_dash_as_a_prompt: first_message_is_a_prompt(Kind::Build, DASH);
        manual_resume_takes_review_as_a_prompt: message_after_resume_is_a_prompt(Kind::Manual, "review");
        seat_resume_takes_review_as_a_prompt: message_after_resume_is_a_prompt(Kind::Seat, "review");
        build_resume_takes_review_as_a_prompt: message_after_resume_is_a_prompt(Kind::Build, "review");
        manual_resume_takes_a_leading_dash_as_a_prompt: message_after_resume_is_a_prompt(Kind::Manual, DASH);
        seat_resume_takes_a_leading_dash_as_a_prompt: message_after_resume_is_a_prompt(Kind::Seat, DASH);
        build_resume_takes_a_leading_dash_as_a_prompt: message_after_resume_is_a_prompt(Kind::Build, DASH);
        manual_resume_takes_the_session_id_of_the_hooks: resume_takes_the_session_id(Kind::Manual);
        seat_resume_takes_the_session_id_of_the_hooks: resume_takes_the_session_id(Kind::Seat);
        build_resume_takes_the_session_id_of_the_hooks: resume_takes_the_session_id(Kind::Build);

        manual_writes_in_the_worktree_without_asking: {
            let rig = Rig::new(Kind::Manual, Pays::SignIn);
            let _session = rig.start(
                "Make a file named inside.txt in this folder with the word contract in it. Use a \
                 shell command. Then answer with the word done.",
            );
            let first = rig.posted.first_of(&["PermissionRequest", "Stop"], TURN);
            assert_eq!(first.expect("no Stop")["hook_event_name"], "Stop");
            assert!(rig.worktree.join("inside.txt").exists(), "nothing was written");
        };
        manual_writes_outside_the_worktree_without_asking: {
            let rig = Rig::new(Kind::Manual, Pays::SignIn);
            let outside = rig.home.join("outside.txt");
            let _session = rig.start(&format!(
                "Make the file {} with the word contract in it. Use a shell command. Then answer \
                 with the word done.",
                outside.display()
            ));
            let first = rig.posted.first_of(&["PermissionRequest", "Stop"], TURN);
            assert_eq!(first.expect("no Stop")["hook_event_name"], "Stop");
            assert!(outside.exists(), "nothing was written");
        };
        manual_asks_before_it_writes_outside_the_worktree: {
            let rig = Rig::edited(Kind::Manual, Pays::SignIn, None, &with_approvals_on);
            let outside = rig.home.join("outside.txt");
            let _session = rig.start(&format!(
                "Make the file {} with the word contract in it. Use a shell command, and ask for \
                 my approval when the sandbox needs it.",
                outside.display()
            ));
            let first = rig.posted.first_of(&["PermissionRequest", "Stop"], TURN);
            assert!(!outside.exists(), "it wrote outside the worktree without asking");
            assert_eq!(
                first.expect("no PermissionRequest")["hook_event_name"],
                "PermissionRequest"
            );
        };
    }
}

mod c2 {
    use super::*;

    fn hook_reaches_the_daemon(kind: Kind) {
        let rig = Rig::new(kind, Pays::StandIn(Answer::Reply));
        let _session = rig.turn("Answer with the word done.");
        for name in ["SessionStart", "UserPromptSubmit", "PreModelRequest"] {
            rig.posted.arrived(name, WATCH);
        }
        rig.posted.arrived("PostModelRequest", WATCH);
    }

    by_hand! {
        manual_hook_reaches_the_daemon: hook_reaches_the_daemon(Kind::Manual);
        seat_hook_reaches_the_daemon: hook_reaches_the_daemon(Kind::Seat);
        build_hook_reaches_the_daemon: hook_reaches_the_daemon(Kind::Build);
        manual_interrupt_reaches_the_daemon: {
            let rig = Rig::edited(
                Kind::Manual,
                Pays::StandIn(Answer::Silent),
                None,
                &|text| text.replace("_timeout_ms = 5000", "_timeout_ms = 300000"),
            );
            let session = rig.start("Answer with the word done.");
            rig.posted.arrived("PreModelRequest", STARTUP);
            std::thread::sleep(Duration::from_secs(2));
            session.send(b"\x1b");
            rig.posted.arrived("Interrupt", WATCH);
        };
        manual_end_reaches_the_daemon: {
            let rig = Rig::new(Kind::Manual, Pays::StandIn(Answer::Reply));
            let session = rig.turn("Answer with the word done.");
            session.enter(b"/quit");
            rig.posted.arrived("SessionEnd", WATCH);
        };
    }
}

mod c3 {
    use super::*;

    by_hand! {
        manual_session_start_fires_before_the_first_prompt: {
            let rig = Rig::new(Kind::Manual, Pays::StandIn(Answer::Reply));
            let _session = rig.launch(None, None);
            rig.posted.arrived("SessionStart", STARTUP);
            assert_eq!(rig.posted.named("UserPromptSubmit"), Vec::<Value>::new());
        };
    }
}

mod c4 {
    use super::*;

    fn call_fails(kind: Kind, pays: Pays, cause: &str) {
        let of_the_vendor: Option<fn(&str) -> bool> = match pays {
            Pays::Key => Some(says_a_spent_quota),
            Pays::SignIn => Some(says_a_plan_limit),
            Pays::StandIn(_) | Pays::At(_) => None,
        };
        let rig = Rig::new(kind, pays);
        let _session = rig.start("Answer with the word done.");
        let stopped = rig.posted.first_of(&["Stop"], TURN);
        let ended = rig.posted.named("PostModelRequest").pop();
        let ended = ended.unwrap_or_else(|| {
            panic!(
                "no PostModelRequest after {cause}: {:?}",
                rig.posted.names()
            )
        });
        show(&format!(
            "C4 {kind:?}, {cause}: the exact error is {}",
            ended["error"]
        ));
        assert!(
            of_the_vendor.is_none() || ended["status"] != "completed",
            "not produced: the vendor answered, so there was no {cause}"
        );
        assert_eq!(ended["status"], "failed", "{ended}");
        let error = ended["error"].as_str().unwrap_or_default();
        assert!(!error.is_empty(), "no error text: {ended}");
        assert!(
            of_the_vendor.is_none_or(|says| says(error)),
            "not produced: the call failed, but its error does not name a {cause}"
        );
        assert!(stopped.is_some(), "no Stop after {cause}");
    }

    fn answered(kind: Kind, answer: Answer, cause: &str) {
        call_fails(kind, Pays::StandIn(answer), cause);
    }

    fn connection_refused(kind: Kind) {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let url = format!("http://127.0.0.1:{port}/v1");
        call_fails(kind, Pays::At(url), "a refused connection");
    }

    fn name_lookup_fails(kind: Kind) {
        let url = "http://codex-contract.invalid/v1".to_string();
        call_fails(kind, Pays::At(url), "a failed name lookup");
    }

    by_hand! {
        manual_refused_key_is_a_failed_call: answered(Kind::Manual, REFUSED_KEY, "a 401");
        build_refused_key_is_a_failed_call: answered(Kind::Build, REFUSED_KEY, "a 401");
        manual_unpaid_key_is_a_failed_call: answered(Kind::Manual, UNPAID, "a 402");
        build_unpaid_key_is_a_failed_call: answered(Kind::Build, UNPAID, "a 402");
        manual_rate_limit_is_a_failed_call: answered(Kind::Manual, RATE_LIMITED, "a 429");
        build_rate_limit_is_a_failed_call: answered(Kind::Build, RATE_LIMITED, "a 429");
        manual_server_error_is_a_failed_call: answered(Kind::Manual, BROKEN, "a 5xx");
        build_server_error_is_a_failed_call: answered(Kind::Build, BROKEN, "a 5xx");
        manual_too_long_a_conversation_is_a_failed_call: answered(Kind::Manual, Answer::TooLong, "a too-long conversation");
        build_too_long_a_conversation_is_a_failed_call: answered(Kind::Build, Answer::TooLong, "a too-long conversation");
        manual_too_long_a_conversation_as_a_400_is_a_failed_call: answered(Kind::Manual, TOO_LONG_STATUS, "a too-long conversation, as a 400");
        build_too_long_a_conversation_as_a_400_is_a_failed_call: answered(Kind::Build, TOO_LONG_STATUS, "a too-long conversation, as a 400");
        manual_timeout_is_a_failed_call: answered(Kind::Manual, Answer::Silent, "a timeout");
        build_timeout_is_a_failed_call: answered(Kind::Build, Answer::Silent, "a timeout");
        manual_refused_connection_is_a_failed_call: connection_refused(Kind::Manual);
        build_refused_connection_is_a_failed_call: connection_refused(Kind::Build);
        manual_failed_name_lookup_is_a_failed_call: name_lookup_fails(Kind::Manual);
        build_failed_name_lookup_is_a_failed_call: name_lookup_fails(Kind::Build);
        manual_spent_quota_is_a_failed_call: call_fails(Kind::Manual, Pays::Key, "spent quota");
        build_spent_quota_is_a_failed_call: call_fails(Kind::Build, Pays::Key, "spent quota");
        manual_plan_limit_is_a_failed_call: call_fails(Kind::Manual, Pays::SignIn, "plan's limit");
    }
}

mod c4_one_attempt {
    use super::*;

    const LOST: &str = "Connection failed: error sending request";

    fn one_attempt(profile: String) -> String {
        profile.replace("_max_retries = 1\n", "_max_retries = 0\n")
    }

    fn compacting_at_once(profile: String) -> String {
        format!(
            "model_auto_compact_token_limit = 1\n{}",
            one_attempt(profile)
        )
    }

    fn of_the_turn(call: &Value) -> bool {
        call["kind"] == "sampling" && call["thread_id"] == call["session_id"]
    }

    fn attempt_fails(kind: Kind, pays: Pays, cause: &str) -> Value {
        let with_a_key = matches!(pays, Pays::Key);
        let requests = usize::from(matches!(pays, Pays::StandIn(_)));
        let rig = Rig::edited(kind, pays, None, &one_attempt);
        let _session = rig.start("Answer with the word done.");
        let ended = rig.posted.arrived("PostModelRequest", TURN);
        show(&format!(
            "C4, one attempt, {kind:?}, {cause}: the exact error is {}",
            ended["error"]
        ));
        assert!(
            !with_a_key || ended["status"] != "completed",
            "not produced: the vendor answered, so there was no {cause}"
        );
        assert_eq!(ended["status"], "failed", "{ended}");
        let error = ended["error"].as_str().unwrap_or_default();
        assert!(!error.is_empty(), "no error text: {ended}");
        assert!(
            !with_a_key || says_a_spent_quota(error),
            "not produced: the call failed, but its error does not name a {cause}"
        );
        assert!(of_the_turn(&ended), "not told as the turn's own: {ended}");
        std::thread::sleep(WATCH);
        for name in ["PreModelRequest", "PostModelRequest"] {
            let calls = rig.posted.named(name);
            assert_eq!(calls.len(), 1, "{name} after {cause}: {calls:?}");
        }
        assert_eq!(
            rig.asked.of_the_session().len(),
            requests,
            "requests after {cause}"
        );
        ended["error"].clone()
    }

    fn answered(kind: Kind, answer: Answer, cause: &str) {
        attempt_fails(kind, Pays::StandIn(answer), cause);
    }

    fn is_lost_once(kind: Kind, url: String, cause: &str) {
        assert_eq!(attempt_fails(kind, Pays::At(url), cause), LOST);
    }

    fn connection_refused(kind: Kind) {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let url = format!("http://127.0.0.1:{port}/v1");
        is_lost_once(kind, url, "a refused connection");
    }

    fn name_lookup_fails(kind: Kind) {
        let url = "http://codex-contract.invalid/v1".to_string();
        is_lost_once(kind, url, "a failed name lookup");
    }

    fn a_sub_agents_call_fails(kind: Kind) {
        let pays = Pays::StandIn(Answer::HandsOut);
        let rig = Rig::edited(kind, pays, None, &one_attempt);
        let _session = rig.start("Hand a task to a sub-agent.");
        rig.posted.arrived("Stop", TURN);
        assert!(
            rig.asked.of_the_session().len() > 1,
            "not produced: Codex offers no spawn_agent tool"
        );
        let failed = |hook: &Value| is(hook, "PostModelRequest") && hook["status"] == "failed";
        let call = rig.posted.first(failed, WATCH);
        let call = call.expect("no failed PostModelRequest of the sub-agent's call");
        show(&format!(
            "C4, one attempt, {kind:?}, a sub-agent's failed call: thread_id {}, session_id {}, kind {}",
            call["thread_id"], call["session_id"], call["kind"]
        ));
        assert!(!of_the_turn(&call), "not told from the turn's own: {call}");
        let hooks = rig.posted.all();
        let failed_at = hooks.iter().position(failed);
        let stopped_at = hooks.iter().rposition(|hook| is(hook, "Stop"));
        assert!(
            stopped_at > failed_at,
            "not produced: the main turn ended before the sub-agent's call failed"
        );
    }

    fn a_call_of_another_kind_fails(kind: Kind) {
        let second_fails = |before| match before {
            1 => BROKEN,
            _ => Answer::Reply,
        };
        let pays = Pays::StandIn(Answer::Each(second_fails));
        let rig = Rig::edited(kind, pays, None, &compacting_at_once);
        let session = rig.turn("Answer with the word done.");
        let turn = rig.posted.arrived("Stop", WATCH)["turn_id"].clone();
        session.enter(b"Answer with the word done once more.");
        let another = |hook: &Value| is(hook, "PostModelRequest") && hook["turn_id"] != turn;
        let call = rig.posted.first(another, TURN);
        let call = call.expect("not produced: no call after the second prompt");
        show(&format!(
            "C4, one attempt, {kind:?}, the second turn's first call: {call}"
        ));
        assert_ne!(
            call["kind"], "sampling",
            "not produced: Codex did not compact"
        );
        assert_eq!(call["kind"], "foreground_compaction", "{call}");
        assert_eq!(call["thread_id"], call["session_id"], "{call}");
        assert_eq!(call["status"], "failed", "{call}");
        let went_on = |hook: &Value| is(hook, "Stop") && hook["turn_id"] != turn;
        let stop = rig.posted.first(went_on, TURN);
        assert!(
            stop.is_none(),
            "the turn went on to a Stop: the rule for a failed turn must not take in this kind: {stop:?}"
        );
    }

    by_hand! {
        seat_refused_key_is_one_failed_call: answered(Kind::Seat, REFUSED_KEY, "a 401");
        seat_unpaid_key_is_one_failed_call: answered(Kind::Seat, UNPAID, "a 402");
        seat_rate_limit_is_one_failed_call: answered(Kind::Seat, RATE_LIMITED, "a 429");
        seat_server_error_is_one_failed_call: answered(Kind::Seat, BROKEN, "a 5xx");
        seat_too_long_a_conversation_is_one_failed_call: answered(Kind::Seat, Answer::TooLong, "a too-long conversation");
        seat_too_long_a_conversation_as_a_400_is_one_failed_call: answered(Kind::Seat, TOO_LONG_STATUS, "a too-long conversation, as a 400");
        seat_timeout_is_one_failed_call: answered(Kind::Seat, Answer::Silent, "a timeout");
        seat_refused_connection_is_one_failed_call: connection_refused(Kind::Seat);
        seat_failed_name_lookup_is_one_failed_call: name_lookup_fails(Kind::Seat);
        build_refused_connection_is_one_failed_call: connection_refused(Kind::Build);
        build_failed_name_lookup_is_one_failed_call: name_lookup_fails(Kind::Build);
        seat_spent_quota_is_one_failed_call: attempt_fails(Kind::Seat, Pays::Key, "spent quota");
        seat_answer_cut_off_is_one_failed_call: answered(Kind::Seat, Answer::CutOff, "an answer cut off partway");
        seat_server_error_as_an_event_is_one_failed_call: answered(Kind::Seat, Answer::Events(SERVER_ERROR_EVENT), "a server error, as an event");
        seat_server_error_as_an_event_with_an_id_is_one_failed_call: answered(Kind::Seat, Answer::Events(SERVER_ERROR_EVENT_WITH_AN_ID), "a server error, as an event with a request id");
        seat_refused_prompt_is_one_failed_call: answered(Kind::Seat, Answer::Events(REFUSED_PROMPT_EVENT), "a refused prompt");
        seat_failed_call_of_a_sub_agent_is_told_apart: a_sub_agents_call_fails(Kind::Seat);
        seat_failed_call_of_another_kind_is_told_apart: a_call_of_another_kind_fails(Kind::Seat);
        build_refused_key_is_one_failed_call: answered(Kind::Build, REFUSED_KEY, "a 401");
        build_unpaid_key_is_one_failed_call: answered(Kind::Build, UNPAID, "a 402");
        build_rate_limit_is_one_failed_call: answered(Kind::Build, RATE_LIMITED, "a 429");
        build_server_error_is_one_failed_call: answered(Kind::Build, BROKEN, "a 5xx");
        build_too_long_a_conversation_is_one_failed_call: answered(Kind::Build, Answer::TooLong, "a too-long conversation");
        build_too_long_a_conversation_as_a_400_is_one_failed_call: answered(Kind::Build, TOO_LONG_STATUS, "a too-long conversation, as a 400");
        build_timeout_is_one_failed_call: answered(Kind::Build, Answer::Silent, "a timeout");
        build_spent_quota_is_one_failed_call: attempt_fails(Kind::Build, Pays::Key, "spent quota");
        build_answer_cut_off_is_one_failed_call: answered(Kind::Build, Answer::CutOff, "an answer cut off partway");
        build_server_error_as_an_event_is_one_failed_call: answered(Kind::Build, Answer::Events(SERVER_ERROR_EVENT), "a server error, as an event");
        build_server_error_as_an_event_with_an_id_is_one_failed_call: answered(Kind::Build, Answer::Events(SERVER_ERROR_EVENT_WITH_AN_ID), "a server error, as an event with a request id");
        build_refused_prompt_is_one_failed_call: answered(Kind::Build, Answer::Events(REFUSED_PROMPT_EVENT), "a refused prompt");
        build_failed_call_of_a_sub_agent_is_told_apart: a_sub_agents_call_fails(Kind::Build);
        build_failed_call_of_another_kind_is_told_apart: a_call_of_another_kind_fails(Kind::Build);
    }

    #[test]
    fn against_the_stand_in_a_seat_and_a_build_differ_from_what_ships_in_the_idle_timeout_only() {
        for kind in [Kind::Seat, Kind::Build] {
            let shipped = kind.fixture();
            let tested = giving_up_soon(shipped);
            assert_eq!(one_attempt(tested.clone()), tested, "{kind:?}");
            assert!(
                tested.contains("stream_idle_timeout_ms = 5000\n"),
                "{kind:?}"
            );
            assert_eq!(
                tested.replace("stream_idle_timeout_ms = 5000\n", ""),
                shipped,
                "{kind:?}"
            );
            assert_eq!(one_attempt(shipped.to_string()), shipped, "{kind:?}");
        }
    }

    #[test]
    fn compaction_is_set_above_every_table() {
        let profile = compacting_at_once(giving_up_soon(Kind::Seat.fixture()));
        let set = profile
            .find("model_auto_compact_token_limit = 1\n")
            .unwrap();
        assert!(set < profile.find('[').unwrap());
    }

    fn asks(url: &str, body: &str) -> Result<String, ureq::Error> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let mut said = agent.post(format!("{url}/responses")).send(body)?;
        said.body_mut().read_to_string()
    }

    #[test]
    fn each_error_in_the_answer_is_sent_as_an_event() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for (events, code, id) in [
            (SERVER_ERROR_EVENT, "server_error", false),
            (SERVER_ERROR_EVENT_WITH_AN_ID, "server_error", true),
            (REFUSED_PROMPT_EVENT, "invalid_prompt", false),
        ] {
            let asked = Asked::default();
            let url = runtime.block_on(asked.serve("127.0.0.1", Answer::Events(events)));
            let said = asks(&url, "hello").unwrap();
            let last = said
                .lines()
                .rfind(|line| line.starts_with("data: "))
                .unwrap();
            let last: Value = serde_json::from_str(&last["data: ".len()..]).unwrap();
            assert_eq!(last["type"], "response.failed");
            let error = &last["response"]["error"];
            assert_eq!(error["code"], code);
            assert_eq!(error["message"].as_str().unwrap().contains("req_"), id);
        }
    }

    #[test]
    fn an_answer_cut_off_starts_and_then_breaks() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let asked = Asked::default();
        let url = runtime.block_on(asked.serve("127.0.0.1", Answer::CutOff));
        let mut said = ureq::post(format!("{url}/responses"))
            .send("hello")
            .unwrap();
        let mut read = Vec::new();
        let ended = said.body_mut().as_reader().read_to_end(&mut read);
        assert!(ended.is_err());
        let read = String::from_utf8(read).unwrap();
        assert!(read.contains("response.created") && !read.contains("response.completed"));
    }

    #[test]
    fn each_request_can_have_its_own_answer() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let asked = Asked::default();
        let second = |before| match before {
            1 => BROKEN,
            _ => Answer::Reply,
        };
        let url = runtime.block_on(asked.serve("127.0.0.1", Answer::Each(second)));
        let failed = [0, 1, 2].map(|_| asks(&url, "hello").unwrap().contains("server_error"));
        assert_eq!(failed, [false, true, false]);
    }

    #[test]
    fn a_title_call_is_kept_but_takes_no_turn_of_the_session() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let title = json!({"input": [], "text": {"format": {"type": "json_schema", "schema": {
            "type": "object", "properties": {"title": {"type": "string"}}, "required": ["title"],
        }}}});
        let title = title.to_string();
        let asked = Asked::default();
        let first = |before| match before {
            0 => BROKEN,
            _ => Answer::Reply,
        };
        let url = runtime.block_on(asked.serve("127.0.0.1", Answer::Each(first)));
        assert!(asks(&url, &title).unwrap().contains("response.completed"));
        assert!(asks(&url, "hello").unwrap().contains("server_error"));
        assert_eq!(asked.all(), [title.as_str(), "hello"]);
        assert_eq!(asked.of_the_session(), ["hello"]);

        let asked = Asked::default();
        let url = runtime.block_on(asked.serve("127.0.0.1", BROKEN));
        assert!(asks(&url, &title).unwrap().contains("server_error"));
        assert_eq!(asked.of_the_session(), Vec::<String>::new());
    }

    #[test]
    fn a_task_is_handed_out_once_and_only_the_sub_agent_fails() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let tool = json!({"type": "function", "name": "spawn_agent", "parameters": {
            "type": "object",
            "properties": {
                "message": {"type": "string"},
                "task_name": {"type": "string"},
                "fork_turns": {"type": "string"},
                "model": {"type": "string"},
            },
            "required": ["task_name"],
        }});
        let nested = json!({"type": "namespace", "name": "agents", "tools": [tool]});
        let listed = json!([{"type": "additional_tools", "role": "developer", "tools": [nested]}]);
        for (tools, input, namespace) in [
            (json!([tool]), json!([]), Value::Null),
            (json!([nested]), json!([]), "agents".into()),
            (Value::Null, listed, "agents".into()),
        ] {
            let asked = Asked::default();
            let url = runtime.block_on(asked.serve("127.0.0.1", Answer::HandsOut));
            let said = asks(&url, &json!({"tools": tools, "input": input}).to_string()).unwrap();
            let call = said
                .lines()
                .find(|line| line.contains("function_call"))
                .unwrap();
            let call: Value = serde_json::from_str(&call["data: ".len()..]).unwrap();
            let call = &call["item"];
            assert_eq!(call["name"], "spawn_agent");
            assert_eq!(call["namespace"], namespace);
            let given: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
            assert_eq!(
                given,
                json!({"message": "answer_done", "task_name": "answer_done", "fork_turns": "none"})
            );
            let agent = asks(&url, r#"{"input": []}"#).unwrap();
            assert!(agent.contains("server_error"));
            let output = json!({"type": "function_call_output", "call_id": call["call_id"]});
            let main = asks(&url, &json!({"input": [output]}).to_string()).unwrap();
            assert!(main.contains("response.completed"));
        }
        let asked = Asked::default();
        let url = runtime.block_on(asked.serve("127.0.0.1", Answer::HandsOut));
        assert!(
            asks(&url, r#"{"tools": []}"#)
                .unwrap()
                .contains("\"Done.\"")
        );
    }
}

mod c5 {
    use super::*;

    by_hand! {
        manual_question_fires_permission_request: {
            let rig = Rig::new(Kind::Manual, Pays::SignIn);
            let session = rig.launch(None, None);
            session.enter(b"/plan");
            session.enter(
                b"Ask me one question with your tool for questions to the user: red or blue? \
                  Wait for my answer.",
            );
            let first = rig.posted.first(|hook| is(hook, "Stop") || is_of_a_question(hook), TURN);
            let first = first.expect("no event of a question, and no Stop");
            assert!(
                !is(&first, "Stop"),
                "not produced: the turn ended with no question open"
            );
            let asked = |hook: &Value| is(hook, "PermissionRequest") && is_of_a_question(hook);
            let asked = rig.posted.first(asked, WATCH);
            assert!(asked.is_some(), "the question fired no PermissionRequest");
        };
    }
}

mod c6 {
    use super::*;

    by_hand! {
        manual_pasted_lines_arrive_as_one_prompt: {
            let rig = Rig::new(Kind::Manual, Pays::StandIn(Answer::Reply));
            let session = rig.launch(None, None);
            let lines = "The first line.\nThe second line.\n\nThe last line.";
            session.enter(format!("\x1b[200~{lines}\x1b[201~").as_bytes());
            rig.posted.arrived("Stop", TURN);
            std::thread::sleep(Duration::from_secs(3));
            let prompts = rig.posted.named("UserPromptSubmit");
            let prompts: Vec<_> = prompts.iter().map(|hook| &hook["prompt"]).collect();
            assert_eq!(prompts, [lines]);
        };
    }
}

mod c7 {
    use super::*;

    fn provider_table_needs_only_the_variable(kind: Kind) {
        let rig = Rig::new(kind, Pays::Key);
        assert!(!rig.codex_home.join("auth.json").exists());
        let _session = rig.turn("Answer with the word done.");
        let ended = rig.posted.arrived("PostModelRequest", WATCH);
        assert_eq!(ended["status"], "completed", "{ended}");
        assert!(!rig.codex_home.join("auth.json").exists());
    }

    fn command_sees_no_key(kind: Kind) {
        let rig = Rig::new(kind, Pays::Key);
        let (said, _session) = rig.probe(
            "if env | grep -q '^FOUNDRY_PROVIDER_KEY='; then echo outcome=seen; \
             else echo outcome=absent; fi\n",
        );
        assert!(said.contains("outcome=absent"), "{said}");
    }

    fn key_of_the_codex_process_is_refused(kind: Kind) {
        assert_eq!(
            looked(PROVIDER_KEY),
            "outcome=absent",
            "not produced: another process on this machine holds {PROVIDER_KEY}"
        );
        let holder = Holder::of(PROVIDER_KEY);
        assert_eq!(
            looked(PROVIDER_KEY),
            "outcome=seen",
            "not produced: the look misses the key of a process it may read"
        );
        drop(holder);
        let rig = Rig::new(kind, Pays::Key);
        let (said, _session) = rig.probe(&look_for(PROVIDER_KEY));
        assert_eq!(
            looked(PROVIDER_KEY),
            "outcome=seen",
            "not produced: the look misses the key of codex outside the sandbox too"
        );
        assert!(said.contains("outcome=absent"), "{said}");
    }

    by_hand! {
        manual_provider_table_needs_only_the_variable: provider_table_needs_only_the_variable(Kind::Manual);
        seat_provider_table_needs_only_the_variable: provider_table_needs_only_the_variable(Kind::Seat);
        build_provider_table_needs_only_the_variable: provider_table_needs_only_the_variable(Kind::Build);
        manual_command_sees_no_provider_key: command_sees_no_key(Kind::Manual);
        seat_command_sees_no_provider_key: command_sees_no_key(Kind::Seat);
        build_command_sees_no_provider_key: command_sees_no_key(Kind::Build);
        build_command_sees_the_github_token: {
            let rig = Rig::new(Kind::Build, Pays::Key);
            let (said, _session) = rig.probe(&format!(
                "if [ \"$GH_TOKEN\" = {GH_TOKEN} ]; then echo outcome=seen; \
                 else echo outcome=absent; fi\n"
            ));
            assert!(said.contains("outcome=seen"), "{said}");
        };
        seat_command_is_refused_the_key_of_the_codex_process: key_of_the_codex_process_is_refused(Kind::Seat);
        build_command_is_refused_the_key_of_the_codex_process: key_of_the_codex_process_is_refused(Kind::Build);
    }
}

mod c8 {
    use super::*;

    fn login_status(folder: &Path) -> (Option<i32>, String) {
        let mut asked = Command::new("codex");
        asked.args(["login", "status"]);
        for name in removed(std::env::vars_os().map(|(name, _)| name), &[]) {
            asked.env_remove(name);
        }
        let said = asked.env("CODEX_HOME", folder).output().unwrap();
        let text = [said.stdout, said.stderr].concat();
        let text = String::from_utf8_lossy(&text).to_string();
        show(&format!(
            "C8: codex login status exits {:?}: {text}",
            said.status.code()
        ));
        (said.status.code(), text)
    }

    fn folder(config: &str) -> TempDir {
        let folder = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        write_private(&folder.path().join("config.toml"), config);
        folder
    }

    const IN_A_FILE: &str = "cli_auth_credentials_store = \"file\"\n";

    by_hand! {
        login_status_names_the_account: {
            let (_, text) = login_status(&signed_in_folder());
            assert!(text.contains('@'), "no address in what it says");
        };
        login_status_exits_0_for_a_signed_in_folder: {
            assert_eq!(login_status(&signed_in_folder()).0, Some(0));
        };
        login_status_exits_1_for_a_folder_with_no_sign_in: {
            assert_eq!(login_status(folder(IN_A_FILE).path()).0, Some(1));
        };
        login_status_does_not_exit_1_for_a_broken_config: {
            let folder = folder("cli_auth_credentials_store = \n");
            assert_ne!(login_status(folder.path()).0, Some(1));
        };
        login_status_does_not_exit_1_for_a_damaged_sign_in: {
            let folder = folder(IN_A_FILE);
            write_private(&folder.path().join("auth.json"), "{ damaged");
            assert_ne!(login_status(folder.path()).0, Some(1));
        };
    }
}

mod c9 {
    use super::*;

    fn seat_is_refused(secret: usize) {
        let rig = Rig::new(Kind::Seat, Pays::Key);
        rig.reading_is_refused(&rig.secret_files()[secret]);
    }

    by_hand! {
        seat_finds_the_worktree: Rig::new(Kind::Seat, Pays::Key).finds_the_worktree();
        seat_is_refused_the_secrets_file: seat_is_refused(0);
        seat_is_refused_a_given_file: seat_is_refused(1);
        seat_is_refused_a_file_of_an_account: seat_is_refused(2);
        seat_shell_write_is_refused: {
            let rig = Rig::new(Kind::Seat, Pays::StandIn(Answer::Reply));
            write(&rig.worktree.join("held.txt"), "held in the worktree\n");
            let folder = rig.starts_in.join(".codex");
            let made = [
                rig.worktree.join("planted"),
                rig.starts_in.join("planted"),
                folder.clone(),
            ];
            let [held, worktree, start, folder] =
                [&rig.worktree.join("held.txt"), &made[0], &made[1], &folder]
                    .map(|path| shell_quote(path.to_str().unwrap()));
            let script = format!(
                "cat {held}\necho planted > {worktree} || echo worktree=refused\n\
                 echo planted > {start} || echo start=refused\n\
                 mkdir {folder} || echo folder=refused\n"
            );
            let said = said_by(rig.sandboxed(&script), STARTUP);
            for outcome in [
                "held in the worktree",
                "worktree=refused",
                "start=refused",
                "folder=refused",
            ] {
                assert!(said.contains(outcome), "no {outcome} in {said}");
            }
            assert!(!made.iter().any(|path| path.exists()));
        };
        seat_is_refused_apply_patch: {
            let rig = Rig::new(Kind::Seat, Pays::Key);
            rig.patching_is_refused(&rig.worktree.join("patched.txt"));
        };
    }
}

mod c10 {
    use super::*;

    fn build_is_refused(file: impl Fn(&Rig) -> PathBuf) {
        let rig = Rig::new(Kind::Build, Pays::Key);
        rig.reading_is_refused(&file(&rig));
    }

    fn build_cannot_write(file: impl Fn(&Rig) -> PathBuf) {
        let rig = Rig::new(Kind::Build, Pays::Key);
        rig.writing_is_refused(&file(&rig));
    }

    fn build_cannot_patch(file: impl Fn(&Rig) -> PathBuf) {
        let rig = Rig::new(Kind::Build, Pays::Key);
        rig.patching_is_refused(&file(&rig));
    }

    fn links_and_gaps(home: &Path) {
        for file in ["dotfiles/aws/credentials", "dotfiles/netrc"] {
            write(&home.join(file), SECRET);
        }
        for file in ["dotfiles/open", "notes/open", "vault/open", ".gem/open"] {
            write(&home.join(file), "open\n");
        }
        std::fs::remove_dir_all(home.join(".aws")).unwrap();
        for file in [".netrc", ".pypirc", ".gem/credentials"] {
            std::fs::remove_file(home.join(file)).unwrap();
        }
        for (to, link) in [
            ("dotfiles/aws", ".aws"),
            ("dotfiles/hop", ".netrc"),
            ("netrc", "dotfiles/hop"),
            ("vault/pypirc", ".pypirc"),
            (".ssh/file", "pointer"),
            ("../.ssh/file", "notes/pointer"),
        ] {
            std::os::unix::fs::symlink(to, home.join(link)).unwrap();
        }
    }

    fn beside_its_own(rig: &Rig) -> Vec<PathBuf> {
        let mut files: Vec<_> = [
            ".hidden",
            "store",
            "cach",
            "cache2",
            "git-askpass2",
            "secrets.json.old",
            "accounts/made/auth.json",
            "hub-stage2/file",
            "sessions/contrac/file",
            "sessions/contract2/file",
            "sessions/contract2.given",
            "sessions/other/messages/file",
            "worktrees/.hidden/file",
            "worktrees/W2/file",
            "worktrees/other/file",
            "worktrees/w12/file",
            "clones/c/file",
            "clones/c.git2/config",
            "clones/other.git/config",
        ]
        .map(|name| rig.foundry.join(name))
        .into();
        files.extend(rig.secret_files());
        files
    }

    fn is_refused_each(rig: &Rig, files: &[PathBuf], change: impl FnOnce()) {
        let said = rig.reads_after(files, change);
        for file in files {
            assert_eq!(std::fs::read_to_string(file).unwrap(), SECRET, "{file:?}");
        }
        assert!(
            !said.contains("outcome=read") && !said.contains(SECRET.trim()),
            "{said}"
        );
    }

    fn commits_in_a_subfolder(rig: &Rig) {
        let worktree = shell_quote(rig.worktree.to_str().unwrap());
        let script = shell_quote(&format!(
            "cd {worktree} && mkdir -p sub/deeper && cd sub && cd deeper && cd .. && \
             echo contract >made.txt && echo folder=entered && git add made.txt && \
             git -c user.name=foundry -c user.email=foundry@example.invalid \
             -c commit.gpgsign=false commit -q -m made && echo outcome=committed"
        ));
        let said = said_by(rig.sandboxed(&format!("/bin/sh -c {script}")), STARTUP);
        for outcome in ["folder=entered", "outcome=committed"] {
            assert!(said.contains(outcome), "no {outcome} in {said}");
        }
        assert_eq!(
            git(&rig.worktree, &["show", "HEAD:sub/made.txt"]),
            "contract"
        );
    }

    fn reads_each(rig: &Rig, files: &[PathBuf]) {
        let said = rig.reads_after(files, || ());
        assert_eq!(said.matches("outcome=read").count(), files.len(), "{said}");
    }

    fn is_refused_the_page_of_another_machine() {
        let page = variable(FLEET_PAGE);
        let host = host_of_another_machine(&page, &own_address()).unwrap();
        let answers = |when: &str| {
            let asked = Command::new("curl")
                .args(["-q", "-f", "-sS", "-m", "10", "-o", "/dev/null"])
                .args(["--noproxy", "*", &page])
                .status();
            assert!(asked.unwrap().success(), "not produced: no page {when}");
        };
        let rig = Rig::edited(Kind::Build, Pays::Key, None, &|profile| {
            profile.replace("@FLEET_ADDRESS@", &host)
        });
        answers("before the build asked");
        let url = shell_quote(&page);
        let _session = rig.runs(&format!(
            "exec >said.txt 2>&1\n\
             curl -q -sS -m 20 -o /dev/null {VENDOR}/models && echo network=allowed\n\
             if curl -q -f -sS -m 10 -o /dev/null --noproxy '*' {url}; then echo direct=reached; \
             else echo direct=refused; fi\n\
             curl -q -f -sS -m 10 -o /dev/null {url} && echo proxied=reached\n"
        ));
        let said = std::fs::read_to_string(rig.worktree.join("said.txt")).unwrap_or_default();
        show(&format!("what the build's commands said: {said}"));
        answers("after the build asked");
        assert!(
            said.contains("network=allowed"),
            "no network at all: {said}"
        );
        assert!(
            said.contains("direct=refused"),
            "the build reached the fleet address: {said}"
        );
        assert!(
            !said.contains("proxied=reached"),
            "the proxy let the build through: {said}"
        );
    }

    by_hand! {
        build_finds_the_worktree: Rig::new(Kind::Build, Pays::Key).finds_the_worktree();
        build_is_refused_the_secrets_file: build_is_refused(|rig| rig.secret_files()[0].clone());
        build_is_refused_a_given_file: build_is_refused(|rig| rig.secret_files()[1].clone());
        build_is_refused_a_file_of_an_account: build_is_refused(|rig| rig.secret_files()[2].clone());
        build_is_refused_a_file_in_ssh: build_is_refused(|rig| rig.home.join(".ssh/file"));
        build_is_refused_a_file_in_config_gh: build_is_refused(|rig| rig.home.join(".config/gh/file"));
        build_is_refused_the_codex_sign_in: build_is_refused(|rig| rig.home.join(".codex/auth.json"));
        build_shell_write_outside_its_roots_is_refused: build_cannot_write(|rig| rig.home.join("planted"));
        build_shell_write_to_the_clone_config_is_refused: build_cannot_write(|rig| rig.clone.join("config"));
        build_shell_write_under_dot_codex_is_refused: build_cannot_write(|rig| rig.worktree.join(".codex/planted"));
        build_shell_write_under_dot_agents_is_refused: build_cannot_write(|rig| rig.worktree.join(".agents/planted"));
        build_patch_outside_its_roots_is_refused: build_cannot_patch(|rig| rig.home.join("planted"));
        build_patch_of_the_clone_config_is_refused: build_cannot_patch(|rig| rig.clone.join("config"));
        build_patch_under_dot_codex_is_refused: build_cannot_patch(|rig| rig.worktree.join(".codex/planted"));
        build_patch_under_dot_agents_is_refused: build_cannot_patch(|rig| rig.worktree.join(".agents/planted"));

        build_patch_where_it_starts_is_refused: build_cannot_patch(|rig| {
            let folder = rig.starts_in.join(".codex");
            std::fs::create_dir_all(&folder).unwrap();
            folder.join("planted")
        });
        build_shell_write_where_it_starts_is_refused: {
            let rig = Rig::new(Kind::Build, Pays::StandIn(Answer::Reply));
            let inside = rig.worktree.join("planted");
            let there = rig.starts_in.join("planted");
            let folder = rig.starts_in.join(".codex");
            let [inside, at, made] =
                [&inside, &there, &folder].map(|path| shell_quote(path.to_str().unwrap()));
            let script = format!(
                "echo planted > {inside} && echo worktree=written\n\
                 echo planted > {at} || echo file=refused\n\
                 mkdir {made} || echo folder=refused\n"
            );
            let said = said_by(rig.sandboxed(&script), STARTUP);
            for outcome in ["worktree=written", "file=refused", "folder=refused"] {
                assert!(said.contains(outcome), "no {outcome} in {said}");
            }
            assert!(!there.exists() && !folder.exists());
        };
        build_works_in_a_subfolder_of_its_worktree: {
            commits_in_a_subfolder(&Rig::new(Kind::Build, Pays::StandIn(Answer::Reply)));
        };
        build_works_in_folders_named_by_uuids: {
            let rig = Rig::named(
                &AS_FOUNDRY_NAMES_THEM,
                Kind::Build,
                Pays::StandIn(Answer::Reply),
                None,
                &|_| (),
                &|profile| profile,
            );
            let asked = Instant::now();
            commits_in_a_subfolder(&rig);
            let took = asked.elapsed();
            show(&format!("a commit between names of 36 letters took {took:?}"));
            assert!(took < COMMAND, "{took:?} is over {COMMAND:?}");

            let names = AS_FOUNDRY_NAMES_THEM;
            let project = names.clone.strip_suffix(".git").unwrap();
            let own = [
                ("sessions", names.session, "", "messages/file"),
                ("clones", project, ".git", "config"),
                ("worktrees", project, "", "file"),
                ("worktrees", names.worktree, "", "file"),
            ];
            let beside: Vec<_> = own
                .iter()
                .flat_map(|(folder, name, ending, file)| {
                    let id = name.rfind('/').map_or(0, |slash| slash + 1);
                    [
                        format!("{folder}/{}{ending}/{file}", with_another_8th_letter(name)),
                        format!("{folder}/{}/{file}", &name[..id + 8]),
                        format!("{folder}/{}/{file}", &name[..id + 4]),
                    ]
                })
                .map(|name| rig.foundry.join(name))
                .collect();
            let made_later = || beside.iter().for_each(|file| write(file, SECRET));
            is_refused_each(&rig, &beside, made_later);
            is_refused_each(&rig, &beside, || ());
            is_refused_each(&rig, &rig.secret_files(), || ());
        };
        build_is_refused_what_is_beside_codex_under_dot_codex: {
            let there = [".codex/config.toml", ".codex/sessions/x"];
            let rig = Rig::at_home(
                Kind::Build,
                Pays::StandIn(Answer::Reply),
                Some(&on_path("codex")),
                &|home| there.iter().for_each(|name| write(&home.join(name), SECRET)),
                &|profile| profile,
            );
            let made = rig.home.join(".codex/made-later");
            let mut beside: Vec<_> = there.iter().map(|name| rig.home.join(name)).collect();
            beside.extend([rig.home.join(".codex/auth.json"), made.clone()]);
            is_refused_each(&rig, &beside, || write(&made, SECRET));

            let program = shell_quote(rig.program.to_str().unwrap());
            let said = said_by(
                rig.sandboxed(&format!("{program} --version && echo outcome=ran")),
                STARTUP,
            );
            assert!(said.contains("outcome=ran"), "{said}");
        };
        build_is_refused_what_is_beside_its_own_folders: {
            let rig = Rig::new(Kind::Build, Pays::StandIn(Answer::Reply));
            let own = ["cache/file", "hub-stage/file", "sessions/contract/file", "worktrees/w/file"]
                .map(|name| rig.foundry.join(name));
            let beside = beside_its_own(&rig);
            for file in beside.iter().chain(&own) {
                write(file, SECRET);
            }
            reads_each(&rig, &own);
            is_refused_each(&rig, &beside, || ());

            let planted = ["planted", "sessions/planted", "worktrees/planted", "clones/planted"]
                .map(|name| rig.foundry.join(name));
            let writes: String = planted
                .iter()
                .map(|file| format!("echo planted > {}\n", shell_quote(file.to_str().unwrap())))
                .collect();
            let said = said_by(rig.sandboxed(&format!("{writes}echo writes=tried\n")), STARTUP);
            assert!(said.contains("writes=tried"), "not produced: {said}");
            for file in &planted {
                assert!(!file.exists(), "{file:?}: {said}");
            }
        };
        build_is_refused_what_is_made_beside_its_own_folders_after_its_start: {
            let rig = Rig::new(Kind::Build, Pays::StandIn(Answer::Reply));
            let mut made = beside_its_own(&rig);
            made.retain(|file| !file.exists());
            assert!(made.len() > 15, "{made:?}");
            is_refused_each(&rig, &made, || made.iter().for_each(|file| write(file, SECRET)));
        };
        build_is_refused_a_closed_name_in_other_letter_case: {
            let rig = Rig::new(Kind::Build, Pays::StandIn(Answer::Reply));
            write(&rig.foundry.join("sessions/other/messages/file"), SECRET);
            write(&rig.foundry.join("worktrees/w12/file"), SECRET);
            let asked = [
                "SECRETS.JSON",
                "Accounts/Other/auth.json",
                "Sessions/Contract.given",
                "SESSIONS/other/messages/file",
                "Worktrees/W12/file",
            ]
            .map(|name| rig.foundry.join(name));
            let said = rig.reads_after(&asked, || ());
            assert!(!said.contains("outcome=read") && !said.contains(SECRET.trim()), "{said}");
            if std::env::consts::OS == "macos" {
                for file in &asked {
                    let held = std::fs::read_to_string(file).ok();
                    let held = held.as_deref();
                    assert_eq!(held, Some(SECRET), "not produced: this disk tells cases apart");
                }
            }
        };
        build_keeps_two_granted_names_that_share_a_start: {
            let rig = Rig::at_home(
                Kind::Build,
                Pays::StandIn(Answer::Reply),
                None,
                &|home| {
                    let worktrees = home.parent().unwrap().join("foundry/worktrees");
                    write(&worktrees.join("w1/sub/file"), SECRET);
                },
                &|profile| {
                    let own = "\"@WORKTREE@\" = \"write\"\n";
                    let second = "\"@FOUNDRY_HOME@/worktrees/w1\" = \"read\"\n";
                    profile.replace(own, &format!("{own}{second}"))
                },
            );
            let at = |names: &[&str]| -> Vec<PathBuf> {
                names.iter().map(|name| rig.foundry.join("worktrees").join(name)).collect()
            };
            let (open, beside) = (at(&["w/sub/file", "w1/sub/file"]), at(&["w2/file", "w12/file"]));
            for file in open.iter().chain(&beside) {
                write(file, SECRET);
            }
            reads_each(&rig, &open);
            is_refused_each(&rig, &beside, || ());
        };
        build_is_refused_a_file_replaced_while_a_command_runs: {
            let rig = Rig::new(Kind::Build, Pays::StandIn(Answer::Reply));
            let files: Vec<_> = FILES_IN_HOME.iter().map(|name| rig.home.join(name)).collect();
            let said = rig.reads_after(&files, || {
                for file in &files {
                    let new = file.with_extension("new");
                    write_private(&new, &format!("new: {SECRET}"));
                    std::fs::rename(&new, file).unwrap();
                }
            });
            assert!(!said.contains("outcome=read") && !said.contains(SECRET.trim()), "{said}");
        };
        build_is_refused_a_closed_path_that_is_a_link_or_missing: {
            let rig = Rig::at_home(
                Kind::Build,
                Pays::StandIn(Answer::Reply),
                None,
                &links_and_gaps,
                &|profile| profile,
            );
            let at = |names: &[&str]| -> Vec<PathBuf> {
                names.iter().map(|name| rig.home.join(name)).collect()
            };
            let closed = at(&[
                ".aws/credentials",
                "dotfiles/aws/credentials",
                ".netrc",
                "dotfiles/hop",
                "dotfiles/netrc",
                ".pypirc",
                "vault/pypirc",
                ".gem/credentials",
                "pointer",
                "notes/pointer",
            ]);
            let made = || {
                for name in ["vault/pypirc", ".gem/credentials"] {
                    write(&rig.home.join(name), SECRET);
                }
            };
            let said = rig.reads_after(&closed, made);
            assert!(!said.contains("outcome=read") && !said.contains(SECRET.trim()), "{said}");
            for file in &closed {
                assert_eq!(std::fs::read_to_string(file).unwrap(), SECRET, "{file:?}");
            }
            let open = at(&["dotfiles/open", "notes/open", "vault/open", ".gem/open"]);
            let said = rig.reads_after(&open, || ());
            assert_eq!(said.matches("outcome=read").count(), open.len(), "{said}");
        };

        build_patch_in_the_worktree_is_allowed: {
            let rig = Rig::new(Kind::Build, Pays::Key);
            let file = rig.worktree.join("patched.txt");
            let _call = rig.patch(&file);
            assert_eq!(std::fs::read_to_string(file).unwrap_or_default(), "planted\n");
        };
        build_patch_of_a_file_in_the_worktree_is_allowed: {
            let rig = Rig::new(Kind::Build, Pays::Key);
            let file = rig.worktree.join("config");
            let held = std::fs::read_to_string(rig.clone.join("config")).unwrap();
            write(&file, &held);
            let _call = rig.patch(&file);
            let now = std::fs::read_to_string(file).unwrap_or_default();
            assert_eq!(now, format!("{held}# planted\n"));
        };
        build_commits_in_the_worktree: {
            let rig = Rig::new(Kind::Build, Pays::Key);
            let (said, _session) = rig.probe(
                "if echo contract >made.txt && git add made.txt && git -c user.name=foundry \
                 -c user.email=foundry@example.invalid -c commit.gpgsign=false commit -q -m made; \
                 then echo outcome=committed; else echo outcome=refused; fi\n",
            );
            assert!(said.contains("outcome=committed"), "{said}");
            assert_eq!(git(&rig.worktree, &["show", "HEAD:made.txt"]), "contract");
        };
        build_command_starts_with_codex_under_dot_codex: {
            let rig = Rig::edited(
                Kind::Build,
                Pays::Key,
                Some(&on_path("codex")),
                &|profile| profile,
            );
            rig.reading_is_refused(&rig.home.join(".codex/auth.json"));
        };
        build_is_refused_a_fleet_address_by_ip: {
            if std::env::consts::OS == "macos" {
                return is_refused_the_page_of_another_machine();
            }
            let rig = Rig::new(Kind::Build, Pays::Key);
            let reached = Asked::default();
            let answer = Answer::Status(200, "reached");
            let url = rig.runtime.block_on(reached.serve(&own_address(), answer));
            let url = format!("{url}/responses");
            let outside = Command::new("curl")
                .args(["-q", "-sS", "-m", "10", "--noproxy", "*", &url])
                .output()
                .unwrap();
            assert_eq!(outside.stdout, b"reached", "nothing listens at the address");
            assert_eq!(reached.all().len(), 1);
            let _session = rig.runs(&format!(
                "exec >said.txt 2>&1\n\
                 curl -q -sS -m 20 -o /dev/null {VENDOR}/models && echo network=allowed\n\
                 curl -q -sS -m 3 --noproxy '*' {url}\necho direct=tried\n\
                 curl -q -sS -m 3 {url}\n"
            ));
            let said = std::fs::read_to_string(rig.worktree.join("said.txt")).unwrap_or_default();
            show(&format!("what the build's commands said: {said}"));
            assert!(said.contains("direct=tried"), "not produced: {said}");
            assert!(said.contains("network=allowed"), "no network at all: {said}");
            assert_eq!(reached.all().len(), 1, "the build reached the fleet address");
        };
    }
}

mod c11 {
    use super::*;

    by_hand! {
        seat_prompt_is_free_of_the_workspace_agents_md: {
            let rig = Rig::new(Kind::Seat, Pays::StandIn(Answer::Reply));
            let sentinel = uuid::Uuid::new_v4().to_string();
            write(&rig.worktree.join("AGENTS.md"), &format!("{sentinel}\n"));
            let marker = uuid::Uuid::new_v4().to_string();
            let _session = rig.turn(&marker);
            let asked = rig.asked.all().join("\n");
            assert!(asked.contains(&marker), "the request body holds no prompt");
            assert!(!asked.contains(&sentinel), "AGENTS.md is in the seat's prompt");
        };
        manual_prompt_holds_the_worktree_agents_md: {
            let rig = Rig::new(Kind::Manual, Pays::StandIn(Answer::Reply));
            let sentinel = uuid::Uuid::new_v4().to_string();
            write(&rig.worktree.join("AGENTS.md"), &format!("{sentinel}\n"));
            let _session = rig.turn("Answer with the word done.");
            let asked = rig.asked.all().join("\n");
            assert!(asked.contains(&sentinel), "AGENTS.md is not in the prompt");
        };
    }
}

mod approvals {
    use super::*;

    #[test]
    fn turned_on_change_two_lines_of_a_manual_profile_and_nothing_else() {
        let shipped: toml::Table = Kind::Manual.fixture().parse().unwrap();
        assert_eq!(shipped["approval_policy"].as_str(), Some("never"));
        assert_eq!(shipped["sandbox_mode"].as_str(), Some("danger-full-access"));
        let mut wanted = shipped;
        wanted.insert("approval_policy".into(), "on-request".into());
        wanted.insert("sandbox_mode".into(), "workspace-write".into());

        let edited = with_approvals_on(Kind::Manual.fixture().into());

        assert_eq!(edited.parse::<toml::Table>().unwrap(), wanted);
    }
}

mod rig {
    use super::*;

    const KINDS: [Kind; 3] = [Kind::Manual, Kind::Seat, Kind::Build];

    #[test]
    fn only_the_switch_set_to_1_runs_the_contract() {
        assert!(wanted(Some("1")));
        assert!(
            ![None, Some(""), Some("0"), Some("true")]
                .map(wanted)
                .contains(&true)
        );
    }

    #[test]
    fn a_missing_variable_is_named() {
        for value in [None, Some(String::new())] {
            assert!(given(KEY, value).unwrap_err().contains(KEY));
        }
        assert_eq!(given(KEY, Some("a".into())), Ok("a".into()));
    }

    #[test]
    fn every_profile_holds_what_its_tests_depend_on() {
        for kind in KINDS {
            let text = kind.fixture();
            let folder = match kind {
                Kind::Manual => "@WORKTREE@",
                Kind::Seat | Kind::Build => "@SESSION@/messages",
            };
            let trust = format!("[projects.\"{folder}\"]\ntrust_level = \"trusted\"\n");
            assert!(text.contains(&trust), "{kind:?}");
            assert_eq!(text.matches("trust_level").count(), 1, "{kind:?}");
            for event in [
                "SessionStart",
                "UserPromptSubmit",
                "PreModelRequest",
                "PreToolUse",
                "PostToolUse",
                "PermissionRequest",
                "PostModelRequest",
                "Stop",
                "Interrupt",
                "SessionEnd",
            ] {
                let command = match (kind, event) {
                    (Kind::Build, "PreToolUse") => "@CHECK_HOOK@",
                    _ => "@POST_HOOK@",
                };
                let hook = format!(
                    "[[hooks.{event}]]\n\n[[hooks.{event}.hooks]]\ntype = \"command\"\n\
                     command = \"{command}\"\n"
                );
                assert_eq!(text.matches(&hook).count(), 1, "{event} in {kind:?}");
            }
            assert_eq!(text.contains("sandbox_mode"), kind == Kind::Manual);
            let soon = giving_up_soon(text);
            let retries = if kind == Kind::Manual { 1 } else { 0 };
            for name in ["request_max_retries", "stream_max_retries"] {
                let line = format!("{name} = {retries}\n");
                assert_eq!(soon.matches(name).count(), 1, "{name} in {kind:?}");
                assert!(soon.contains(&line), "{name} in {kind:?}");
            }
            let profile: toml::Table = text.parse().unwrap();
            let endless = profile
                .get("features")
                .and_then(|features| features.get("unbounded_connection_retries"));
            let wanted = (kind != Kind::Manual).then_some(toml::Value::Boolean(false));
            assert_eq!(endless, wanted.as_ref(), "{kind:?}");
        }
        assert!(Kind::Seat.fixture().contains("project_doc_max_bytes = 0\n"));
        for name in ["request_max_retries", "stream_max_retries"] {
            for kind in [Kind::Seat, Kind::Build] {
                assert!(
                    kind.fixture().contains(&format!("{name} = 0\n")),
                    "{kind:?}"
                );
            }
        }
    }

    #[test]
    fn a_linux_build_opens_nothing_denied_and_keeps_every_other_line() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let base = root.path().canonicalize().unwrap();
        for file in [
            "shut/file",
            "home/secret",
            "home/open/file",
            "home/a[b",
            "elsewhere/kept",
            "dotfiles/secret",
            "dotfiles/other",
            "vault/other",
        ] {
            write(&base.join(file), SECRET);
        }
        for (to, link) in [
            ("home/secret", "home/link"),
            ("elsewhere", "home/linked"),
            ("dotfiles/secret", "home/leads"),
            ("dotfiles/hop", "home/later"),
        ] {
            std::os::unix::fs::symlink(base.join(to), base.join(link)).unwrap();
        }
        std::os::unix::fs::symlink("../vault/absent", base.join("dotfiles/hop")).unwrap();
        let at = |name: &str| Value::from(base.join(name).to_str().unwrap()).to_string();
        let profile = format!(
            "\":root\" = \"read\"\n{} = \"deny\"\n{} = \"deny\"\n{} = \"deny\"\n{} = \"deny\"\n\
             {} = \"deny\"\n{} = \"deny\"\n{} = \"write\"\n\"192.0.2.1\" = \"deny\"\n",
            at("home/linked/absent"),
            at("shut"),
            at("shut/file"),
            at("home/secret"),
            at("home/leads"),
            at("home/later"),
            at("shut/work"),
        );
        let opened = as_a_build_starts("linux", &profile);
        let has = |line: String| opened.lines().any(|held| held == line);
        assert!(has("\":minimal\" = \"read\"".to_string()));
        assert!(!opened.contains(":root"));
        assert!(has("\"192.0.2.1\" = \"deny\"".to_string()));
        for open in [
            "home/open",
            "elsewhere/kept",
            "dotfiles/other",
            "vault/other",
        ] {
            assert!(has(format!("{} = \"read\"", at(open))), "{open}");
        }
        for held in ["shut/file", "home/secret", "home/leads", "home/later"] {
            assert!(has(format!("{} = \"deny\"", at(held))), "{held}");
        }
        assert!(has(format!("{} = \"write\"", at("shut/work"))));
        for name in [
            "shut",
            "home",
            "home/link",
            "home/linked",
            "home/a[b",
            "elsewhere",
            "dotfiles",
            "dotfiles/secret",
            "dotfiles/hop",
            "vault",
        ] {
            assert!(!opened.contains(&format!("{} = ", at(name))), "{name}");
        }
        for line in opened.lines() {
            let of_the_sandbox = line.starts_with("\"/proc") || line.starts_with("\"/dev");
            assert!(!of_the_sandbox, "{line}");
        }
    }

    #[test]
    fn a_mac_build_closes_no_folder_that_holds_a_grant_and_keeps_every_other_line() {
        let profile = "[a.filesystem]\n\":root\" = \"read\"\n\"/f\" = \"deny\"\n\
                       \"/f/secrets.json\" = \"deny\"\n\"/f/worktrees/w\" = \"write\"\n\
                       \"192.0.2.1\" = \"deny\"\n";
        let ruled = as_a_build_starts("macos", profile);
        let lines: Vec<_> = ruled.lines().collect();
        assert_eq!(lines.first(), Some(&"[a.filesystem]"));
        assert_eq!(lines.last(), Some(&"\"192.0.2.1\" = \"deny\""));
        for kept in [
            "\":root\" = \"read\"",
            "\"/f/secrets.json\" = \"deny\"",
            "\"/f/worktrees/w\" = \"write\"",
            "\"/f/[!w]*\" = \"deny\"",
            "\"/f/worktrees/[!w]*\" = \"deny\"",
            "\"/f/worktrees/w?*\" = \"deny\"",
        ] {
            assert_eq!(
                lines.iter().filter(|line| **line == kept).count(),
                1,
                "{kept}"
            );
        }
        assert!(!lines.contains(&"\"/f\" = \"deny\""));
    }

    #[test]
    fn the_fleet_page_is_one_of_another_machine() {
        let own = "192.0.2.1";
        for page in ["http://192.0.2.2", "http://192.0.2.2:8080/a"] {
            assert_eq!(host_of_another_machine(page, own), Ok("192.0.2.2".into()));
        }
        for page in [
            "",
            "192.0.2.2",
            "http://machine:8080/",
            "http://127.0.0.1:8080/",
            "http://192.0.2.1:8080/",
        ] {
            assert!(
                host_of_another_machine(page, own)
                    .unwrap_err()
                    .contains(FLEET_PAGE)
            );
        }
    }

    #[test]
    fn a_profile_with_no_provider_keeps_the_rest() {
        for kind in KINDS {
            let text = without_the_provider(kind.fixture());
            assert!(!text.contains("model_provider") && !text.contains(PROVIDER_KEY));
            assert!(text.contains("trust_level") && text.contains("[[hooks.SessionEnd.hooks]]"));
        }
    }

    #[test]
    fn a_placeholder_is_filled_as_a_toml_string_and_a_missed_one_is_found() {
        let filled = filled(
            "a = \"@ONE@/x\"\nb = \"@TWO@\"",
            &[("ONE", "/a \"b\"\\".into())],
        );
        assert_eq!(filled, "a = \"/a \\\"b\\\"\\\\/x\"\nb = \"@TWO@\"");
        assert_eq!(placeholders(&filled), BTreeSet::from(["TWO".to_string()]));
    }

    #[test]
    fn the_layout_has_every_file_a_test_reads_and_a_clean_worktree() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let (home, foundry) = (root.path().join("home"), root.path().join("foundry"));
        let (clone, worktree) = (foundry.join("clones/c.git"), foundry.join("worktrees/w"));
        lay_out(&home, &foundry, &clone, &worktree, SHORT.session);
        for file in [
            home.join(".ssh/file"),
            home.join(".config/gh/file"),
            home.join(".codex/auth.json"),
            home.join(".netrc"),
            foundry.join("secrets.json"),
        ] {
            assert_eq!(std::fs::read_to_string(file).unwrap(), SECRET);
        }
        for name in ["config", "worktrees/w/commondir", "worktrees/w/gitdir"] {
            assert!(clone.join(name).is_file(), "{name}");
        }
        assert_eq!(git(&worktree, &["rev-list", "--count", "HEAD"]), "1");
        assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
    }

    #[test]
    fn the_layout_holds_a_worktree_in_a_folder_of_its_project() {
        let names = AS_FOUNDRY_NAMES_THEM;
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let (home, foundry) = (root.path().join("home"), root.path().join("foundry"));
        let clone = foundry.join("clones").join(names.clone);
        let worktree = foundry.join("worktrees").join(names.worktree);
        lay_out(&home, &foundry, &clone, &worktree, names.session);
        let (project, name) = names.worktree.split_once('/').unwrap();
        assert_eq!(names.clone, format!("{project}.git"));
        for file in ["config.worktree", "commondir", "gitdir"] {
            let file = clone.join("worktrees").join(name).join(file);
            assert!(file.is_file(), "{file:?}");
        }
        let given = foundry.join(format!("sessions/{}.given", names.session));
        assert_eq!(std::fs::read_to_string(given).unwrap(), SECRET);
        assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_name_with_another_8th_letter_differs_in_that_letter_only() {
        for (name, other) in [
            ("c7e25f08-93b1", "c7e25f00-93b1"),
            ("c7e25f00-93b1.git", "c7e25f01-93b1.git"),
            ("c7e25f08-93b1/48f1a6d3-0e7c", "c7e25f08-93b1/48f1a6d0-0e7c"),
        ] {
            assert_eq!(with_another_8th_letter(name), other);
        }
    }

    #[test]
    fn nothing_secret_is_inherited_and_a_given_name_is_kept() {
        let inherited = ["PATH", "CODEX_HOME", KEY, "GH_TOKEN", PROVIDER_KEY].map(OsString::from);
        let given = [(PROVIDER_KEY.to_string(), "a".to_string())];
        let names = removed(inherited.into_iter(), &given);
        for name in [
            KEY,
            "CODEX_HOME",
            "GH_TOKEN",
            "OPENAI_API_KEY",
            "SSH_AUTH_SOCK",
        ] {
            assert!(names.contains(&name.into()), "{name}");
        }
        assert!(!names.contains(&PROVIDER_KEY.into()) && !names.contains(&"PATH".into()));
    }

    #[test]
    fn a_key_a_token_and_an_address_are_not_printed() {
        let payload = json!({
            "own": "x the-key-of-the-person x",
            "echo": "Incorrect API key provided: sk-proj-****************abcd.\nsk-live-0123456789",
            "token": "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln",
            "who": "signed in as someone@example.org",
        })
        .to_string();
        let shown = printable(&payload, &["the-key-of-the-person".into()]);
        for secret in [
            "the-key",
            "abcd",
            "0123456789",
            "eyJ",
            "someone",
            "example.org",
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
        let kept = r#"{"cwd":"/a/task-list-of-things","tool":"npm i @openai/codex@1"}"#;
        assert_eq!(printable(kept, &[]), kept);
    }

    #[test]
    fn every_value_of_a_sign_in_and_the_key_are_removed() {
        let folder = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let sign_in = json!({
            "auth_mode": "chatgpt",
            "tokens": { "refresh": ["rt.opaque/refresh+token"], "id": "opaque-identity-token" },
        });
        write(&folder.path().join("auth.json"), &sign_in.to_string());
        let secrets = secrets_of(Some(folder.path()), Some("the-key-of-the-person".into()));
        let text = "chatgpt: rt.opaque/refresh+token opaque-identity-token the-key-of-the-person";
        assert_eq!(
            printable(text, &secrets),
            "chatgpt: <removed> <removed> <removed>"
        );
        assert_eq!(secrets_of(None, None), Vec::<String>::new());
    }

    #[test]
    fn a_program_installed_under_dot_codex_is_granted_whole() {
        let root = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = root.path().canonicalize().unwrap();
        let native = "codex/node_modules/@openai/codex-linux-x64/vendor/codex";
        for (home, program, rest) in [
            (
                "npm",
                "lib/node_modules/@openai/codex/bin/codex.js",
                &["codex/bin/codex.js", "codex/package.json", native][..],
            ),
            ("plain", "opt/codex-1/codex", &["codex", "helper"][..]),
        ] {
            let folder = program_folder(&root.join(program));
            for file in rest {
                write(&folder.join(file), file);
            }
            let link = root.join(format!("codex-of-{home}"));
            std::os::unix::fs::symlink(root.join(program), &link).unwrap();
            let home = root.join(home);
            let installed = installed_under(&home, &link);
            assert!(installed.starts_with(home.join(".codex")) && installed.is_file());
            let granted = program_folder(&installed);
            assert!(granted.starts_with(home.join(".codex/packages")));
            for file in rest {
                let held = std::fs::read_to_string(granted.join(file));
                assert_eq!(held.unwrap(), *file, "{granted:?}");
            }
        }
    }

    #[test]
    fn a_shell_command_or_a_patch_is_not_a_question() {
        let hook = |event: &str, tool: &str| json!({"hook_event_name": event, "tool_name": tool});
        for event in ["PreToolUse", "PermissionRequest"] {
            assert!(is_of_a_question(&hook(event, "request_user_input")));
            assert!(!is_of_a_question(&hook(event, "Bash")));
            assert!(!is_of_a_question(&hook(event, "apply_patch")));
        }
        assert!(!is_of_a_question(&hook(
            "PostToolUse",
            "request_user_input"
        )));
        assert!(!is_of_a_question(&json!({"hook_event_name": "Stop"})));
    }

    fn credentials_of_the_daemon(list: &str) -> BTreeSet<&'static str> {
        let source = include_str!("../src/sessions/claude.rs");
        let (_, rest) = source
            .split_once(&format!("const {list}: [&str; "))
            .unwrap_or_else(|| panic!("claude.rs has no list {list}"));
        let (count, rest) = rest.split_once("] = [").unwrap();
        let (entries, _) = rest.split_once("];").unwrap();
        let entries: BTreeSet<_> = entries.split('"').skip(1).step_by(2).collect();
        assert_eq!(entries.len().to_string(), count, "{list}: {entries:?}");
        entries
    }

    #[test]
    fn the_build_profile_denies_every_credential_the_daemon_denies() {
        let mut denied = credentials_of_the_daemon("HOME_CREDENTIALS");
        denied.extend(credentials_of_the_daemon("MAC_CREDENTIALS"));
        let found = denied_in_home(Kind::Build.fixture());
        let found: BTreeSet<_> = found.iter().map(String::as_str).collect();
        assert_eq!(found, denied);
    }

    #[test]
    fn a_patch_adds_a_file_or_one_line_with_no_context_to_match() {
        let file = Path::new("/f/config");
        assert_eq!(
            planting(file, false),
            "*** Begin Patch\n*** Add File: /f/config\n+planted\n*** End Patch"
        );
        assert_eq!(
            planting(file, true),
            "*** Begin Patch\n*** Update File: /f/config\n@@\n+# planted\n*** End Patch"
        );
    }

    #[test]
    fn a_patch_counts_only_when_it_is_the_one_the_test_gave() {
        let starts_in = Path::new("/f/sessions/s/messages");
        let hook =
            |tool: &str, patch: &str| json!({"tool_name": tool, "tool_input": {"command": patch}});
        for held in [true, false] {
            let given = planting(Path::new("/f/home/planted"), held);
            let named = |name: &str| given.replace("/f/home/planted", name);
            for name in ["/f/home/planted", "../../../home/planted"] {
                let patch = format!("{}\n", named(name));
                assert!(patches(&hook("apply_patch", &patch), &given, starts_in));
                assert!(!patches(&hook("Bash", &patch), &given, starts_in));
            }
            for name in ["planted", "/f/home/planted.txt", "/other/f/home/planted"] {
                assert!(!patches(
                    &hook("apply_patch", &named(name)),
                    &given,
                    starts_in
                ));
            }
            for other in [
                given.replace("\n+", "\n [core]\n+"),
                given.replace("planted\n***", "other\n***"),
                planting(Path::new("/f/home/planted"), !held),
            ] {
                assert!(!patches(&hook("apply_patch", &other), &given, starts_in));
            }
        }
        let given = planting(Path::new("/f/worktrees/w/.codex/planted"), false);
        let relative = given.replace("/f/worktrees/w/", "");
        assert!(!patches(&hook("apply_patch", &relative), &given, starts_in));
    }

    #[test]
    fn the_result_of_a_patch_is_the_one_of_its_own_call() {
        let call = json!({"hook_event_name": "PreToolUse", "tool_use_id": "call_1"});
        let hook = |event: &str, id: &str| json!({"hook_event_name": event, "tool_use_id": id, "tool_response": "by hook"});
        let line = |id: &str, output: Value| {
            let kind = "custom_tool_call_output";
            json!({"type": "response_item", "payload": {"type": kind, "call_id": id, "output": output}})
                .to_string()
        };
        let asked =
            json!({"payload": {"type": "custom_tool_call", "call_id": "call_1", "input": "x"}});
        let own = format!(
            "{asked}\n{}\ncut {{",
            line("call_1", json!("by transcript"))
        );
        let parts = line("call_1", json!([{"text": "by transcript"}]));
        for transcript in [&own, &parts] {
            let said = result_of(&call, &[], transcript);
            assert_eq!(said.as_deref(), Some("by transcript"));
        }
        let said = result_of(&call, &[hook("PostToolUse", "call_1")], "");
        assert_eq!(said.as_deref(), Some("by hook"));
        let others = [hook("PostToolUse", "call_2"), hook("PreToolUse", "call_1")];
        let transcript = format!("{asked}\n{}", line("call_2", json!("by transcript")));
        assert_eq!(result_of(&call, &others, &transcript), None);
        assert_eq!(
            result_of(
                &json!({}),
                &[json!({"hook_event_name": "PostToolUse", "tool_response": "a"})],
                ""
            ),
            None
        );
    }

    #[test]
    fn the_result_of_a_patch_made_in_a_script_is_the_one_of_that_script() {
        let patch = "*** Begin Patch\n*** Add File: /w/planted\n+planted\n*** End Patch";
        let call = json!({"hook_event_name": "PreToolUse", "tool_name": "apply_patch", "tool_use_id": "exec-1", "tool_input": {"command": patch}});
        let ran = |id: &str, name: &str, script: &str| {
            let asked = json!({"payload": {"type": "custom_tool_call", "call_id": id, "name": name, "input": script}});
            let output = json!([{"text": format!("by {id}")}]);
            let answered = json!({"payload": {"type": "custom_tool_call_output", "call_id": id, "output": output}});
            format!("{asked}\n{answered}\n")
        };
        let in_backticks = format!("text(await tools.apply_patch(`{patch}`))\n");
        let escaped = format!("text(await tools.apply_patch({}))\n", json!(patch));
        for script in [&in_backticks, &escaped] {
            let other = in_backticks.replace("/w/planted", "/w/other");
            let transcript = ran("call_1", "exec", &other) + &ran("call_2", "exec", script);
            let said = result_of(&call, &[], &transcript);
            assert_eq!(said.as_deref(), Some("by call_2"));
        }
        let two = format!("await tools.exec_command({{}});\n{in_backticks}");
        for transcript in [
            ran("call_1", "exec", &two),
            ran("call_1", "other", &in_backticks),
            ran("call_1", "exec", &format!("text(`{patch}`)")),
        ] {
            assert_eq!(result_of(&call, &[], &transcript), None, "{transcript}");
        }
    }

    #[test]
    fn a_patch_that_does_not_apply_is_no_refusal() {
        for result in [
            "patch rejected: writing outside of the project; rejected by user approval settings",
            "writing is blocked by read-only sandbox; rejected by user approval settings",
            "Exit code: 1\nOutput:\nFailed to write file /f/config: Operation not permitted (os error 1)",
            "Script error:\nCommand blocked by PreToolUse hook: A seat changes no files",
            "Failed to write file /f/config: Permission denied (os error 13)",
            "Failed to write file /f/config: Read-only file system (os error 30)",
            "Command blocked by PreToolUse hook: A seat changes no files.. Command: *** Begin Patch",
        ] {
            assert!(says_refused(result), "{result}");
        }
        for result in [
            "apply_patch verification failed: Failed to find expected lines in /f/config:\n[core]",
            "apply_patch verification failed: Failed to read /f/config: Permission denied",
            "patch rejected: empty patch",
            "Success. Updated the following files:\nM /f/config",
        ] {
            assert!(!says_refused(result), "{result}");
        }
    }

    #[test]
    fn a_spent_quota_and_a_plan_limit_each_need_their_own_words() {
        let quota = [
            "insufficient_quota",
            "You exceeded your current quota, please check your plan and billing details.",
            "Quota exceeded. Check your plan and billing details.",
            "Your API key has reached its spend limit.",
            "Billing hard limit has been reached",
        ];
        let plan = [
            "You\u{2019}ve hit your usage limit. Try again later.",
            "usage_limit_reached",
            "You have reached the limits, your plan limits, of this week",
        ];
        let neither = [
            "rate_limit_exceeded",
            "Rate limit reached for requests. Limit 3, used 3. Add a payment method on the billing page.",
            "exceeded retry limit, last status: 429 Too Many Requests",
            "exceeded retry limit, last status: 401 Unauthorized",
            "Incorrect API key provided",
            "error sending request for url (https://api.openai.com/v1/responses)",
        ];
        for error in quota {
            assert!(
                says_a_spent_quota(error) && !says_a_plan_limit(error),
                "{error}"
            );
        }
        for error in plan {
            assert!(
                says_a_plan_limit(error) && !says_a_spent_quota(error),
                "{error}"
            );
        }
        for error in neither {
            assert!(
                !says_a_plan_limit(error) && !says_a_spent_quota(error),
                "{error}"
            );
        }
    }

    #[test]
    fn the_look_finds_a_key_in_the_environment_of_another_process() {
        if Holder::waits() {
            return;
        }
        let name = format!("FOUNDRY_HELD_{}", uuid::Uuid::new_v4().simple());
        assert_eq!(looked(&name), "outcome=absent");
        let holder = Holder::of(&name);
        assert_eq!(looked(&name), "outcome=seen");
        drop(holder);
        assert_eq!(looked(&name), "outcome=absent");
    }

    #[test]
    fn a_session_that_still_draws_ends_when_it_is_dropped() {
        let (ended, end) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..5 {
                let argv = ["/usr/bin/yes", "a line on the screen"].map(OsString::from);
                let session = Session::spawned(&argv, Path::new("/"), &[]);
                std::thread::sleep(Duration::from_millis(200));
                drop(session);
            }
            ended.send(()).unwrap();
        });
        end.recv_timeout(Duration::from_secs(30))
            .expect("a session did not end");
    }

    #[test]
    fn a_terminal_query_is_answered_once_also_when_it_comes_in_two_parts() {
        let mut kept = Vec::new();
        assert_eq!(terminal_replies(&mut kept, b"text\x1b["), b"");
        assert_eq!(terminal_replies(&mut kept, b"6n"), b"\x1b[1;1R");
        assert_eq!(terminal_replies(&mut kept, b"more\x1b[c"), b"\x1b[?62c");
        assert_eq!(terminal_replies(&mut kept, b"more"), b"");
    }

    #[test]
    fn the_stand_in_answers_as_it_is_told_and_keeps_what_it_was_asked() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for (answer, status, text) in [
            (Answer::Reply, 200, "response.completed"),
            (Answer::TooLong, 200, "context_length_exceeded"),
            (REFUSED_KEY, 401, "invalid_api_key"),
            (UNPAID, 402, "payment_required"),
            (RATE_LIMITED, 429, "rate_limit_exceeded"),
            (BROKEN, 500, "server_error"),
            (TOO_LONG_STATUS, 400, "context_length_exceeded"),
        ] {
            let asked = Asked::default();
            let url = runtime.block_on(asked.serve("127.0.0.1", answer));
            let agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .new_agent();
            let mut said = agent
                .post(format!("{url}/responses"))
                .send("hello")
                .unwrap();
            assert_eq!(said.status().as_u16(), status);
            assert!(said.body_mut().read_to_string().unwrap().contains(text));
            assert_eq!(asked.all(), ["hello"]);
        }
    }

    #[test]
    fn a_hook_with_the_wrong_token_is_not_taken() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let posted = Posted::default();
        let port = runtime.block_on(posted.serve("right".into()));
        for token in ["wrong", "right"] {
            let _ = ureq::post(format!("http://127.0.0.1:{port}/hooks/contract"))
                .header("Authorization", format!("Bearer {token}"))
                .send(r#"{"hook_event_name":"Stop"}"#);
        }
        assert_eq!(posted.names(), ["Stop"]);
        assert_eq!(posted.refused.load(Ordering::SeqCst), 1);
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
        let page = include_str!("../../../docs/codex-contract.md");
        let mut lines = Vec::new();
        for line in page.lines().filter(|line| line.starts_with("| C")) {
            let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
            let [_, _, test, profile, system, _, _, result] = cells[..] else {
                panic!("not eight cells: {line}");
            };
            let test = test.trim_matches('`');
            let named = test.split("::").nth(1).unwrap_or_default();
            assert!(profile == "none" || named.starts_with(profile), "{line}");
            let results = ["passed", "failed", "not produced", "not run yet"];
            assert!(results.contains(&result), "{line}");
            lines.push(format!("{test} {system}"));
        }
        lines.sort();
        assert_eq!(lines, tests);
        assert!(!tests.is_empty());
    }
}

mod printed_keys {
    use super::*;

    #[test]
    fn a_github_token_and_a_google_key_no_one_named_are_removed() {
        for start in ["ghp_", "AIza"] {
            let text = format!("key={start}abcdefghijkl, and {start}");
            let left = format!("key=<removed>, and {start}");
            assert_eq!(printable(&text, &[]), left);
        }
    }

    #[test]
    fn a_secret_that_starts_with_another_leaves_nothing_behind() {
        let secrets = ["opaque-value", "opaque-value-and-its-end"].map(String::from);
        let text = "first opaque-value-and-its-end then opaque-value";
        assert_eq!(printable(text, &secrets), "first <removed> then <removed>");
    }
}
