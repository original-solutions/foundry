use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read, Write as _};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use foundry_proto::script::ScriptManifest;
use serde::{Deserialize, Serialize};

use super::answer::{Answer, Unread};
use crate::checks::kept;
use crate::clock::Clock;
use crate::git_auth::with_only_path;
use crate::lock::lock;
use crate::process::{group_is_gone, kill_group};
use crate::secrets::Hider;
use crate::tail::tail_bytes;
use crate::{cli_install, private_folder};

pub(crate) const OUTPUT_MAX: usize = 64 * 1024;
pub(crate) const LOG_MAX: usize = 64 * 1024;

const LOG_HEARD: usize = 2 * LOG_MAX;
const POLL: Duration = Duration::from_millis(10);
const PIPE_POLLS: u32 = 100;
const GROUP_POLLS: u32 = 200;
const LANG: &str = "C.UTF-8";

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Machine {
    pub(crate) path: Option<OsString>,
    pub(crate) home: Option<OsString>,
    pub(crate) lang: Option<OsString>,
    pub(crate) temp: PathBuf,
}

impl Machine {
    pub(crate) fn here() -> Self {
        let (path, home) = (std::env::var_os("PATH"), std::env::var_os("HOME"));
        Self {
            path: cli_install::path_with_local_bin(path.as_deref(), home.as_deref()).or(path),
            home,
            lang: std::env::var_os("LANG"),
            temp: std::env::temp_dir(),
        }
    }
}

pub(crate) struct Start<'a> {
    pub(crate) folder: &'a Path,
    pub(crate) manifest: &'a ScriptManifest,
    pub(crate) input: &'a [u8],
    pub(crate) secrets: &'a [(String, String)],
    pub(crate) machine: &'a Machine,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) stop: &'a AtomicBool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Failure {
    NotStarted,
    Exited(Option<i32>),
    TooLong,
    NotAnObject,
    Broken(Vec<String>),
    NoAnswer(u32),
    Stopped,
    KeeperEnded,
}

impl fmt::Display for Failure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NotStarted => out.write_str("it could not be started"),
            Failure::Exited(Some(code)) => write!(out, "it exited with {code}"),
            Failure::Exited(None) => out.write_str("a signal ended it"),
            Failure::TooLong => out.write_str("its output was over 64 KiB"),
            Failure::NotAnObject => out.write_str("its output is not one JSON object"),
            Failure::Broken(_) => out.write_str("its answer breaks a rule"),
            Failure::NoAnswer(1) => out.write_str("no answer in 1 minute"),
            Failure::NoAnswer(minutes) => write!(out, "no answer in {minutes} minutes"),
            Failure::Stopped => out.write_str("it was stopped"),
            Failure::KeeperEnded => out.write_str("Foundry's keeper of it ended first"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Ran {
    pub(crate) answer: Result<Answer, Failure>,
    pub(crate) log: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Raw {
    ended: Result<(), Failure>,
    output: Vec<u8>,
    log: Vec<u8>,
    log_cut: bool,
}

impl Raw {
    pub(crate) fn failed(why: Failure) -> Self {
        Self {
            ended: Err(why),
            output: Vec::new(),
            log: Vec::new(),
            log_cut: false,
        }
    }

    fn not_started(what: &str, error: &io::Error) -> Self {
        Self {
            log: format!("{what}: {error}\n").into_bytes(),
            ..Self::failed(Failure::NotStarted)
        }
    }

    pub(crate) fn read(self, secrets: &[(String, String)]) -> Ran {
        let values: Vec<String> = secrets.iter().map(|(_, value)| value.clone()).collect();
        let hider = Hider::from_values(&values);
        Ran {
            answer: self
                .ended
                .and_then(|()| answer(&self.output))
                .map(|answer| answer.hidden(&hider)),
            log: hidden_log(&self.log, self.log_cut, &hider, &values),
        }
    }
}

pub(crate) fn run(start: &Start<'_>) -> Ran {
    raw(start, |_| {}).read(start.secrets)
}

pub(crate) fn raw(start: &Start<'_>, spawned: impl FnOnce(u32)) -> Raw {
    let temp = match Temp::new(&start.machine.temp) {
        Ok(temp) => temp,
        Err(error) => return Raw::not_started("a temporary folder cannot be made", &error),
    };
    let mut command = match command(start, &temp.0) {
        Ok(command) => command,
        Err(error) => return Raw::not_started("the script's folder cannot be opened", &error),
    };
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Raw::not_started("the command of plugin.json cannot be started", &error);
        }
    };
    spawned(child.id());
    give(&mut child, start.input);
    let output = hear(child.stdout.take(), Heard::first);
    let log = hear(child.stderr.take(), Heard::last);
    let ended = wait(&mut child, &output, start);
    kill_group(&mut child);
    until(GROUP_POLLS, || group_is_gone(&child));
    until(PIPE_POLLS, || lock(&output).ended && lock(&log).ended);
    let (output, log) = (lock(&output), lock(&log));
    Raw {
        ended: ended.and_then(|status| exited(status, output.cut)),
        output: output.bytes.clone(),
        log: log.bytes.clone(),
        log_cut: log.cut,
    }
}

fn command(start: &Start<'_>, temp: &Path) -> io::Result<Command> {
    let folder = start.folder.canonicalize()?;
    let mut argv = start.manifest.run.iter();
    let program = argv.next().map_or("", String::as_str);
    let mut command = if program.contains('/') {
        with_only_path(folder.join(program))
    } else {
        with_only_path(program)
    };
    command
        .args(argv)
        .current_dir(folder)
        .envs(start.secrets.iter().map(|(name, value)| (name, value)))
        .env(
            "LANG",
            start.machine.lang.clone().unwrap_or_else(|| LANG.into()),
        )
        .env("TMPDIR", temp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    for (name, value) in [("PATH", &start.machine.path), ("HOME", &start.machine.home)] {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    Ok(command)
}

fn give(child: &mut Child, input: &[u8]) {
    let Some(mut pipe) = child.stdin.take() else {
        return;
    };
    let bytes = input.to_vec();
    thread::spawn(move || {
        let _ = pipe.write_all(&bytes);
    });
}

fn wait(
    child: &mut Child,
    output: &Mutex<Heard>,
    start: &Start<'_>,
) -> Result<ExitStatus, Failure> {
    let minutes = start.manifest.minutes;
    let limit = Duration::from_secs(60 * u64::from(minutes));
    let begun = start.clock.now();
    loop {
        if lock(output).cut {
            return Err(Failure::TooLong);
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(_) => return Err(Failure::Exited(None)),
        }
        if start.stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        if start.clock.now().saturating_sub(begun) >= limit {
            return Err(Failure::NoAnswer(minutes));
        }
        thread::sleep(POLL);
    }
}

fn exited(status: ExitStatus, cut: bool) -> Result<(), Failure> {
    if cut {
        return Err(Failure::TooLong);
    }
    if status.success() {
        return Ok(());
    }
    Err(Failure::Exited(
        status.code().filter(|_| status.signal().is_none()),
    ))
}

fn answer(output: &[u8]) -> Result<Answer, Failure> {
    Answer::read(output).map_err(|unread| match unread {
        Unread::NotAnObject => Failure::NotAnObject,
        Unread::Broken(fields) => Failure::Broken(fields),
    })
}

fn hidden_log(log: &[u8], cut: bool, hider: &Hider, values: &[String]) -> String {
    let hidden = hider.hide(&String::from_utf8_lossy(log));
    let half_a_secret = if cut {
        2 * values.iter().map(String::len).max().unwrap_or(0)
    } else {
        0
    };
    let whole = hidden.len().saturating_sub(half_a_secret);
    tail_bytes(&hidden, whole.min(LOG_MAX)).to_owned()
}

fn until(polls: u32, done: impl Fn() -> bool) {
    for _ in 0..polls {
        if done() {
            return;
        }
        thread::sleep(POLL);
    }
}

#[derive(Default)]
struct Heard {
    bytes: Vec<u8>,
    cut: bool,
    ended: bool,
}

impl Heard {
    fn first(&mut self, more: &[u8]) {
        let room = OUTPUT_MAX - self.bytes.len();
        self.cut |= more.len() > room;
        self.bytes.extend_from_slice(&more[..more.len().min(room)]);
    }

    fn last(&mut self, more: &[u8]) {
        self.bytes.extend_from_slice(more);
        if let Some(over) = self
            .bytes
            .len()
            .checked_sub(LOG_HEARD)
            .filter(|over| *over > 0)
        {
            self.bytes.drain(..over);
            self.cut = true;
        }
    }
}

fn hear(
    pipe: Option<impl Read + Send + 'static>,
    keep: fn(&mut Heard, &[u8]),
) -> Arc<Mutex<Heard>> {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let writer = heard.clone();
    thread::spawn(move || {
        let mut buffer = [0; 8 * 1024];
        if let Some(mut pipe) = pipe {
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => keep(&mut lock(&writer), &buffer[..read]),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        }
        lock(&writer).ended = true;
    });
    heard
}

struct Temp(PathBuf);

impl Temp {
    fn new(parent: &Path) -> io::Result<Self> {
        let folder = parent.join(format!("foundry-script-{}", uuid::Uuid::new_v4()));
        private_folder::make_new(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = kept::delete(&self.0) {
            eprintln!(
                "warning: {}, the temporary folder of a script, cannot be deleted: {error}",
                self.0.display()
            );
        }
    }
}

#[cfg(test)]
mod tests;
