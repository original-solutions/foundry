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
use nix::sys::signal::killpg;
use nix::unistd::Pid;

use super::answer::{Answer, Unread};
use super::input::Input;
use crate::checks::kept;
use crate::clock::Clock;
use crate::lock::lock;
use crate::process::kill_group;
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
    pub(crate) input: &'a Input,
    pub(crate) secrets: &'a [(String, String)],
    pub(crate) machine: &'a Machine,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) stop: &'a AtomicBool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    NotStarted,
    Exited(Option<i32>),
    TooLong,
    NotAnObject,
    Broken(Vec<String>),
    NoAnswer(u32),
    Stopped,
}

impl fmt::Display for Failure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NotStarted => out.write_str("it could not be started"),
            Failure::Exited(Some(code)) => write!(out, "it exited with {code}"),
            Failure::Exited(None) => out.write_str("it was ended by a signal"),
            Failure::TooLong => out.write_str("its output was over 64 KiB"),
            Failure::NotAnObject => out.write_str("its output is not one JSON object"),
            Failure::Broken(_) => out.write_str("its answer breaks a rule"),
            Failure::NoAnswer(1) => out.write_str("no answer in 1 minute"),
            Failure::NoAnswer(minutes) => write!(out, "no answer in {minutes} minutes"),
            Failure::Stopped => out.write_str("it was stopped"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Ran {
    pub(crate) answer: Result<Answer, Failure>,
    pub(crate) log: String,
}

pub(crate) fn run(start: &Start<'_>) -> Ran {
    let _ = start;
    todo!()
}

#[derive(Default)]
struct Heard {
    bytes: Vec<u8>,
    cut: bool,
}

impl Heard {
    fn last(&mut self, more: &[u8]) {
        self.bytes.extend_from_slice(more);
        self.cut = true;
    }
}

fn hidden_log(log: &Heard, _: &Hider, _: &[String]) -> String {
    String::from_utf8_lossy(&log.bytes).into_owned()
}

#[cfg(test)]
mod tests;
