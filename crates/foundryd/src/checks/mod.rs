use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use crate::clock::Clock;
use crate::git_auth::with_only_path;
use crate::process::{Ran, run_bounded};
use crate::removal::gone;
use crate::secrets::Hider;

pub mod answer;
mod cage;
pub(crate) mod fields;
mod folder;
pub mod kept;
pub mod package;
mod proxy;
mod relay;
pub mod start;
#[cfg(test)]
mod tests;
pub(crate) mod watch;

pub use folder::digest;
pub use package::CONTRACT;

use answer::Finding;
use cage::Cage;
use fields::MINUTES_MAX;
use package::{Package, STAGE};
use proxy::{Proxy, Reach};

const ANSWER_AT_MOST: usize = 1 << 20;
const KEPT_AT_MOST: usize = 64 * 1024;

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
    WrongStage,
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

#[derive(Serialize)]
struct Asked<'a> {
    contract: u32,
    stage: &'static str,
    repo: &'a str,
    issue: &'a Issue,
    pull_request: &'a PullRequest,
    base: &'a str,
    head: &'a str,
    checkout: &'static str,
    diff: &'static str,
    earlier: &'a [Earlier],
}

struct Failed {
    reason: Reason,
    detail: String,
    printed: String,
}

impl Failed {
    fn new(reason: Reason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
            printed: String::new(),
        }
    }

    fn unavailable(error: &io::Error) -> Self {
        Self::new(
            Reason::SandboxUnavailable,
            format!("the sandbox did not start: {error}"),
        )
    }
}

impl Runner {
    pub fn new(
        bwrap: Option<PathBuf>,
        starter: PathBuf,
        scratch: PathBuf,
        clock: Arc<dyn Clock>,
    ) -> Self {
        if let Err(error) = emptied(&scratch) {
            tracing::warn!("what an earlier check left could not be removed: {error}");
        }
        Self {
            bwrap,
            starter,
            scratch,
            clock,
        }
    }

    pub fn run(&self, check: &Check<'_>) -> Outcome {
        let secrets = match spoken(check.package).and_then(|()| named(check)) {
            Ok(secrets) => secrets,
            Err(failed) => return outcome(Err(failed), &Hidden::of(&BTreeMap::new())),
        };
        let hidden = Hidden::of(&secrets);
        outcome(self.answered(check, &secrets, &hidden), &hidden)
    }

    fn answered(
        &self,
        check: &Check<'_>,
        secrets: &BTreeMap<&str, &str>,
        hidden: &Hidden,
    ) -> Result<(Vec<Finding>, String), Failed> {
        let Some(bwrap) = &self.bwrap else {
            return Err(Failed::new(
                Reason::SandboxUnavailable,
                "this machine has no sandbox for a check",
            ));
        };
        let proxy = check
            .package
            .network
            .then(|| Proxy::start(&self.scratch, Reach::of_this_machine()))
            .transpose()
            .map_err(|error| Failed::unavailable(&error))?;
        let socket = proxy.as_ref().map(Proxy::socket);
        let handed = asked(check.input)
            .and_then(|input| start::handed(secrets, &input))
            .map_err(|error| Failed::unavailable(&error))?;
        let mut command = with_only_path(bwrap);
        command.args(cage::arguments(
            &Cage {
                folder: check.folder,
                checkout: check.checkout,
                diff: check.diff,
                starter: &self.starter,
                proxy: socket.as_deref(),
                run: &check.package.run,
            },
            Path::new("/"),
        ));
        let minutes = check.package.minutes.clamp(1, MINUTES_MAX);
        let ran = run_bounded(
            &mut command,
            Duration::from_secs(60) * minutes,
            start::STARTED.len() + ANSWER_AT_MOST,
            &*self.clock,
            Some(handed),
        );
        drop(proxy);
        judged(ran, minutes, &check.input.head, hidden)
    }
}

fn emptied(scratch: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(scratch) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        gone(std::fs::remove_dir_all(entry?.path()))?;
    }
    Ok(())
}

fn spoken(package: &Package) -> Result<(), Failed> {
    if package.contract != CONTRACT {
        return Err(Failed::new(
            Reason::WrongContract,
            format!(
                "the package is for contract {}, not {CONTRACT}",
                package.contract
            ),
        ));
    }
    if package.stage != STAGE {
        return Err(Failed::new(
            Reason::WrongStage,
            format!(
                "the package is for the stage {}, not {STAGE}",
                package.stage
            ),
        ));
    }
    Ok(())
}

fn named<'a>(check: &Check<'a>) -> Result<BTreeMap<&'a str, &'a str>, Failed> {
    let mut held = BTreeMap::new();
    let mut missing = Vec::new();
    for name in &check.package.secrets {
        match check.secrets.get(name).filter(|value| !value.is_empty()) {
            Some(value) => {
                held.insert(name.as_str(), value.as_str());
            }
            None => missing.push(name.as_str()),
        }
    }
    if missing.is_empty() {
        return Ok(held);
    }
    Err(Failed::new(
        Reason::SecretMissing,
        format!("this machine holds no value for {}", missing.join(", ")),
    ))
}

fn asked(input: &Input) -> io::Result<Vec<u8>> {
    Ok(serde_json::to_vec(&Asked {
        contract: CONTRACT,
        stage: STAGE,
        repo: &input.repo,
        issue: &input.issue,
        pull_request: &input.pull_request,
        base: &input.base,
        head: &input.head,
        checkout: cage::CHECKOUT,
        diff: cage::DIFF,
        earlier: &input.earlier,
    })?)
}

fn judged(
    ran: Ran,
    minutes: u32,
    head: &str,
    hidden: &Hidden,
) -> Result<(Vec<Finding>, String), Failed> {
    let (code, stdout, stderr, stdout_cut, stderr_cut) = match ran {
        Ran::NotStarted(error) => return Err(Failed::unavailable(&error)),
        Ran::TimedOut | Ran::Exit { held: true, .. } => {
            return Err(Failed::new(
                Reason::TimedOut,
                format!("no answer in {minutes} min"),
            ));
        }
        Ran::Exit {
            code,
            stdout,
            stderr,
            stdout_cut,
            stderr_cut,
            ..
        } => (code, stdout, stderr, stdout_cut, stderr_cut),
    };
    let said = hidden.text(&stderr, stderr_cut);
    let Some(answer) = stdout.strip_prefix(start::STARTED) else {
        return Err(Failed {
            printed: said,
            ..Failed::new(Reason::SandboxUnavailable, "the sandbox did not start")
        });
    };
    let failed = |reason, detail: String| Failed {
        printed: format!("{said}{}", hidden.text(answer, stdout_cut)),
        ..Failed::new(reason, detail)
    };
    if stdout_cut || stderr_cut || answer.len() > ANSWER_AT_MOST {
        return Err(failed(
            Reason::OutputTooLarge,
            "the output is over 1 MiB".into(),
        ));
    }
    if code != Some(0) {
        let detail = code.map_or_else(
            || "the sandbox was killed".to_owned(),
            |code| format!("the check ended with {code}"),
        );
        return Err(failed(Reason::ExitStatus, detail));
    }
    match answer::read(answer, head) {
        Ok(findings) => Ok((findings, said)),
        Err(reason) => Err(failed(reason, "the answer breaks the contract".into())),
    }
}

fn outcome(answered: Result<(Vec<Finding>, String), Failed>, hidden: &Hidden) -> Outcome {
    match answered {
        Ok((findings, printed)) => Outcome {
            verdict: if findings.is_empty() {
                Verdict::Pass
            } else {
                Verdict::Findings(findings.iter().map(|one| hidden.finding(one)).collect())
            },
            detail: String::new(),
            output: cut(printed),
        },
        Err(failed) => Outcome {
            verdict: Verdict::CouldNotRun(failed.reason),
            detail: failed.detail,
            output: cut(failed.printed),
        },
    }
}

fn cut(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(KEPT_AT_MOST));
    text
}

struct Hidden {
    hider: Hider,
}

impl Hidden {
    fn of(secrets: &BTreeMap<&str, &str>) -> Self {
        let values: Vec<String> = secrets
            .values()
            .flat_map(|value| {
                let quoted = serde_json::Value::from(*value).to_string();
                [(*value).to_owned(), quoted[1..quoted.len() - 1].to_owned()]
            })
            .collect();
        Self {
            hider: Hider::from_values(&values),
        }
    }

    fn text(&self, printed: &[u8], cut: bool) -> String {
        if !cut {
            return self.hider.hide(&String::from_utf8_lossy(printed));
        }
        let torn = printed
            .utf8_chunks()
            .last()
            .map_or(0, |chunk| chunk.invalid().len());
        let whole = &printed[..printed.len() - torn];
        self.hider.hide_cut(&String::from_utf8_lossy(whole))
    }

    fn finding(&self, finding: &Finding) -> Finding {
        Finding {
            id: self.hider.hide(&finding.id),
            path: finding.path.as_deref().map(|path| self.hider.hide(path)),
            line: finding.line,
            title: self.hider.hide(&finding.title),
            fix: finding.fix.as_deref().map(|fix| self.hider.hide(fix)),
        }
    }
}
