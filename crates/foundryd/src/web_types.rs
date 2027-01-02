use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ts_rs::{Config, TS, TypeVisitor};

use crate::api::accounts::SignInStarted;
use crate::api::away_settings::AwaySaved;
use crate::api::council_settings::{
    CouncilMembers, CouncilReviewSeats, CouncilSaved, CouncilVotes,
};
use crate::api::director_save::DirectorProposalSaved;
use crate::api::director_settings::{
    DirectorCounts, DirectorLearningAdded, DirectorLearningSaved, DirectorLearnings, DirectorSaved,
};
use crate::api::director_thread::{DirectorMessageSent, DirectorThreadList, DirectorWorkShown};
use crate::api::factory::{
    CouncilDecides, CouncilDecidesSaved, FactoryOverview, FleetSettingsSaved, HostSettingsSaved,
    MergeQueueGate, ProjectEdit, ProjectFactorySaved, ProjectHostEdit, ProjectHostSaved, ReadyPull,
    RunEvents, RunFindings, StopRecorded, Written,
};
use crate::api::lessons::LessonList;
use crate::api::machine_link::Link;
use crate::api::machine_storage::{Cleanups, Storage};
use crate::api::projects::{ConfigGate, ConfigLimit, ConfigProblem, ConfigProposed, FactoryConfig};
use crate::api::review_gate_settings::ReviewGateView;
use crate::api::schedules::Create;
use crate::api::search::{FoundIssue, IssueSearch, SkippedProject};
use crate::api::shares::Share;
use crate::api::{Blockers, Chosen, MachineList, Made, Resumed, Start, Waiting};
use crate::factory::runs::answering::OpenDecision;
use crate::placement::{Listed, Preview};
use crate::sessions::brief::{Brief, Mark};
use crate::usage::Usage;
use crate::workspaces::Changes;
use crate::workspaces::Shipping;

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_types";

fn config() -> Config {
    Config::new().with_large_int("number")
}

struct Collect<'a> {
    cfg: &'a Config,
    seen: BTreeSet<TypeId>,
    decls: BTreeMap<String, String>,
    imports: BTreeSet<String>,
}

impl TypeVisitor for Collect<'_> {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if T::output_path().is_none() || !self.seen.insert(TypeId::of::<T>()) {
            return;
        }
        if std::any::type_name::<T>().starts_with("foundry_proto::") {
            self.imports.insert(T::ident(self.cfg));
            return;
        }
        let name = T::ident(self.cfg);
        assert!(
            self.decls
                .insert(name.clone(), without_docs(&T::decl(self.cfg)))
                .is_none(),
            "two REST types are both named {name}"
        );
        T::visit_dependencies(self);
        T::visit_generics(self);
    }
}

fn without_docs(decl: &str) -> String {
    let mut text = decl.to_owned();
    while let Some(start) = text.find("\n/**") {
        let end = text[start..]
            .find("*/\n")
            .map_or(text.len(), |at| start + at + 3);
        text.replace_range(start..end, "");
    }
    text
}

fn collected(cfg: &Config) -> Collect<'_> {
    let mut collect = Collect {
        cfg,
        seen: BTreeSet::new(),
        decls: BTreeMap::new(),
        imports: BTreeSet::new(),
    };
    collect.visit::<FactoryOverview>();
    collect.visit::<ProjectFactorySaved>();
    collect.visit::<Written<ProjectFactorySaved>>();
    collect.visit::<MergeQueueGate>();
    collect.visit::<CouncilDecides>();
    collect.visit::<CouncilDecidesSaved>();
    collect.visit::<RunEvents>();
    collect.visit::<StopRecorded>();
    collect.visit::<FleetSettingsSaved>();
    collect.visit::<HostSettingsSaved>();
    collect.visit::<ProjectHostSaved>();
    collect.visit::<SignInStarted>();
    collect.visit::<RunFindings>();
    collect.visit::<OpenDecision>();
    collect.visit::<ReadyPull>();
    collect.visit::<MachineList>();
    collect.visit::<Made>();
    collect.visit::<Chosen<Made>>();
    collect.visit::<Resumed>();
    collect.visit::<Waiting>();
    collect.visit::<Blockers>();
    collect.visit::<Changes>();
    collect.visit::<Shipping>();
    collect.visit::<Brief>();
    collect.visit::<Mark>();
    collect.visit::<Listed>();
    collect.visit::<Preview>();
    collect.visit::<LessonList>();
    collect.visit::<DirectorProposalSaved>();
    collect.visit::<DirectorSaved>();
    collect.visit::<CouncilSaved>();
    collect.visit::<CouncilMembers>();
    collect.visit::<CouncilVotes>();
    collect.visit::<CouncilReviewSeats>();
    collect.visit::<ReviewGateView>();
    collect.visit::<AwaySaved>();
    collect.visit::<DirectorLearnings>();
    collect.visit::<DirectorLearningAdded>();
    collect.visit::<DirectorLearningSaved>();
    collect.visit::<DirectorCounts>();
    collect.visit::<DirectorThreadList>();
    collect.visit::<DirectorMessageSent>();
    collect.visit::<DirectorWorkShown>();
    collect.visit::<Link>();
    collect.visit::<Usage>();
    collect.visit::<Storage>();
    collect.visit::<Cleanups>();
    collect.visit::<Share>();
    collect.visit::<FactoryConfig>();
    collect.visit::<ConfigProblem>();
    collect.visit::<ConfigGate>();
    collect.visit::<ConfigLimit>();
    collect.visit::<ConfigProposed>();
    collect.visit::<IssueSearch>();
    collect.visit::<FoundIssue>();
    collect.visit::<SkippedProject>();
    collect.visit::<ProjectEdit>();
    collect.visit::<ProjectHostEdit>();
    collect.visit::<Start>();
    collect.visit::<Create>();
    collect.visit::<crate::digest::shape::Digest>();
    collect.visit::<crate::api::schedules::ScheduleRuns>();
    collect.visit::<crate::api::schedules::Change>();
    collect.visit::<crate::raise::Item>();
    collect
}

fn build() -> String {
    let cfg = config();
    let collect = collected(&cfg);
    for name in &collect.imports {
        assert!(
            !collect.decls.contains_key(name),
            "rest.ts declares {name}, which it also imports"
        );
    }
    let mut text = String::new();
    if !collect.imports.is_empty() {
        let names: Vec<&str> = collect.imports.iter().map(String::as_str).collect();
        text.push_str(&format!(
            "import type {{ {} }} from \"./wire\";\n\n",
            names.join(", ")
        ));
    }
    let mut first = true;
    for decl in collect.decls.values() {
        if !first {
            text.push('\n');
        }
        first = false;
        text.push_str("export ");
        text.push_str(decl);
        text.push('\n');
    }
    text
}

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/generated/rest.ts")
}

fn compare(expected: &str, file: Option<&str>) -> Result<(), String> {
    match file {
        Some(file) if file == expected => Ok(()),
        Some(_) => Err(format!(
            "web/src/generated/rest.ts is out of date with the daemon's response types; regenerate it with: {REGENERATE}"
        )),
        None => Err(format!(
            "web/src/generated/rest.ts is missing; write it with: {REGENERATE}"
        )),
    }
}

#[test]
fn the_committed_rest_types_are_what_the_daemon_serialises() {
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
fn the_generated_file_carries_no_comments() {
    let text = build();
    assert!(!text.contains("/*") && !text.contains("//"), "{text}");
}

#[test]
fn a_stale_or_missing_rest_file_fails_the_check() {
    let expected = build();
    assert_eq!(compare(&expected, Some(&expected)), Ok(()));
    let stale = expected.replacen("export type", "export type Extra = string;\nexport type", 1);
    let refusal = compare(&expected, Some(&stale)).unwrap_err();
    assert!(refusal.contains(REGENERATE), "{refusal}");
    let refusal = compare(&expected, None).unwrap_err();
    assert!(refusal.contains(REGENERATE), "{refusal}");
}

#[test]
fn a_choose_create_answer_declares_the_machine_beside_the_made_answer() {
    let text = build();
    assert!(
        text.contains("export type Chosen<T> = { machine: MachineId, } & T;"),
        "{text}"
    );
    assert!(
        text.contains("export type Made = { id: string, error?: string, warning?: string, };"),
        "{text}"
    );
}

#[test]
fn a_project_edit_answer_declares_its_unreadable_flag() {
    let text = build();
    assert!(text.contains("export type Written<T> = "), "{text}");
    assert!(text.contains("unreadable: boolean"), "{text}");
}

#[test]
fn a_lesson_list_declares_each_held_lesson_with_its_project_name() {
    let text = build();
    assert!(
        text.contains("export type LessonList = { lessons: Array<HeldLesson>, };"),
        "{text}"
    );
    assert!(
        text.contains(
            "export type HeldLesson = { project_name: string | null, id: LessonId, skill: string, \
             text: string, session: SessionId, project: ProjectId | null, at: number, \
             exported: boolean, };"
        ),
        "{text}"
    );
    assert!(
        text.lines().next().unwrap().contains(" LessonId,"),
        "{text}"
    );
}

#[test]
fn a_machine_link_and_a_shared_file_declare_the_fields_the_web_reads() {
    let text = build();
    assert!(
        text.contains(
            "export type MachineLink = { online: boolean, why: string | null, ago_secs: number | null, };"
        ),
        "{text}"
    );
    assert!(
        text.contains("export type SharedFile = { name: string, type: string, size: number, };"),
        "{text}"
    );
}

#[test]
fn a_learning_list_declares_its_learnings_as_the_wire_director_learning() {
    let text = build();
    assert!(
        text.contains("export type DirectorLearnings = { learnings: Array<DirectorLearning>, };"),
        "{text}"
    );
    assert!(
        text.lines().next().unwrap().contains(" DirectorLearning,"),
        "{text}"
    );
    assert!(!text.contains("ProjectLearning"), "{text}");
}

#[test]
fn the_director_counts_declare_each_kinds_decided_and_unchanged() {
    let text = build();
    assert!(
        text.contains("export type DirectorCount = { decided: number, unchanged: number, };"),
        "{text}"
    );
    assert!(
        text.contains(
            "export type DirectorCounts = { needs_info: DirectorCount, stuck_retry: DirectorCount, };"
        ),
        "{text}"
    );
}

#[test]
fn the_factory_answers_the_web_reads_are_declared() {
    let text = build();
    for declared in [
        "RunEvents = { run: RunId, events: Array<RunEvent>, };",
        "StopRecorded = { stopped: boolean, already: boolean, message: string, };",
        "FleetSettingsSaved = { settings: FactorySettings, };",
        "HostSettingsSaved = { settings: HostSettings, };",
        "ProjectHostSaved = { host: ProjectHost, };",
        "SignInStarted = { sign_in: string, terminal: TerminalId, };",
    ] {
        assert!(
            text.contains(&format!("export type {declared}")),
            "{declared} is not in:\n{text}"
        );
    }
}
