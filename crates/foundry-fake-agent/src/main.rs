//! Stands in for Claude Code in tests. It reads a script of steps and acts them out: waits for a
//! line of input, sleeps, prints, and fires hooks the way Claude Code does, by running every
//! command registered for the event in the settings file with the payload on stdin. Used only by
//! tests.
//!
//! ```yaml
//! - wait_input                          # read one line from stdin; EOF carries on
//! - wait_prompt                         # take one prompt as Claude Code does (below)
//! - hook: {event: PreToolUse, tool_name: Bash}   # extra keys join the payload
//! - stop: {last_assistant_message: "done"}       # fires Stop with that message
//! - notify: "may I?"                    # fires Notification with that message
//! - wait_line: ""                       # read one line or paste, report no hook (below)
//! - wait_line: "/factory-build"         # read lines until one starts with that text
//! - sleep_ms: 200
//! - print: "some text"
//! - print_env: ANTHROPIC_AUTH_TOKEN     # prints NAME=value, or "NAME unset"
//! - print_args                          # one ARG=<argument> line per argument
//! - exit: 3
//! ```
//!
//! The end of the script exits 0.
//!
//! `wait_prompt` acts out Claude Code's raw-mode input box: it turns the terminal's echo and line
//! editing off while it reads, and bracketed paste on, then reads one prompt, a bracketed paste
//! and the Enter after it, or else one typed line. It prints `PROMPT=` and the prompt as a JSON
//! string on a line of its own, and fires `UserPromptSubmit` with it as `prompt`.
//!
//! `wait_line` reads a prompt as `wait_prompt` does and prints `LINE=` and it as a JSON string,
//! but fires no hook: it stands for a line Claude Code never reported as a prompt. With a
//! non-empty argument it keeps reading, printing `LINE=` for each line, until one starts with
//! that text. The end of the input ends the wait.

use std::collections::BTreeMap;
use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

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
    KeyHelper,
    Exit(u8),
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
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
    steps: Vec<Step>,
}

fn run(cli: Cli) -> Result<u8, String> {
    match cli.command.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => session(&cli),
        ["auth", "status"] => auth_status(),
        ["auth", "login"] => auth_login(&cli),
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

fn auth_status() -> Result<u8, String> {
    let path = config_dir()?.join(STATUS_FILE);
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let logged_in = serde_json::from_str::<serde_json::Value>(&text)
        .is_ok_and(|status| status["loggedIn"] == true);
    if logged_in {
        say(text.trim_end());
        Ok(0)
    } else {
        say(LOGGED_OUT);
        Ok(1)
    }
}

fn auth_login(cli: &Cli) -> Result<u8, String> {
    let script = read_script(cli)?;
    say("Paste this code: FAKE-LOGIN-CODE");
    let Some(login) = script.login else {
        eprintln!("foundry-fake-agent: the script has no login");
        return Ok(1);
    };
    let login: serde_json::Value =
        serde_json::to_value(login).map_err(|e| format!("cannot read the login: {e}"))?;
    if !login.is_object() {
        return Err("the script's login is not a mapping".to_string());
    }
    let dir = config_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let path = dir.join(STATUS_FILE);
    std::fs::write(&path, login.to_string())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(0)
}

fn read_script(cli: &Cli) -> Result<Script, String> {
    let path = cli.script.as_ref().ok_or("--script is required")?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let cannot_parse = |e: serde_yaml_ng::Error| format!("cannot parse {}: {e}", path.display());
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).map_err(cannot_parse)?;
    let (login, steps) = match value {
        serde_yaml_ng::Value::Mapping(mut mapping) => {
            let login = mapping.remove("login");
            let steps = mapping
                .remove("steps")
                .unwrap_or(serde_yaml_ng::Value::Sequence(Vec::new()));
            if let Some((key, _)) = mapping.into_iter().next() {
                return Err(format!(
                    "cannot parse {}: unknown key {key:?}",
                    path.display()
                ));
            }
            (login, steps)
        }
        steps => (None, steps),
    };
    let steps =
        serde_yaml_ng::with::singleton_map_recursive::deserialize(steps).map_err(cannot_parse)?;
    Ok(Script { login, steps })
}

fn session(cli: &Cli) -> Result<u8, String> {
    let steps = read_script(cli)?.steps;
    let settings_path = cli.settings.as_ref().ok_or("--settings is required")?;
    let settings: serde_json::Value = std::fs::read(settings_path)
        .map_err(|e| format!("cannot read {}: {e}", settings_path.display()))
        .and_then(|bytes| {
            serde_json::from_slice(&bytes)
                .map_err(|e| format!("cannot parse {}: {e}", settings_path.display()))
        })?;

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
                say(&format!(
                    "\nPROMPT={}",
                    serde_json::Value::from(prompt.as_str())
                ));
                let extra = BTreeMap::from([("prompt".to_string(), prompt.into())]);
                fire(&settings, "UserPromptSubmit", extra);
            }
            Step::Stop {
                last_assistant_message,
            } => {
                let extra = BTreeMap::from([(
                    "last_assistant_message".to_string(),
                    last_assistant_message.into(),
                )]);
                fire(&settings, "Stop", extra);
            }
            Step::Notify(message) => {
                let extra = BTreeMap::from([("message".to_string(), message.into())]);
                fire(&settings, "Notification", extra);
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
            Step::Hook { event, extra } => fire(&settings, &event, extra),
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
            Step::KeyHelper => say(&format!("KEY_LENGTH={}", helper_key_length(&settings))),
            Step::Exit(code) => return Ok(code),
        }
    }
    Ok(0)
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

/// Runs each command hook registered for `event`, with the payload on its stdin, and waits for
/// it. A command that fails is reported on stderr and the script carries on.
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

fn fire(settings: &serde_json::Value, event: &str, extra: BTreeMap<String, serde_json::Value>) {
    let mut payload = serde_json::Map::new();
    payload.insert("hook_event_name".into(), event.into());
    payload.insert("session_id".into(), "fake-session".into());
    let cwd = std::env::current_dir().unwrap_or_default();
    payload.insert("cwd".into(), cwd.to_string_lossy().into_owned().into());
    payload.extend(extra);
    let payload = serde_json::Value::Object(payload).to_string();

    let entries = settings["hooks"][event].as_array().into_iter().flatten();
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
