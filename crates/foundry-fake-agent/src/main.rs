//! Stands in for Claude Code in tests, or for Codex, Antigravity or Grok when `codex`, `agy` or
//! `grok` is the first argument. It acts out a script of steps and fires hooks by running every
//! command registered for the event, with the payload on stdin. Claude mode reads them from
//! `--settings`, Codex mode from `$CODEX_HOME/<profile>.config.toml` for `-p <profile>`
//! (`$HOME/.codex` when unset), agy mode from `.agents/hooks.json` in `--add-dir`, with the
//! `statusLine` command from `--settings`, and grok mode from `$GROK_HOME/hooks/foundry.json`.
//!
//! ```yaml
//! - wait_input                          # claude, codex: read one line from stdin; EOF carries on
//! - wait_prompt                         # take one prompt (below)
//! - first_prompt                        # codex only: the `-- <prompt>` argument, as a prompt
//! - hook: {event: PreToolUse, tool_name: Bash}   # claude, codex: extra keys join the payload
//! - notify: "may I?"                    # claude, codex: fires Notification with that message
//! - stop: {last_assistant_message: "done"}       # fires Stop; in agy and grok ends the turn
//! - wait_line: "/factory-build"         # read lines until one starts with that; "" takes any
//! - sleep_ms: 200                       # all modes: also print: "text", print_args, exit: 3
//! - print_env: ANTHROPIC_AUTH_TOKEN     # prints NAME=value, or "NAME unset"
//! - sign_in                             # agy only: signs `$HOME` in; also at_once: [run: "ls"]
//! - run: "ls"                           # agy, grok: a tool that ends; tools need a turn
//! - approval: "ls"                      # a tool that waits for y or yes; else an error, exit 2
//! - question: {question: "Which?", options: [Red, Blue]}   # any line answers it
//! - cancel                              # ends the turn; the rest is grok only, and failed_tool
//! - fail: {error: rate_limit, message: "wait"}   # or end_turn: no report; also idle_prompt
//! - late_report: cancel                 # or stop, fail: for the turn with none; also new_session
//! - spawn_subagent: explore             # then subagent: {subagent_type: explore, tools: [...]}
//! ```
//! A script is that list, or a mapping of `steps`, `version` (agy, grok), `models` (codex, agy) and
//! `login` (what a login writes, or `cancelled` in grok mode) and `conversation` (claude: the
//! transcript file every hook names, whose stem is its `session_id`). The end exits 0. `wait_prompt` reads
//! one bracketed paste and its Enter, or one typed line, with echo off, prints `PROMPT=` and it as
//! JSON, and fires `UserPromptSubmit` (agy: `PreInvocation`). Agy and grok take the prompt argument
//! first, and end at `/exit` and `/quit`. `wait_line` prints `LINE=` and fires no hook.

mod agy;
mod grok;

use std::collections::BTreeMap;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use nix::sys::termios::{self, LocalFlags, SetArg, SpecialCharacterIndices, Termios};
use serde::Deserialize;

/// Command line: the script, and the settings file Claude Code would have been given. The
/// model and the flags a factory start adds are accepted and ignored.
#[derive(Parser)]
struct Cli {
    command: Vec<String>,
    #[arg(long)]
    script: Option<PathBuf>,
    #[arg(long)]
    settings: Option<PathBuf>,
    #[arg(long)]
    #[allow(dead_code)]
    json: bool,
    #[arg(long)]
    #[allow(dead_code)]
    model: Option<String>,
    #[arg(long)]
    #[allow(dead_code)]
    plugin_dir: Option<PathBuf>,
    #[arg(long)]
    #[allow(dead_code)]
    append_system_prompt: Option<String>,
    #[arg(long)]
    #[allow(dead_code)]
    dangerously_skip_permissions: bool,
    #[arg(long)]
    #[allow(dead_code)]
    effort: Option<String>,
    #[arg(long)]
    #[allow(dead_code)]
    strict_mcp_config: bool,
    #[arg(long)]
    #[allow(dead_code)]
    autocompact: Option<String>,
    #[arg(long)]
    #[allow(dead_code)]
    setting_sources: Option<String>,
    #[arg(long)]
    #[allow(dead_code)]
    add_dir: Option<PathBuf>,
    #[arg(long)]
    #[allow(dead_code)]
    tools: Option<String>,
    #[arg(long)]
    #[allow(dead_code)]
    resume: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    WaitInput,
    WaitPrompt,
    FirstPrompt,
    Stop {
        last_assistant_message: String,
    },
    Notify(String),
    WaitLine(String),
    Hook {
        event: String,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
    SleepMs(u64),
    Print(String),
    PrintEnv(String),
    PrintArgs,
    PrintCwd,
    KeyHelper,
    Exit(u8),
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.split_first() {
        Some((first, rest)) if first == "codex" => codex(rest),
        Some((first, rest)) if first == "agy" => agy::main(rest),
        Some((first, rest)) if first == "grok" => grok::main(rest),
        _ => run(Cli::parse()),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("foundry-fake-agent: {message}");
            ExitCode::from(2)
        }
    }
}

const STATUS_FILE: &str = "fake-auth-status.json";
const LOGGED_OUT: &str = "{\"loggedIn\": false}";

struct Script {
    login: Option<serde_yaml_ng::Value>,
    models: Option<serde_yaml_ng::Value>,
    conversation: Option<PathBuf>,
    steps: Vec<Step>,
}

struct Agent {
    config: serde_json::Value,
    session_id: String,
    transcript_path: Option<String>,
    prompt: Option<String>,
}

fn run(cli: Cli) -> Result<u8, String> {
    match cli.command.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => session(&cli),
        ["auth", "status"] => auth_status(),
        ["auth", "login"] => {
            let script = read_script(cli.script.as_deref(), false)?;
            login(script, config_dir()?, "Paste this code: FAKE-LOGIN-CODE")
        }
        _ => Err(format!("unknown command: {}", cli.command.join(" "))),
    }
}

fn config_dir() -> Result<PathBuf, String> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir)),
        _ => std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join(".claude"))
            .ok_or_else(|| "neither CLAUDE_CONFIG_DIR nor HOME is set".to_string()),
    }
}

fn signed_in(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(STATUS_FILE)).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .is_ok_and(|status| status["loggedIn"] == true)
        .then_some(text)
}

fn auth_status() -> Result<u8, String> {
    if let Some(text) = signed_in(&config_dir()?) {
        say(text.trim_end());
        Ok(0)
    } else {
        say(LOGGED_OUT);
        Ok(1)
    }
}

fn login(script: Script, dir: PathBuf, code: &str) -> Result<u8, String> {
    say(code);
    let Some(login) = script.login else {
        eprintln!("foundry-fake-agent: the script has no login");
        return Ok(1);
    };
    let login: serde_json::Value =
        serde_json::to_value(login).map_err(|e| format!("cannot read the login: {e}"))?;
    if !login.is_object() {
        return Err("the script's login is not a mapping".to_string());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let path = dir.join(STATUS_FILE);
    std::fs::write(&path, login.to_string())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(0)
}

fn read_script(path: Option<&Path>, codex: bool) -> Result<Script, String> {
    let path = path.ok_or("--script is required")?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let cannot_parse = |e: serde_yaml_ng::Error| format!("cannot parse {}: {e}", path.display());
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).map_err(cannot_parse)?;
    let (login, models, conversation, steps) = match value {
        serde_yaml_ng::Value::Mapping(mut mapping) => {
            let login = mapping.remove("login");
            let models = if codex {
                mapping.remove("models")
            } else {
                None
            };
            let conversation = if codex {
                None
            } else {
                mapping.remove("conversation")
            };
            let steps = mapping
                .remove("steps")
                .unwrap_or(serde_yaml_ng::Value::Sequence(Vec::new()));
            if let Some((key, _)) = mapping.into_iter().next() {
                return Err(format!(
                    "cannot parse {}: unknown key {key:?}",
                    path.display()
                ));
            }
            (login, models, conversation, steps)
        }
        steps => (None, None, None, steps),
    };
    let steps: Vec<Step> =
        serde_yaml_ng::with::singleton_map_recursive::deserialize(steps).map_err(cannot_parse)?;
    if !codex && steps.iter().any(|step| matches!(step, Step::FirstPrompt)) {
        return Err(format!(
            "cannot parse {}: first_prompt is a codex step",
            path.display()
        ));
    }
    let conversation = conversation
        .map(serde_yaml_ng::from_value)
        .transpose()
        .map_err(cannot_parse)?;
    Ok(Script {
        login,
        models,
        conversation,
        steps,
    })
}

fn session(cli: &Cli) -> Result<u8, String> {
    let script = read_script(cli.script.as_deref(), false)?;
    let settings_path = cli.settings.as_ref().ok_or("--settings is required")?;
    let settings: serde_json::Value = std::fs::read(settings_path)
        .map_err(|e| format!("cannot read {}: {e}", settings_path.display()))
        .and_then(|bytes| {
            serde_json::from_slice(&bytes)
                .map_err(|e| format!("cannot parse {}: {e}", settings_path.display()))
        })?;
    let agent = Agent {
        config: settings,
        session_id: script
            .conversation
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(
                || "fake-session".to_string(),
                |stem| stem.to_string_lossy().into_owned(),
            ),
        transcript_path: script
            .conversation
            .map(|path| path.to_string_lossy().into_owned()),
        prompt: None,
    };
    act(&agent, script.steps)
}

fn act(agent: &Agent, steps: Vec<Step>) -> Result<u8, String> {
    for step in steps {
        match step {
            Step::WaitInput => {
                let mut line = String::new();
                let _ = std::io::stdin().lock().read_line(&mut line);
            }
            Step::WaitPrompt => {
                let quiet = Quiet::new();
                print!("\x1b[?2004h");
                let _ = std::io::stdout().flush();
                let prompt = read_prompt().unwrap_or_default();
                drop(quiet);
                submit(agent, "\n", &prompt);
            }
            Step::FirstPrompt => {
                if let Some(prompt) = &agent.prompt {
                    submit(agent, "", prompt);
                }
            }
            Step::Stop {
                last_assistant_message,
            } => {
                let extra = BTreeMap::from([(
                    "last_assistant_message".to_string(),
                    last_assistant_message.into(),
                )]);
                fire(agent, "Stop", extra);
            }
            Step::Notify(message) => {
                let extra = BTreeMap::from([("message".to_string(), message.into())]);
                fire(agent, "Notification", extra);
            }
            Step::WaitLine(start) => {
                let _quiet = Quiet::new();
                while let Some(line) = read_prompt() {
                    say(&format!("LINE={}", serde_json::Value::from(line.as_str())));
                    if line.starts_with(&start) {
                        break;
                    }
                }
            }
            Step::Hook { event, extra } => fire(agent, &event, extra),
            Step::SleepMs(ms) => std::thread::sleep(Duration::from_millis(ms)),
            Step::Print(text) => say(&text),
            Step::PrintEnv(name) => match std::env::var(&name) {
                Ok(value) => say(&format!("{name}={value}")),
                Err(_) => say(&format!("{name} unset")),
            },
            Step::PrintArgs => {
                for arg in std::env::args().skip(1) {
                    say(&format!("ARG={arg}"));
                }
            }
            Step::PrintCwd => {
                let cwd = std::env::current_dir().unwrap_or_default();
                say(&format!("CWD={}", cwd.display()));
            }
            Step::KeyHelper => say(&format!("KEY_LENGTH={}", helper_key_length(&agent.config))),
            Step::Exit(code) => return Ok(code),
        }
    }
    Ok(0)
}

fn submit(agent: &Agent, lead: &str, prompt: &str) {
    say(&format!("{lead}PROMPT={}", serde_json::Value::from(prompt)));
    let extra = BTreeMap::from([("prompt".to_string(), prompt.into())]);
    fire(agent, "UserPromptSubmit", extra);
}

struct Quiet(Option<Termios>);

impl Quiet {
    fn new() -> Self {
        let stdin = std::io::stdin();
        let Ok(saved) = termios::tcgetattr(&stdin) else {
            return Quiet(None);
        };
        let mut raw = saved.clone();
        raw.local_flags
            .remove(LocalFlags::ECHO | LocalFlags::ICANON);
        raw.control_chars[SpecialCharacterIndices::VMIN as usize] = 1;
        raw.control_chars[SpecialCharacterIndices::VTIME as usize] = 0;
        if termios::tcsetattr(&stdin, SetArg::TCSANOW, &raw).is_err() {
            return Quiet(None);
        }
        Quiet(Some(saved))
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        if let Some(saved) = &self.0 {
            let _ = termios::tcsetattr(std::io::stdin(), SetArg::TCSANOW, saved);
        }
    }
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// One prompt from stdin, as Claude Code's input box takes it: a bracketed paste with its
/// newlines kept, up to the Enter after it, or else one typed line, which Enter ends. The
/// terminal still turns Enter's return into a newline. `None` at the end of the input.
fn read_prompt() -> Option<String> {
    let mut stdin = std::io::stdin().lock();
    let mut read = Vec::new();
    if stdin.read_until(b'\n', &mut read).unwrap_or(0) == 0 {
        return None;
    }
    let Some(pasted) = read.strip_prefix(PASTE_START) else {
        return Some(
            String::from_utf8_lossy(&read)
                .trim_end_matches(['\r', '\n'])
                .to_string(),
        );
    };
    let mut pasted = pasted.to_vec();
    loop {
        if let Some(end) = pasted.windows(PASTE_END.len()).position(|w| w == PASTE_END) {
            pasted.truncate(end);
            return Some(String::from_utf8_lossy(&pasted).into_owned());
        }
        let mut more = Vec::new();
        if stdin.read_until(b'\n', &mut more).unwrap_or(0) == 0 {
            return Some(String::from_utf8_lossy(&pasted).into_owned());
        }
        pasted.extend(more);
    }
}

/// Prints a line and flushes it.
fn say(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

fn helper_key_length(settings: &serde_json::Value) -> usize {
    let Some(helper) = settings["apiKeyHelper"].as_str() else {
        return 0;
    };
    Command::new("sh")
        .arg("-c")
        .arg(helper)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().len())
        .unwrap_or(0)
}

/// Runs each command hook registered for `event`, with the payload on its stdin, and waits for
/// it. A command that fails is reported on stderr and the script carries on.
fn fire(agent: &Agent, event: &str, extra: BTreeMap<String, serde_json::Value>) {
    let mut payload = serde_json::Map::new();
    payload.insert("hook_event_name".into(), event.into());
    payload.insert("session_id".into(), agent.session_id.as_str().into());
    let cwd = std::env::current_dir().unwrap_or_default();
    payload.insert("cwd".into(), cwd.to_string_lossy().into_owned().into());
    if let Some(transcript_path) = &agent.transcript_path {
        payload.insert("transcript_path".into(), transcript_path.as_str().into());
    }
    if event == "PostModelRequest" {
        payload.insert("thread_id".into(), agent.session_id.as_str().into());
    }
    payload.extend(extra);
    let payload = serde_json::Value::Object(payload).to_string();

    let entries = agent.config["hooks"][event]
        .as_array()
        .into_iter()
        .flatten();
    for hook in entries.flat_map(|e| e["hooks"].as_array().into_iter().flatten()) {
        if hook["type"] != "command" {
            continue;
        }
        let Some(command) = hook["command"].as_str() else {
            continue;
        };
        if let Err(message) = send(command, &payload) {
            eprintln!("foundry-fake-agent: hook {event}: {message}");
        }
    }
}

fn send(command: &str, payload: &str) -> Result<(), String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run sh: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A command that does not read its stdin closes it early; that is not an error here.
        let _ = stdin.write_all(payload.as_bytes());
    }
    let status = child.wait().map_err(|e| format!("cannot wait: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the command {status}"))
    }
}

const CODEX_VERSION: &str = "codex-cli 0.179.0";
const NO_MODELS: &str = "{\"models\":[]}";

#[derive(Default)]
struct CodexCli {
    script: Option<PathBuf>,
    profile: Option<String>,
    model: Option<String>,
    no_daemon: bool,
    bypass_hook_trust: bool,
    device_auth: bool,
    version: bool,
    words: Vec<String>,
    prompt: Option<String>,
}

impl CodexCli {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut cli = CodexCli::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let flag = arg.as_str();
            match flag {
                "--script" => set_once(&mut cli.script, flag, &mut args)?,
                "-p" => set_once(&mut cli.profile, flag, &mut args)?,
                "-m" => set_once(&mut cli.model, flag, &mut args)?,
                "--no-daemon" => set_flag(&mut cli.no_daemon, flag)?,
                "--dangerously-bypass-hook-trust" => set_flag(&mut cli.bypass_hook_trust, flag)?,
                "--device-auth" => set_flag(&mut cli.device_auth, flag)?,
                "--version" => set_flag(&mut cli.version, flag)?,
                "--" => {
                    let [prompt] = args.as_slice() else {
                        return Err("-- takes exactly one prompt".to_string());
                    };
                    cli.prompt = Some(prompt.clone());
                    break;
                }
                _ if flag.starts_with('-') => return Err(format!("unknown flag: {flag}")),
                _ => cli.words.push(arg.clone()),
            }
        }
        Ok(cli)
    }

    fn launches(&self) -> bool {
        self.profile.is_some()
            || self.model.is_some()
            || self.no_daemon
            || self.bypass_hook_trust
            || self.prompt.is_some()
    }
}

fn set_once<T: for<'a> From<&'a String>>(
    slot: &mut Option<T>,
    flag: &str,
    args: &mut std::slice::Iter<String>,
) -> Result<(), String> {
    match (slot.is_some(), args.next()) {
        (true, _) => Err(format!("{flag} is given twice")),
        (false, None) => Err(format!("{flag} needs a value")),
        (false, Some(value)) if value.starts_with('-') => Err(format!("{flag} needs a value")),
        (false, Some(value)) => {
            *slot = Some(T::from(value));
            Ok(())
        }
    }
}

fn set_flag(slot: &mut bool, flag: &str) -> Result<(), String> {
    if *slot {
        return Err(format!("{flag} is given twice"));
    }
    *slot = true;
    Ok(())
}

fn codex(args: &[String]) -> Result<u8, String> {
    let cli = CodexCli::parse(args)?;
    let words: Vec<&str> = cli.words.iter().map(String::as_str).collect();
    let launches = cli.launches();
    match (&words[..], launches, cli.device_auth, cli.version) {
        ([], false, false, true) => {
            say(CODEX_VERSION);
            Ok(0)
        }
        ([], _, false, false) => codex_session(&cli, None),
        (["resume", id], _, false, false) => codex_session(&cli, Some(id)),
        (["login"], false, device_auth, false) => {
            let script = read_script(cli.script.as_deref(), true)?;
            let code = if device_auth {
                "Enter this one-time code: FAKE-DEVICE-CODE"
            } else {
                "Paste this code: FAKE-LOGIN-CODE"
            };
            login(script, codex_home()?, code)
        }
        (["login", "status"], false, false, false) => codex_login_status(),
        (["debug", "models"], false, false, false) => codex_models(&cli),
        _ => Err(format!("unknown command: codex {}", args.join(" "))),
    }
}

fn codex_home() -> Result<PathBuf, String> {
    match std::env::var_os("CODEX_HOME") {
        Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir)),
        _ => std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join(".codex"))
            .ok_or_else(|| "neither CODEX_HOME nor HOME is set".to_string()),
    }
}

fn codex_session(cli: &CodexCli, id: Option<&str>) -> Result<u8, String> {
    let name = cli.profile.as_deref().ok_or("-p is required")?;
    let steps = read_script(cli.script.as_deref(), true)?.steps;
    let home = codex_home()?;
    let path = home.join(format!("{name}.config.toml"));
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let profile: toml::Table =
        toml::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    let config = serde_json::to_value(profile)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let session_id = id.map_or_else(new_session_id, str::to_string);
    let transcript_path = home
        .join("sessions")
        .join(format!("rollout-{session_id}.jsonl"));
    let agent = Agent {
        config,
        session_id,
        transcript_path: Some(transcript_path.to_string_lossy().into_owned()),
        prompt: cli.prompt.clone(),
    };
    act(&agent, steps)
}

fn new_session_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let bits = (nanos << 32) ^ u128::from(std::process::id());
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn codex_login_status() -> Result<u8, String> {
    if signed_in(&codex_home()?).is_some() {
        say("Logged in using ChatGPT");
        Ok(0)
    } else {
        say("Not logged in");
        Ok(1)
    }
}

fn codex_models(cli: &CodexCli) -> Result<u8, String> {
    let models = match cli.script.as_deref() {
        Some(path) => read_script(Some(path), true)?.models,
        None => None,
    };
    match models {
        Some(models) => {
            let models: serde_json::Value =
                serde_json::to_value(models).map_err(|e| format!("cannot read the models: {e}"))?;
            say(&models.to_string());
        }
        None => say(NO_MODELS),
    }
    Ok(0)
}
