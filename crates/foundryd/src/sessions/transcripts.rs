use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path};

use crate::plain_file::{Folder, identity, is_missing_or_a_link};

const READ_AT_MOST: u64 = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Removed {
    Gone,
    NotThere,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Left {
    Outside,
    Linked,
    NotAPlainFile,
    AnotherSession,
    Changed,
    Failed(io::ErrorKind),
}

impl fmt::Display for Left {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Outside => f.write_str("it is not in Claude Code's transcript folder"),
            Self::Linked => f.write_str("it is a link, or its folder is"),
            Self::NotAPlainFile => f.write_str("it is not a plain file"),
            Self::AnotherSession => f.write_str("it does not carry the session's id"),
            Self::Changed => f.write_str("it changed while it was checked"),
            Self::Failed(kind) => write!(f, "it could not be read or deleted: {kind}"),
        }
    }
}

impl From<io::Error> for Left {
    fn from(error: io::Error) -> Self {
        if is_missing_or_a_link(&error) {
            return Self::Linked;
        }
        match error.kind() {
            io::ErrorKind::InvalidInput => Self::NotAPlainFile,
            kind => Self::Failed(kind),
        }
    }
}

pub(super) fn remove(
    projects: &Path,
    transcript: &Path,
    conversation: &str,
) -> Result<Removed, Left> {
    let Some(root) = there(std::fs::canonicalize(projects))? else {
        return Ok(Removed::NotThere);
    };
    let (project, name) = inside(&[projects, &root], transcript).ok_or(Left::Outside)?;
    if name.strip_suffix(".jsonl") != Some(conversation) {
        return Err(Left::AnotherSession);
    }
    let Some(folder) = there(Folder::open(&root, &[project]))? else {
        return Ok(Removed::NotThere);
    };
    let Some(file) = there(folder.existing_to_read(name))? else {
        return Ok(Removed::NotThere);
    };
    let read = identity(&file.metadata()?);
    if first_session(file)?.as_deref() != Some(conversation) {
        return Err(Left::AnotherSession);
    }
    match there(folder.remove_same(name, read))? {
        Some(true) => Ok(Removed::Gone),
        Some(false) => Err(Left::Changed),
        None => Ok(Removed::NotThere),
    }
}

fn there<T>(opened: io::Result<T>) -> Result<Option<T>, Left> {
    match opened {
        Ok(opened) => Ok(Some(opened)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn inside<'a>(roots: &[&Path], transcript: &'a Path) -> Option<(&'a str, &'a str)> {
    let below = roots
        .iter()
        .find_map(|root| transcript.strip_prefix(root).ok())?;
    let mut parts = below.components();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Component::Normal(project)), Some(Component::Normal(name)), None) => {
            Some((project.to_str()?, name.to_str()?))
        }
        _ => None,
    }
}

fn first_session(file: File) -> io::Result<Option<String>> {
    let mut lines = BufReader::new(file.take(READ_AT_MOST));
    let mut line = Vec::new();
    loop {
        line.clear();
        if lines.read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        let Ok(said) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        if let Some(id) = said.get("sessionId").and_then(serde_json::Value::as_str) {
            return Ok(Some(id.to_owned()));
        }
    }
}

#[cfg(test)]
#[path = "tests/transcripts.rs"]
mod tests;
