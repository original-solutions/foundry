use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use foundry_proto::factory::{MachineHeld, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::script::{
    FleetScript, HeldScript, ScriptBadge, ScriptDrop, ScriptFact, ScriptManifest, ScriptProject,
    ScriptValues,
};
use foundry_proto::settings::SharedSettings;
use foundry_proto::units::EpochMs;
use serde::Serialize;
use serde_json::Value;

use super::{DAY, due, items, lines, looks, of_script};
use crate::factory::github_repo;
use crate::scripts::safe_mode;
use crate::scripts::standing::Standing;
use crate::scripts::starts::{self, Outcome, Start};
use crate::store::{Store, StoreError};

pub(crate) type Starts = BTreeMap<String, Vec<Start>>;
pub(crate) type Waiting = BTreeSet<(ProjectId, String)>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    SafeMode,
    Off,
    Waiting(String),
    Failing(String),
    On,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Lacks {
    pub(crate) machine: String,
    pub(crate) script: bool,
    pub(crate) secrets: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ShownProject {
    pub(crate) project: ProjectId,
    pub(crate) waiting: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ShownDrop {
    pub(crate) run: RunId,
    #[serde(flatten)]
    pub(crate) drop: ScriptDrop,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ShownScript {
    pub(crate) name: String,
    pub(crate) digest: String,
    pub(crate) manifest: ScriptManifest,
    pub(crate) on: bool,
    pub(crate) state: State,
    pub(crate) values: ScriptValues,
    pub(crate) project_values: BTreeMap<ProjectId, ScriptValues>,
    pub(crate) projects: Vec<ShownProject>,
    pub(crate) lacks: Vec<Lacks>,
    pub(crate) dropped: Vec<ShownDrop>,
    pub(crate) starts: Vec<Start>,
    #[serde(skip)]
    added: EpochMs,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Copy {
    pub(crate) name: String,
    pub(crate) digest: String,
    pub(crate) manifest: ScriptManifest,
    pub(crate) machines: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct OnRun {
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) badge: Option<ScriptBadge>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) facts: Vec<ScriptFact>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ShownRun {
    pub(crate) run: RunId,
    pub(crate) scripts: Vec<OnRun>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Shown {
    pub(crate) safe_mode: bool,
    pub(crate) unconfirmed: Vec<String>,
    pub(crate) scripts: Vec<ShownScript>,
    pub(crate) held: Vec<Copy>,
    pub(crate) runs: Vec<ShownRun>,
}

#[derive(Clone, Copy)]
pub(crate) struct Seen {
    pub(crate) me: MachineId,
    pub(crate) acting: MachineId,
    pub(crate) stopped: bool,
    pub(crate) now: EpochMs,
}

pub(crate) fn stopped(home: &Path, settings: &SharedSettings) -> bool {
    let told = safe_mode::told(home);
    settings.scripts_stopped
        || safe_mode::wish(home)
            .is_some_and(|wish| wish.on && !(told.wish == Some(wish.id) && told.accepted))
}

fn projects_of<'a>(
    settings: &'a SharedSettings,
    script: &'a FleetScript,
    run: &'a RunId,
) -> impl Iterator<Item = (ProjectId, &'a ScriptProject)> {
    settings
        .projects
        .iter()
        .filter(|project| {
            github_repo(&project.repo).is_some_and(|repo| repo.eq_ignore_ascii_case(run.repo()))
        })
        .filter_map(|project| Some((project.id, script.projects.get(&project.id)?)))
}

pub(crate) fn waiting(
    store: &Store,
    settings: &SharedSettings,
    name: &str,
    script: &FleetScript,
    now: EpochMs,
) -> Result<Waiting, StoreError> {
    let mut found = Waiting::new();
    if !script.on {
        return Ok(found);
    }
    let young = now.0.saturating_sub(DAY);
    let Some(from) = script
        .projects
        .values()
        .flat_map(|project| project.since.values())
        .min()
    else {
        return Ok(found);
    };
    for run in store.runs_with_a_line_from(EpochMs((*from).max(young)))? {
        let mut read = None;
        for (project, entry) in projects_of(settings, script, &run) {
            let (records, held) = match &read {
                Some(read) => read,
                None => read.insert((of_script(store, name, &run)?, lines(store, &run, "", "")?)),
            };
            let standing = Standing(records);
            found.extend(
                due(held, script, entry)
                    .filter(|line| line.ms > young && !standing.settled(&line.payload.id))
                    .map(|line| (project, line.payload.id.clone())),
            );
        }
    }
    Ok(found)
}

fn lacks(machine: String, held: Option<&MachineHeld>, name: &str, script: &FleetScript) -> Lacks {
    let copy = held.and_then(|held| {
        held.scripts
            .iter()
            .find(|copy| copy.manifest.name == name && copy.digest == script.digest)
    });
    let secrets = script
        .manifest
        .secrets
        .iter()
        .filter(|secret| {
            !copy.is_some_and(|copy| {
                copy.secrets
                    .iter()
                    .any(|held| held.name == **secret && held.set)
            })
        })
        .cloned();
    Lacks {
        machine,
        script: copy.is_none(),
        secrets: if copy.is_some() {
            secrets.collect()
        } else {
            Vec::new()
        },
    }
}

fn why(lacks: &Lacks) -> Option<String> {
    let machine = &lacks.machine;
    if lacks.script {
        return Some(format!("{machine} coordinates and does not hold it"));
    }
    (!lacks.secrets.is_empty()).then(|| {
        format!(
            "{machine} coordinates and lacks its secret {}",
            lacks.secrets.join(", ")
        )
    })
}

pub(crate) fn copies(store: &Store) -> Result<Vec<(MachineId, HeldScript)>, StoreError> {
    Ok(store
        .helds()?
        .into_iter()
        .flat_map(|(machine, held)| held.scripts.into_iter().map(move |copy| (machine, copy)))
        .collect())
}

fn held(store: &Store, settings: &SharedSettings, stopped: bool) -> Result<Vec<Copy>, StoreError> {
    let mut all: BTreeMap<(String, String), Copy> = BTreeMap::new();
    for (machine, copy) in copies(store)? {
        if settings.machine(machine).is_none() {
            continue;
        }
        let key = (copy.manifest.name.clone(), copy.digest.clone());
        all.entry(key)
            .or_insert_with(|| Copy {
                name: copy.manifest.name.clone(),
                digest: copy.digest.clone(),
                manifest: unlinked(copy.manifest, stopped),
                machines: Vec::new(),
            })
            .machines
            .push(settings.machine_name(machine));
    }
    Ok(all.into_values().collect())
}

fn unlinked(manifest: ScriptManifest, stopped: bool) -> ScriptManifest {
    ScriptManifest {
        link: manifest.link.filter(|_| !stopped),
        ..manifest
    }
}

fn runs(store: &Store, settings: &SharedSettings) -> Result<Vec<ShownRun>, StoreError> {
    let mut of: BTreeMap<RunId, BTreeSet<String>> = BTreeMap::new();
    for held in store.script_runs_with_a_badge_or_facts()? {
        of.entry(held.record.run)
            .or_default()
            .insert(held.record.script);
    }
    let mut shown = Vec::new();
    for (run, names) in of {
        let mut scripts = Vec::new();
        for name in names {
            let entry = settings
                .scripts
                .get(&name)
                .filter(|script| script.on)
                .and_then(|script| projects_of(settings, script, &run).next())
                .map(|(_, entry)| entry);
            let Some(entry) = entry else {
                continue;
            };
            let records = of_script(store, &name, &run)?;
            let standing = Standing(&records);
            let badge = standing.badge(entry.id).cloned();
            let facts = standing.facts(entry.id).to_vec();
            if badge.is_some() || !facts.is_empty() {
                scripts.push(OnRun { name, badge, facts });
            }
        }
        if !scripts.is_empty() {
            shown.push(ShownRun { run, scripts });
        }
    }
    Ok(shown)
}

pub(crate) fn shown(
    store: &Store,
    settings: &SharedSettings,
    seen: Seen,
) -> Result<Shown, StoreError> {
    let helds = store.helds()?;
    let mut dropped = items::dropped(store, settings)?;
    let mut scripts = Vec::new();
    for (name, script) in &settings.scripts {
        let waiting = waiting(store, settings, name, script, seen.now)?;
        let of = |machine: MachineId| {
            lacks(
                settings.machine_name(machine),
                helds.get(&machine),
                name,
                script,
            )
        };
        let state = if seen.stopped {
            State::SafeMode
        } else if !script.on {
            State::Off
        } else {
            why(&of(seen.acting)).map_or(State::On, State::Waiting)
        };
        scripts.push(ShownScript {
            name: name.clone(),
            digest: script.digest.clone(),
            manifest: unlinked(script.manifest.clone(), seen.stopped),
            on: script.on,
            state,
            values: script.values.clone(),
            project_values: script.project_values.clone(),
            projects: script
                .projects
                .keys()
                .map(|project| ShownProject {
                    project: *project,
                    waiting: waiting.iter().filter(|(of, _)| of == project).count(),
                })
                .collect(),
            lacks: settings
                .machines
                .iter()
                .map(|machine| of(machine.id))
                .filter(|lacks| lacks.script || !lacks.secrets.is_empty())
                .collect(),
            dropped: dropped
                .remove(name)
                .unwrap_or_default()
                .into_iter()
                .map(|(run, drop)| ShownDrop { run, drop })
                .collect(),
            starts: Vec::new(),
            added: EpochMs(script.added),
        });
    }
    Ok(Shown {
        safe_mode: seen.stopped,
        unconfirmed: looks::unconfirmed(store, settings, seen.me, seen.stopped)?,
        scripts,
        held: held(store, settings, seen.stopped)?,
        runs: if seen.stopped {
            Vec::new()
        } else {
            runs(store, settings)?
        },
    })
}

fn hide_what_it_shows(start: &mut Start) {
    let answer = match start.ended.as_mut().map(|ended| &mut ended.outcome) {
        Some(Outcome::Answered(Value::Object(answer))) => answer,
        _ => return,
    };
    answer.retain(|field, _| field == "message");
}

impl Shown {
    pub(crate) fn with_starts(mut self, mut all: Starts) -> Self {
        for script in &mut self.scripts {
            script.starts = all.remove(&script.name).unwrap_or_default();
            if script.state == State::On
                && let Some((why, _)) = starts::failing(&script.starts, script.added)
            {
                script.state = State::Failing(why.to_owned());
            }
            if self.safe_mode {
                for start in &mut script.starts {
                    hide_what_it_shows(start);
                }
            }
        }
        self
    }
}

pub(crate) fn starts_here(home: &Path, names: &[String]) -> io::Result<Starts> {
    names
        .iter()
        .map(|name| Ok((name.clone(), starts::last(home, name)?)))
        .collect()
}
