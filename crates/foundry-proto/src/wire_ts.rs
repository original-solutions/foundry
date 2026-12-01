use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ts_rs::{Config, TS, TypeVisitor};

use crate::factory::{
    FactorySettings, FactoryStatus, GatewayKeys, HostSettings, MachineHeld, Priority, ProjectHost,
    VimsSettings,
};
use crate::ids::{MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId};
use crate::messages::UiMessage;
use crate::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use crate::settings::{Limits, Machine, Project, SharedSettings};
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

fn build() -> String {
    let cfg = config();
    let mut collect = Collect {
        cfg: &cfg,
        seen: BTreeSet::new(),
        decls: BTreeMap::new(),
    };
    collect.visit::<UiMessage>();
    collect.visit::<SharedSettings>();
    collect.visit::<FactoryStatus>();
    collect.visit::<FactorySettings>();
    collect.visit::<Priority>();
    collect.visit::<MachineHeld>();
    collect.visit::<GatewayKeys>();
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
    collect.visit::<WorkspaceId>();
    collect.visit::<TerminalId>();
    collect.visit::<SessionId>();
    let mut text = String::new();
    for decl in collect.decls.values() {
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
