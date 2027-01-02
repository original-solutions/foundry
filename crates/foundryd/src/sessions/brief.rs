//! What a session is for and what it is doing, read from its hooks' payloads: the first prompt
//! it was given, the newest prompt, tool call or question, what Claude said at the end of its
//! last turn, and the trail of every step it took,
//! the newest [`TRAIL_LONGEST`] of them. Kept in memory for the session's life and never written
//! to a record, so it does not sync and does not outlive the daemon.
//!
//! Prompts and commands can hold anything a person typed, so every text is cut to one short
//! line, the secrets this daemon knows are hidden, and so are any word shaped like a token and
//! the password of any URL.

use std::collections::VecDeque;

use ring::digest::{SHA256, digest};
use serde::Serialize;

use super::state::Hook;
use crate::secrets::{HIDDEN_UNREADABLE, redact};

/// The longest text kept, in characters, before an ellipsis.
const LONGEST: usize = 120;
/// The shortest run of letters, digits, `-` and `_` taken for a token when it mixes letters and
/// digits.
const TOKEN_LENGTH: usize = 24;
/// The longest answer kept, in characters, before an ellipsis: enough to read, not a document.
pub const SAID_LONGEST: usize = 600;
/// The most steps a trail keeps; past it, the oldest go.
pub const TRAIL_LONGEST: usize = 200;
pub const MESSAGE_LONGEST: usize = 4_000;
pub const ERROR_LONGEST: usize = 1_000;
/// What a hidden secret or token shows as.
pub const HIDDEN: &str = "•••";

/// A session's brief, as the UI is sent it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Brief {
    /// The first prompt since the session started, was cleared or resumed another conversation,
    /// slash commands left out.
    pub title: Option<String>,
    /// The newest step of the turn, until the turn ends.
    pub now: Option<Step>,
    /// What Claude said when its last turn ended, its lines kept, until the next prompt. Left
    /// out when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub said: Option<String>,
    /// Every step it took, oldest first, in the order its hooks arrived. Served on its own, so
    /// the briefs of a busy fleet stay small.
    #[serde(skip)]
    pub trail: VecDeque<Mark>,
}

/// One step on a session's trail, and when its hook arrived, in milliseconds since the Unix
/// epoch. The time is for showing; the trail's order is the order the hooks arrived in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Mark {
    pub kind: StepKind,
    pub text: String,
    /// The tool's name as Claude Code gives it, on a tool step only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tool: Option<String>,
    pub at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub outcome: Option<Outcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub said: Option<String>,
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub call: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Step {
    pub kind: StepKind,
    /// The step as one line, for showing.
    pub text: String,
    /// The tool's name as Claude Code gives it, on a tool step only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tool: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// A prompt was submitted.
    Prompt,
    /// A tool is about to run.
    Tool,
    /// Claude Code asks the person something, as its notification says.
    Ask,
    /// The turn ended. Only on a trail, with no text.
    Done,
}

impl Brief {
    /// The brief as it is served: its title and newest step, without the trail, which is
    /// served on its own.
    pub fn summary(&self) -> Brief {
        Brief {
            title: self.title.clone(),
            now: self.now.clone(),
            said: self.said.clone(),
            trail: VecDeque::new(),
        }
    }

    /// Takes in one hook payload that arrived at `at`, in milliseconds since the Unix epoch,
    /// with what `hides` knows hidden.
    #[cfg(test)]
    pub fn note(&mut self, payload: &serde_json::Value, hides: &impl Hides, at: u64) -> Counts {
        self.take(Arrival::read(payload, hides), at)
    }

    pub fn take(&mut self, arrival: Arrival, at: u64) -> Counts {
        match arrival {
            Arrival::Nothing => {}
            Arrival::Cleared => {
                self.title = None;
                self.now = None;
                self.said = None;
            }
            Arrival::Prompt { title, step } => {
                if self.title.is_none() {
                    self.title = title;
                }
                self.now = step.clone();
                self.said = None;
                self.push(step, None, at);
            }
            Arrival::Tool { step, call } => {
                self.now = step.clone();
                if call.is_none() || self.trail.iter().all(|mark| mark.call != call) {
                    self.push(step, call, at);
                }
            }
            Arrival::Ask(step) => {
                self.now = step.clone();
                self.push(step, None, at);
            }
            Arrival::Ended {
                said,
                whole,
                failed,
                silent,
            } => {
                self.now = None;
                if !silent {
                    self.said = said;
                }
                let done = Step {
                    kind: StepKind::Done,
                    text: String::new(),
                    tool: None,
                };
                self.push(Some(done), None, at);
                if let Some(mark) = self.trail.back_mut() {
                    mark.said = whole;
                    mark.outcome = failed.then_some(Outcome::Failed);
                }
            }
            Arrival::Over => self.now = None,
            Arrival::Failed(failure) => return self.fail(failure),
        }
        Counts::Yes
    }

    fn push(&mut self, step: Option<Step>, call: Option<u64>, at: u64) {
        let Some(Step { kind, text, tool }) = step else {
            return;
        };
        if self.trail.len() == TRAIL_LONGEST {
            self.trail.pop_front();
        }
        self.trail.push_back(Mark {
            kind,
            text,
            tool,
            at,
            outcome: None,
            code: None,
            error: None,
            said: None,
            call,
        });
    }

    fn fail(&mut self, failure: Failure) -> Counts {
        let done = self.trail.iter().rposition(|m| m.kind == StepKind::Done);
        let step = failure
            .call
            .and_then(|call| self.trail.iter().position(|m| m.call == Some(call)));
        if let Some(mark) = step.and_then(|at| self.trail.get_mut(at))
            && mark.outcome.is_none()
        {
            mark.outcome = Some(match failure.stopped {
                true => Outcome::Stopped,
                false => Outcome::Failed,
            });
            mark.code = failure.code;
            mark.error = failure
                .error
                .filter(|_| mark.tool.as_deref().is_some_and(is_command));
        }
        let running = self
            .trail
            .iter()
            .skip(done.map_or(0, |done| done + 1))
            .any(|m| matches!(m.kind, StepKind::Prompt | StepKind::Tool));
        match step {
            _ if failure.stopped => Counts::No,
            Some(step) if done.is_some_and(|done| done > step) => Counts::No,
            Some(_) => Counts::Yes,
            None if running => Counts::Yes,
            None if done.is_some() => Counts::No,
            None => Counts::UnlessIdle,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counts {
    Yes,
    No,
    UnlessIdle,
}

pub trait Hides {
    fn hidden(&self, text: &str) -> Option<String>;
}

pub enum Arrival {
    Nothing,
    Cleared,
    Prompt {
        title: Option<String>,
        step: Option<Step>,
    },
    Tool {
        step: Option<Step>,
        call: Option<u64>,
    },
    Ask(Option<Step>),
    Ended {
        said: Option<String>,
        whole: Option<String>,
        failed: bool,
        silent: bool,
    },
    Over,
    Failed(Failure),
}

pub struct Failure {
    call: Option<u64>,
    stopped: bool,
    code: Option<i32>,
    error: Option<String>,
}

impl Arrival {
    pub fn read(payload: &serde_json::Value, hides: &impl Hides) -> Self {
        let field = |name: &str| payload.get(name).and_then(|v| v.as_str());
        let step = |kind, text: &str| {
            let text = line(text, hides);
            (!text.is_empty()).then_some(Step {
                kind,
                text,
                tool: None,
            })
        };
        match Hook::from_name(field("hook_event_name").unwrap_or_default()) {
            // `/clear` and `/resume` both put another conversation in the same session.
            Hook::SessionStart if matches!(field("source"), Some("clear" | "resume")) => {
                Self::Cleared
            }
            Hook::UserPromptSubmit => {
                let prompt = field("prompt").unwrap_or_default();
                let step = step(StepKind::Prompt, prompt);
                let title = step
                    .as_ref()
                    .map(|step| step.text.clone())
                    .filter(|text| text != HIDDEN_UNREADABLE)
                    .filter(|_| !prompt.trim_start().starts_with('/'));
                Self::Prompt { title, step }
            }
            Hook::PreToolUse => Self::Tool {
                step: step(StepKind::Tool, &tool(payload)).map(|step| Step {
                    tool: field("tool_name").map(|name| name_of(name, hides)),
                    ..step
                }),
                call: call_of(payload),
            },
            Hook::PostToolUseFailure => Self::Failed(Failure::read(payload, hides)),
            Hook::Notification => match field("message") {
                Some(message) => Self::Ask(step(StepKind::Ask, message)),
                None => Self::Nothing,
            },
            ended @ (Hook::Stop | Hook::StopFailure) => {
                let text = field("last_assistant_message").and_then(|text| block(text, hides));
                Self::Ended {
                    said: text.as_deref().and_then(said),
                    whole: text.as_deref().and_then(whole),
                    failed: ended == Hook::StopFailure,
                    silent: false,
                }
            }
            Hook::SessionEnd => Self::Over,
            _ => Self::Nothing,
        }
    }
}

impl Failure {
    fn read(payload: &serde_json::Value, hides: &impl Hides) -> Self {
        let stopped = payload["is_interrupt"].as_bool().unwrap_or(false);
        let arrived = payload["error"].as_str().filter(|_| !stopped);
        Self {
            call: call_of(payload),
            stopped,
            code: arrived.and_then(exit_code),
            error: arrived
                .filter(|_| payload["tool_name"].as_str().is_none_or(is_command))
                .and_then(|error| block(error, hides))
                .map(|error| last(&error, ERROR_LONGEST))
                .filter(|error| !error.trim().is_empty()),
        }
    }
}

fn is_command(tool: &str) -> bool {
    matches!(tool, "Bash" | "run_terminal_command")
}

fn exit_code(error: &str) -> Option<i32> {
    let rest = error.strip_prefix("Exit code ")?;
    let digits = rest.strip_prefix('-').unwrap_or(rest);
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    rest[..rest.len() - digits.len() + end].parse().ok()
}

fn call_of(payload: &serde_json::Value) -> Option<u64> {
    let id = payload["tool_use_id"]
        .as_str()
        .filter(|id| !id.is_empty())?;
    let hash = digest(&SHA256, id.as_bytes());
    let first = hash.as_ref().first_chunk::<8>()?;
    Some(u64::from_be_bytes(*first))
}

fn last(text: &str, longest: usize) -> String {
    let skip = text.chars().count().saturating_sub(longest);
    text.chars().skip(skip).collect()
}

fn name_of(name: &str, hides: &impl Hides) -> String {
    hides
        .hidden(&plain(name))
        .unwrap_or_else(|| HIDDEN_UNREADABLE.to_owned())
}

fn line(text: &str, hides: &impl Hides) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let Some(text) = cleaned(text, hides) else {
        return HIDDEN_UNREADABLE.to_owned();
    };
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match hides.hidden(&line) {
        Some(line) => cut_line(&tokens_hidden(&line)),
        None => HIDDEN_UNREADABLE.to_owned(),
    }
}

fn block(text: &str, hides: &impl Hides) -> Option<String> {
    Some(tokens_hidden(&cleaned(text, hides)?).replace('\t', " "))
}

fn cleaned(text: &str, hides: &impl Hides) -> Option<String> {
    hides.hidden(&plain(&hides.hidden(text)?))
}

fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let taken = escape_length(rest).unwrap_or(c.len_utf8());
        if !c.is_control() || matches!(c, '\n' | '\t') {
            plain.push(c);
        }
        rest = &rest[taken..];
    }
    plain
}

fn escape_length(text: &str) -> Option<usize> {
    let (body, string) = if let Some(rest) = text.strip_prefix('\u{1b}') {
        match rest.chars().next()? {
            '[' => (&rest[1..], false),
            ']' | 'P' | 'X' | '^' | '_' => (&rest[1..], true),
            _ => {
                let end = rest.find(|c: char| !('\u{20}'..='\u{2f}').contains(&c))?;
                let whole = matches!(rest[end..].chars().next()?, '\u{30}'..='\u{7e}');
                return whole.then_some(1 + end + 1);
            }
        }
    } else if let Some(rest) = text.strip_prefix('\u{9b}') {
        (rest, false)
    } else {
        let rest = text.strip_prefix(['\u{90}', '\u{98}', '\u{9d}', '\u{9e}', '\u{9f}'])?;
        (rest, true)
    };
    let before = text.len() - body.len();
    if !string {
        let end = body.find(|c: char| !('\u{20}'..='\u{3f}').contains(&c))?;
        let whole = matches!(body[end..].chars().next()?, '\u{40}'..='\u{7e}');
        return Some(before + end + usize::from(whole));
    }
    let end = body.find(['\u{7}', '\u{9c}', '\u{1b}', '\n'])?;
    let close = ["\u{7}", "\u{9c}", "\u{1b}\\"]
        .into_iter()
        .find(|close| body[end..].starts_with(close))?;
    Some(before + end + close.len())
}

/// A tool call as one line: the tool and what it acts on, a path shown from the session's
/// folder.
fn tool(payload: &serde_json::Value) -> String {
    let name = payload
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("tool");
    let cwd = payload.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
    let path = |p: &str| {
        let inside = p
            .strip_prefix(cwd)
            .filter(|_| !cwd.is_empty())
            .and_then(|rest| rest.strip_prefix('/'));
        inside.unwrap_or(p).to_string()
    };
    let detail = payload
        .get("tool_input")
        .and_then(|input| acts_on(name, input))
        .map(|on| match name {
            "Bash" | "run_terminal_command" => format!("$ {on}"),
            "Grep" | "Glob" => format!("{name} {on}"),
            "WebFetch" => format!("Fetch {on}"),
            "WebSearch" => format!("Search {on}"),
            "Task" | "Agent" => format!("Agent: {on}"),
            _ => format!("{name} {}", path(on)),
        });
    detail.unwrap_or_else(|| name.to_string())
}

/// What the tool `name` acts on, from its `input`: a `Bash` command, a `Grep` or `Glob`
/// pattern, a `WebFetch` URL, a `WebSearch` query, an agent's description, or else the file,
/// notebook or path any other tool names. `None` when the input holds none of those.
pub(super) fn acts_on<'a>(name: &str, input: &'a serde_json::Value) -> Option<&'a str> {
    let field = |key: &str| input.get(key).and_then(|v| v.as_str());
    match name {
        "Bash" | "run_terminal_command" => field("command"),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        "Task" | "Agent" => field("description"),
        _ => field("file_path")
            .or_else(|| field("notebook_path"))
            .or_else(|| field("path")),
    }
}

/// `text` on one line, with `secrets`, token-shaped words and the password of any URL hidden,
/// then cut to [`LONGEST`]. Hidden before the cut, so a cut never leaves part of a secret with
/// nothing left to mark it as one.
pub fn shown(text: &str, secrets: &[&str]) -> String {
    let line = redact(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    cut_line(&tokens_hidden(&each_hidden(line, secrets)))
}

fn each_hidden(mut text: String, secrets: &[&str]) -> String {
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        text = text.replace(secret, HIDDEN);
    }
    text
}

fn cut_line(line: &str) -> String {
    if line.chars().count() <= LONGEST {
        return line.to_owned();
    }
    let cut: String = line.chars().take(LONGEST - 1).collect();
    format!("{}…", cut.trim_end())
}

fn said(text: &str) -> Option<String> {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        if !(line.is_empty() && lines.last().is_none_or(|l| l.is_empty())) {
            lines.push(line);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let text = lines.join("\n");
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= SAID_LONGEST {
        return Some(text);
    }
    let cut: String = text.chars().take(SAID_LONGEST - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

fn whole(text: &str) -> Option<String> {
    let text = text.trim_end().trim_start_matches('\n');
    if text.is_empty() {
        return None;
    }
    let first: String = text.chars().take(MESSAGE_LONGEST).collect();
    Some(match first.len() < text.len() {
        true => format!("{first}…"),
        false => first,
    })
}

/// `text` with each run of letters, digits, `-` and `_` that is at least [`TOKEN_LENGTH`] long
/// and mixes letters and digits hidden: API keys, bearer tokens and hashes look like that, words
/// and paths do not.
pub(crate) fn tokens_hidden(text: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let letters = run.chars().any(|c| c.is_ascii_alphabetic());
        let digits = run.chars().any(|c| c.is_ascii_digit());
        if run.len() >= TOKEN_LENGTH && letters && digits {
            out.push_str(HIDDEN);
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if word(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

#[cfg(test)]
impl<const N: usize> Hides for [&str; N] {
    fn hidden(&self, text: &str) -> Option<String> {
        Some(each_hidden(redact(text), self))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn noted(payloads: &[serde_json::Value]) -> Brief {
        let mut brief = Brief::default();
        for p in payloads {
            brief.note(p, &["sk-gateway"], 0);
        }
        brief
    }

    fn prompt(text: &str) -> serde_json::Value {
        json!({"hook_event_name": "UserPromptSubmit", "prompt": text})
    }

    fn tool_use(name: &str, input: serde_json::Value) -> serde_json::Value {
        json!({"hook_event_name": "PreToolUse", "cwd": "/w/tidy", "tool_name": name, "tool_input": input})
    }

    fn now(brief: &Brief) -> Option<(StepKind, &str)> {
        brief.now.as_ref().map(|s| (s.kind, s.text.as_str()))
    }

    #[test]
    fn the_first_prompt_is_the_title_and_the_newest_is_now() {
        let brief = noted(&[
            prompt("fix the login\nbug please"),
            prompt("and add a test"),
        ]);
        assert_eq!(brief.title.as_deref(), Some("fix the login bug please"));
        assert_eq!(now(&brief), Some((StepKind::Prompt, "and add a test")));
    }

    #[test]
    fn a_command_grok_runs_reads_as_one_bash_runs() {
        let input = json!({"command": "cargo test", "description": "Runs them"});
        for name in ["Bash", "run_terminal_command"] {
            let brief = noted(&[tool_use(name, input.clone())]);
            assert_eq!(
                now(&brief),
                Some((StepKind::Tool, "$ cargo test")),
                "{name}"
            );
        }
    }

    #[test]
    fn a_slash_command_is_never_the_title() {
        let brief = noted(&[prompt("/model opus"), prompt("tidy the readme")]);
        assert_eq!(brief.title.as_deref(), Some("tidy the readme"));
    }

    #[test]
    fn clear_and_resume_forget_the_conversation_and_other_session_starts_do_not() {
        let start = |source| json!({"hook_event_name": "SessionStart", "source": source});
        let brief = noted(&[prompt("one"), start("compact"), start("startup")]);
        assert_eq!(brief.title.as_deref(), Some("one"));
        assert_eq!(now(&brief), Some((StepKind::Prompt, "one")));
        // `/clear` and `/resume` both leave the conversation the title names.
        for source in ["clear", "resume"] {
            let brief = noted(&[prompt("one"), start(source)]);
            assert_eq!((brief.title, brief.now), (None, None), "{source}");
            let brief = noted(&[prompt("one"), stop("Done."), start(source)]);
            assert_eq!(brief.said, None, "{source}");
            let brief = noted(&[prompt("one"), start(source), prompt("two")]);
            assert_eq!(brief.title.as_deref(), Some("two"), "{source}");
        }
    }

    #[test]
    fn a_tool_call_names_the_tool_and_what_it_acts_on() {
        let cases = [
            (
                tool_use("Edit", json!({"file_path": "/w/tidy/README.md"})),
                "Edit README.md",
            ),
            (
                tool_use("Read", json!({"file_path": "/elsewhere/x.rs"})),
                "Read /elsewhere/x.rs",
            ),
            (
                tool_use("Bash", json!({"command": "npm test\n  -- --watch"})),
                "$ npm test -- --watch",
            ),
            (
                tool_use("Grep", json!({"pattern": "fn main"})),
                "Grep fn main",
            ),
            (
                tool_use("WebFetch", json!({"url": "https://example.com/a"})),
                "Fetch https://example.com/a",
            ),
            (
                tool_use("Task", json!({"description": "find the bug"})),
                "Agent: find the bug",
            ),
            (tool_use("TodoWrite", json!({"todos": []})), "TodoWrite"),
            (json!({"hook_event_name": "PreToolUse"}), "tool"),
        ];
        for (payload, want) in cases {
            assert_eq!(now(&noted(&[payload])), Some((StepKind::Tool, want)));
        }
    }

    #[test]
    fn a_notification_is_an_ask_and_the_end_of_a_turn_clears_now() {
        let ask = json!({"hook_event_name": "Notification", "message": "Claude needs your permission to use Bash"});
        let brief = noted(&[prompt("go"), ask.clone()]);
        assert_eq!(
            now(&brief),
            Some((StepKind::Ask, "Claude needs your permission to use Bash"))
        );
        let stop = json!({"hook_event_name": "Stop"});
        let brief = noted(&[prompt("go"), ask, stop]);
        assert_eq!(brief.now, None);
        assert_eq!(brief.title.as_deref(), Some("go"));
    }

    fn stop(said: &str) -> serde_json::Value {
        json!({"hook_event_name": "Stop", "last_assistant_message": said})
    }

    #[test]
    fn the_end_of_a_turn_keeps_what_claude_said_until_the_next_prompt() {
        let brief = noted(&[prompt("go"), stop("Done.\n\n\n\nAll   tests pass.  \n")]);
        assert_eq!(brief.said.as_deref(), Some("Done.\n\nAll   tests pass."));
        let brief = noted(&[prompt("go"), stop("Done."), prompt("next")]);
        assert_eq!(brief.said, None);
        let start = json!({"hook_event_name": "SessionStart", "source": "clear"});
        assert_eq!(noted(&[prompt("go"), stop("Done."), start]).said, None);
        let end = json!({"hook_event_name": "SessionEnd"});
        let brief = noted(&[prompt("go"), stop("Done."), end]);
        assert_eq!(brief.said.as_deref(), Some("Done."));
        let blank = noted(&[prompt("go"), json!({"hook_event_name": "Stop"})]);
        assert_eq!(blank.said, None);
        assert_eq!(noted(&[prompt("go"), stop("  \n ")]).said, None);
        assert_eq!(
            serde_json::to_value(brief.summary()).unwrap()["said"],
            json!("Done.")
        );
    }

    #[test]
    fn what_claude_said_hides_secrets_and_is_cut_short() {
        let brief = noted(&[stop(
            "key sk-gateway\ntoken abcdefghij0123456789ABCDEF\nhttps://bot:hunter2@example.com/r",
        )]);
        assert_eq!(
            brief.said.as_deref(),
            Some("key •••\ntoken •••\nhttps://***@example.com/r")
        );
        let long = noted(&[stop(&"word ".repeat(400))]).said.unwrap();
        assert_eq!(long.chars().count(), SAID_LONGEST);
        assert!(long.ends_with('…'));
        let url = format!(
            "{}https://bot:hunter2secret@example.com/r",
            "a ".repeat(296)
        );
        let cut = noted(&[stop(&url)]).said.unwrap();
        assert!(!cut.contains("hunter2"), "{cut}");
    }

    #[test]
    fn post_tool_use_and_unknown_hooks_leave_the_brief_alone() {
        let brief = noted(&[
            tool_use("Edit", json!({"file_path": "/w/tidy/a.md"})),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Edit"}),
            json!({"hook_event_name": "SubagentStop"}),
            json!({"no": "name"}),
        ]);
        assert_eq!(now(&brief), Some((StepKind::Tool, "Edit a.md")));
    }

    #[test]
    fn known_secrets_and_token_shaped_words_are_hidden() {
        let brief = noted(&[prompt("use sk-gateway and abcdefghij0123456789ABCDEF here")]);
        assert_eq!(brief.title.as_deref(), Some("use ••• and ••• here"));
        let payload = tool_use(
            "Bash",
            json!({"command": "curl -H 'Authorization: Bearer 3f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c' x"}),
        );
        assert_eq!(
            now(&noted(&[payload])),
            Some((StepKind::Tool, "$ curl -H 'Authorization: Bearer •••' x"))
        );
    }

    #[test]
    fn a_url_password_the_cut_falls_inside_is_still_hidden() {
        // The cut at LONGEST lands inside the password: cut first, the `@` that marks it as one
        // would be gone and the start of it shown.
        let text = format!(
            "{}https://bot:hunter2secret@example.com/r.git",
            "a ".repeat(50)
        );
        let shown = shown(&text, &[]);
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(!shown.contains("bot:"), "{shown}");
        assert!(shown.ends_with("https://***@example…"), "{shown}");
    }

    #[test]
    fn a_tool_step_names_its_tool_apart_from_its_text() {
        let brief = noted(&[tool_use(
            "WebFetch",
            json!({"url": "https://example.com/a"}),
        )]);
        let step = brief.now.as_ref().unwrap();
        assert_eq!(step.tool.as_deref(), Some("WebFetch"));
        assert_eq!(brief.trail[0].tool.as_deref(), Some("WebFetch"));
        let brief = noted(&[prompt("go")]);
        assert_eq!(brief.now.as_ref().unwrap().tool, None);
        assert_eq!(
            serde_json::to_value(&brief.trail[0]).unwrap(),
            json!({"kind": "prompt", "text": "go", "at": 0})
        );
        let brief = noted(&[json!({"hook_event_name": "PreToolUse"})]);
        assert_eq!(brief.now.as_ref().unwrap().tool, None);
    }

    #[test]
    fn words_and_paths_are_not_taken_for_tokens() {
        let text = "internationalization_of_everything src/components/VeryLongComponentName.tsx v2";
        assert_eq!(shown(text, &[]), text);
    }

    #[test]
    fn a_long_text_is_cut_to_one_short_line() {
        let long = "word ".repeat(60);
        let cut = shown(&long, &[]);
        assert_eq!(cut.chars().count(), LONGEST);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn an_empty_prompt_leaves_no_title() {
        let brief = noted(&[prompt("   ")]);
        assert_eq!(brief.title, None);
        assert_eq!(brief.now, None);
    }
    fn trail(brief: &Brief) -> Vec<(StepKind, &str)> {
        brief
            .trail
            .iter()
            .map(|m| (m.kind, m.text.as_str()))
            .collect()
    }

    #[test]
    fn the_trail_keeps_every_step_and_turn_end_in_order_with_its_time() {
        let mut brief = Brief::default();
        let ask = json!({"hook_event_name": "Notification", "message": "Claude needs your permission to use Bash"});
        let payloads = [
            prompt("fix the bug"),
            tool_use("Read", json!({"file_path": "/w/tidy/a.rs"})),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Read"}),
            ask,
            tool_use("Bash", json!({"command": "cargo test"})),
            json!({"hook_event_name": "Stop"}),
            prompt("thanks"),
        ];
        for (at, p) in payloads.iter().enumerate() {
            brief.note(p, &[], 1000 + at as u64);
        }
        assert_eq!(
            trail(&brief),
            [
                (StepKind::Prompt, "fix the bug"),
                (StepKind::Tool, "Read a.rs"),
                (StepKind::Ask, "Claude needs your permission to use Bash"),
                (StepKind::Tool, "$ cargo test"),
                (StepKind::Done, ""),
                (StepKind::Prompt, "thanks"),
            ]
        );
        let at: Vec<u64> = brief.trail.iter().map(|m| m.at).collect();
        assert_eq!(at, [1000, 1001, 1003, 1004, 1005, 1006]);
    }

    #[test]
    fn the_trail_hides_secrets_and_keeps_only_the_newest_steps() {
        let mut brief = Brief::default();
        brief.note(&prompt("use sk-gateway"), &["sk-gateway"], 0);
        assert_eq!(trail(&brief), [(StepKind::Prompt, "use •••")]);
        for n in 0..TRAIL_LONGEST {
            brief.note(
                &tool_use("Bash", json!({"command": format!("echo {n}")})),
                &[],
                0,
            );
        }
        assert_eq!(brief.trail.len(), TRAIL_LONGEST);
        assert_eq!(trail(&brief)[0], (StepKind::Tool, "$ echo 0"));
        assert_eq!(
            trail(&brief)[TRAIL_LONGEST - 1],
            (StepKind::Tool, &*format!("$ echo {}", TRAIL_LONGEST - 1))
        );
    }

    #[test]
    fn clear_keeps_the_trail_and_the_brief_is_sent_without_it() {
        let start = json!({"hook_event_name": "SessionStart", "source": "clear"});
        let brief = noted(&[prompt("one"), start, prompt("two")]);
        assert_eq!(
            trail(&brief),
            [(StepKind::Prompt, "one"), (StepKind::Prompt, "two")]
        );
        assert_eq!(
            serde_json::to_value(&brief).unwrap(),
            json!({"title": "two", "now": {"kind": "prompt", "text": "two"}})
        );
    }

    mod stop_failure {
        use super::*;

        fn failed(said: &str) -> serde_json::Value {
            json!({
                "hook_event_name": "StopFailure",
                "error": "rate_limit",
                "last_assistant_message": said,
            })
        }

        #[test]
        fn a_failed_turn_ends_the_current_step_as_a_stop_does() {
            let brief = noted(&[
                prompt("fix the bug"),
                tool_use("Bash", json!({"command": "cargo test"})),
                failed("API Error: Request rejected (429)"),
            ]);
            assert_eq!(brief.now, None);
            assert_eq!(
                brief.said.as_deref(),
                Some("API Error: Request rejected (429)")
            );
            assert_eq!(
                trail(&brief),
                [
                    (StepKind::Prompt, "fix the bug"),
                    (StepKind::Tool, "$ cargo test"),
                    (StepKind::Done, ""),
                ]
            );
        }

        #[test]
        fn what_a_failed_turn_said_hides_secrets_and_goes_at_the_next_prompt() {
            let brief = noted(&[prompt("go"), failed("API Error: key sk-gateway refused")]);
            assert_eq!(brief.said.as_deref(), Some("API Error: key ••• refused"));
            let brief = noted(&[prompt("go"), failed("API Error"), prompt("again")]);
            assert_eq!(brief.said, None);
            let blank = noted(&[prompt("go"), json!({"hook_event_name": "StopFailure"})]);
            assert_eq!((blank.now, blank.said), (None, None));
        }
    }

    mod what_a_step_gains {
        use serde_json::{Value, json};

        use super::*;

        struct Unreadable;

        impl Hides for Unreadable {
            fn hidden(&self, _: &str) -> Option<String> {
                None
            }
        }

        fn tool(name: &str, call: &str) -> Value {
            json!({"hook_event_name": "PreToolUse", "tool_name": name, "tool_use_id": call,
                "tool_input": {"command": call, "file_path": call}})
        }

        fn failure(name: &str, call: &str, error: &str) -> Value {
            json!({"hook_event_name": "PostToolUseFailure", "tool_name": name,
                "tool_use_id": call, "error": error, "is_interrupt": false})
        }

        fn interrupt(call: &str) -> Value {
            let mut stopped = failure("Bash", call, "Exit code 137\nkilled");
            stopped["is_interrupt"] = json!(true);
            stopped
        }

        fn step<'a>(brief: &'a Brief, text: &str) -> &'a Mark {
            brief.trail.iter().find(|m| m.text.contains(text)).unwrap()
        }

        fn take(brief: &mut Brief, payload: &Value) -> Counts {
            brief.note(payload, &["sk-gateway"], 0)
        }

        #[test]
        fn a_failure_marks_only_its_own_step_whichever_result_arrives_first() {
            let passed = json!({"hook_event_name": "PostToolUse", "tool_name": "Bash",
                "tool_use_id": "one"});
            let error = format!("Exit code 3\n{}the end", "x".repeat(10_000));
            let failed = failure("Bash", "two", &error);
            for results in [[&passed, &failed], [&failed, &passed]] {
                let mut brief = noted(&[prompt("go"), tool("Bash", "one"), tool("Bash", "two")]);
                for result in results {
                    assert_eq!(take(&mut brief, result), Counts::Yes);
                }
                let one = step(&brief, "$ one");
                assert_eq!((one.outcome, one.code, &one.error), (None, None, &None));
                let two = step(&brief, "$ two");
                assert_eq!((two.outcome, two.code), (Some(Outcome::Failed), Some(3)));
                let kept = two.error.as_deref().unwrap();
                assert_eq!(kept.chars().count(), 1_000);
                assert!(error.ends_with(kept));
            }
        }

        #[test]
        fn a_code_is_read_only_from_the_very_start_of_the_error() {
            for (error, code) in [
                ("Exit code 3\nno", Some(3)),
                ("Exit code -1", Some(-1)),
                ("Exit code 127", Some(127)),
                ("Exit code ", None),
                ("Exit code x3", None),
                ("Exit code 99999999999999", None),
                (" Exit code 3", None),
                ("it said Exit code 3", None),
                ("File does not exist.", None),
            ] {
                assert_eq!(exit_code(error), code, "{error:?}");
            }
        }

        #[test]
        fn a_failed_tool_that_is_not_a_command_keeps_no_error() {
            let brief = noted(&[
                tool("Read", "a"),
                failure("Read", "a", "File does not exist."),
                tool("run_terminal_command", "b"),
                failure("run_terminal_command", "b", "Exit code 2\nno such file"),
                tool("Edit", "c"),
                failure("Edit", "c", "Exit code 4\nno"),
            ]);
            let marks: Vec<_> = brief
                .trail
                .iter()
                .map(|m| (m.outcome, m.code, m.error.as_deref()))
                .collect();
            let failed = Some(Outcome::Failed);
            assert_eq!(
                marks,
                [
                    (failed, None, None),
                    (failed, Some(2), Some("Exit code 2\nno such file")),
                    (failed, Some(4), None),
                ]
            );
        }

        #[test]
        fn a_blank_error_is_left_out() {
            let brief = noted(&[tool("Bash", "a"), failure("Bash", "a", " \n ")]);
            assert_eq!(brief.trail[0].outcome, Some(Outcome::Failed));
            assert_eq!(brief.trail[0].error, None);
        }

        #[test]
        fn a_failure_with_no_step_on_the_trail_or_no_id_marks_nothing() {
            let mut no_id = failure("Bash", "a", "Exit code 1");
            no_id.as_object_mut().unwrap().remove("tool_use_id");
            for lost in [failure("Bash", "other", "Exit code 1"), no_id] {
                let mut brief = noted(&[prompt("go"), tool("Bash", "a")]);
                let before = brief.clone();
                assert_eq!(take(&mut brief, &lost), Counts::Yes);
                assert_eq!(brief, before);
            }
        }

        #[test]
        fn a_second_failure_of_a_step_changes_nothing() {
            let mut brief = noted(&[
                tool("Bash", "a"),
                failure("Bash", "a", "Exit code 1\nfirst"),
            ]);
            let before = brief.clone();
            take(&mut brief, &failure("Bash", "a", "Exit code 2\nsecond"));
            take(&mut brief, &interrupt("a"));
            assert_eq!(brief, before);
        }

        #[test]
        fn a_second_start_with_an_id_on_the_trail_adds_no_step() {
            let brief = noted(&[
                tool("Bash", "a"),
                failure("Bash", "a", "Exit code 1"),
                tool("Bash", "a"),
            ]);
            assert_eq!(brief.trail.len(), 1);
            assert_eq!(brief.trail[0].outcome, Some(Outcome::Failed));
            assert_eq!(now(&brief), Some((StepKind::Tool, "$ a")));
        }

        #[test]
        fn a_failure_after_its_turn_ended_marks_its_step_and_does_not_count() {
            let mut brief = noted(&[prompt("go"), tool("Bash", "a"), stop("done")]);
            let late = failure("Bash", "a", "Exit code 1");
            assert_eq!(take(&mut brief, &late), Counts::No);
            assert_eq!(step(&brief, "$ a").outcome, Some(Outcome::Failed));
            assert_eq!(brief.trail.len(), 3);
            assert_eq!(brief.said.as_deref(), Some("done"));

            take(&mut brief, &prompt("again"));
            assert_eq!(take(&mut brief, &late), Counts::No);
        }

        #[test]
        fn a_failure_no_step_is_known_for_counts_only_while_a_turn_runs() {
            let asks = json!({"hook_event_name": "Notification", "message": "Still there?"});
            let lost = failure("Bash", "lost", "Exit code 1");
            for (before, counts) in [
                (vec![], Counts::UnlessIdle),
                (vec![asks.clone()], Counts::UnlessIdle),
                (vec![prompt("go")], Counts::Yes),
                (vec![prompt("go"), stop("done")], Counts::No),
                (vec![prompt("go"), stop("done"), asks], Counts::No),
                (vec![stop("done"), prompt("go")], Counts::Yes),
            ] {
                assert_eq!(take(&mut noted(&before), &lost), counts, "{before:?}");
            }
        }

        #[test]
        fn an_interrupt_marks_its_step_stopped_with_no_code_or_error() {
            let mut brief = noted(&[prompt("go"), tool("Bash", "a")]);
            assert_eq!(take(&mut brief, &interrupt("a")), Counts::No);
            let mark = step(&brief, "$ a");
            assert_eq!(
                (mark.outcome, mark.code, &mark.error),
                (Some(Outcome::Stopped), None, &None)
            );
            assert_eq!(take(&mut brief, &interrupt("lost")), Counts::No);
        }

        #[test]
        fn a_step_is_found_by_a_hash_that_every_build_gives_and_nothing_serves() {
            let call = json!({"tool_use_id": "toolu_01ABC"});
            assert_eq!(call_of(&call), Some(CALL_OF_TOOLU_01ABC));
            assert_eq!(call_of(&json!({"tool_use_id": ""})), None);
            assert_eq!(call_of(&json!({})), None);

            let brief = noted(&[
                tool("Read", "toolu_01ABC"),
                failure("Read", "toolu_01ABC", "no"),
            ]);
            let mut served = serde_json::to_value(&brief.trail[0]).unwrap();
            served["text"] = json!("");
            assert_eq!(
                served,
                json!({"kind": "tool", "text": "", "tool": "Read", "at": 0,
                    "outcome": "failed"})
            );
        }

        const CALL_OF_TOOLU_01ABC: u64 = 0x7661_0110_23ab_0fab;

        #[test]
        fn every_turn_end_keeps_its_own_message_past_the_next_prompt() {
            let long = format!("  one\n\n\ntwo {}", "é".repeat(5_000));
            let brief = noted(&[
                prompt("a"),
                stop(&long),
                prompt("b"),
                stop("second\nline"),
                prompt("c"),
            ]);
            let said: Vec<_> = brief
                .trail
                .iter()
                .filter(|m| m.kind == StepKind::Done)
                .map(|m| m.said.clone().unwrap())
                .collect();
            let first: String = long.chars().take(4_000).collect();
            assert_eq!(said, [format!("{first}…"), "second\nline".to_owned()]);
            assert_eq!(brief.said, None);

            let exact = "a".repeat(4_000);
            let brief = noted(&[stop(&exact)]);
            assert_eq!(brief.trail[0].said.as_deref(), Some(exact.as_str()));
            assert_eq!(brief.said.unwrap().chars().count(), SAID_LONGEST);
        }

        #[test]
        fn a_failed_model_request_ends_its_turn_as_failed() {
            let brief = noted(&[
                json!({"hook_event_name": "StopFailure", "last_assistant_message": "API Error"}),
                stop(""),
            ]);
            assert_eq!(brief.trail[0].outcome, Some(Outcome::Failed));
            assert_eq!(brief.trail[0].said.as_deref(), Some("API Error"));
            assert_eq!(brief.trail[0].text, "");
            assert_eq!(
                (brief.trail[1].outcome, &brief.trail[1].said),
                (None, &None)
            );
        }

        #[test]
        fn a_secret_broken_by_a_colour_code_across_the_cut_leaves_no_part() {
            let secret = "hunter2-horse-battery";
            for inside in ["\u{1b}[31m", "\u{1b}]0;t\u{7}", "\u{0}", "\r", "\u{9b}0m"] {
                let (left, right) = secret.split_at(9);
                for after in 980..1_000 {
                    let error = format!(
                        "Exit code 1\n{} {left}{inside}{right} {}",
                        ". ".repeat(50),
                        "y".repeat(after)
                    );
                    let mut brief = Brief::default();
                    brief.note(&tool("Bash", "a"), &[secret], 0);
                    brief.note(&failure("Bash", "a", &error), &[secret], 0);
                    let kept = brief.trail[0].error.clone().unwrap();
                    for part in ["hunter", "horse", "battery", "tery", "ry"] {
                        assert!(!kept.contains(part), "{inside:?} {after}: {kept}");
                    }
                }
            }
        }

        #[test]
        fn a_secret_across_the_end_of_a_message_leaves_no_part() {
            let secret = "hunter2-horse-battery";
            for before in 3_975..4_001 {
                let text = format!("{}{secret} end", ".".repeat(before));
                let mut brief = Brief::default();
                brief.note(&stop(&text), &[secret], 0);
                let kept = brief.trail[0].said.clone().unwrap();
                assert!(!kept.contains("hu"), "{before}");
            }
        }

        #[test]
        fn control_characters_go_and_line_breaks_stay() {
            assert_eq!(
                block("a\u{1b}[1;31mb\u{1b}[0m\r\n\tc\u{7}\u{200b}", &[""; 0]).as_deref(),
                Some("ab\n c\u{200b}")
            );
        }

        #[test]
        fn what_is_hidden_by_shape_is_hidden_in_an_error_and_a_message() {
            let text = "see https://me:pw@example.com and ghp_abcdefghijklmnop1234567890ABCDEF";
            let brief = noted(&[tool("Bash", "a"), failure("Bash", "a", text), stop(text)]);
            for kept in [&brief.trail[0].error, &brief.trail[1].said] {
                let kept = kept.as_deref().unwrap();
                assert!(!kept.contains("pw@"), "{kept}");
                assert!(!kept.contains("ghp_abc"), "{kept}");
            }
        }

        #[test]
        fn with_an_unreadable_store_a_step_keeps_only_the_words_that_say_so() {
            let mut brief = Brief::default();
            for payload in [
                prompt("a secret"),
                tool("Bash", "a"),
                failure("Bash", "a", "Exit code 3\na secret"),
                stop("a secret"),
            ] {
                brief.note(&payload, &Unreadable, 0);
            }
            let words = "[hidden: the secret store could not be read]";
            let texts: Vec<_> = brief.trail.iter().map(|m| m.text.as_str()).collect();
            assert_eq!(texts, [words, words, ""]);
            assert_eq!(brief.trail[1].tool.as_deref(), Some(words));
            assert_eq!(brief.trail[1].outcome, Some(Outcome::Failed));
            assert_eq!(brief.trail[1].error, None);
            assert_eq!(brief.trail[2].said, None);
            assert_eq!((brief.title, brief.said), (None, None));
        }
    }

    mod issued_keys_hidden_by_form {
        use super::*;

        fn held() -> String {
            let tail: String = "abcDEF_-ghiJKL".chars().cycle().take(43).collect();
            format!("fsk_{tail}")
        }

        #[test]
        fn a_prompt_holding_an_issued_key_shows_none_of_it() {
            let key = held();
            let brief = noted(&[prompt(&format!("use {key} for the call"))]);
            let title = brief.title.clone().unwrap_or_default();
            assert!(!title.contains(&key[4..]), "{title}");
            let shown = now(&brief)
                .map(|(_, text)| text.to_owned())
                .unwrap_or_default();
            assert!(!shown.contains(&key[4..]), "{shown}");
            assert!(
                title.contains("***") && shown.contains("***"),
                "{title} / {shown}"
            );
        }

        #[test]
        fn a_tool_input_holding_an_issued_key_shows_none_of_it() {
            let key = held();
            let brief = noted(&[tool_use(
                "Bash",
                json!({"command": format!("curl -H 'x-api-key: {key}' https://gw/v1")}),
            )]);
            let shown = now(&brief)
                .map(|(_, text)| text.to_owned())
                .unwrap_or_default();
            assert!(!shown.contains(&key[4..]), "{shown}");
        }
    }
}
