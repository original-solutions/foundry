use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use serde_yaml_ng::Value as Yaml;

use super::{Quiet, new_session_id, read_prompt, say, set_flag, set_once};

const VERSION: &str = "1.0.116";
const BUILD: &str = "d45bc0d81417";
const SHELL_TOOL: &str = "run_terminal_command";
const QUESTION_TOOL: &str = "ask_user_question";
const SPAWN_TOOL: &str = "spawn_subagent";
const EMPTY_SIGN_IN: &str = "{}";
const ONE_SPELLING: [&str; 9] = [
    "backgroundTasks",
    "cancelTrigger",
    "cancelledBy",
    "isBackgrounded",
    "promptId",
    "sessionCrons",
    "toolInputTruncated",
    "toolResultTruncated",
    "workspaceRoot",
];

#[derive(Default)]
struct Cli {
    script: Option<PathBuf>,
    trust: bool,
    permission_mode: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    rules: Option<String>,
    resume: Option<String>,
    tools: Option<String>,
    disable_web_search: bool,
    no_memory: bool,
    no_subagents: bool,
    no_plan: bool,
    sandbox: Option<String>,
    version: bool,
    oauth: bool,
    device_auth: bool,
    words: Vec<String>,
}

impl Cli {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut cli = Cli::default();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--script" => set_once(&mut cli.script, flag, &mut args)?,
                "--trust" => set_flag(&mut cli.trust, flag)?,
                "--permission-mode" => set_once(&mut cli.permission_mode, flag, &mut args)?,
                "-m" => set_once(&mut cli.model, flag, &mut args)?,
                "--effort" => set_once(&mut cli.effort, flag, &mut args)?,
                "--rules" => set_once(&mut cli.rules, flag, &mut args)?,
                "--resume" => set_once(&mut cli.resume, flag, &mut args)?,
                "--tools" => set_once(&mut cli.tools, flag, &mut args)?,
                "--disable-web-search" => set_flag(&mut cli.disable_web_search, flag)?,
                "--no-memory" => set_flag(&mut cli.no_memory, flag)?,
                "--no-subagents" => set_flag(&mut cli.no_subagents, flag)?,
                "--no-plan" => set_flag(&mut cli.no_plan, flag)?,
                "--sandbox" => set_once(&mut cli.sandbox, flag, &mut args)?,
                "--version" => set_flag(&mut cli.version, flag)?,
                "--oauth" => set_flag(&mut cli.oauth, flag)?,
                "--device-auth" => set_flag(&mut cli.device_auth, flag)?,
                _ if flag.starts_with('-') => return Err(format!("unknown flag: {flag}")),
                _ => cli.words.push(flag.clone()),
            }
        }
        match cli.permission_mode.as_deref() {
            None | Some("default" | "bypassPermissions") => Ok(cli),
            Some(mode) => Err(format!("--permission-mode does not take {mode}")),
        }
    }

    fn launches(&self) -> bool {
        self.trust
            || self.permission_mode.is_some()
            || self.model.is_some()
            || self.effort.is_some()
            || self.rules.is_some()
            || self.resume.is_some()
            || self.tools.is_some()
            || self.disable_web_search
            || self.no_memory
            || self.no_subagents
            || self.no_plan
            || self.sandbox.is_some()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    WaitPrompt,
    WaitLine(String),
    Run(String),
    FailedTool(String),
    Approval(String),
    Question(Question),
    SpawnSubagent(String),
    Subagent(Subagent),
    Stop(Answer),
    Cancel,
    Fail(Failure),
    EndTurn,
    IdlePrompt,
    LateReport(Report),
    NewSession,
    SleepMs(u64),
    Print(String),
    PrintEnv(String),
    PrintArgs,
    PrintCwd,
    Exit(u8),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Run(String),
    FailedTool(String),
    Approval(String),
    Question(Question),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Report {
    Stop(Answer),
    Cancel,
    Fail(Failure),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    question: String,
    options: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subagent {
    subagent_type: String,
    tools: Vec<Action>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    last_assistant_message: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    error: String,
    message: String,
}

struct Script {
    version: String,
    login_is_cancelled: bool,
    steps: Vec<Step>,
}

impl Script {
    fn read(path: Option<&Path>) -> Result<Self, String> {
        let mut script = Script {
            version: VERSION.to_string(),
            login_is_cancelled: false,
            steps: Vec::new(),
        };
        if let Some(path) = path {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            script
                .fill(&text)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
        }
        Ok(script)
    }

    fn fill(&mut self, text: &str) -> Result<(), String> {
        let steps = match serde_yaml_ng::from_str(text).map_err(|e| e.to_string())? {
            Yaml::Mapping(mut mapping) => {
                if let Some(version) = mapping.remove("version") {
                    self.version = version.as_str().ok_or("version is not text")?.to_string();
                }
                if let Some(login) = mapping.remove("login") {
                    if login != "cancelled" {
                        return Err("login takes cancelled only".to_string());
                    }
                    self.login_is_cancelled = true;
                }
                let steps = mapping.remove("steps");
                if let Some((key, _)) = mapping.iter().next() {
                    return Err(format!("unknown key {key:?}"));
                }
                steps.unwrap_or(Yaml::Sequence(Vec::new()))
            }
            steps => steps,
        };
        self.steps = serde_yaml_ng::with::singleton_map_recursive::deserialize(steps)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

pub(crate) fn main(args: &[String]) -> Result<u8, String> {
    let mut cli = Cli::parse(args)?;
    let words = std::mem::take(&mut cli.words);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match (words.as_slice(), cli.oauth, cli.device_auth, cli.version) {
        (["login"], oauth, device_auth, false) if oauth != device_auth && !cli.launches() => {
            login(&cli)
        }
        ([], false, false, true) if !cli.launches() => {
            let version = Script::read(cli.script.as_deref())?.version;
            say(&format!("grok {version} ({BUILD})"));
            Ok(0)
        }
        ([], false, false, false) => session(cli, None),
        ([prompt], false, false, false) if prompt.contains(char::is_whitespace) => {
            session(cli, Some(prompt.to_string()))
        }
        _ => Err(format!("unknown command: grok {}", args.join(" "))),
    }
}

fn grok_home() -> Result<PathBuf, String> {
    match std::env::var_os("GROK_HOME") {
        Some(home) if !home.is_empty() => Ok(PathBuf::from(home)),
        _ => Err("GROK_HOME is not set".to_string()),
    }
}

fn is_signed_in(home: &Path) -> bool {
    std::fs::metadata(home.join("auth.json"))
        .is_ok_and(|file| file.len() > EMPTY_SIGN_IN.len() as u64)
}

fn login(cli: &Cli) -> Result<u8, String> {
    let script = Script::read(cli.script.as_deref())?;
    let home = grok_home()?;
    let id = new_session_id();
    if cli.oauth {
        say("Sign in at https://example.com/grok/oauth");
    } else {
        say(&format!(
            "Open https://example.com/grok/device and type {}",
            &id[..4]
        ));
    }
    if !script.login_is_cancelled {
        write_sign_in(&home, &json!({ "fake_sign_in": id }).to_string())?;
        return Ok(0);
    }
    if cli.oauth && !home.join("auth.json").exists() {
        write_sign_in(&home, EMPTY_SIGN_IN)?;
    }
    Ok(130)
}

fn write_sign_in(home: &Path, text: &str) -> Result<(), String> {
    let path = home.join("auth.json");
    let write = || {
        std::fs::create_dir_all(home)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(text.as_bytes())
    };
    write().map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HooksFile {
    hooks: BTreeMap<String, Vec<Group>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    hooks: Vec<Hook>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Hook {
    Command { command: String, timeout: u64 },
}

fn read_hooks(folder: &Path) -> Result<BTreeMap<String, Vec<Group>>, String> {
    let path = folder.join("foundry.json");
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    serde_json::from_slice::<HooksFile>(&text)
        .map(|file| file.hooks)
        .map_err(|e| format!("cannot parse {}: {e}", path.display()))
}

fn run_hook(folder: &Path, command: &str, timeout: u64, payload: &str) -> Result<(), String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(folder)
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot run sh: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let payload = payload.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
        });
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    loop {
        match child.try_wait().map_err(|e| format!("cannot wait: {e}"))? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(format!("the command {status}")),
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            None => break,
        }
    }
    let group = i32::try_from(child.id()).map_err(|e| format!("cannot stop the command: {e}"))?;
    killpg(Pid::from_raw(group), Signal::SIGKILL)
        .map_err(|e| format!("cannot stop the command: {e}"))?;
    child.wait().map_err(|e| format!("cannot wait: {e}"))?;
    Err(format!("the command ran past its timeout of {timeout} s"))
}

#[derive(Clone)]
struct Turn {
    session_id: String,
    prompt_id: String,
}

struct ToolUse {
    name: String,
    input: Value,
    id: String,
}

enum Next {
    Step,
    Close,
    Exit(u8),
}

struct Session {
    home: PathBuf,
    cwd: String,
    permission_mode: String,
    hooks: BTreeMap<String, Vec<Group>>,
    prompt: Option<String>,
    session_id: String,
    newest_prompt_id: Option<String>,
    turn: Option<Turn>,
    unreported: Option<Turn>,
    subagents: BTreeMap<String, String>,
    tools: u32,
}

fn session(cli: Cli, prompt: Option<String>) -> Result<u8, String> {
    if cli.script.is_none() {
        return Err("--script is required".to_string());
    }
    let script = Script::read(cli.script.as_deref())?;
    let home = grok_home()?;
    if !is_signed_in(&home) {
        return Err("a session needs a signed-in account".to_string());
    }
    let hooks = if cli.trust {
        read_hooks(&home.join("hooks"))?
    } else {
        BTreeMap::new()
    };
    let cwd = std::env::current_dir().map_err(|e| format!("cannot read the folder: {e}"))?;
    let mut session = Session {
        home,
        cwd: cwd.to_string_lossy().into_owned(),
        permission_mode: cli.permission_mode.unwrap_or("default".to_string()),
        hooks,
        prompt,
        session_id: cli.resume.unwrap_or_else(new_session_id),
        newest_prompt_id: None,
        turn: None,
        unreported: None,
        subagents: BTreeMap::new(),
        tools: 0,
    };
    session.log(&session.session_id, "session", &session.session_id)?;
    session.fire("SessionStart", json!({ "source": "new" }));
    for step in script.steps {
        match session.act(step)? {
            Next::Step => {}
            Next::Close => break,
            Next::Exit(code) => return Ok(code),
        }
    }
    session.close();
    Ok(0)
}

impl Session {
    fn act(&mut self, step: Step) -> Result<Next, String> {
        match step {
            Step::WaitPrompt => return self.wait_prompt(),
            Step::WaitLine(start) => loop {
                let line = answer().ok_or("the input ended at a line")?;
                say(&format!("LINE={}", Value::from(line.as_str())));
                if line.starts_with(&start) {
                    break;
                }
            },
            Step::Run(command) => self.main_tool("run", Action::Run(command))?,
            Step::FailedTool(name) => self.main_tool("failed_tool", Action::FailedTool(name))?,
            Step::Approval(command) => self.main_tool("approval", Action::Approval(command))?,
            Step::Question(question) => self.main_tool("question", Action::Question(question))?,
            Step::SpawnSubagent(kind) => self.spawn_subagent(kind)?,
            Step::Subagent(Subagent {
                subagent_type,
                tools,
            }) => {
                if !self.subagents.contains_key(&subagent_type) {
                    return Err(format!("no subagent {subagent_type} was started"));
                }
                for tool in tools {
                    self.tool(Some(&subagent_type), tool)?;
                }
            }
            Step::Stop(answer) => self.report("stop", Report::Stop(answer))?,
            Step::Cancel => self.report("cancel", Report::Cancel)?,
            Step::Fail(failure) => self.report("fail", Report::Fail(failure))?,
            Step::EndTurn => self.unreported = Some(self.end_turn("end_turn")?),
            Step::IdlePrompt => {
                self.unreported = self.turn.take().or(self.unreported.take());
                self.notify("idle_prompt", "Grok is waiting for a prompt.");
            }
            Step::LateReport(report) => {
                let turn = self.unreported.take();
                let turn = turn.ok_or("late_report needs a turn that sent no report")?;
                self.send_report(&turn, report)?;
            }
            Step::NewSession => {
                if self.turn.is_some() {
                    return Err("new_session inside a turn".to_string());
                }
                self.new_session()?;
            }
            Step::SleepMs(ms) => std::thread::sleep(Duration::from_millis(ms)),
            Step::Print(text) => say(&text),
            Step::PrintEnv(name) => match std::env::var(&name) {
                Ok(value) => say(&format!("{name}={value}")),
                Err(_) => say(&format!("{name} unset")),
            },
            Step::PrintCwd => {
                let cwd = std::env::current_dir().unwrap_or_default();
                say(&format!("CWD={}", cwd.display()));
            }
            Step::PrintArgs => {
                for arg in std::env::args().skip(1) {
                    say(&format!("ARG={arg}"));
                }
            }
            Step::Exit(code) => return Ok(Next::Exit(code)),
        }
        Ok(Next::Step)
    }

    fn wait_prompt(&mut self) -> Result<Next, String> {
        if self.turn.is_some() {
            return Err("wait_prompt inside a turn".to_string());
        }
        let prompt = match self.prompt.take() {
            Some(prompt) => prompt,
            None => match self.typed_prompt()? {
                Some(prompt) => prompt,
                None => return Ok(Next::Close),
            },
        };
        say(&format!("PROMPT={}", Value::from(prompt.as_str())));
        let turn = Turn {
            session_id: self.session_id.clone(),
            prompt_id: new_session_id(),
        };
        self.log(&turn.session_id, "user", &prompt)?;
        self.fire(
            "UserPromptSubmit",
            json!({ "prompt": prompt, "promptId": turn.prompt_id }),
        );
        self.newest_prompt_id = Some(turn.prompt_id.clone());
        self.turn = Some(turn);
        Ok(Next::Step)
    }

    fn typed_prompt(&mut self) -> Result<Option<String>, String> {
        let _quiet = Quiet::new();
        print!("\x1b[?2004h");
        let _ = std::io::stdout().flush();
        loop {
            let line = read_prompt().ok_or("the input ended at a prompt")?;
            match line.trim() {
                "" => {}
                "/new" | "/clear" => self.new_session()?,
                "/quit" => return Ok(None),
                _ => {
                    say("");
                    return Ok(Some(line));
                }
            }
        }
    }

    fn new_session(&mut self) -> Result<(), String> {
        self.session_id = new_session_id();
        self.newest_prompt_id = None;
        self.log(&self.session_id, "session", &self.session_id)
    }

    fn end_turn(&mut self, step: &str) -> Result<Turn, String> {
        self.turn
            .take()
            .ok_or_else(|| format!("{step} needs a turn"))
    }

    fn report(&mut self, step: &str, report: Report) -> Result<(), String> {
        let turn = self.end_turn(step)?;
        self.send_report(&turn, report)
    }

    fn send_report(&self, turn: &Turn, report: Report) -> Result<(), String> {
        let (event, own) = match report {
            Report::Stop(Answer {
                last_assistant_message: text,
            }) => {
                self.log(&turn.session_id, "assistant", &text)?;
                say(&text);
                ("Stop", stop_fields("end_turn", &text))
            }
            Report::Cancel => (
                "StopCancelled",
                json!({
                    "reason": "user_interrupt",
                    "cancelTrigger": "ctrl_c",
                    "cancelledBy": "user",
                }),
            ),
            Report::Fail(Failure { error, message }) => {
                self.log(&turn.session_id, "error", &message)?;
                say(&message);
                (
                    "StopFailure",
                    json!({
                        "error": error,
                        "errorDetails": message,
                        "lastAssistantMessage": message,
                    }),
                )
            }
        };
        let own = with(own, json!({ "promptId": turn.prompt_id }));
        self.fire_from(&turn.session_id, event, own);
        Ok(())
    }

    fn close(&self) {
        let mut last = stop_fields("shutdown", "");
        if let Some(id) = &self.newest_prompt_id {
            last["promptId"] = json!(id);
        }
        self.fire("Stop", last);
        self.fire("SessionEnd", json!({ "reason": "shutdown" }));
    }

    fn main_tool(&mut self, step: &str, tool: Action) -> Result<(), String> {
        if self.turn.is_none() {
            return Err(format!("{step} needs a turn"));
        }
        self.tool(None, tool)
    }

    fn tool(&mut self, subagent: Option<&str>, tool: Action) -> Result<(), String> {
        match tool {
            Action::Run(command) => {
                let tool = self.open_tool(subagent, SHELL_TOOL, shell_input(&command), &command)?;
                self.end_tool(subagent, tool, self.shell_result(&command));
            }
            Action::Approval(command) => {
                let tool = self.open_tool(subagent, SHELL_TOOL, shell_input(&command), &command)?;
                self.request(&format!("Allow this command? {command}"))?;
                self.end_tool(subagent, tool, self.shell_result(&command));
            }
            Action::FailedTool(name) => {
                let tool = self.open_tool(subagent, &name, json!({}), &name)?;
                let failed = json!({
                    "durationMs": 1,
                    "error": format!("the tool {name} did not start"),
                });
                self.fire_tool(subagent, "PostToolUseFailure", &tool, failed);
            }
            Action::Question(Question { question, options }) => {
                let input = json!({ "questions": [{ "question": question, "options": options }] });
                let tool = self.open_tool(subagent, QUESTION_TOOL, input, &question)?;
                self.notify("elicitation_dialog", "Grok has a question for you.");
                say(&format!("{question} [{}]", options.join(" / ")));
                let answer = answer().ok_or("the input ended at a question")?;
                self.end_tool(subagent, tool, json!({ "answer": answer }));
            }
        }
        Ok(())
    }

    fn spawn_subagent(&mut self, kind: String) -> Result<(), String> {
        if self.turn.is_none() {
            return Err("spawn_subagent needs a turn".to_string());
        }
        let input = json!({ "subagent_type": kind, "description": "A fake subagent" });
        let tool = self.open_tool(None, SPAWN_TOOL, input, &kind)?;
        if self.permission_mode == "default" {
            self.request(&format!("Start this subagent? {kind}"))?;
        }
        let id = new_session_id();
        self.log(&id, "session", &id)?;
        self.end_tool(None, tool, json!({ "subagent_type": kind }));
        self.subagents.insert(kind, id);
        Ok(())
    }

    fn request(&self, shown: &str) -> Result<(), String> {
        self.notify("permission_prompt", "Grok needs your approval.");
        say(shown);
        let answer = answer().ok_or("the input ended at an approval")?;
        if matches!(answer.trim(), "y" | "yes") {
            Ok(())
        } else {
            Err("the approval was not answered with y or yes".to_string())
        }
    }

    fn open_tool(
        &mut self,
        subagent: Option<&str>,
        name: &str,
        input: Value,
        content: &str,
    ) -> Result<ToolUse, String> {
        self.tools += 1;
        let tool = ToolUse {
            name: name.to_string(),
            input,
            id: format!("call-{}-{}", new_session_id(), self.tools),
        };
        self.log(self.id_of(subagent), "tool", content)?;
        self.fire_tool(subagent, "PreToolUse", &tool, json!({}));
        Ok(tool)
    }

    fn end_tool(&self, subagent: Option<&str>, tool: ToolUse, result: Value) {
        let ended = json!({
            "durationMs": 1,
            "isBackgrounded": false,
            "toolResult": result,
            "toolResultTruncated": false,
        });
        self.fire_tool(subagent, "PostToolUse", &tool, ended);
    }

    fn fire_tool(&self, subagent: Option<&str>, event: &str, tool: &ToolUse, more: Value) {
        let mut own = json!({
            "toolName": tool.name,
            "toolInput": tool.input,
            "toolInputTruncated": false,
            "toolUseId": tool.id,
        });
        if let Some(kind) = subagent {
            own["subagentType"] = json!(kind);
        }
        self.fire_from(self.id_of(subagent), event, with(own, more));
    }

    fn id_of(&self, subagent: Option<&str>) -> &str {
        subagent
            .and_then(|kind| self.subagents.get(kind))
            .unwrap_or(&self.session_id)
    }

    fn shell_result(&self, command: &str) -> Value {
        json!({
            "command": command,
            "current_dir": self.cwd,
            "description": "A fake command",
            "exit_code": 0,
            "output": [],
            "output_file": self.home.join("fake-output.log"),
            "output_for_prompt": "(no output)",
            "signal": null,
            "timed_out": false,
            "total_bytes": 0,
            "truncated": false,
            "type": "Bash",
        })
    }

    fn notify(&self, kind: &str, message: &str) {
        self.fire(
            "Notification",
            json!({ "notificationType": kind, "message": message, "level": "info" }),
        );
    }

    fn fire(&self, event: &str, own: Value) {
        self.fire_from(&self.session_id, event, own);
    }

    fn fire_from(&self, session_id: &str, event: &str, own: Value) {
        let mut fields = json!({
            "cwd": self.cwd,
            "permissionMode": self.permission_mode,
            "sessionId": session_id,
            "timestamp": timestamp(),
            "workspaceRoot": self.cwd,
        });
        if event != "SessionStart" || cfg!(target_os = "macos") {
            fields["transcriptPath"] = json!(self.transcript(session_id));
        }
        let mut payload = in_both_spellings(with(fields, own));
        payload.insert("hookEventName".to_string(), json!(&snake(event)[1..]));
        payload.insert("hook_event_name".to_string(), json!(event));
        let payload = Value::Object(payload).to_string();
        let groups = self.hooks.get(event).into_iter().flatten();
        for Hook::Command { command, timeout } in groups.flat_map(|group| &group.hooks) {
            if let Err(message) = run_hook(&self.home.join("hooks"), command, *timeout, &payload) {
                eprintln!("foundry-fake-agent: hook {event}: {message}");
            }
        }
    }

    fn transcript(&self, session_id: &str) -> PathBuf {
        self.home
            .join("sessions")
            .join(session_id)
            .join("transcript.jsonl")
    }

    fn log(&self, session_id: &str, kind: &str, content: &str) -> Result<(), String> {
        let path = self.transcript(session_id);
        let write = || {
            std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            writeln!(file, "{}", json!({ "type": kind, "content": content }))
        };
        write().map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

fn answer() -> Option<String> {
    let _quiet = Quiet::new();
    read_prompt()
}

fn shell_input(command: &str) -> Value {
    json!({ "command": command, "description": "A fake command" })
}

fn stop_fields(reason: &str, text: &str) -> Value {
    json!({
        "backgroundTasks": [],
        "lastAssistantMessage": text,
        "reason": reason,
        "sessionCrons": [],
        "stopHookActive": false,
    })
}

fn with(fields: Value, more: Value) -> Value {
    match (fields, more) {
        (Value::Object(mut fields), Value::Object(more)) => {
            fields.extend(more);
            Value::Object(fields)
        }
        (fields, _) => fields,
    }
}

fn in_both_spellings(fields: Value) -> Map<String, Value> {
    let mut both = Map::new();
    for (key, value) in fields.as_object().into_iter().flatten() {
        if key == "toolResult" {
            both.insert("tool_response".to_string(), value.clone());
        } else if !ONE_SPELLING.contains(&key.as_str()) {
            both.insert(snake(key), value.clone());
        }
        both.insert(key.clone(), value.clone());
    }
    both
}

fn snake(name: &str) -> String {
    let mut snake = String::new();
    for letter in name.chars() {
        if letter.is_ascii_uppercase() {
            snake.push('_');
        }
        snake.push(letter.to_ascii_lowercase());
    }
    snake
}

fn timestamp() -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let (year, month, day) = date(since.as_secs() / 86_400);
    let second = since.as_secs() % 86_400;
    let fraction = if cfg!(target_os = "macos") {
        format!("{:06}", since.subsec_micros())
    } else {
        format!("{:09}", since.subsec_nanos())
    };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{fraction}+00:00",
        second / 3_600,
        second / 60 % 60,
        second % 60,
    )
}

fn date(mut days: u64) -> (u64, usize, u64) {
    let is_leap =
        |year: u64| year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
    let mut year = 1970;
    while days >= 365 + u64::from(is_leap(year)) {
        days -= 365 + u64::from(is_leap(year));
        year += 1;
    }
    let february = 28 + u64::from(is_leap(year));
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    (year, month, days + 1)
}

#[cfg(test)]
mod tests {
    use super::date;

    #[test]
    fn a_day_since_1970_has_its_date() {
        for (days, expected) in [
            (0, (1970, 1, 1)),
            (10956, (1999, 12, 31)),
            (11016, (2000, 2, 29)),
            (11017, (2000, 3, 1)),
            (20815, (2026, 12, 28)),
            (20819, (2027, 1, 1)),
            (47540, (2100, 2, 28)),
            (47541, (2100, 3, 1)),
        ] {
            assert_eq!(date(days), expected);
        }
    }
}
