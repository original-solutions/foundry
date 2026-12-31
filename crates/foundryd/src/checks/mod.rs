use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use crate::clock::Clock;

pub mod answer;
mod cage;
pub mod package;
mod proxy;
mod relay;
pub mod start;
#[cfg(test)]
mod tests;

use answer::Finding;
use package::Package;

pub const CONTRACT: u32 = 1;

#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    pub key: String,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Earlier {
    pub from: String,
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Input {
    pub repo: String,
    pub issue: Issue,
    pub pull_request: PullRequest,
    pub base: String,
    pub head: String,
    pub earlier: Vec<Earlier>,
}

pub struct Check<'a> {
    pub package: &'a Package,
    pub folder: &'a Path,
    pub checkout: &'a Path,
    pub diff: &'a Path,
    pub input: &'a Input,
    pub secrets: &'a BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    SandboxUnavailable,
    SecretMissing,
    TimedOut,
    OutputTooLarge,
    ExitStatus,
    AnswerInvalid,
    WrongContract,
    WrongHead,
    PassWithFindings,
    FindingsEmpty,
    TooManyFindings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Findings(Vec<Finding>),
    CouldNotRun(Reason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub verdict: Verdict,
    pub detail: String,
    pub output: String,
}

pub struct Runner {
    bwrap: Option<PathBuf>,
    starter: PathBuf,
    scratch: PathBuf,
    clock: Arc<dyn Clock>,
}

impl Runner {
    pub fn new(
        bwrap: Option<PathBuf>,
        starter: PathBuf,
        scratch: PathBuf,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            bwrap,
            starter,
            scratch,
            clock,
        }
    }

    pub fn run(&self, _check: &Check<'_>) -> Outcome {
        let _ = (&self.bwrap, &self.starter, &self.scratch, &self.clock);
        Outcome {
            verdict: Verdict::Pass,
            detail: String::new(),
            output: String::new(),
        }
    }
}
