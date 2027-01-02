use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use foundry_proto::ids::ProjectId;
use foundry_proto::messages::UiMessage;
use foundry_proto::settings::Project;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::finding::{Earlier, known};
use super::report;
use super::tried::{TryAsked, TryState};
use crate::workspaces::review_result::ReviewExit;

const LOOK_EVERY: Duration = Duration::from_secs(1);
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
const BEGIN_WITHIN: Duration = Duration::from_secs(10 * 60);
const MISSED_LOOKS: u32 = 30;

#[derive(Debug, clap::Args)]
pub struct TryArgs {
    #[arg(long, help = "The project, by its name, its repository or its id")]
    project: String,
    #[arg(long, help = "The commit the pull request is against")]
    base: String,
    #[arg(long, help = "The commit to review")]
    head: String,
    #[arg(
        long,
        value_name = "DIR",
        default_value = ".",
        help = "The repository on this machine that holds the commits"
    )]
    repo: PathBuf,
    #[arg(
        long,
        value_name = "FILE",
        help = "The pull request's title and body, as text"
    )]
    text: Option<PathBuf>,
    #[arg(long, value_name = "FILE", help = "The issue, as text")]
    issue: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        num_args = 1..,
        help = "Instructors' comments on the issue, one file for each. Leave out comments on the pull request: a checker may drop a finding on these words"
    )]
    comments: Vec<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        help = "The findings of earlier reviews, as a JSON array"
    )]
    findings: Option<PathBuf>,
    #[arg(
        long,
        value_name = "COMMIT",
        help = "The head the earlier review read, so what changed since is shown as new"
    )]
    since: Option<String>,
    #[arg(
        long,
        value_name = "NUMBER",
        help = "The pull request's number. This review's sessions can then be resumed for 7 days, and once it finishes those of its earlier reviews are deleted"
    )]
    pull_request: Option<u64>,
    #[arg(
        long,
        value_name = "ID",
        num_args = 1..,
        help = "Run only these personas, by id; left out, every persona that is on by default runs"
    )]
    persona: Vec<String>,
}

#[derive(Deserialize)]
struct Begun {
    id: String,
}

#[must_use]
pub fn try_command(args: &TryArgs) -> ExitCode {
    match run(args) {
        Ok(Ended::Done(text)) => match std::io::stdout().write_all(text.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failed(&format!("the result cannot be printed: {error}")),
        },
        Ok(Ended::Incomplete(why)) => {
            println!("The review is incomplete: {}", report::plain(&why));
            ExitCode::from(u8::from(ReviewExit::Incomplete))
        }
        Err(why) => failed(&why),
    }
}

fn failed(why: &str) -> ExitCode {
    eprintln!("foundryd review-round try: {}", report::plain(why));
    ExitCode::FAILURE
}

enum Ended {
    Done(String),
    Incomplete(String),
}

fn run(args: &TryArgs) -> Result<Ended, String> {
    let port = crate::home::port()?;
    let state: UiMessage = call(port, "/api/state", None)?;
    let UiMessage::State { settings, .. } = state else {
        return Err("the daemon's answer is not its state".to_owned());
    };
    let asked = asked(args, project(&settings.projects, &args.project)?)?;
    let begun: Begun = call(port, "/api/review-tries", Some(&asked))?;
    eprintln!(
        "Reviewing {} against {} in workspace {}. To stop it, archive that workspace.",
        asked.head, asked.base, begun.id
    );
    let path = format!("/api/review-tries/{}", begun.id);
    let mut missed = 0;
    loop {
        match look(port, &path) {
            Ok(Some(TryState::Running)) => missed = 0,
            Ok(Some(TryState::Done { result })) => return Ok(Ended::Done(report::text(&result))),
            Ok(Some(TryState::Incomplete { why })) => return Ok(Ended::Incomplete(why)),
            Ok(None) => {
                return Err(format!(
                    "the daemon no longer knows this review: it started again while the review ran. Archive workspace {}, if it is still there, to end its sessions",
                    begun.id
                ));
            }
            Err(why) if missed >= MISSED_LOOKS => return Err(why),
            Err(_) => missed += 1,
        }
        sleep(LOOK_EVERY);
    }
}

pub(super) fn project(projects: &[Project], named: &str) -> Result<ProjectId, String> {
    let found: Vec<&Project> = projects
        .iter()
        .filter(|one| {
            one.name == named
                || one.id.to_string() == named
                || one.repo.eq_ignore_ascii_case(named)
                || one
                    .repo
                    .trim_end_matches(".git")
                    .to_ascii_lowercase()
                    .ends_with(&format!("/{}", named.to_ascii_lowercase()))
        })
        .collect();
    match found.as_slice() {
        [one] => Ok(one.id),
        [] => Err(format!("no project here is {named:?}")),
        _ => Err(format!(
            "{named:?} names more than one project: give its id"
        )),
    }
}

pub(super) fn asked(args: &TryArgs, project: ProjectId) -> Result<TryAsked, String> {
    let earlier: Vec<Earlier> = match &args.findings {
        None => Vec::new(),
        Some(file) => serde_json::from_str(&read(file)?)
            .map_err(|error| format!("{} does not hold findings: {error}", file.display()))?,
    };
    known(&earlier)?;
    let checkout = repository(&args.repo)?;
    Ok(TryAsked {
        project,
        checkout,
        base: commit(&args.repo, &args.base)?,
        head: commit(&args.repo, &args.head)?,
        since: args
            .since
            .as_deref()
            .map(|since| commit(&args.repo, since))
            .transpose()?,
        pull_request: args.pull_request,
        text: args
            .text
            .as_deref()
            .map(read)
            .transpose()?
            .unwrap_or_default(),
        issue: args
            .issue
            .as_deref()
            .map(read)
            .transpose()?
            .unwrap_or_default(),
        comments: args
            .comments
            .iter()
            .map(|file| read(file))
            .collect::<Result<_, _>>()?,
        earlier,
        personas: args.persona.clone(),
    })
}

fn read(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file)
        .map_err(|error| format!("{} cannot be read: {error}", file.display()))
}

fn rev_parse(repo: &Path, args: &[&str]) -> Option<String> {
    let out = crate::git_copy::git(repo)
        .arg("rev-parse")
        .args(args)
        .output()
        .ok()?;
    let said = String::from_utf8(out.stdout).ok()?;
    let said = said.trim_end_matches('\n');
    (out.status.success() && !said.is_empty()).then(|| said.to_owned())
}

fn commit(repo: &Path, rev: &str) -> Result<String, String> {
    (!rev.starts_with('-'))
        .then(|| rev_parse(repo, &["--verify", "--quiet", &format!("{rev}^{{commit}}")]))
        .flatten()
        .ok_or_else(|| format!("{rev:?} is not a commit in {}", repo.display()))
}

fn repository(repo: &Path) -> Result<PathBuf, String> {
    rev_parse(repo, &["--path-format=absolute", "--git-common-dir"])
        .map(PathBuf::from)
        .ok_or_else(|| format!("{} is not a git repository", repo.display()))
}

fn ask(
    port: u16,
    path: &str,
    body: Option<&TryAsked>,
) -> Result<(String, ureq::http::Response<ureq::Body>), String> {
    let url = format!("http://127.0.0.1:{port}{path}");
    let within = if body.is_some() {
        BEGIN_WITHIN
    } else {
        ANSWER_WITHIN
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(within))
        .http_status_as_error(false)
        .build()
        .into();
    let answer = match body {
        Some(body) => agent.post(&url).send_json(body),
        None => agent.get(&url).call(),
    };
    match answer {
        Ok(response) => Ok((url, response)),
        Err(error) => Err(unanswered(port, &url, body.is_some(), &error)),
    }
}

pub(super) fn unanswered(port: u16, url: &str, starting: bool, error: &ureq::Error) -> String {
    match error {
        ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            format!("no daemon is running on 127.0.0.1:{port}")
        }
        ureq::Error::ConnectionFailed => format!("no daemon is running on 127.0.0.1:{port}"),
        ureq::Error::Timeout(_) if starting => format!(
            "the daemon did not have the review's workspace ready within {} minutes. It may still be making it: when it is ready, the daemon archives it and starts no review",
            BEGIN_WITHIN.as_secs() / 60
        ),
        error => format!("cannot read {url}: {error}"),
    }
}

fn answered<T: DeserializeOwned>(
    url: &str,
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<T, String> {
    let status = response.status();
    if !status.is_success() {
        let said = response
            .body_mut()
            .read_json::<serde_json::Value>()
            .ok()
            .and_then(|body| body["error"].as_str().map(str::to_owned));
        return Err(said.unwrap_or_else(|| format!("{url} answered {status}")));
    }
    response
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_json()
        .map_err(|error| format!("the answer from {url} cannot be read: {error}"))
}

fn call<T: DeserializeOwned>(port: u16, path: &str, body: Option<&TryAsked>) -> Result<T, String> {
    let (url, response) = ask(port, path, body)?;
    answered(&url, response)
}

fn look(port: u16, path: &str) -> Result<Option<TryState>, String> {
    let (url, response) = ask(port, path, None)?;
    if response.status().as_u16() == 404 {
        return Ok(None);
    }
    answered(&url, response).map(Some)
}
