use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Component, Path};

use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, open, openat};
use nix::sys::stat::{FileStat, Mode, SFlag, fstat, fstatat};
use nix::unistd::{UnlinkatFlags, unlinkat};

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

impl From<Errno> for Left {
    fn from(errno: Errno) -> Self {
        match errno {
            Errno::ELOOP | Errno::ENOTDIR => Self::Linked,
            errno => Self::Failed(io::Error::from(errno).kind()),
        }
    }
}

pub(super) fn remove(
    projects: &Path,
    transcript: &Path,
    conversation: &str,
) -> Result<Removed, Left> {
    let root = match std::fs::canonicalize(projects) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Removed::NotThere),
        Err(error) => return Err(Left::Failed(error.kind())),
    };
    let (project, name) = inside(&[projects, &root], transcript).ok_or(Left::Outside)?;
    if name.to_str() != Some(format!("{conversation}.jsonl").as_str()) {
        return Err(Left::AnotherSession);
    }
    let folder_flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let root = open(&root, folder_flags, Mode::empty())?;
    let Some(folder) = there(openat(&root, project, folder_flags, Mode::empty()))? else {
        return Ok(Removed::NotThere);
    };
    let file_flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
    let Some(file) = there(openat(&folder, name, file_flags, Mode::empty()))? else {
        return Ok(Removed::NotThere);
    };
    let read = fstat(&file)?;
    if !plain(&read) {
        return Err(Left::NotAPlainFile);
    }
    if first_session(file)
        .map_err(|error| Left::Failed(error.kind()))?
        .as_deref()
        != Some(conversation)
    {
        return Err(Left::AnotherSession);
    }
    unlink_same(&folder, name, &read)
}

fn unlink_same(folder: &impl AsFd, name: &OsStr, read: &FileStat) -> Result<Removed, Left> {
    let now = fstatat(folder, name, AtFlags::AT_SYMLINK_NOFOLLOW)?;
    if (now.st_dev, now.st_ino) != (read.st_dev, read.st_ino) {
        return Err(Left::Changed);
    }
    unlinkat(folder, name, UnlinkatFlags::NoRemoveDir)?;
    Ok(Removed::Gone)
}

fn there(opened: nix::Result<OwnedFd>) -> Result<Option<OwnedFd>, Left> {
    match opened {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::ENOENT) => Ok(None),
        Err(errno) => Err(errno.into()),
    }
}

fn plain(stat: &FileStat) -> bool {
    let kind = SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT;
    kind == SFlag::S_IFREG && stat.st_nlink == 1
}

fn inside<'a>(roots: &[&Path], transcript: &'a Path) -> Option<(&'a OsStr, &'a OsStr)> {
    let below = roots
        .iter()
        .find_map(|root| transcript.strip_prefix(root).ok())?;
    let mut parts = below.components();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Component::Normal(project)), Some(Component::Normal(name)), None) => {
            Some((project, name))
        }
        _ => None,
    }
}

fn first_session(file: OwnedFd) -> io::Result<Option<String>> {
    let mut lines = BufReader::new(File::from(file).take(READ_AT_MOST));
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
