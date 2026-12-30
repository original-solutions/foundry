use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{CliUpdate, Provider};

use crate::claude_auth::CONFIG_DIR_VAR;
use crate::cli_install::{self, Latest};
use crate::cli_version::{at_least, is_version};
use crate::codex_auth::HOME_VAR;
use crate::lock::lock;
use crate::process::exit_code_within;

const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
const UPDATE_WITHIN: Duration = Duration::from_secs(10 * 60);
const ANSWER_AT_MOST: u64 = 64 * 1024;
const HOMES: [&str; 3] = [HOME_VAR, CONFIG_DIR_VAR, crate::sessions::grok::HOME];

#[derive(Clone)]
pub struct CliUpdates(Arc<Inner>);

struct Inner {
    commands: BTreeMap<Provider, Vec<String>>,
    latest: Option<Latest>,
    machine: Box<dyn Fn() -> String + Send + Sync>,
    answer_within: Duration,
    update_within: Duration,
    clis: Mutex<BTreeMap<Provider, Cli>>,
    woken: AtomicBool,
}

#[derive(Default)]
struct Cli {
    installed: Option<String>,
    latest: Option<String>,
    next_at: Option<Duration>,
    checking: bool,
    unable: Option<String>,
    update: Option<Update>,
    failed: Option<Failed>,
}

struct Update {
    installed: String,
    latest: String,
    step: Step,
}

#[derive(Clone, Copy)]
enum Step {
    Running,
    Ended(Outcome),
    ReadAgain(Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Succeeded,
    Failed,
    TimedOut,
}

struct Failed {
    installed: String,
    text: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Seen {
    pub version: Option<String>,
    pub reading: bool,
    pub unread: bool,
    pub asked: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Noted {
    pub updates: Vec<CliUpdate>,
    pub read_again: Vec<Provider>,
}

impl CliUpdates {
    pub(crate) fn new(
        commands: [(Provider, Vec<String>); 4],
        latest: Option<Latest>,
        machine: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Inner {
            commands: commands.into(),
            latest,
            machine: Box::new(machine),
            answer_within: ANSWER_WITHIN,
            update_within: UPDATE_WITHIN,
            clis: Mutex::default(),
            woken: AtomicBool::new(false),
        }))
    }

    pub(crate) fn woken(&self) -> bool {
        self.0.woken.load(Ordering::SeqCst)
    }

    pub(crate) fn note(&self, now: Duration, seen: [(Provider, Seen); 4]) -> Noted {
        self.0.woken.store(false, Ordering::SeqCst);
        let mut noted = Noted::default();
        let mut clis = lock(&self.0.clis);
        for (provider, seen) in seen {
            let cli = clis.entry(provider).or_default();
            cli.installed.clone_from(&seen.version);
            let read_again = cli.advance(provider, &seen, &self.0.machine);
            if read_again {
                noted.read_again.push(provider);
            }
            noted
                .updates
                .extend(cli.entry(provider, seen.reading || read_again));
            if cli.check_due(now)
                && let Some(url) = self.0.latest.as_ref().and_then(|of| of.of(provider))
            {
                cli.checking = true;
                cli.next_at = Some(now + CHECK_EVERY);
                self.check(provider, url);
            }
        }
        drop(clis);
        noted.updates.sort_by_key(|update| update.provider);
        noted
    }

    fn check(&self, provider: Provider, url: String) {
        let updates = self.clone();
        tokio::spawn(async move {
            let within = updates.0.answer_within;
            let read = tokio::task::spawn_blocking(move || {
                fetched(&url, within).and_then(|answer| version_in(provider, &answer))
            })
            .await
            .unwrap_or_else(|_| Err("the read of it stopped early".to_owned()));
            updates.checked(provider, read);
        });
    }

    fn checked(&self, provider: Provider, read: Result<String, String>) {
        {
            let mut clis = lock(&self.0.clis);
            let cli = clis.entry(provider).or_default();
            cli.checking = false;
            let name = name(provider);
            match read {
                Ok(latest) => {
                    if cli.unable.take().is_some() {
                        tracing::info!(%latest, "the latest version of {name} can be read again");
                    }
                    cli.latest = Some(latest);
                }
                Err(why) => {
                    if cli.unable.as_ref() != Some(&why) {
                        tracing::warn!(%why, "the latest version of {name} cannot be read");
                        cli.unable = Some(why);
                    }
                }
            }
        }
        self.wake();
    }

    pub(crate) fn start(&self, provider: Provider) -> Result<(), String> {
        let name = name(provider);
        let machine = (self.0.machine)();
        let nothing = || format!("{name} has no update to install on {machine}.");
        let argv = self.0.commands.get(&provider).ok_or_else(nothing)?;
        let mut command =
            command(provider, argv, cli_install::update_vars()).ok_or_else(nothing)?;
        {
            let mut clis = lock(&self.0.clis);
            let cli = clis.get_mut(&provider).ok_or_else(nothing)?;
            if cli.update.is_some() {
                return Err(format!("{name} is already being updated on {machine}."));
            }
            let (installed, latest) = cli.newer().ok_or_else(nothing)?;
            tracing::info!(%installed, %latest, "updating {name}");
            cli.failed = None;
            cli.update = Some(Update {
                installed,
                latest,
                step: Step::Running,
            });
        }
        self.wake();
        let updates = self.clone();
        tokio::spawn(async move {
            let ended = exit_code_within(&mut command, updates.0.update_within).await;
            let outcome = match ended {
                Ok(0) => Outcome::Succeeded,
                Err("timed out") => Outcome::TimedOut,
                Ok(_) | Err(_) => Outcome::Failed,
            };
            tracing::info!(?ended, "the update of {name} ended");
            if let Some(update) = lock(&updates.0.clis)
                .get_mut(&provider)
                .and_then(|cli| cli.update.as_mut())
            {
                update.step = Step::Ended(outcome);
            }
            updates.wake();
        });
        Ok(())
    }

    fn wake(&self) {
        self.0.woken.store(true, Ordering::SeqCst);
    }
}

impl Cli {
    fn check_due(&self, now: Duration) -> bool {
        self.installed.is_some() && !self.checking && self.next_at.is_none_or(|next| now >= next)
    }

    fn newer(&self) -> Option<(String, String)> {
        let (installed, latest) = self.installed.as_ref().zip(self.latest.as_ref())?;
        (is_version(installed) && !at_least(installed, latest))
            .then(|| (installed.clone(), latest.clone()))
    }

    fn advance(&mut self, provider: Provider, seen: &Seen, machine: &dyn Fn() -> String) -> bool {
        let Some(update) = &mut self.update else {
            if let Some(installed) = &seen.version {
                self.failed.take_if(|failed| failed.installed != *installed);
            }
            return false;
        };
        let outcome = match update.step {
            Step::Running => return false,
            Step::Ended(_) if seen.reading => return false,
            Step::Ended(outcome) => {
                update.step = Step::ReadAgain(outcome);
                return true;
            }
            Step::ReadAgain(_) if seen.reading || seen.asked => return false,
            Step::ReadAgain(outcome) => outcome,
        };
        let installed = match (&seen.version, seen.unread) {
            (Some(installed), false) => installed.clone(),
            _ if outcome == Outcome::Succeeded => return false,
            _ => update.installed.clone(),
        };
        self.failed = (!at_least(&installed, &update.latest)).then(|| Failed {
            text: said(provider, outcome, &installed, machine),
            installed,
        });
        self.update = None;
        false
    }

    fn entry(&self, provider: Provider, reading: bool) -> Option<CliUpdate> {
        if let Some(update) = &self.update {
            let there = self.installed.is_some() || reading;
            let running = !matches!(update.step, Step::ReadAgain(_));
            return (running || there).then(|| CliUpdate {
                provider,
                installed: update.installed.clone(),
                latest: update.latest.clone(),
                running: true,
                failed: None,
            });
        }
        let (installed, latest) = self.newer()?;
        Some(CliUpdate {
            provider,
            installed,
            latest,
            running: false,
            failed: self.failed.as_ref().map(|failed| failed.text.clone()),
        })
    }
}

fn said(
    provider: Provider,
    outcome: Outcome,
    installed: &str,
    machine: &dyn Fn() -> String,
) -> String {
    let word = word(provider);
    match outcome {
        Outcome::Failed => {
            let machine = machine();
            format!("`{word} update` failed. Run it on {machine} to see why.")
        }
        Outcome::TimedOut => format!("`{word} update` did not finish within 10 minutes."),
        Outcome::Succeeded => {
            let name = name(provider);
            format!("`{word} update` ran, and {name} is still {installed}.")
        }
    }
}

fn name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Antigravity => "Antigravity",
        Provider::Grok => "Grok",
        Provider::Unknown => "That agent",
    }
}

fn word(provider: Provider) -> &'static str {
    match provider {
        Provider::Antigravity => "agy",
        other => other.as_str(),
    }
}

fn command(
    provider: Provider,
    argv: &[String],
    set: Vec<(&'static str, std::ffi::OsString)>,
) -> Option<tokio::process::Command> {
    let (program, rest) = argv.split_first()?;
    let mut command = tokio::process::Command::new(program);
    command.args(rest).arg("update").stdin(Stdio::null());
    for name in HOMES
        .into_iter()
        .map(str::to_owned)
        .chain(crate::sessions::kept_from(provider))
    {
        command.env_remove(name);
    }
    command.envs(set);
    Some(command)
}

fn fetched(url: &str, within: Duration) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(within))
        .http_status_as_error(false)
        .https_only(url.starts_with("https://"))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("it answered {}", response.status().as_u16()));
    }
    response
        .body_mut()
        .with_config()
        .limit(ANSWER_AT_MOST)
        .read_to_string()
        .map_err(|error| error.to_string())
}

fn version_in(provider: Provider, answer: &str) -> Result<String, String> {
    let field = |name: &str| {
        serde_json::from_str::<serde_json::Value>(answer)
            .ok()?
            .get(name)?
            .as_str()
            .map(str::to_owned)
    };
    match provider {
        Provider::Claude | Provider::Grok => Some(answer.trim().to_owned()),
        Provider::Codex => {
            field("tag_name").and_then(|tag| tag.strip_prefix("rust-v").map(str::to_owned))
        }
        Provider::Antigravity => field("version"),
        Provider::Unknown => None,
    }
    .filter(|version| is_version(version))
    .ok_or_else(|| "its answer is not a version".to_owned())
}

#[cfg(test)]
impl CliUpdates {
    pub(crate) fn none() -> Self {
        Self::new(
            [
                Provider::Claude,
                Provider::Codex,
                Provider::Antigravity,
                Provider::Grok,
            ]
            .map(|provider| (provider, Vec::new())),
            None,
            || "this machine".to_owned(),
        )
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
