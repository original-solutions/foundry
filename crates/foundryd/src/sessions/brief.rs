//! What a session is for and what it is doing, read from its hooks' payloads: the first prompt
//! it was given, the newest prompt, tool call or question, what Claude said at the end of its
//! last turn, and the trail of every step it took,
//! the newest [`TRAIL_LONGEST`] of them. Kept in memory for the session's life and never written
//! to a record, so it does not sync and does not outlive the daemon.

use std::collections::VecDeque;
use std::sync::Arc;

use foundry_proto::factory::Provider;
use serde::Serialize;

use super::state::Hook;
use super::turns::hide_each;
use crate::secrets::{Hider, Secrets, hide_with, redact};
use crate::tail::plain;

/// The longest text kept, in characters, before an ellipsis.
const LONGEST: usize = 120;
/// The shortest run of letters, digits, `-` and `_` taken for a token when it mixes letters and
/// digits.
const TOKEN_LENGTH: usize = 24;
/// The longest answer kept, in characters, before an ellipsis: enough to read, not a document.
pub const SAID_LONGEST: usize = 600;
const SAID_ON_A_TRAIL: usize = 4000;
const ERROR_LONGEST: usize = 1000;
const EXIT_CODE: &str = "Exit code ";
/// The most steps a trail keeps; past it, the oldest go.
pub const TRAIL_LONGEST: usize = 200;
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
    #[serde(skip)]
    turn_goes_on: bool,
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
    pub outcome: Option<StepOutcome>,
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
    pub id: Option<IdHash>,
    #[serde(skip)]
    runs_a_command: bool,
    #[serde(skip)]
    turn_goes_on: bool,
}

pub type IdHash = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Noted {
    Counts,
    OnlyMarks,
}

pub struct Known {
    live: Vec<String>,
    stored: Option<Arc<Hider>>,
}

impl Known {
    pub fn read(live: Vec<String>, secrets: Option<&dyn Secrets>) -> Self {
        let stored = secrets.and_then(|secrets| {
            Hider::from_secrets(secrets)
                .inspect_err(|error| {
                    tracing::warn!(%error, "a step's text is not kept: the secret store could not be read");
                })
                .ok()
        });
        Self { live, stored }
    }

    #[cfg(test)]
    pub fn of(live: &[&str]) -> Self {
        Self {
            live: live.iter().map(|&secret| secret.to_owned()).collect(),
            stored: Some(Arc::new(Hider::from_values(&[]))),
        }
    }

    fn hide(&self, text: &str) -> Option<String> {
        self.stored.is_some().then(|| self.hide_or_say_why(text))
    }

    fn hide_or_say_why(&self, text: &str) -> String {
        let text = hide_each(&plain(&newlines(text)), &self.live, HIDDEN);
        tokens_hidden(&hide_with(self.stored.as_deref(), &text))
    }

    fn line(&self, text: &str) -> String {
        if text.trim().is_empty() {
            return String::new();
        }
        one_short_line(&self.hide_or_say_why(text))
    }
}

impl Mark {
    fn bounds_a_turn(&self) -> bool {
        matches!(self.kind, StepKind::Done | StepKind::Prompt)
    }

    pub(super) fn hidden_again(mut self, live: &[String]) -> Self {
        let hide = |text: &mut String| *text = tokens_hidden(&hide_each(text, live, HIDDEN));
        hide(&mut self.text);
        for text in [&mut self.tool, &mut self.error, &mut self.said] {
            text.iter_mut().for_each(hide);
        }
        self
    }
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
            turn_goes_on: false,
        }
    }

    pub fn note(
        &mut self,
        provider: Provider,
        payload: &serde_json::Value,
        known: &Known,
        at: u64,
    ) -> Noted {
        if is_a_failure(payload) {
            return self.failed(payload, known);
        }
        let field = |name: &str| payload.get(name).and_then(|v| v.as_str());
        let id = id_of(payload);
        let step = |kind, text: &str| {
            let text = known.line(text);
            (!text.is_empty()).then_some(Step {
                kind,
                text,
                tool: None,
            })
        };
        let hook = Hook::from_name(field("hook_event_name").unwrap_or_default());
        let mut said_at_the_end = None;
        let taken = match hook {
            // `/clear` and `/resume` both put another conversation in the same session.
            Hook::SessionStart if matches!(field("source"), Some("clear" | "resume")) => {
                self.title = None;
                self.now = None;
                self.said = None;
                self.turn_goes_on = false;
                None
            }
            Hook::UserPromptSubmit => {
                let prompt = field("prompt").unwrap_or_default();
                let names_it = known.stored.is_some() && !prompt.trim_start().starts_with('/');
                if self.title.is_none() && names_it {
                    self.title = step(StepKind::Prompt, prompt).map(|s| s.text);
                }
                self.now = step(StepKind::Prompt, prompt);
                self.said = None;
                self.now.clone()
            }
            Hook::PreToolUse if id.is_some() && self.trail.iter().any(|mark| mark.id == id) => None,
            Hook::PreToolUse => {
                self.now = step(StepKind::Tool, &tool(payload)).map(|s| Step {
                    tool: field("tool_name").map(|name| known.line(name)),
                    ..s
                });
                self.now.clone()
            }
            Hook::Notification => match field("message") {
                Some(message) => {
                    self.now = step(StepKind::Ask, message);
                    self.now.clone()
                }
                None => None,
            },
            Hook::Stop | Hook::StopFailure => {
                self.now = None;
                let said = field("last_assistant_message").and_then(|text| known.hide(text));
                self.said = said.as_deref().and_then(said_in_short);
                said_at_the_end = said.as_deref().and_then(said_on_a_trail);
                Some(Step {
                    kind: StepKind::Done,
                    text: String::new(),
                    tool: None,
                })
            }
            Hook::SessionEnd => {
                self.now = None;
                None
            }
            _ => None,
        };
        if let Some(Step { kind, text, tool }) = taken {
            if kind == StepKind::Done {
                self.turn_goes_on = provider.is_claude()
                    && Hook::from_payload(payload) == Some(Hook::StopAwaitingBackground);
            }
            let turn_goes_on = self.turn_goes_on;
            if self.trail.len() == TRAIL_LONGEST {
                self.trail.pop_front();
            }
            self.trail.push_back(Mark {
                kind,
                text,
                tool,
                at,
                outcome: (hook == Hook::StopFailure && !turn_goes_on)
                    .then_some(StepOutcome::Failed),
                code: None,
                error: None,
                said: said_at_the_end,
                id: id.filter(|_| kind == StepKind::Tool),
                runs_a_command: kind == StepKind::Tool
                    && field("tool_name").is_some_and(runs_a_command),
                turn_goes_on,
            });
        }
        Noted::Counts
    }

    fn failed(&mut self, payload: &serde_json::Value, known: &Known) -> Noted {
        let Some(place) = id_of(payload)
            .and_then(|id| self.trail.iter().rposition(|mark| mark.id == Some(id)))
            .filter(|&place| self.trail[place].outcome.is_none())
        else {
            return Noted::OnlyMarks;
        };
        let turn_is_over = self
            .trail
            .iter()
            .skip(place)
            .any(|mark| mark.bounds_a_turn() && !mark.turn_goes_on);
        let mark = &mut self.trail[place];
        if is_an_interrupt(payload) {
            mark.outcome = Some(StepOutcome::Stopped);
            return Noted::OnlyMarks;
        }
        let error = payload
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        mark.outcome = Some(StepOutcome::Failed);
        mark.code = exit_code(error);
        if mark.runs_a_command {
            mark.error = known.hide(error).as_deref().and_then(end_of_error);
        }
        if turn_is_over {
            Noted::OnlyMarks
        } else {
            Noted::Counts
        }
    }
}

pub(super) fn is_a_failure(payload: &serde_json::Value) -> bool {
    ["hook_event_name", "event"]
        .iter()
        .filter_map(|name| payload.get(name)?.as_str())
        .any(|name| Hook::from_name(name) == Hook::PostToolUseFailure)
}

pub(super) fn is_an_interrupt(payload: &serde_json::Value) -> bool {
    payload.get("is_interrupt").and_then(|v| v.as_bool()) == Some(true)
}

fn id_of(payload: &serde_json::Value) -> Option<IdHash> {
    let id = payload
        .get("tool_use_id")?
        .as_str()
        .filter(|id| !id.is_empty())?;
    let digest = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    digest.as_ref().try_into().ok()
}

fn runs_a_command(tool: &str) -> bool {
    matches!(tool, "Bash" | "run_terminal_command")
}

fn exit_code(error: &str) -> Option<i32> {
    let after = error.strip_prefix(EXIT_CODE)?;
    let end = after
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(after.len());
    after[..end].parse().ok()
}

fn end_of_error(text: &str) -> Option<String> {
    let text = text.trim_end();
    let extra = text.chars().count().saturating_sub(ERROR_LONGEST);
    let end: String = text.chars().skip(extra).collect();
    (!end.trim().is_empty()).then_some(end)
}

fn said_on_a_trail(text: &str) -> Option<String> {
    let text = text.trim_end();
    if text.is_empty() {
        return None;
    }
    let mut kept: String = text.chars().take(SAID_ON_A_TRAIL).collect();
    if kept.len() < text.len() {
        kept.push('…');
    }
    Some(kept)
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
            name if runs_a_command(name) => format!("$ {on}"),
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
        name if runs_a_command(name) => field("command"),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        "Task" | "Agent" => field("description"),
        _ => field("file_path")
            .or_else(|| field("notebook_path"))
            .or_else(|| field("path")),
    }
}

pub fn shown(text: &str, secrets: &[&str]) -> String {
    let mut line = redact(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        line = line.replace(secret, HIDDEN);
    }
    one_short_line(&tokens_hidden(&line))
}

fn one_short_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LONGEST {
        return line;
    }
    let cut: String = line.chars().take(LONGEST - 1).collect();
    format!("{}…", cut.trim_end())
}

fn said_in_short(text: &str) -> Option<String> {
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

fn newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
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
mod tests {
    use serde_json::json;

    use super::*;

    fn noted(payloads: &[serde_json::Value]) -> Brief {
        let mut brief = Brief::default();
        for p in payloads {
            brief.note(Provider::Claude, p, &Known::of(&["sk-gateway"]), 0);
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
            brief.note(Provider::Claude, p, &Known::of(&[]), 1000 + at as u64);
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
        brief.note(
            Provider::Claude,
            &prompt("use sk-gateway"),
            &Known::of(&["sk-gateway"]),
            0,
        );
        assert_eq!(trail(&brief), [(StepKind::Prompt, "use •••")]);
        for n in 0..TRAIL_LONGEST {
            brief.note(
                Provider::Claude,
                &tool_use("Bash", json!({"command": format!("echo {n}")})),
                &Known::of(&[]),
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

    mod readable_steps {
        use serde_json::{Value, json};

        use super::*;

        fn starts(id: &str, command: &str) -> Value {
            json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": id,
                "tool_input": {"command": command}})
        }

        fn fails(id: &str, tool: &str, error: &str) -> Value {
            json!({"hook_event_name": "PostToolUseFailure", "tool_name": tool, "tool_use_id": id,
                "error": error, "is_interrupt": false})
        }

        fn stopped(id: &str) -> Value {
            json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
                "tool_use_id": id, "error": "Exit code 137\nkilled", "is_interrupt": true})
        }

        fn passes(id: &str) -> Value {
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_use_id": id})
        }

        fn served(brief: &Brief) -> Value {
            serde_json::to_value(&brief.trail).unwrap()
        }

        fn note(brief: &mut Brief, payload: &Value) -> Noted {
            brief.note(Provider::Claude, payload, &Known::of(&["sk-gateway"]), 0)
        }

        #[test]
        fn only_the_failed_one_of_two_commands_is_marked_whichever_result_comes_first() {
            let output = "line of output\n".repeat(700);
            let failure = fails("two", "Bash", &format!("Exit code 3\n{output}the end"));
            for results in [
                [passes("one"), failure.clone()],
                [failure.clone(), passes("one")],
            ] {
                let brief = noted(&[
                    starts("one", "true"),
                    starts("two", "false"),
                    results[0].clone(),
                    results[1].clone(),
                ]);
                let steps = served(&brief);
                assert_eq!(
                    steps[0],
                    json!({"kind": "tool", "text": "$ true", "tool": "Bash", "at": 0})
                );
                assert_eq!(steps[1]["outcome"], "failed");
                assert_eq!(steps[1]["code"], 3);
                let error = steps[1]["error"].as_str().unwrap();
                assert_eq!(error.chars().count(), 1000);
                assert!(error.ends_with("line of output\nthe end"), "{error}");
            }
        }

        #[test]
        fn every_text_of_a_kept_step_is_hidden_again_from_a_key_issued_later() {
            let tool = json!({"hook_event_name": "PreToolUse", "tool_name": "key-two",
                "tool_use_id": "one", "tool_input": {"path": "key-two"}});
            let command = fails("two", "Bash", "Exit code 1\nkey-two");
            let brief = noted(&[
                tool,
                starts("two", "echo key-two"),
                command,
                stop("key-two"),
            ]);
            assert_eq!(served(&brief).to_string().matches("key-two").count(), 6);
            let again: Vec<Mark> = brief
                .trail
                .into_iter()
                .map(|mark| mark.hidden_again(&["key-two".to_owned()]))
                .collect();
            let answer = serde_json::to_string(&again).unwrap();
            assert!(!answer.contains("key-two"), "{answer}");
            assert_eq!(answer.matches(HIDDEN).count(), 6, "{answer}");
        }

        #[test]
        fn the_code_is_read_only_at_the_very_start_of_the_error() {
            for (error, code) in [
                ("Exit code 3", Some(3)),
                ("Exit code 127\nnot found", Some(127)),
                ("Exit code -1\nkilled", Some(-1)),
                (" Exit code 3", None),
                ("it said Exit code 3", None),
                ("Exit code three", None),
                ("Exit code 99999999999999999999", None),
            ] {
                let brief = noted(&[starts("one", "x"), fails("one", "Bash", error)]);
                assert_eq!(brief.trail[0].code, code, "{error}");
                assert_eq!(brief.trail[0].outcome, Some(StepOutcome::Failed));
            }
        }

        #[test]
        fn a_tool_that_is_not_a_command_keeps_only_that_it_failed_and_its_code() {
            let edit = json!({"hook_event_name": "PreToolUse", "tool_name": "Edit",
                "tool_use_id": "one", "tool_input": {"file_path": "/a.rs"}});
            let brief = noted(&[
                edit.clone(),
                fails("one", "Edit", "String not found: let quoted = 1;"),
            ]);
            assert_eq!(
                served(&brief)[0],
                json!({"kind": "tool", "text": "Edit /a.rs", "tool": "Edit", "at": 0,
                    "outcome": "failed"})
            );
            let brief = noted(&[edit, fails("one", "Edit", "Exit code 2\nquoted")]);
            assert_eq!(served(&brief)[0]["code"], 2);
            assert_eq!(served(&brief)[0].get("error"), None);
        }

        #[test]
        fn a_failure_that_names_a_command_does_not_give_an_edit_its_error() {
            let edit = json!({"hook_event_name": "PreToolUse", "tool_name": "Edit",
                "tool_use_id": "one", "tool_input": {"file_path": "/a.rs"}});
            let brief = noted(&[edit, fails("one", "Bash", "quoted")]);
            assert_eq!(served(&brief)[0].get("error"), None);
        }

        #[test]
        fn a_command_grok_runs_keeps_its_error() {
            let start = json!({"hook_event_name": "PreToolUse", "tool_name": "run_terminal_command",
                "tool_use_id": "one", "tool_input": {"command": "x"}});
            let brief = noted(&[start, fails("one", "run_terminal_command", "no such shell")]);
            assert_eq!(served(&brief)[0]["error"], "no such shell");
        }

        #[test]
        fn a_failure_with_no_step_to_mark_changes_nothing() {
            let mut brief = noted(&[
                starts("one", "x"),
                fails("one", "Bash", "Exit code 1\nfirst"),
            ]);
            let before = brief.clone();
            let mut no_id = fails("one", "Bash", "Exit code 2\nsecond");
            no_id.as_object_mut().unwrap().remove("tool_use_id");
            for payload in [
                fails("one", "Bash", "Exit code 2\nsecond"),
                fails("other", "Bash", "Exit code 2\nsecond"),
                fails("", "Bash", "Exit code 2\nsecond"),
                stopped("one"),
                no_id,
            ] {
                assert_eq!(note(&mut brief, &payload), Noted::OnlyMarks, "{payload}");
                assert_eq!(brief, before, "{payload}");
            }
        }

        #[test]
        fn a_step_with_no_id_is_marked_by_no_failure() {
            let brief = noted(&[
                tool_use("Bash", json!({"command": "x"})),
                fails("", "Bash", "Exit code 1"),
            ]);
            assert_eq!(brief.trail[0].outcome, None);
        }

        #[test]
        fn a_second_start_with_a_known_id_adds_no_step() {
            let brief = noted(&[starts("one", "x"), starts("two", "y"), starts("one", "x")]);
            assert_eq!(
                trail(&brief),
                [(StepKind::Tool, "$ x"), (StepKind::Tool, "$ y")]
            );
            let brief = noted(&[
                tool_use("Bash", json!({"command": "x"})),
                tool_use("Bash", json!({"command": "x"})),
            ]);
            assert_eq!(brief.trail.len(), 2);
        }

        #[test]
        fn a_failure_counts_as_a_result_only_while_its_turn_runs() {
            let failure = fails("one", "Bash", "Exit code 1");
            let mut running = noted(&[prompt("go"), starts("one", "x")]);
            assert_eq!(note(&mut running, &failure), Noted::Counts);
            for after in [stop("Done."), prompt("next")] {
                let mut over = noted(&[prompt("go"), starts("one", "x"), after]);
                assert_eq!(note(&mut over, &failure), Noted::OnlyMarks);
                assert_eq!(over.trail[1].outcome, Some(StepOutcome::Failed));
                assert_eq!(over.trail[1].code, Some(1));
            }
        }

        fn ends(event: &str, subagent: &str) -> Value {
            json!({"hook_event_name": event, "last_assistant_message": "It runs.",
                "background_tasks": [{"type": "subagent", "status": subagent}]})
        }

        #[test]
        fn a_stop_that_waits_for_a_background_agent_does_not_end_the_turn_of_a_failure() {
            let notice = || prompt("<task-notification>\n<task-id>b</task-id>");
            let paused = || ends("Stop", "running");
            let ended = || ends("Stop", "completed");
            let one = || starts("one", "x");
            let cleared = || json!({"hook_event_name": "SessionStart", "source": "clear"});
            for (hooks, noted_as) in [
                (vec![one(), paused()], Noted::Counts),
                (vec![one(), ended()], Noted::OnlyMarks),
                (vec![paused(), one(), notice()], Noted::Counts),
                (vec![one(), paused(), notice()], Noted::Counts),
                (vec![paused(), one(), notice(), notice()], Noted::Counts),
                (vec![paused(), one(), notice(), ended()], Noted::OnlyMarks),
                (vec![ended(), one(), prompt("next")], Noted::OnlyMarks),
                (
                    vec![paused(), cleared(), one(), prompt("next")],
                    Noted::OnlyMarks,
                ),
            ] {
                let mut brief = noted(&[vec![prompt("go")], hooks.clone()].concat());
                let failure = fails("one", "Bash", "Exit code 1");
                assert_eq!(note(&mut brief, &failure), noted_as, "{hooks:?}");
                let step = brief.trail.iter().find(|mark| mark.kind == StepKind::Tool);
                assert_eq!(step.unwrap().outcome, Some(StepOutcome::Failed));
            }
        }

        #[test]
        fn a_turn_still_goes_on_when_its_pause_left_the_trail() {
            let mut hooks = vec![prompt("go"), ends("Stop", "running")];
            hooks.extend((0..TRAIL_LONGEST).map(|at| starts(&format!("call {at}"), "y")));
            hooks.extend([starts("one", "x"), prompt("<task-notification>")]);
            let mut brief = noted(&hooks);
            assert!(brief.trail.iter().all(|mark| mark.kind != StepKind::Done));
            let failure = fails("one", "Bash", "Exit code 1");
            assert_eq!(note(&mut brief, &failure), Noted::Counts);
        }

        #[test]
        fn only_claude_pauses_a_turn_for_a_background_agent() {
            for provider in [Provider::Grok, Provider::Codex, Provider::Antigravity] {
                let mut brief = noted(&[prompt("go"), starts("one", "x")]);
                let known = Known::of(&[]);
                brief.note(provider, &ends("StopFailure", "running"), &known, 0);
                assert_eq!(brief.trail[2].outcome, Some(StepOutcome::Failed));
                let late = brief.note(provider, &fails("one", "Bash", ""), &known, 0);
                assert_eq!(late, Noted::OnlyMarks, "{provider:?}");
            }
        }

        #[test]
        fn a_failed_request_that_waits_for_a_background_agent_is_no_failed_end() {
            for (status, outcome) in [("running", None), ("completed", Some(StepOutcome::Failed))] {
                let brief = noted(&[prompt("go"), ends("StopFailure", status)]);
                assert_eq!(brief.trail[1].outcome, outcome, "{status}");
            }
        }

        #[test]
        fn an_interrupt_marks_its_step_stopped_with_no_code_and_no_error() {
            let mut brief = noted(&[prompt("go"), starts("one", "x")]);
            assert_eq!(note(&mut brief, &stopped("one")), Noted::OnlyMarks);
            assert_eq!(
                served(&brief)[1],
                json!({"kind": "tool", "text": "$ x", "tool": "Bash", "at": 0,
                    "outcome": "stopped"})
            );
        }

        #[test]
        fn the_end_of_a_turn_keeps_its_message_on_the_trail_with_its_lines() {
            let brief = noted(&[prompt("go"), stop("One.\n\n\n  Two.\n"), prompt("next")]);
            assert_eq!(
                served(&brief)[1],
                json!({"kind": "done", "text": "", "at": 0, "said": "One.\n\n\n  Two."})
            );
            assert_eq!(brief.said, None);
            let silent = noted(&[
                prompt("go"),
                json!({"hook_event_name": "Stop"}),
                stop(" \n "),
            ]);
            for end in [1, 2] {
                assert_eq!(
                    served(&silent)[end],
                    json!({"kind": "done", "text": "", "at": 0})
                );
            }
        }

        #[test]
        fn a_long_message_keeps_its_first_4000_characters() {
            let of = |length: usize| {
                let text: String = "né "
                    .chars()
                    .cycle()
                    .take(length - 1)
                    .chain(['.'])
                    .collect();
                (noted(&[stop(&text)]).trail[0].said.clone().unwrap(), text)
            };
            let (whole, text) = of(4000);
            assert_eq!(whole, text);
            let (cut, text) = of(4001);
            let first: String = text.chars().take(4000).collect();
            assert_eq!(cut, format!("{first}…"));
        }

        #[test]
        fn a_failed_model_request_marks_the_end_of_its_turn() {
            let brief = noted(&[json!({"hook_event_name": "StopFailure",
                "last_assistant_message": "API Error"})]);
            assert_eq!(
                served(&brief)[0],
                json!({"kind": "done", "text": "", "at": 0, "outcome": "failed",
                    "said": "API Error"})
            );
        }

        #[test]
        fn colour_codes_and_control_characters_go_and_line_breaks_stay() {
            let error = "Exit code 1\r\n\u{1b}[31mred\u{1b}[0m\u{7} text\rnext\u{9b}1mbold\u{0}";
            let brief = noted(&[starts("one", "x"), fails("one", "Bash", error)]);
            assert_eq!(
                brief.trail[0].error.as_deref(),
                Some("Exit code 1\nred text\nnextbold")
            );
            let brief = noted(&[
                prompt("a \u{1b}[1mbold\u{1b}[0m word"),
                stop("\u{1b}]0;title\u{7}One\u{1b}[0m.\nTwo."),
            ]);
            assert_eq!(brief.trail[0].text, "a bold word");
            assert_eq!(brief.trail[1].said.as_deref(), Some("One.\nTwo."));
        }

        #[test]
        fn every_text_of_a_step_hides_live_and_stored_secrets_through_a_colour_code() {
            let known = Known {
                live: vec!["sk-gateway".to_owned()],
                stored: Some(Arc::new(Hider::from_values(&["stored-pass".to_owned()]))),
            };
            let text = "a sto\u{1b}[31mred-pass b sk-\u{1b}[0mgateway c";
            let mut brief = Brief::default();
            for payload in [
                prompt(text),
                json!({"hook_event_name": "PreToolUse", "tool_name": text, "tool_use_id": "one",
                    "tool_input": {"path": text}}),
                json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": "two",
                    "tool_input": {"command": text}}),
                fails("two", "Bash", text),
                json!({"hook_event_name": "Notification", "message": text}),
                stop(text),
            ] {
                brief.note(Provider::Claude, &payload, &known, 0);
            }
            let hidden = "a *** b ••• c";
            assert_eq!(brief.title.as_deref(), Some(hidden));
            assert_eq!(brief.said.as_deref(), Some(hidden));
            assert_eq!(brief.trail[1].tool.as_deref(), Some(hidden));
            assert_eq!(brief.trail[2].error.as_deref(), Some(hidden));
            assert_eq!(brief.trail[4].said.as_deref(), Some(hidden));
            let all = format!("{} {:?}", served(&brief), brief);
            assert!(
                !all.contains("red-pass") && !all.contains("gateway"),
                "{all}"
            );
        }

        #[test]
        fn a_secret_the_cut_falls_inside_is_hidden_first() {
            let known = Known {
                live: Vec::new(),
                stored: Some(Arc::new(Hider::from_values(&[
                    "stored pass word".to_owned()
                ]))),
            };
            let error = format!("stored pass word{}", "x ".repeat(495));
            let mut brief = Brief::default();
            brief.note(Provider::Claude, &starts("one", "x"), &known, 0);
            brief.note(Provider::Claude, &fails("one", "Bash", &error), &known, 0);
            brief.note(
                Provider::Claude,
                &stop(&format!("{}stored pass word", "x ".repeat(1995))),
                &known,
                0,
            );
            let kept = served(&brief).to_string();
            assert!(!kept.contains("word") && !kept.contains("stored"), "{kept}");
        }

        #[test]
        fn an_unreadable_store_keeps_no_text_in_clear() {
            let known = Known {
                live: Vec::new(),
                stored: None,
            };
            let mut brief = Brief::default();
            for payload in [
                prompt("a stored-pass"),
                starts("one", "echo stored-pass"),
                fails("one", "Bash", "Exit code 4\nstored-pass"),
                stop("stored-pass"),
            ] {
                brief.note(Provider::Claude, &payload, &known, 0);
            }
            let placeholder = "[hidden: the secret store could not be read]";
            assert_eq!(
                served(&brief),
                json!([
                    {"kind": "prompt", "text": placeholder, "at": 0},
                    {"kind": "tool", "text": placeholder, "tool": placeholder, "at": 0,
                        "outcome": "failed", "code": 4},
                    {"kind": "done", "text": "", "at": 0},
                ])
            );
            assert!(!format!("{brief:?}").contains("stored-pass"));
            assert_eq!(brief.title, None);
            brief.note(
                Provider::Claude,
                &prompt("fix the build"),
                &Known::of(&[]),
                0,
            );
            assert_eq!(brief.title.as_deref(), Some("fix the build"));
        }

        #[test]
        fn the_id_is_kept_as_a_hash_every_build_agrees_on_and_is_never_served() {
            let brief = noted(&[starts("abc", "x")]);
            let hash = brief.trail[0].id.unwrap();
            assert_eq!(hash[..4], [0xba, 0x78, 0x16, 0xbf]);
            assert_eq!(hash[28..], [0xf2, 0x00, 0x15, 0xad]);
            assert_eq!(served(&brief)[0].get("id"), None);
        }

        #[test]
        fn a_failure_grok_sent_is_known_by_the_event_its_translation_keeps() {
            let mut failure = fails("one", "run_terminal_command", "no such shell");
            failure["hook_event_name"] = json!("PostToolUse");
            failure["event"] = json!("PostToolUseFailure");
            let brief = noted(&[starts("one", "x"), failure]);
            assert_eq!(brief.trail[0].outcome, Some(StepOutcome::Failed));
        }
    }
}
