use std::collections::BTreeMap;

use foundry_proto::ids::ProjectId;
use foundry_proto::script::{
    FleetScript, ScriptChange, ScriptCopy, ScriptManifest, ScriptProject, ScriptValues,
};
use uuid::Uuid;

use super::manifest::{takes, value_rule};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

pub type FellBack = Vec<(Option<ProjectId>, String)>;

pub fn changed(
    name: &str,
    held: Option<&FleetScript>,
    change: &ScriptChange,
) -> Result<FleetScript, Refused> {
    let listed = || {
        held.cloned()
            .ok_or_else(|| Refused(format!("holds no script called {name}")))
    };
    match change {
        ScriptChange::TurnOn {
            id,
            at,
            copy,
            projects,
        } => {
            let script = match held {
                Some(script) => script.clone(),
                None => added(name, copy, *at)?,
            };
            Ok(turned_on(script, *id, *at, projects.as_deref()))
        }
        ScriptChange::TurnOff => Ok(FleetScript {
            on: false,
            ..listed()?
        }),
        ScriptChange::AddProject { project, id, at } => {
            let mut script = listed()?;
            let entry = entry(*id, *at, &script.manifest);
            script.projects.entry(*project).or_insert(entry);
            Ok(script)
        }
        ScriptChange::RemoveProject { project } => {
            let mut script = listed()?;
            script.projects.remove(project);
            Ok(script)
        }
        ScriptChange::SetValues { project, values } => {
            let mut script = listed()?;
            check(&script.manifest, project.is_some(), values)?;
            match project {
                None => script.values.clone_from(values),
                Some(project) if values.is_empty() => {
                    script.project_values.remove(project);
                }
                Some(project) => {
                    script.project_values.insert(*project, values.clone());
                }
            }
            Ok(script)
        }
        ScriptChange::UseVersion { id, at, copy } => {
            let script = listed()?;
            named(name, copy)?;
            Ok(with_version(script, *id, *at, copy))
        }
    }
}

fn named(name: &str, copy: &ScriptCopy) -> Result<(), Refused> {
    if copy.manifest.name == name {
        Ok(())
    } else {
        Err(Refused(format!(
            "was given the manifest of {} for the script {name}",
            copy.manifest.name
        )))
    }
}

fn added(name: &str, copy: &ScriptCopy, at: u64) -> Result<FleetScript, Refused> {
    named(name, copy)?;
    Ok(FleetScript {
        digest: copy.digest.clone(),
        manifest: copy.manifest.clone(),
        on: false,
        added: at,
        values: ScriptValues::new(),
        project_values: BTreeMap::new(),
        projects: BTreeMap::new(),
    })
}

fn entry(id: Uuid, at: u64, manifest: &ScriptManifest) -> ScriptProject {
    ScriptProject {
        id,
        since: manifest
            .events
            .iter()
            .map(|event| (event.clone(), at))
            .collect(),
    }
}

fn turned_on(
    script: FleetScript,
    id: Uuid,
    at: u64,
    projects: Option<&[ProjectId]>,
) -> FleetScript {
    let chosen: Vec<ProjectId> = match projects {
        Some(projects) => projects.to_vec(),
        None => script.projects.keys().copied().collect(),
    };
    let projects = chosen
        .into_iter()
        .map(|project| {
            let kept = script.on.then(|| script.projects.get(&project)).flatten();
            let entry = kept
                .cloned()
                .unwrap_or_else(|| entry(id, at, &script.manifest));
            (project, entry)
        })
        .collect();
    FleetScript {
        on: true,
        projects,
        ..script
    }
}

fn with_version(script: FleetScript, id: Uuid, at: u64, copy: &ScriptCopy) -> FleetScript {
    let projects = script
        .projects
        .iter()
        .map(|(project, held)| {
            let since = copy
                .manifest
                .events
                .iter()
                .map(|event| (event.clone(), held.since.get(event).copied().unwrap_or(at)))
                .collect();
            (*project, ScriptProject { id, since })
        })
        .collect();
    let (values, project_values, _) = carried(&script, &copy.manifest);
    FleetScript {
        digest: copy.digest.clone(),
        manifest: copy.manifest.clone(),
        values,
        project_values,
        projects,
        ..script
    }
}

pub fn carried(
    script: &FleetScript,
    manifest: &ScriptManifest,
) -> (ScriptValues, BTreeMap<ProjectId, ScriptValues>, FellBack) {
    let mut fell_back = FellBack::new();
    let values = still_taken(manifest, None, &script.values, &mut fell_back);
    let mut project_values = BTreeMap::new();
    for (project, held) in &script.project_values {
        let kept = still_taken(manifest, Some(*project), held, &mut fell_back);
        if !kept.is_empty() {
            project_values.insert(*project, kept);
        }
    }
    (values, project_values, fell_back)
}

fn still_taken(
    manifest: &ScriptManifest,
    project: Option<ProjectId>,
    held: &ScriptValues,
    fell_back: &mut FellBack,
) -> ScriptValues {
    let mut kept = ScriptValues::new();
    for (id, value) in held {
        let one = ScriptValues::from([(id.clone(), value.clone())]);
        if check(manifest, project.is_some(), &one).is_ok() {
            kept.extend(one);
        } else {
            fell_back.push((project, id.clone()));
        }
    }
    kept
}

fn check(
    manifest: &ScriptManifest,
    for_project: bool,
    values: &ScriptValues,
) -> Result<(), Refused> {
    for (id, value) in values {
        let Some(setting) = manifest.settings.iter().find(|setting| setting.id == *id) else {
            return Err(Refused(format!(
                "has no setting {id} in the script {}",
                manifest.name
            )));
        };
        if for_project && !setting.per_project {
            return Err(Refused(format!(
                "cannot take {id} for one project: it has one value for every project"
            )));
        }
        if !takes(&setting.control, value) {
            return Err(Refused(format!(
                "cannot take that value for {id}: it must be {}",
                value_rule(&setting.control)
            )));
        }
    }
    Ok(())
}

pub fn values_for(script: &FleetScript, project: &ProjectId) -> ScriptValues {
    let mut values = script.values.clone();
    if let Some(own) = script.project_values.get(project) {
        values.extend(own.clone());
    }
    super::input::settings(&script.manifest, &values)
}

#[cfg(test)]
pub(crate) mod tests;
