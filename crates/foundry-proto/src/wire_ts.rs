use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ts_rs::{Config, TS, TypeVisitor};

use serde_json::Value;

use crate::away::{TrailEvent, TrailState};
use crate::director_thread::{
    DirectorAction, DirectorEvent, DirectorMessage, DirectorReply, DirectorSaved, DirectorSummary,
};
use crate::factory::tests::accounts::account;
use crate::factory::tests::host_sessions::{
    bare_session, bare_workspace, host_session, manual_workspace,
};
use crate::factory::tests::{held, status, vims_status};
use crate::factory::{
    AccountRecord, ActingAs, AnswerFailure, ClaudeCode, DirectorLearning, FactorySettings,
    FactoryStatus, GatewayKeys, GivenAnswer, HostSettings, HubSkill, MachineHeld, NotHolding,
    Priority, ProjectHost, RunEvent, UnendedRun, VimsSettings,
};
use crate::ids::{
    LessonId, MachineId, ProjectId, ScheduleId, SessionId, SkillId, TerminalId, WorkspaceId,
};
use crate::messages::{Capabilities, MachineStatus, PROTOCOL, UiMessage};
use crate::record::tests::{machine_sample, session, terminal, workspace};
use crate::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use crate::settings::tests::settings_with_lessons;
use crate::settings::{Lesson, Limits, Machine, Project, SharedSettings};
use crate::state::{SessionState, TerminalState};

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundry-proto wire_ts";

fn config() -> Config {
    Config::new().with_large_int("number")
}

struct Collect<'a> {
    cfg: &'a Config,
    seen: BTreeSet<TypeId>,
    decls: BTreeMap<String, String>,
}

impl TypeVisitor for Collect<'_> {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if T::output_path().is_none() || !self.seen.insert(TypeId::of::<T>()) {
            return;
        }
        self.decls.insert(T::ident(self.cfg), T::decl(self.cfg));
        T::visit_dependencies(self);
        T::visit_generics(self);
    }
}

fn decls() -> BTreeMap<String, String> {
    let cfg = config();
    let mut collect = Collect {
        cfg: &cfg,
        seen: BTreeSet::new(),
        decls: BTreeMap::new(),
    };
    collect.visit::<UiMessage>();
    collect.visit::<TrailEvent>();
    collect.visit::<TrailState>();
    collect.visit::<SharedSettings>();
    collect.visit::<FactoryStatus>();
    collect.visit::<FactorySettings>();
    collect.visit::<UnendedRun>();
    collect.visit::<RunEvent>();
    collect.visit::<GivenAnswer>();
    collect.visit::<AnswerFailure>();
    collect.visit::<Priority>();
    collect.visit::<MachineHeld>();
    collect.visit::<AccountRecord>();
    collect.visit::<ClaudeCode>();
    collect.visit::<GatewayKeys>();
    collect.visit::<HubSkill>();
    collect.visit::<HostSettings>();
    collect.visit::<VimsSettings>();
    collect.visit::<ProjectHost>();
    collect.visit::<Limits>();
    collect.visit::<Project>();
    collect.visit::<Machine>();
    collect.visit::<Record<Workspace>>();
    collect.visit::<AnyRecord>();
    collect.visit::<Workspace>();
    collect.visit::<Terminal>();
    collect.visit::<Session>();
    collect.visit::<MachineSample>();
    collect.visit::<SessionState>();
    collect.visit::<TerminalState>();
    collect.visit::<MachineId>();
    collect.visit::<ProjectId>();
    collect.visit::<ScheduleId>();
    collect.visit::<SkillId>();
    collect.visit::<LessonId>();
    collect.visit::<Lesson>();
    collect.visit::<DirectorLearning>();
    collect.visit::<DirectorEvent>();
    collect.visit::<DirectorMessage>();
    collect.visit::<DirectorReply>();
    collect.visit::<DirectorSummary>();
    collect.visit::<DirectorSaved>();
    collect.visit::<DirectorAction>();
    collect.visit::<WorkspaceId>();
    collect.visit::<TerminalId>();
    collect.visit::<SessionId>();
    collect.decls
}

fn build() -> String {
    let mut text = String::new();
    for decl in decls().values() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("export ");
        text.push_str(decl);
        text.push('\n');
    }
    text
}

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/generated/wire.ts")
}

fn compare(expected: &str, file: Option<&str>) -> Result<(), String> {
    match file {
        Some(file) if file == expected => Ok(()),
        Some(_) => Err(format!(
            "web/src/generated/wire.ts is out of date with foundry-proto; regenerate it with: {REGENERATE}"
        )),
        None => Err(format!(
            "web/src/generated/wire.ts is missing; write it with: {REGENERATE}"
        )),
    }
}

#[test]
fn the_committed_wire_types_are_what_foundry_proto_generates() {
    let expected = build();
    let path = path();
    if std::env::var_os("FOUNDRY_BLESS").is_some_and(|v| v == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    let file = std::fs::read_to_string(&path).ok();
    if let Err(refusal) = compare(&expected, file.as_deref()) {
        panic!("{refusal}");
    }
}

#[test]
fn a_stale_or_missing_wire_file_fails_the_check() {
    let expected = build();
    assert_eq!(compare(&expected, Some(&expected)), Ok(()));
    let stale = expected.replacen("export type", "export type Extra = string;\nexport type", 1);
    let refusal = compare(&expected, Some(&stale)).unwrap_err();
    assert!(refusal.contains(REGENERATE), "{refusal}");
    let refusal = compare(&expected, None).unwrap_err();
    assert!(refusal.contains(REGENERATE), "{refusal}");
}

fn split_top(text: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut quoted, mut start) = (0i32, false, 0);
    for (at, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '{' | '<' | '(' | '[' if !quoted => depth += 1,
            '}' | '>' | ')' | ']' if !quoted => depth -= 1,
            c if c == sep && depth == 0 && !quoted => {
                parts.push(text[start..at].trim());
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

fn unwrapped(text: &str) -> &str {
    let text = text.trim();
    match text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(inner) if split_top(text, ' ').len() == 1 => unwrapped(inner),
        _ => text,
    }
}

fn substituted(text: &str, params: &[String], args: &[&str]) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        match params.iter().position(|param| param == word) {
            Some(k) => out.push_str(args[k]),
            None => out.push_str(word),
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

struct Field {
    key: String,
    optional: bool,
    ty: String,
}

struct Wire {
    types: BTreeMap<String, (Vec<String>, String)>,
}

impl Wire {
    fn new() -> Self {
        let mut types = BTreeMap::new();
        for decl in decls().values() {
            let decl = decl.strip_prefix("type ").unwrap();
            let (head, body) = decl.split_once(" = ").unwrap();
            let (name, params) = match head.split_once('<') {
                Some((name, params)) => (
                    name,
                    split_top(params.trim_end_matches('>'), ',')
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                ),
                None => (head, Vec::new()),
            };
            types.insert(
                name.to_owned(),
                (params, body.trim_end_matches(';').to_owned()),
            );
        }
        Self { types }
    }

    fn resolved(&self, ty: &str) -> Result<String, String> {
        let (name, args) = match ty.split_once('<') {
            Some((name, args)) => (name, split_top(args.strip_suffix('>').unwrap_or(args), ',')),
            None => (ty, Vec::new()),
        };
        let (params, body) = self
            .types
            .get(name)
            .ok_or_else(|| format!("{ty} is not a generated type"))?;
        Ok(substituted(body, params, &args))
    }

    fn fields(&self, ty: &str) -> Result<Vec<Field>, String> {
        let ty = unwrapped(ty);
        let parts = split_top(ty, '&');
        if parts.len() > 1 {
            let mut fields = Vec::new();
            for part in parts {
                fields.extend(self.fields(part)?);
            }
            return Ok(fields);
        }
        if split_top(ty, '|').len() > 1 || ty.starts_with("{ [key in") {
            return Err(format!("{ty} is not an object type"));
        }
        let Some(inner) = ty.strip_prefix('{').and_then(|t| t.strip_suffix('}')) else {
            return self.fields(&self.resolved(ty)?);
        };
        split_top(inner, ',')
            .into_iter()
            .map(|field| {
                let (key, ty) = split_top(field, ':')
                    .split_first()
                    .map(|(key, rest)| (*key, rest.join(":")))
                    .ok_or_else(|| format!("{field} is not a field"))?;
                let optional = key.ends_with('?');
                Ok(Field {
                    key: key.trim_end_matches('?').trim_matches('"').to_owned(),
                    optional,
                    ty,
                })
            })
            .collect()
    }

    fn object(&self, ty: &str, value: &Value, at: &str) -> Result<(), String> {
        let fields = self.fields(ty)?;
        let Value::Object(sent) = value else {
            return Err(format!("{at} is declared {ty} but is sent as {value}"));
        };
        if let Some(key) = sent
            .keys()
            .find(|key| !fields.iter().any(|f| &f.key == *key))
        {
            return Err(format!("{at}.{key} is sent but {ty} does not declare it"));
        }
        for field in &fields {
            match sent.get(&field.key) {
                None if field.optional => {}
                None => {
                    return Err(format!(
                        "{at}.{} is declared required in {ty} but is left out of what is sent",
                        field.key
                    ));
                }
                Some(value) => self.conforms(&field.ty, value, &format!("{at}.{}", field.key))?,
            }
        }
        Ok(())
    }

    fn conforms(&self, ty: &str, value: &Value, at: &str) -> Result<(), String> {
        let ty = unwrapped(ty);
        let members = split_top(ty, '|');
        if members.len() > 1 {
            let refusals: Vec<String> = members
                .iter()
                .map(|member| self.conforms(member, value, at))
                .filter_map(Result::err)
                .collect();
            return if refusals.len() < members.len() {
                Ok(())
            } else {
                Err(refusals.join("; nor "))
            };
        }
        let fits = match ty {
            "string" => value.is_string(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ if ty.starts_with('"') => value.as_str() == Some(ty.trim_matches('"')),
            _ if ty.starts_with("Array<") => {
                let item = &ty["Array<".len()..ty.len() - 1];
                let Value::Array(items) = value else {
                    return Err(format!("{at} is declared {ty} but is sent as {value}"));
                };
                for (k, value) in items.iter().enumerate() {
                    self.conforms(item, value, &format!("{at}[{k}]"))?;
                }
                true
            }
            _ if ty.starts_with("{ [key in") => {
                let (_, item) = ty.split_once("]").unwrap();
                let item = item.trim_start_matches('?').trim_start_matches(':');
                let item = item.trim().trim_end_matches('}').trim();
                let Value::Object(entries) = value else {
                    return Err(format!("{at} is declared {ty} but is sent as {value}"));
                };
                for (key, value) in entries {
                    self.conforms(item, value, &format!("{at}[{key}]"))?;
                }
                true
            }
            _ if ty.starts_with('{') || split_top(ty, '&').len() > 1 => {
                return self.object(ty, value, at);
            }
            _ => return self.conforms(&self.resolved(ty)?, value, at),
        };
        if fits {
            Ok(())
        } else {
            Err(format!("{at} is declared {ty} but is sent as {value}"))
        }
    }
}

fn sent() -> Vec<UiMessage> {
    let mut settings = settings_with_lessons();
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    *settings.factory_seen = [(mac, 46), (vps, 12)].into();
    let mut filled = vims_status();
    filled.runs[0].gating = true;
    filled.runs[0].pr_url = Some("https://github.com/original-solutions/foundry/pull/8".into());
    filled.credential = Some(ActingAs::Login {
        login: "tomkaczocha".into(),
    });
    filled.not_holding = Some(NotHolding::HeldBy {
        machine: vps,
        generation: 4,
    });
    let mut app = status();
    app.credential = Some(ActingAs::App {
        slug: "original-solutions-foundry".into(),
    });
    app.not_holding = Some(NotHolding::NoToken {
        login: "rawphp".into(),
    });
    vec![
        UiMessage::State {
            protocol: PROTOCOL,
            records: vec![
                AnyRecord::Workspace(workspace()),
                AnyRecord::Terminal(terminal()),
                AnyRecord::Session(session()),
                AnyRecord::MachineSample(machine_sample()),
            ],
            settings: settings.clone(),
            online: Some(vec![mac, vps]),
            held: [(mac, held())].into(),
            protocols: [(mac, PROTOCOL), (vps, PROTOCOL - 1)].into(),
            status: [(mac, MachineStatus::Online), (vps, MachineStatus::Unknown)].into(),
            acting: Some(mac),
            capabilities: [(mac, Capabilities::of(PROTOCOL))].into(),
            accounts: vec![account(mac), account(vps)],
            hosts_withheld: true,
        },
        UiMessage::State {
            protocol: PROTOCOL,
            records: vec![],
            settings: SharedSettings::default(),
            online: None,
            held: BTreeMap::new(),
            protocols: BTreeMap::new(),
            status: BTreeMap::new(),
            acting: None,
            capabilities: BTreeMap::new(),
            accounts: vec![],
            hosts_withheld: false,
        },
        UiMessage::Record {
            protocol: PROTOCOL,
            record: AnyRecord::Session(session()),
        },
        UiMessage::Settings {
            protocol: PROTOCOL,
            settings,
            acting: Some(vps),
        },
        UiMessage::Settings {
            protocol: PROTOCOL,
            settings: SharedSettings::default(),
            acting: None,
        },
        UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: status(),
        },
        UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: filled,
        },
        UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: app,
        },
        UiMessage::Held {
            protocol: PROTOCOL,
            machine: mac,
            held: held(),
        },
        UiMessage::Held {
            protocol: PROTOCOL,
            machine: vps,
            held: MachineHeld::default(),
        },
        UiMessage::HostRecords {
            protocol: PROTOCOL,
            sessions: vec![host_session(mac), bare_session(vps)],
            workspaces: vec![manual_workspace(mac), bare_workspace(vps)],
        },
        UiMessage::HostRecords {
            protocol: PROTOCOL,
            sessions: vec![],
            workspaces: vec![],
        },
    ]
}

#[test]
fn every_message_sent_to_the_web_matches_its_generated_declaration() {
    let wire = Wire::new();
    for message in sent() {
        let json = serde_json::to_value(&message).unwrap();
        if let Err(refusal) = wire.conforms("UiMessage", &json, "UiMessage") {
            panic!("{refusal}\n{json}");
        }
    }
}

#[test]
fn a_key_left_out_or_sent_undeclared_fails_the_declaration_check() {
    let wire = Wire::new();
    let json = serde_json::to_value(UiMessage::FactoryStatus {
        protocol: PROTOCOL,
        status: status(),
    })
    .unwrap();
    assert_eq!(wire.conforms("UiMessage", &json, "UiMessage"), Ok(()));
    let mut left_out = json.clone();
    left_out["status"]["held_up"][1]
        .as_object_mut()
        .unwrap()
        .remove("workspaces");
    let refusal = wire
        .conforms("UiMessage", &left_out, "UiMessage")
        .unwrap_err();
    assert!(
        refusal.contains("UiMessage.status.held_up[1].workspaces is declared required"),
        "{refusal}"
    );
    let mut undeclared = json.clone();
    undeclared["status"]["runs"][0]["extra"] = Value::Bool(true);
    let refusal = wire
        .conforms("UiMessage", &undeclared, "UiMessage")
        .unwrap_err();
    assert!(
        refusal.contains("UiMessage.status.runs[0].extra is sent but"),
        "{refusal}"
    );
    let mut wrong = json;
    wrong["status"]["pass"] = Value::String("41".into());
    let refusal = wire.conforms("UiMessage", &wrong, "UiMessage").unwrap_err();
    assert!(
        refusal.contains("UiMessage.status.pass is declared number"),
        "{refusal}"
    );
}
