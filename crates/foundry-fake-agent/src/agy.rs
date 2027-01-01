use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use serde_yaml_ng::Value as Yaml;

use super::{Quiet, new_session_id, read_prompt, say, send, set_flag, set_once, signed_in};

const TOKEN_FILE: &str = "antigravity-oauth-token-unified";
const VERSION: &str = "1.6.4";
const DEFAULT_MODEL: &str = "gemini-4-neon-low";
const MODELS: [(&str, &str); 3] = [
    ("gemini-4-neon-low", "Gemini Neon (Low)"),
    ("gemini-4-neon-high", "Gemini Neon (High)"),
    ("gemini-4-argon-high", "Gemini Argon (High)"),
];
const EMAIL: &str = "person@example.com";
const PLAN_TIER: &str = "fake-plan-tier";
const QUOTA: &str = "fake-quota";
const STATUS_GAP: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Cli {
    script: Option<PathBuf>,
    model: Option<String>,
    settings: Option<PathBuf>,
    add_dir: Option<PathBuf>,
    conversation: Option<String>,
    message: Option<String>,
    no_server: bool,
    skip_permissions: bool,
    status: bool,
    version: bool,
    words: Vec<String>,
}

impl Cli {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut cli = Cli::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let flag = arg.as_str();
            match flag {
                "--script" => set_once(&mut cli.script, flag, &mut args)?,
                "--model" => set_once(&mut cli.model, flag, &mut args)?,
                "--settings" => set_once(&mut cli.settings, flag, &mut args)?,
                "--add-dir" => set_once(&mut cli.add_dir, flag, &mut args)?,
                "--conversation" => set_once(&mut cli.conversation, flag, &mut args)?,
                "-i" if cli.message.is_some() => return Err(format!("{flag} is given twice")),
                "-i" => match args.next() {
                    Some(message) => cli.message = Some(message.clone()),
                    None => return Err(format!("{flag} needs a value")),
                },
                "--no-server" => set_flag(&mut cli.no_server, flag)?,
                "--dangerously-skip-permissions" => set_flag(&mut cli.skip_permissions, flag)?,
                "--status" => set_flag(&mut cli.status, flag)?,
                "--version" => set_flag(&mut cli.version, flag)?,
                _ if flag.starts_with('-') => return Err(format!("unknown flag: {flag}")),
                _ => cli.words.push(arg.clone()),
            }
        }
        Ok(cli)
    }

    fn launches(&self) -> bool {
        self.no_server
            || self.skip_permissions
            || self.model.is_some()
            || self.settings.is_some()
            || self.add_dir.is_some()
            || self.conversation.is_some()
            || self.message.is_some()
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Tool {
    Run(String),
    Approval(String),
    Question {
        question: String,
        options: Vec<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    SignIn,
    WaitPrompt,
    WaitLine(String),
    Run(String),
    Approval(String),
    Question {
        question: String,
        options: Vec<String>,
    },
    AtOnce(Vec<Tool>),
    Stop {
        last_assistant_message: String,
    },
    Cancel,
    SleepMs(u64),
    Shell(String),
    Print(String),
    PrintEnv(String),
    PrintArgs,
    Exit(u8),
}

struct Script {
    version: String,
    models: Vec<(String, String)>,
    steps: Vec<Step>,
}

impl Script {
    fn read(path: Option<&Path>) -> Result<Self, String> {
        let mut script = Script {
            version: VERSION.to_string(),
            models: MODELS
                .iter()
                .map(|(id, name)| (id.to_string(), name.to_string()))
                .collect(),
            steps: Vec::new(),
        };
        let Some(path) = path else {
            return Ok(script);
        };
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        script
            .fill(&text)
            .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
        Ok(script)
    }

    fn fill(&mut self, text: &str) -> Result<(), String> {
        let steps = match serde_yaml_ng::from_str(text).map_err(|e| e.to_string())? {
            Yaml::Mapping(mut mapping) => {
                if let Some(version) = mapping.remove("version") {
                    self.version = version.as_str().ok_or("version is not text")?.to_string();
                }
                if let Some(models) = mapping.remove("models") {
                    self.models = models
                        .as_mapping()
                        .ok_or("models is not a mapping")?
                        .iter()
                        .map(|(id, name)| {
                            Some((id.as_str()?.to_string(), name.as_str()?.to_string()))
                        })
                        .collect::<Option<_>>()
                        .ok_or("a model is not an id and a name")?;
                }
                let steps = mapping
                    .remove("steps")
                    .unwrap_or(Yaml::Sequence(Vec::new()));
                if let Some((key, _)) = mapping.into_iter().next() {
                    return Err(format!("unknown key {key:?}"));
                }
                steps
            }
            steps => steps,
        };
        self.steps = serde_yaml_ng::with::singleton_map_recursive::deserialize(steps)
            .map_err(|e: serde_yaml_ng::Error| e.to_string())?;
        Ok(())
    }
}

pub(crate) fn main(args: &[String]) -> Result<u8, String> {
    let cli = Cli::parse(args)?;
    let words: Vec<&str> = cli.words.iter().map(String::as_str).collect();
    match (&words[..], cli.launches(), cli.status, cli.version) {
        ([], false, false, true) => {
            say(&Script::read(cli.script.as_deref())?.version);
            Ok(0)
        }
        (["models"], false, false, false) => {
            for (id, name) in Script::read(cli.script.as_deref())?.models {
                say(&format!("{id}\t{name}"));
            }
            Ok(0)
        }
        (["login"], false, true, false) => login_status(),
        ([], _, false, false) => session(cli),
        _ => Err(format!("unknown command: agy {}", args.join(" "))),
    }
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".gemini/antigravity-cli"))
        .ok_or_else(|| "HOME is not set".to_string())
}

fn login_status() -> Result<u8, String> {
    if signed_in(&home()?).is_some() {
        say(&format!("Signed in as {EMAIL}"));
        Ok(0)
    } else {
        say("Not signed in");
        Ok(1)
    }
}

fn sign_in(home: &Path) -> Result<(), String> {
    if signed_in(home).is_some() {
        return Ok(());
    }
    say("Sign in at https://example.com/fake-agy-sign-in");
    let path = home.join(super::STATUS_FILE);
    std::fs::create_dir_all(home)
        .and_then(|()| std::fs::write(&path, "{\"loggedIn\": true}"))
        .and_then(|()| std::fs::write(home.join(TOKEN_FILE), "a fake sign-in"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("cannot parse {}: {e}", path.display()))
}

fn session(cli: Cli) -> Result<u8, String> {
    let path = cli.script.as_deref().ok_or("--script is required")?;
    let script = Script::read(Some(path))?;
    let status_line = match &cli.settings {
        Some(path) => read_json(path)?["statusLine"].take(),
        None => Value::Null,
    };
    let hooks = match cli
        .add_dir
        .as_ref()
        .map(|dir| dir.join(".agents/hooks.json"))
    {
        Some(path) if path.exists() => read_json(&path)?,
        _ => Value::Null,
    };
    let model = cli.model.unwrap_or_else(|| DEFAULT_MODEL.to_string());
    let model_name = script
        .models
        .iter()
        .find(|(id, _)| *id == model)
        .map_or_else(|| model.clone(), |(_, name)| name.clone());
    let session = Session {
        home: home()?,
        cwd: std::env::current_dir()
            .map_err(|e| format!("cannot read the working directory: {e}"))?
            .to_string_lossy()
            .into_owned(),
        add_dir: cli.add_dir.map(|dir| dir.to_string_lossy().into_owned()),
        id: cli.conversation.unwrap_or_else(new_session_id),
        version: script.version,
        model,
        model_name,
        status_line,
        hooks,
        message: cli.message,
        last_input: String::new(),
        opened: false,
        in_turn: false,
        turns: 0,
        steps: 0,
        initial_steps: 0,
        calls: 0,
        last_command: None,
    };
    session.act(script.steps)
}

fn shell(command: &str) -> Result<(), String> {
    let shell = if cfg!(target_os = "macos") {
        "zsh"
    } else {
        "bash"
    };
    let status = Command::new(shell)
        .args(["-c", command])
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run {shell}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the command {status}"))
    }
}

struct Session {
    home: PathBuf,
    cwd: String,
    add_dir: Option<String>,
    id: String,
    version: String,
    model: String,
    model_name: String,
    status_line: Value,
    hooks: Value,
    message: Option<String>,
    last_input: String,
    opened: bool,
    in_turn: bool,
    turns: u64,
    steps: u64,
    initial_steps: u64,
    calls: u64,
    last_command: Option<Instant>,
}

struct Call {
    step: u64,
    call: Value,
}

impl Session {
    fn act(mut self, steps: Vec<Step>) -> Result<u8, String> {
        for step in steps {
            match step {
                Step::SignIn => sign_in(&self.home)?,
                Step::WaitPrompt => {
                    if !self.wait_prompt()? {
                        return Ok(0);
                    }
                }
                Step::WaitLine(start) => {
                    let _quiet = Quiet::new();
                    while let Some(line) = read_prompt() {
                        say(&format!("LINE={}", Value::from(line.as_str())));
                        if line.starts_with(&start) {
                            break;
                        }
                    }
                }
                Step::Run(command) => self.tools("run", vec![Tool::Run(command)])?,
                Step::Approval(command) => {
                    self.tools("approval", vec![Tool::Approval(command)])?;
                }
                Step::Question { question, options } => {
                    self.tools("question", vec![Tool::Question { question, options }])?;
                }
                Step::AtOnce(tools) => self.tools("at_once", tools)?,
                Step::Stop {
                    last_assistant_message,
                } => self.stop(&last_assistant_message)?,
                Step::Cancel => {
                    self.needs_turn("cancel")?;
                    self.end_turn();
                }
                Step::SleepMs(ms) => std::thread::sleep(Duration::from_millis(ms)),
                Step::Shell(command) => shell(&command)?,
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
                Step::Exit(code) => return Ok(code),
            }
        }
        Ok(0)
    }

    fn wait_prompt(&mut self) -> Result<bool, String> {
        if self.in_turn {
            return Err("wait_prompt inside a turn".to_string());
        }
        let account = signed_in(&self.home).is_some();
        let prompt = match self.message.take() {
            Some(message) => message,
            None => {
                if account && !self.opened {
                    self.open();
                    self.status("idle", false);
                }
                let Some(prompt) = typed_prompt()? else {
                    return Ok(false);
                };
                prompt
            }
        };
        if !account {
            return Err("a turn needs a signed-in account".to_string());
        }
        say(&format!("PROMPT={}", Value::from(prompt.as_str())));
        self.last_input = prompt;
        self.log("USER_INPUT", "USER", &self.last_input)?;
        self.in_turn = true;
        self.steps += 1;
        self.initial_steps = self.steps;
        self.status("working", false);
        if !self.opened {
            self.open();
        }
        self.hook("PreInvocation", self.invocation());
        Ok(true)
    }

    fn open(&mut self) {
        self.opened = true;
        self.hook("SessionStart", json!({}));
    }

    fn invocation(&self) -> Value {
        json!({"initialNumSteps": self.initial_steps, "invocationNum": self.turns})
    }

    fn needs_turn(&self, step: &str) -> Result<(), String> {
        if self.in_turn {
            Ok(())
        } else {
            Err(format!("{step} needs a turn"))
        }
    }

    fn tools(&mut self, step: &str, tools: Vec<Tool>) -> Result<(), String> {
        self.needs_turn(step)?;
        self.log("PLANNER_RESPONSE", "MODEL", "")?;
        self.steps += 1;
        let mut runs = Vec::new();
        let mut approvals = Vec::new();
        let mut questions = Vec::new();
        for tool in tools {
            let call = self.begin(&tool);
            match tool {
                Tool::Run(_) => runs.push(call),
                Tool::Approval(command) => approvals.push((call, command)),
                Tool::Question { question, options } => questions.push((call, question, options)),
            }
        }
        self.status("tool_use", !approvals.is_empty());
        for call in runs {
            self.finish(call, RAN);
        }
        let mut waiting = approvals.len();
        for (call, command) in approvals {
            say(&format!("Allow this command? {command}"));
            let answer = answer().ok_or("the input ended at an approval")?;
            if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
                return Err("the approval was not answered with y or yes".to_string());
            }
            waiting -= 1;
            self.status("tool_use", waiting > 0);
            self.finish(call, RAN);
        }
        for (call, question, options) in questions {
            say(&format!("{question} [{}]", options.join(" / ")));
            let asked = Instant::now();
            let answer = answer().ok_or("the input ended at a question")?;
            let seconds = asked.elapsed().as_secs();
            self.finish(call, &format!("Duration: {seconds}s\nA1: {answer}"));
        }
        self.status("working", false);
        Ok(())
    }

    fn begin(&mut self, tool: &Tool) -> Call {
        let (name, args) = match tool {
            Tool::Run(command) | Tool::Approval(command) => (
                "run_command",
                json!({
                    "CommandLine": command,
                    "WaitMsBeforeAsync": 5000,
                    "toolSummary": format!("Run {command}"),
                }),
            ),
            Tool::Question { question, options } => (
                "ask_question",
                json!({"questions": [{
                    "is_multi_select": false, "options": options, "question": question
                }]}),
            ),
        };
        self.calls += 1;
        let call = Call {
            step: self.steps,
            call: json!({"args": args, "id": format!("call_{}", self.calls), "name": name}),
        };
        self.steps += 1;
        self.hook(
            "PreToolUse",
            json!({"stepIdx": call.step, "toolCall": call.call}),
        );
        call
    }

    fn finish(&mut self, call: Call, result: &str) {
        self.hook(
            "PostToolUse",
            json!({"error": "", "result": result, "stepIdx": call.step, "toolCall": call.call}),
        );
    }

    fn stop(&mut self, message: &str) -> Result<(), String> {
        self.needs_turn("stop")?;
        say(message);
        self.log("PLANNER_RESPONSE", "MODEL", message)?;
        self.steps += 1;
        self.hook("PostInvocation", self.invocation());
        self.hook(
            "Stop",
            json!({
                "continuationActive": false,
                "error": "",
                "executionNum": self.turns,
                "fullyIdle": true,
                "terminationReason": "NO_TOOL_CALL",
            }),
        );
        self.end_turn();
        Ok(())
    }

    fn end_turn(&mut self) {
        self.in_turn = false;
        self.turns += 1;
        self.status("idle", false);
    }

    fn artifacts(&self) -> PathBuf {
        self.home.join("brain").join(&self.id)
    }

    fn transcript(&self) -> PathBuf {
        self.artifacts()
            .join(".system_generated/logs/transcript_full.jsonl")
    }

    fn log(&self, kind: &str, source: &str, content: &str) -> Result<(), String> {
        let path = self.transcript();
        let line = json!({"type": kind, "source": source, "status": "DONE", "content": content});
        let append = || {
            std::fs::create_dir_all(path.parent().unwrap_or(&self.home))?;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            file.write_all(format!("{line}\n").as_bytes())
        };
        append().map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    fn hook(&mut self, event: &str, extra: Value) {
        let mut folders = vec![self.cwd.as_str()];
        folders.extend(self.add_dir.as_deref());
        let mut payload = json!({
            "artifactDirectoryPath": self.artifacts(),
            "conversationId": self.id,
            "cwd": self.cwd,
            "hookEventName": event,
            "lastUserInput": self.last_input,
            "modelName": self.model,
            "rootConversationId": self.id,
            "transcriptPath": self.transcript(),
            "workspacePaths": folders,
        });
        if let (Value::Object(payload), Value::Object(extra)) = (&mut payload, extra) {
            payload.extend(extra);
        }
        let tool = payload["toolCall"]["name"].as_str();
        for command in commands(&self.hooks, event, tool) {
            self.last_command = Some(Instant::now());
            if let Err(message) = send(&command, &payload.to_string()) {
                eprintln!("foundry-fake-agent: hook {event}: {message}");
            }
        }
    }

    fn status(&mut self, state: &str, pending: bool) {
        if self.status_line["enabled"] == false {
            return;
        }
        let Some(command) = command(&self.status_line) else {
            return;
        };
        let mut payload = json!({
            "cwd": self.cwd,
            "session_id": self.id,
            "conversation_id": self.id,
            "conversation_title": "Fake conversation",
            "transcript_path": format!(
                "~/.gemini/antigravity-cli/brain/{}/.system_generated/logs/transcript.jsonl",
                self.id
            ),
            "model": {
                "id": self.model,
                "display_name": self.model_name,
                "effort": self.model.rsplit('-').next(),
            },
            "workspace": {"current_dir": self.cwd, "project_dir": self.cwd},
            "version": self.version,
            "context_window": {
                "total_input_tokens": 32122,
                "total_output_tokens": 159,
                "context_window_size": 1_048_576,
                "used_percentage": 6.273_828_125,
                "remaining_percentage": 93.726_171_875,
                "current_usage": {
                    "input_tokens": 23956,
                    "output_tokens": 159,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0,
                },
            },
            "exceeds_200k_tokens": false,
            "product": "antigravity",
            "quota": QUOTA,
            "agent_state": state,
            "vcs": {"type": "git"},
            "cycle_mode": "accept-edits",
            "sandbox": {"enabled": false},
            "plan_tier": PLAN_TIER,
            "email": EMAIL,
            "terminal_width": 140,
        });
        if pending {
            payload["tool_confirmation_pending"] = true.into();
        }
        if let Some(last) = self.last_command {
            std::thread::sleep(STATUS_GAP.saturating_sub(last.elapsed()));
        }
        self.last_command = Some(Instant::now());
        if let Err(message) = send(&command, &payload.to_string()) {
            eprintln!("foundry-fake-agent: status line: {message}");
        }
    }
}

const RAN: &str = "Command exited with code 0.\n\nNo output from the command.";

fn typed_prompt() -> Result<Option<String>, String> {
    let _quiet = Quiet::new();
    print!("\x1b[?2004h");
    let _ = std::io::stdout().flush();
    loop {
        let line = read_prompt().ok_or("the input ended at a prompt")?;
        match line.trim() {
            "" => {}
            "/exit" => return Ok(None),
            _ => {
                say("");
                return Ok(Some(line));
            }
        }
    }
}

fn answer() -> Option<String> {
    let _quiet = Quiet::new();
    read_prompt()
}

fn command(entry: &Value) -> Option<String> {
    (entry["type"] == "command")
        .then(|| entry["command"].as_str().map(str::to_string))
        .flatten()
}

fn commands(hooks: &Value, event: &str, tool: Option<&str>) -> Vec<String> {
    let entries = hooks
        .as_object()
        .into_iter()
        .flat_map(|named| named.values())
        .filter_map(|events| events[event].as_array())
        .flatten();
    match tool {
        None => entries.filter_map(command).collect(),
        Some(tool) => entries
            .filter(|entry| entry["matcher"] == "*" || entry["matcher"] == tool)
            .filter_map(|entry| entry["hooks"].as_array())
            .flatten()
            .filter_map(command)
            .collect(),
    }
}
