use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use foundry_proto::factory::RunId;
use foundry_proto::units::EpochMs;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::private_folder;

const FOLDER: &str = "script-starts";
const KEPT: usize = 20;
const ENDING: &str = ".json";
pub(crate) const CUT_OFF: &str = "Foundry stopped while it ran";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Start {
    pub(crate) version: String,
    pub(crate) digest: String,
    pub(crate) run: RunId,
    pub(crate) event: String,
    pub(crate) event_id: String,
    pub(crate) at: EpochMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<Ended>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ended {
    pub(crate) at: EpochMs,
    pub(crate) outcome: Outcome,
    pub(crate) log: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Answered(Value),
    Failed(String),
    Stopped,
}

fn folder(home: &Path, script: &str) -> PathBuf {
    home.join(FOLDER).join(script)
}

fn numbered(folder: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let number = name
            .to_str()
            .and_then(|name| name.strip_suffix(ENDING))
            .and_then(|number| number.parse().ok());
        if let Some(number) = number {
            found.push((number, entry.path()));
        }
    }
    found.sort_unstable();
    Ok(found)
}

fn write(path: &Path, start: &Start) -> io::Result<()> {
    let whole = path.with_extension("part");
    fs::write(&whole, serde_json::to_vec(start)?)?;
    fs::rename(whole, path)
}

pub(crate) fn begin(home: &Path, script: &str, start: &Start) -> io::Result<PathBuf> {
    let folder = folder(home, script);
    private_folder::make(&home.join(FOLDER))?;
    private_folder::make(&folder)?;
    let held = numbered(&folder)?;
    let next = held.last().map_or(1, |(number, _)| number + 1);
    let path = folder.join(format!("{next}{ENDING}"));
    write(&path, start)?;
    for (_, old) in held.iter().rev().skip(KEPT - 1) {
        fs::remove_file(old)?;
    }
    Ok(path)
}

pub(crate) fn end(path: &Path, start: &Start, ended: Ended) -> io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    write(
        path,
        &Start {
            ended: Some(ended),
            ..start.clone()
        },
    )
}

pub(crate) fn last(home: &Path, script: &str) -> io::Result<Vec<Start>> {
    let held = numbered(&folder(home, script))?;
    let mut starts = Vec::new();
    for (_, path) in held.iter().rev() {
        match fs::read(path) {
            Ok(bytes) => starts.extend(serde_json::from_slice::<Start>(&bytes).ok()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(starts)
}

pub(crate) fn cut_off(home: &Path, now: EpochMs) -> io::Result<()> {
    let scripts = match fs::read_dir(home.join(FOLDER)) {
        Ok(scripts) => scripts,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for script in scripts {
        for (_, path) in numbered(&script?.path())? {
            let Ok(start) = serde_json::from_slice::<Start>(&fs::read(&path)?) else {
                continue;
            };
            if start.ended.is_none() {
                let ended = Ended {
                    at: now,
                    outcome: Outcome::Failed(CUT_OFF.to_owned()),
                    log: String::new(),
                };
                end(&path, &start, ended)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn failing(starts: &[Start], since: EpochMs) -> Option<(&str, EpochMs)> {
    let streak: Vec<_> = starts
        .iter()
        .filter(|start| start.at >= since)
        .filter_map(|start| start.ended.as_ref())
        .filter(|ended| ended.outcome != Outcome::Stopped)
        .map(|ended| match &ended.outcome {
            Outcome::Failed(why) => Some((why.as_str(), ended.at)),
            _ => None,
        })
        .map_while(|failure| failure)
        .collect();
    let third = streak.iter().rev().nth(2)?;
    Some((streak.first()?.0, third.1))
}

#[cfg(test)]
mod tests;
