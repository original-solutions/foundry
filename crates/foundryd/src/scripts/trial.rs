use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use foundry_proto::script::{ScriptControl, ScriptManifest, ScriptSetting};
use serde_json::Value;
use tokio::signal::unix::{SignalKind, signal};

use super::answer::{Answer, Badge, Fact};
use super::command::{NO_SANDBOX, ended, say};
use super::input::{Input, Settings, settings};
use super::manifest::{self, takes, value_rule};
use super::run::{Failure, Machine, Ran, Start, run};
use super::sample;
use crate::checks::package::manifest_in;
use crate::clock::SystemClock;
use crate::public_event::PublicEvent;
use crate::secrets::{FileSecrets, Secrets as _, plugin_secret};

pub struct Ask {
    pub folder: PathBuf,
    pub event: Option<String>,
    pub action: Option<String>,
    pub set: Vec<String>,
}

pub fn try_command(ask: &Ask) -> ExitCode {
    ended(
        "plugin try",
        attempt(
            crate::home::home().as_deref(),
            ask,
            &mut io::stdout().lock(),
        ),
    )
}

#[derive(Clone, Copy)]
enum Cause<'a> {
    Event(PublicEvent),
    Press(&'a str),
}

struct Secret {
    name: String,
    value: Option<String>,
}

fn attempt(home: Option<&Path>, ask: &Ask, out: &mut dyn Write) -> Result<(), String> {
    let manifest = manifest::parse(&manifest_in(&ask.folder)?)?;
    let set = set(&manifest, &ask.set)?;
    let cause = cause(&manifest, ask)?;
    let secrets = secrets(home, &manifest)?;
    let input = match cause {
        Cause::Event(event) => sample::event(&manifest, event, &set),
        Cause::Press(action) => sample::press(&manifest, action, &set),
    };
    say(out, &before(&manifest, cause, &secrets))?;
    let ran = started(ask, &manifest, &input, &secrets)?;
    let page = page(&manifest, &settings(&manifest, &set), &secrets);
    let shown = match &ran.answer {
        Ok(answer) => places(&manifest, cause, answer),
        Err(Failure::Broken(fields)) => section(
            "Each field of its answer that breaks a rule",
            &indented(&fields.join("\n"), 2),
        ),
        Err(_) => String::new(),
    };
    let log = section(
        "Its log",
        &indented(&or_nothing(ran.log.clone(), "nothing"), 2),
    );
    let page = section("On its settings page", &page);
    say(out, &plain(&format!("{shown}{page}{log}")))?;
    ran.answer.map(drop).map_err(|why| why.to_string())
}

fn cause<'a>(manifest: &ScriptManifest, ask: &'a Ask) -> Result<Cause<'a>, String> {
    if let Some(action) = &ask.action {
        return if manifest.actions.iter().any(|one| one.id == *action) {
            Ok(Cause::Press(action))
        } else {
            Err(format!("--action: the script has no action {action}"))
        };
    }
    let named = |name: &str| PublicEvent::ALL.into_iter().find(|one| one.name() == name);
    match &ask.event {
        Some(name) => named(name).map(Cause::Event).ok_or_else(|| {
            let names = PublicEvent::ALL.map(PublicEvent::name);
            format!("--event: must be one of {}", names.join(", "))
        }),
        None => Ok(Cause::Event(
            manifest
                .events
                .first()
                .and_then(|name| named(name))
                .unwrap_or(PublicEvent::BuildPullRequest),
        )),
    }
}

fn set(manifest: &ScriptManifest, asked: &[String]) -> Result<Settings, String> {
    asked
        .iter()
        .map(|one| {
            let (id, text) = one
                .split_once('=')
                .ok_or_else(|| "--set: must be <id>=<value>".to_owned())?;
            let control = &manifest
                .settings
                .iter()
                .find(|setting| setting.id == id)
                .ok_or_else(|| format!("--set: the script has no setting {id}"))?
                .control;
            let value = match control {
                ScriptControl::Switch { .. } => text.parse::<bool>().ok().map(Value::from),
                ScriptControl::Number { .. } => text.parse::<i64>().ok().map(Value::from),
                _ => Some(Value::from(text)),
            };
            value
                .filter(|value| takes(control, value))
                .map(|value| (id.to_owned(), value))
                .ok_or_else(|| format!("--set {id}: must be {}", value_rule(control)))
        })
        .collect()
}

fn secrets(home: Option<&Path>, manifest: &ScriptManifest) -> Result<Vec<Secret>, String> {
    let store = home.map(|home| FileSecrets::new(home.join("secrets.json")));
    manifest
        .secrets
        .iter()
        .map(|name| {
            let value = match &store {
                Some(store) => store
                    .get(&plugin_secret(&manifest.name, name))
                    .map_err(|error| error.to_string())?,
                None => None,
            };
            Ok(Secret {
                name: name.clone(),
                value,
            })
        })
        .collect()
}

fn before(manifest: &ScriptManifest, cause: Cause<'_>, secrets: &[Secret]) -> String {
    let mut said = format!("{NO_SANDBOX} What it does outside Foundry is real.\n");
    for secret in secrets.iter().filter(|secret| secret.value.is_none()) {
        let (script, name) = (&manifest.name, &secret.name);
        let _ = writeln!(
            said,
            "{name} is not set: foundryd secret set {}",
            plugin_secret(script, name)
        );
    }
    let _ = match cause {
        Cause::Event(event) => {
            let name = event.name();
            if !manifest.events.iter().any(|one| one == name) {
                let _ = writeln!(
                    said,
                    "plugin.json does not name {name}, so Foundry would not start it for one."
                );
            }
            writeln!(said, "Started once with a sample of {name}.")
        }
        Cause::Press(action) => writeln!(said, "Started once with a sample press of {action}."),
    };
    said
}

fn started(
    ask: &Ask,
    manifest: &ScriptManifest,
    input: &Input,
    secrets: &[Secret],
) -> Result<Ran, String> {
    let stop = Arc::new(AtomicBool::new(false));
    stop_on_a_signal(&stop).map_err(|error| format!("a signal cannot be watched: {error}"))?;
    let given: Vec<(String, String)> = secrets
        .iter()
        .filter_map(|secret| Some((secret.name.clone(), secret.value.clone()?)))
        .collect();
    Ok(run(&Start {
        folder: &ask.folder,
        manifest,
        input: &input.bytes(),
        secrets: &given,
        machine: &Machine::here(),
        clock: &SystemClock,
        stop: &stop,
    }))
}

fn stop_on_a_signal(stop: &Arc<AtomicBool>) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let (mut keyboard, mut asked, mut closed) = {
        let _inside = runtime.enter();
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
            signal(SignalKind::hangup())?,
        )
    };
    let stop = Arc::clone(stop);
    thread::spawn(move || {
        runtime.block_on(async {
            tokio::select! {
                _ = keyboard.recv() => {}
                _ = asked.recv() => {}
                _ = closed.recv() => {}
            }
        });
        stop.store(true, Ordering::Relaxed);
    });
    Ok(())
}

fn places(manifest: &ScriptManifest, cause: Cause<'_>, answer: &Answer) -> String {
    let merged = matches!(cause, Cause::Event(PublicEvent::PullRequestMerged));
    let (card, peek) = if merged {
        (
            "Its badge, on its settings page, as a merged run has no card",
            "Its facts, on its settings page",
        )
    } else {
        ("On the run's card", "In the run's peek and Jump to")
    };
    let mut shown = section(card, &indented(&badge(manifest, answer.badge.as_ref()), 2));
    let mut rows = vec![manifest.name.clone()];
    rows.push(indented(&facts(answer.facts.as_deref()), 2));
    if !merged {
        for action in &manifest.actions {
            rows.push(format!("  button: {}", action.label));
        }
    }
    let rows: Vec<&str> = rows.iter().map(|row| row.trim_end_matches('\n')).collect();
    shown.push_str(&section(peek, &indented(&rows.join("\n"), 2)));
    if let Some(message) = &answer.message {
        let place = match cause {
            Cause::Press(_) => "To the person who pressed",
            Cause::Event(_) => "In Settings, beside this start",
        };
        shown.push_str(&section(place, &indented(message, 2)));
    }
    shown
}

fn badge(manifest: &ScriptManifest, badge: Option<&Option<Badge>>) -> String {
    match badge {
        None => "no change".into(),
        Some(None) => "no badge".into(),
        Some(Some(badge)) => {
            let tone = serde_json::to_value(badge.tone).unwrap_or_default();
            let tone = tone.as_str().unwrap_or_default();
            format!("[{}] {tone} · {}", badge.text, manifest.name)
        }
    }
}

fn facts(facts: Option<&[Fact]>) -> String {
    let Some(facts) = facts else {
        return "no change to its facts".into();
    };
    if facts.is_empty() {
        return "no facts".into();
    }
    let rows: Vec<String> = facts
        .iter()
        .map(|fact| match &fact.link {
            Some(link) => format!("{}: {} ({link})", fact.name, fact.value),
            None => format!("{}: {}", fact.name, fact.value),
        })
        .collect();
    rows.join("\n")
}

fn page(manifest: &ScriptManifest, values: &Settings, secrets: &[Secret]) -> String {
    let mut page = vec![manifest.name.clone()];
    page.extend(manifest.about.clone());
    page.push(format!("version {}", manifest.version));
    if let Some(link) = &manifest.link {
        page.push(format!("{}: {}", link.label, link.url));
    }
    let mut depth = "";
    for setting in &manifest.settings {
        if let Some(section) = &setting.section {
            page.push(section.clone());
            depth = "  ";
        }
        let value = values.get(&setting.id).unwrap_or(&Value::Null);
        page.push(format!("{depth}{}", drawn(setting, value)));
        if let Some(help) = &setting.help {
            page.push(format!("{depth}  {help}"));
        }
    }
    for secret in secrets {
        let state = if secret.value.is_some() {
            "set"
        } else {
            "not set"
        };
        page.push(format!("{}: {state}", secret.name));
    }
    indented(&page.join("\n"), 2)
}

fn drawn(setting: &ScriptSetting, value: &Value) -> String {
    let (value, rule) = match &setting.control {
        ScriptControl::Switch { .. } => {
            let on = value.as_bool().unwrap_or_default();
            (if on { "On" } else { "Off" }.to_owned(), None)
        }
        ScriptControl::Choice { options, .. } => (text(value), Some(options.join(", "))),
        ScriptControl::Number { min, max, unit, .. } => {
            let unit = unit
                .as_ref()
                .map_or(String::new(), |unit| format!(" {unit}"));
            (
                format!("{value}{unit}"),
                Some(format!("a number from {min} to {max}")),
            )
        }
        ScriptControl::Text { .. } => (or_nothing(text(value), "empty"), None),
        ScriptControl::Unknown => (text(value), None),
    };
    let differs = setting
        .per_project
        .then(|| "can differ by project".to_owned());
    let notes: Vec<String> = rule.into_iter().chain(differs).collect();
    if notes.is_empty() {
        format!("{}: {value}", setting.label)
    } else {
        format!("{}: {value} ({})", setting.label, notes.join("; "))
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn or_nothing(text: String, nothing: &str) -> String {
    if text.is_empty() {
        nothing.to_owned()
    } else {
        text
    }
}

fn section(place: &str, body: &str) -> String {
    format!("\n{place}:\n{}\n", body.trim_end_matches('\n'))
}

pub(super) fn indented(text: &str, by: usize) -> String {
    text.lines().fold(String::new(), |mut lines, line| {
        let _ = writeln!(lines, "{:by$}{line}", "");
        lines
    })
}

pub(super) fn plain(text: &str) -> String {
    text.chars().fold(String::new(), |mut plain, one| {
        if one.is_control() && !matches!(one, '\n' | '\t') {
            plain.extend(one.escape_unicode());
        } else {
            plain.push(one);
        }
        plain
    })
}
