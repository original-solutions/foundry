use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read as _, Write};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use foundry_proto::factory::RunId;
use foundry_proto::hex::encode;
use foundry_proto::script::ScriptManifest;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use super::run::{Failure, Machine, Ran, Raw, Start, raw};
use crate::clock::SystemClock;
use crate::git_auth::with_only_path;
use crate::private_folder;
use crate::process::{kill_group_of, no_group_of};

const POLL: Duration = Duration::from_millis(10);
const LOCKS: &str = "script-locks";
const COMMAND: &str = "script-keeper";

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Ask {
    pub(crate) folder: PathBuf,
    pub(crate) manifest: ScriptManifest,
    pub(crate) input: Vec<u8>,
    pub(crate) secrets: Vec<(String, String)>,
    pub(crate) machine: Machine,
    pub(crate) lock: PathBuf,
}

#[derive(Serialize, Deserialize)]
enum Said {
    Started(u32),
    Ended(Raw),
}

pub(crate) fn lock_of(home: &Path, script: &str, run: &RunId) -> PathBuf {
    let named = digest(&SHA256, format!("{script}\0{run}").as_bytes());
    home.join(LOCKS).join(encode(named.as_ref()))
}

#[derive(Clone, Debug)]
pub(crate) struct Keeper {
    pub(crate) program: PathBuf,
}

impl Keeper {
    pub(crate) fn start(&self, ask: &Ask, stop: &AtomicBool) -> Ran {
        match self.spawned(ask) {
            Ok((child, said)) => heard(child, &said, stop),
            Err(error) => {
                tracing::warn!(%error, "a script's keeper cannot be started");
                Raw::failed(Failure::NotStarted)
            }
        }
        .read(&ask.secrets)
    }

    fn spawned(&self, ask: &Ask) -> io::Result<(Child, Receiver<Said>)> {
        if let Some(folder) = ask.lock.parent() {
            private_folder::make(folder)?;
        }
        let mut line = serde_json::to_vec(ask)?;
        line.push(b'\n');
        let mut child = with_only_path(&self.program)
            .arg(COMMAND)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(asked) = child.stdin.as_mut() {
            let _ = asked.write_all(&line);
        }
        let said = listen(child.stdout.take());
        Ok((child, said))
    }
}

fn listen(stdout: Option<ChildStdout>) -> Receiver<Said> {
    let (tell, said) = channel();
    thread::spawn(move || {
        for line in stdout
            .into_iter()
            .flat_map(|out| BufReader::new(out).lines())
        {
            let Some(word) = line.ok().and_then(|line| serde_json::from_str(&line).ok()) else {
                return;
            };
            if tell.send(word).is_err() {
                return;
            }
        }
    });
    said
}

fn heard(mut keeper: Child, said: &Receiver<Said>, stop: &AtomicBool) -> Raw {
    let mut script = None;
    let ended = loop {
        if stop.load(Ordering::SeqCst) {
            drop(keeper.stdin.take());
        }
        match said.recv_timeout(POLL) {
            Ok(Said::Started(group)) => script = Some(group),
            Ok(Said::Ended(raw)) => break Some(raw),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break None,
        }
    };
    if ended.is_none() {
        let _ = keeper.kill();
    }
    let _ = keeper.wait();
    ended.unwrap_or_else(|| {
        if let Some(group) = script {
            ended_for_good(group);
        }
        Raw::failed(if stop.load(Ordering::SeqCst) {
            Failure::Stopped
        } else {
            Failure::KeeperEnded
        })
    })
}

fn ended_for_good(group: u32) {
    kill_group_of(group);
    while !no_group_of(group) {
        thread::sleep(POLL);
    }
}

pub fn command() -> ExitCode {
    let mut asked = BufReader::new(io::stdin());
    let mut line = String::new();
    if asked.read_line(&mut line).is_err() {
        return ExitCode::FAILURE;
    }
    let Ok(ask) = serde_json::from_str::<Ask>(&line) else {
        return ExitCode::FAILURE;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let ended = stop.clone();
    thread::spawn(move || {
        let _ = asked.read_to_end(&mut Vec::new());
        ended.store(true, Ordering::SeqCst);
    });
    let held = match locked(&ask.lock, &stop) {
        Ok(Some(held)) => held,
        Ok(None) => {
            say(&Said::Ended(Raw::failed(Failure::Stopped)));
            return ExitCode::SUCCESS;
        }
        Err(_) => {
            say(&Said::Ended(Raw::failed(Failure::NotStarted)));
            return ExitCode::FAILURE;
        }
    };
    let mut group = None;
    let raw = raw(
        &Start {
            folder: &ask.folder,
            manifest: &ask.manifest,
            input: &ask.input,
            secrets: &ask.secrets,
            machine: &ask.machine,
            clock: &SystemClock,
            stop: &stop,
        },
        |started| {
            group = Some(started);
            say(&Said::Started(started));
        },
    );
    if let Some(group) = group {
        ended_for_good(group);
    }
    let _ = fs::remove_file(&ask.lock);
    drop(held);
    say(&Said::Ended(raw));
    ExitCode::SUCCESS
}

fn say(word: &Said) {
    let mut out = io::stdout().lock();
    if let Ok(mut line) = serde_json::to_vec(word) {
        line.push(b'\n');
        let _ = out.write_all(&line).and_then(|()| out.flush());
    }
}

fn locked(path: &Path, stop: &AtomicBool) -> io::Result<Option<Flock<File>>> {
    while !stop.load(Ordering::SeqCst) {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path)?;
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(held) if still_there(&held, path) => return Ok(Some(held)),
            Ok(_) => {}
            Err((_, Errno::EWOULDBLOCK | Errno::EINTR)) => thread::sleep(POLL),
            Err((_, errno)) => return Err(errno.into()),
        }
    }
    Ok(None)
}

fn still_there(held: &File, path: &Path) -> bool {
    let (Ok(held), Ok(there)) = (held.metadata(), fs::metadata(path)) else {
        return false;
    };
    (held.dev(), held.ino()) == (there.dev(), there.ino())
}

#[cfg(test)]
pub(crate) mod tests;
