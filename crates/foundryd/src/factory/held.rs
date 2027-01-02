//! The GitHub logins, the skill, the gateway keys and the Vims token this machine holds.
//!
//! Every [`CHECK_EVERY`] this machine reads the logins it holds a token for, its default login,
//! which gateway keys are set, and whether the `factory-build` skill is installed for the
//! service user, and writes a [`MachineHeld`] record when any differs from what it last wrote,
//! the first check at once, and again every [`REWRITE_EVERY`] when nothing differs. The age
//! between checks and between writes is read on the sleep-counting clock of [`crate::clock`].
//! Only the names of the secrets are listed, and the default login (which is no secret) is read:
//! no token or key is read, and none is ever logged.
//!
//! A list of names that cannot be read at all, or a default login that cannot be read, fails
//! the check: nothing is written and the old record stays. `gateway` and `vims` (whether the
//! Vims token's name is listed, never its value) are `None` only when the list read for them
//! alone cannot be read.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{
    ANTIGRAVITY_ACCOUNTS_OPEN, AccountRecord, AccountStatus, AgentCan, AgentHeld, AgentHeldModel,
    ClaudeCode, CliUpdate, FactoryBody, GatewayKeys, GatewayUrlSource, HostKind, KeysMode,
    MachineHeld, Provider, SessionKeys,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use crate::antigravity::{AgyEnv, AgyRead, OLDEST_VERSION, agy_env, agy_read, new_enough};
use crate::cli_update::{CliUpdates, Seen};
use crate::clock::Clock;
use crate::codex_models::{self, CODEX_READ_HOME, CodexRead};
use crate::factory::cutoff::CUT_OFF_AFTER;
use crate::factory::status::{Freshness, factory_on};
use crate::file_stamp::FileStamp;
use crate::grok_auth::{SignInFile, sign_in_file};
use crate::lock::lock;
use crate::process::ran;
use crate::sandbox::{CREDENTIALS_REASON, SANDBOX_REASON, SandboxCheck};
use crate::secrets::SecretsError;
use crate::secrets::{self, Secrets};
use crate::sessions::account_choice;
use crate::sessions::account_choice::Login;
use crate::sessions::claude::ClaudeVersion;
use crate::sessions::factory::{BuildSources, ReadBuildSources};
use crate::sessions::grok;
use crate::sessions::links::LinkCheck;
use crate::store::{Applied, Store, StoreError};

/// Why a check wrote nothing.
#[derive(Debug, thiserror::Error)]
enum HeldError {
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the store did not take the record: {0:?}")]
    NotStored(Applied),
}

/// How often the logins and the skill are checked.
pub const CHECK_EVERY: Duration = Duration::from_secs(5);

/// How long a record that has not changed stands before it is written again, at a new version.
/// A copy of it that an older build stored on a peer, re-serialised without the fields this build
/// adds, is replaced by the next write, which nothing else would make while nothing changes.
/// That older build is one from before `default` and `gateway`: once no fleet can hold one, the
/// rewrite can go. A peer at protocol 7 or above, which #376 brings, has both fields.
pub const REWRITE_EVERY: Duration = Duration::from_secs(10 * 60);

pub const UNHEARD_AFTER: Duration = Duration::from_secs(CUT_OFF_AFTER.as_secs() / 2);

/// How often the clock is read while waiting. It only paces the reads: the wait is measured on
/// the clock.
const POLL: Duration = Duration::from_millis(100);

#[derive(Default)]
struct HubWatch {
    path: Option<PathBuf>,
    switch: Option<PathBuf>,
    hub: crate::skills::hub::Hub,
    seen: SkillSeen,
}

#[derive(Default)]
struct SkillSeen {
    had: bool,
    missed: bool,
}

impl SkillSeen {
    fn note(&mut self, has: bool) -> bool {
        if has {
            self.had = true;
            self.missed = false;
            return true;
        }
        let held = self.had && !self.missed;
        self.missed = true;
        if !held {
            self.had = false;
        }
        held
    }
}

const REVIEW_LINK: &str = ".claude/skills/review-gate";

const PYTHON: &str = "python3";

pub const REVIEW_PROBE_EVERY: Duration = Duration::from_secs(60 * 60);

pub const SANDBOX_CHECK_EVERY: Duration = Duration::from_secs(60);

pub const SANDBOX_NOT_SAID: &str =
    "its foundryd does not say whether it can start the sandbox: update foundryd on it";

pub const SANDBOX_REFUSED: &str = "sandbox_refused";

const SANDBOX_CHECK: &str = "the sandbox check";
const NOT_CHECKED: &str = "it has not been checked yet";
const UNKNOWN_AFTER: Duration = Duration::from_secs(60);
const CLAUDE_READ_EVERY: Duration = Duration::from_secs(5 * 60);
const CLAUDE_READ: &str = "claude --version";

#[derive(Clone, Debug)]
pub(crate) struct ReviewCheck {
    pub(crate) link: PathBuf,
    pub(crate) python: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Unable {
    Sandbox(String),
    Credentials(String),
}

impl Unable {
    fn said(&self) -> Option<String> {
        match self {
            Self::Sandbox(_) => None,
            Self::Credentials(why) => Some(why.clone()),
        }
    }

    fn warn(&self) {
        match self {
            Self::Sandbox(why) => tracing::warn!(%why, "{SANDBOX_REASON}"),
            Self::Credentials(why) => tracing::warn!("{why}"),
        }
    }
}

struct SandboxWatch {
    check: Option<SandboxCheck>,
    links: Option<LinkCheck>,
    running: Option<tokio::task::JoinHandle<Result<(), Unable>>>,
    began: Option<Duration>,
    able: Result<(), Unable>,
}

impl SandboxWatch {
    fn new(check: Option<SandboxCheck>, links: Option<LinkCheck>) -> Self {
        let able = if check.is_some() {
            Err(Unable::Sandbox(NOT_CHECKED.to_owned()))
        } else if links.is_some() {
            Err(Unable::Credentials(format!(
                "{CREDENTIALS_REASON}: {NOT_CHECKED}"
            )))
        } else {
            Ok(())
        };
        Self {
            check,
            links,
            running: None,
            began: None,
            able,
        }
    }

    fn begin_when_due(&mut self, clock: &Arc<dyn Clock>) {
        let now = clock.now();
        if (self.check.is_some() || self.links.is_some())
            && self.running.is_none()
            && self
                .began
                .is_none_or(|at| now.saturating_sub(at) >= SANDBOX_CHECK_EVERY)
        {
            self.running = Some(tokio::spawn(able_to_build(
                self.check.clone(),
                self.links.clone(),
                clock.clone(),
            )));
            self.began = Some(now);
        }
    }

    fn finished(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
    }

    async fn first(&mut self, clock: &Arc<dyn Clock>, until: Duration) {
        while let Some(running) = self.running.as_mut()
            && clock.now() < until
        {
            let done = tokio::select! {
                done = running => Some(done),
                () = tokio::time::sleep(POLL) => None,
            };
            if let Some(done) = done {
                self.running = None;
                self.read(done);
            }
        }
    }

    async fn read_finished(&mut self) {
        if let Some(done) = self.running.take_if(|running| running.is_finished()) {
            self.read(done.await);
        }
    }

    fn read(&mut self, done: Result<Result<(), Unable>, tokio::task::JoinError>) {
        let able =
            done.unwrap_or_else(|error| joined(SANDBOX_CHECK, Err(error)).map_err(Unable::Sandbox));
        if able != self.able {
            match &able {
                Ok(()) => tracing::info!("this machine can take a factory build"),
                Err(unable) => unable.warn(),
            }
            self.able = able;
        }
    }
}

async fn able_to_build(
    check: Option<SandboxCheck>,
    links: Option<LinkCheck>,
    clock: Arc<dyn Clock>,
) -> Result<(), Unable> {
    if let Some(check) = check {
        let ran = tokio::task::spawn_blocking(move || check.run(&*clock)).await;
        joined(SANDBOX_CHECK, ran).map_err(Unable::Sandbox)?;
    }
    match links {
        Some(links) => links.run().await.map_err(Unable::Credentials),
        None => Ok(()),
    }
}

const CODEX_READ: &str = "the read of codex";

struct CodexWatch {
    command: Vec<String>,
    home: Option<PathBuf>,
    sources: Option<ReadBuildSources>,
    read: CodexKept,
    running: Option<tokio::task::JoinHandle<Result<CodexRead, String>>>,
    models_unable: Option<String>,
    seat_unable: Option<String>,
    build_unable: Option<String>,
}

impl CodexWatch {
    fn new(command: Vec<String>, data: Option<&Path>, sources: Option<ReadBuildSources>) -> Self {
        Self {
            command,
            home: data.map(|data| data.join(CODEX_READ_HOME)),
            sources,
            read: CodexKept::default(),
            running: None,
            models_unable: None,
            seat_unable: None,
            build_unable: None,
        }
    }

    fn begin_when_due(&mut self, now: Duration, found: Option<Binary>, clock: &Arc<dyn Clock>) {
        let (Some(home), Some(_)) = (&self.home, &found) else {
            self.read = CodexKept::default();
            self.running = None;
            self.models_unable = None;
            self.seat_unable = None;
            self.build_unable = None;
            return;
        };
        if self.running.is_none() && self.read.due(now, &found) {
            self.read.begun(found);
            let (command, home, clock) = (self.command.clone(), home.clone(), clock.clone());
            let sources = self.sources.clone();
            self.running = Some(tokio::spawn(async move {
                let sources = match sources {
                    Some(read) => read().await,
                    None => Ok(BuildSources::default()),
                };
                let read = tokio::task::spawn_blocking(move || {
                    codex_models::read(&command, &home, &sources, &*clock)
                });
                joined(CODEX_READ, read.await)
            }));
        }
    }

    fn finished(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
    }

    async fn read_finished(&mut self, now: Duration) {
        if let Some(done) = self.running.take_if(|running| running.is_finished()) {
            let read = joined(CODEX_READ, done.await);
            let mut partly_failed = false;
            if let Ok(read) = &read {
                self.note_models(read.models.as_ref().err());
                self.note_seat(&read.seat);
                self.note_build(&read.build);
                partly_failed = read.partly_failed();
            }
            self.read.read(read, now);
            if partly_failed {
                self.read.next_at = Some(now + UNKNOWN_AFTER);
            }
        }
    }

    fn note_models(&mut self, why: Option<&String>) {
        match why {
            Some(why) if self.models_unable.as_ref() != Some(why) => {
                tracing::warn!(%why, "the models Codex offers cannot be read");
                self.models_unable = Some(why.clone());
            }
            None if self.models_unable.take().is_some() => {
                tracing::info!("the models Codex offers can be read again");
            }
            _ => {}
        }
    }

    fn note_seat(&mut self, seat: &AgentCan) {
        note(
            &mut self.seat_unable,
            seat,
            "Codex can hold a council seat on this machine again",
            "Codex cannot hold a council seat on this machine",
        );
    }

    fn note_build(&mut self, build: &AgentCan) {
        note(
            &mut self.build_unable,
            build,
            "Codex can run a build on this machine again",
            "Codex cannot run a build on this machine",
        );
    }

    fn held(&self) -> Vec<AgentHeld> {
        self.read
            .known
            .iter()
            .map(|read| AgentHeld {
                provider: Provider::Codex,
                version: Some(read.version.clone()),
                models: read.models.clone().unwrap_or_default(),
                seat: read.seat.clone(),
                build: read.build.clone(),
                signed_in: None,
                accounts: false,
            })
            .collect()
    }
}

fn note(unable: &mut Option<String>, now: &AgentCan, again: &str, cannot: &str) {
    if now.can {
        if unable.take().is_some() {
            tracing::info!("{again}");
        }
        return;
    }
    let why = now.why.clone().unwrap_or_default();
    if unable.as_ref() != Some(&why) {
        tracing::warn!(%why, "{cannot}");
        *unable = Some(why);
    }
}

pub(crate) struct AntigravityWatch {
    command: Vec<String>,
    changed: Arc<AtomicBool>,
    asked: bool,
    read: CliRead<AgyRead>,
    signed_in: Option<bool>,
    running: Option<tokio::task::JoinHandle<(AgyEnv, Result<AgyRead, String>)>>,
}

impl AntigravityWatch {
    pub(crate) fn new(command: Vec<String>, changed: Arc<AtomicBool>) -> Self {
        Self {
            command,
            changed,
            asked: false,
            read: CliRead::default(),
            signed_in: None,
            running: None,
        }
    }

    fn asked(&mut self) -> bool {
        let asked = self.running.is_none() && self.changed.swap(false, Ordering::SeqCst);
        self.asked |= asked;
        asked
    }

    fn begin_when_due(&mut self, now: Duration, found: Option<Binary>) {
        self.asked();
        if found.is_none() {
            self.asked = false;
            self.read = CliRead::default();
            self.signed_in = None;
            self.running = None;
            return;
        }
        if self.running.is_none() && (self.asked || self.read.due(now, &found)) {
            self.asked = false;
            self.read.begun(found);
            let command = self.command.clone();
            self.running = Some(tokio::spawn(async move {
                let env = agy_env(&command).await;
                (env, agy_read(&command, &env).await)
            }));
        }
    }

    fn finished(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
    }

    async fn read_finished(&mut self, now: Duration) {
        if let Some(done) = self.running.take_if(|running| running.is_finished()) {
            let done = done.await.map(|(env, read)| {
                self.signed_in = env.signed_in.or(self.signed_in);
                read
            });
            let read = joined("the read of agy", done);
            let no_models = read.as_ref().is_ok_and(|read| read.models.is_empty());
            self.read.read(read, now);
            if no_models && self.signed_in == Some(true) {
                self.read.next_at = Some(now + UNKNOWN_AFTER);
            }
        }
    }

    fn held(&self) -> Option<AgentHeld> {
        let known = self.read.known.as_ref();
        (known.is_some() || self.signed_in.is_some()).then(|| AgentHeld {
            provider: Provider::Antigravity,
            version: known.map(|read| read.version.clone()),
            models: known
                .map(|read| read.models.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|model| AgentHeldModel {
                    model: model.clone(),
                    efforts: Vec::new(),
                })
                .collect(),
            seat: antigravity_seat(known.map(|read| read.version.as_str()), self.signed_in),
            build: AgentCan::default(),
            signed_in: self.signed_in,
            accounts: ANTIGRAVITY_ACCOUNTS_OPEN,
        })
    }
}

fn antigravity_seat(version: Option<&str>, signed_in: Option<bool>) -> AgentCan {
    let why = match (version, signed_in) {
        (None, _) => "Antigravity's version could not be read.".to_owned(),
        (Some(version), _) if !new_enough(version) => format!(
            "Antigravity CLI is {version}. A council seat needs {OLDEST_VERSION} or later. Run `agy update`."
        ),
        (Some(_), Some(false)) => "Antigravity is not signed in.".to_owned(),
        (Some(_), None) => "Antigravity's sign-in could not be checked.".to_owned(),
        (Some(_), Some(true)) => {
            return AgentCan {
                can: true,
                why: None,
                account_only: false,
            };
        }
    };
    AgentCan {
        can: false,
        why: Some(why),
        account_only: false,
    }
}

const GROK_READ_HOME: &str = "grok-version";

struct GrokRead {
    version: String,
}

struct GrokWatch {
    command: Vec<String>,
    home: Option<PathBuf>,
    read: CliRead<GrokRead>,
    running: Option<tokio::task::JoinHandle<Result<GrokRead, String>>>,
    models: BTreeMap<PathBuf, GrokModels>,
}

type GrokSignIns = BTreeMap<PathBuf, SignInFile>;

type GrokModelsRead = (Result<Vec<String>, String>, Option<SignInFile>);

#[derive(Default)]
struct GrokModels {
    known: Vec<String>,
    unable: Option<String>,
    next_at: Option<Duration>,
    binary: Option<Binary>,
    sign_in: Option<SignInFile>,
    follow_up: bool,
    running: Option<tokio::task::JoinHandle<GrokModelsRead>>,
}

impl Drop for GrokModels {
    fn drop(&mut self) {
        if let Some(running) = &self.running {
            running.abort();
        }
    }
}

impl GrokModels {
    fn due(&self, now: Duration, binary: &Binary, sign_in: SignInFile) -> bool {
        self.running.is_none()
            && (self.next_at.is_none_or(|next| now >= next)
                || self.binary.as_ref() != Some(binary)
                || self.sign_in != Some(sign_in))
    }

    fn read(&mut self, result: Result<Vec<String>, String>, at: Duration) {
        match result {
            Ok(models) => {
                if self.unable.take().is_some() {
                    tracing::info!("the models Grok offers can be read again");
                }
                self.known = models;
                self.next_at = Some(at + CLAUDE_READ_EVERY);
            }
            Err(why) => {
                if self.unable.as_ref() != Some(&why) {
                    tracing::warn!(%why, "the models Grok offers cannot be read");
                    self.unable = Some(why);
                }
                self.known.clear();
                self.next_at = Some(at + UNKNOWN_AFTER);
            }
        }
    }
}

async fn read_grok_models(command: Vec<String>, folder: PathBuf) -> GrokModelsRead {
    let models = grok::models_in(command, &folder).await;
    (models, sign_in_file(&folder).ok().flatten())
}

impl GrokWatch {
    fn new(command: Vec<String>, data: Option<&Path>) -> Self {
        Self {
            command,
            home: data.map(|data| data.join(GROK_READ_HOME)),
            read: CliRead::default(),
            running: None,
            models: BTreeMap::new(),
        }
    }

    fn begin_when_due(&mut self, now: Duration, found: Option<Binary>) {
        let (Some(home), Some(_)) = (&self.home, &found) else {
            self.read = CliRead::default();
            self.running = None;
            return;
        };
        if self.running.is_none() && self.read.due(now, &found) {
            self.read.begun(found);
            self.running = Some(tokio::spawn(read_grok(self.command.clone(), home.clone())));
        }
    }

    fn begin_models_when_due(
        &mut self,
        now: Duration,
        found: Option<Binary>,
        signed_in: &GrokSignIns,
    ) {
        let Some(binary) = found else {
            self.models.clear();
            return;
        };
        self.models
            .retain(|folder, _| signed_in.contains_key(folder));
        for (folder, sign_in) in signed_in {
            let account = self.models.entry(folder.clone()).or_default();
            if account.due(now, &binary, *sign_in) {
                account.binary = Some(binary.clone());
                account.sign_in = Some(*sign_in);
                account.running = Some(tokio::spawn(read_grok_models(
                    self.command.clone(),
                    folder.clone(),
                )));
            }
        }
    }

    fn read_again(&mut self) {
        self.read.next_at = None;
        for account in self.models.values_mut() {
            account.next_at = None;
        }
    }

    fn known_models(&self) -> BTreeMap<PathBuf, Vec<String>> {
        self.models
            .iter()
            .map(|(folder, account)| (folder.clone(), account.known.clone()))
            .collect()
    }

    fn finished(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
            || self.models.values().any(|account| {
                account
                    .running
                    .as_ref()
                    .is_some_and(tokio::task::JoinHandle::is_finished)
            })
    }

    async fn read_finished(&mut self, now: Duration) {
        if let Some(done) = self.running.take_if(|running| running.is_finished()) {
            self.read.read(joined("the read of grok", done.await), now);
        }
        for account in self.models.values_mut() {
            if let Some(done) = account.running.take_if(|running| running.is_finished()) {
                let (models, sign_in) = match done.await {
                    Ok(read) => read,
                    Err(error) => (
                        joined("the read of Grok's models", Err(error)),
                        account.sign_in,
                    ),
                };
                let changed = account.sign_in != sign_in;
                account.sign_in = sign_in;
                account.read(models, now);
                account.follow_up = changed && !account.follow_up;
                if account.follow_up {
                    account.next_at = Some(now);
                }
            }
        }
    }

    fn held(&self) -> Option<AgentHeld> {
        self.read.known.as_ref().map(|read| AgentHeld {
            provider: Provider::Grok,
            version: Some(read.version.clone()),
            models: Vec::new(),
            seat: AgentCan::default(),
            build: AgentCan::default(),
            signed_in: None,
            accounts: false,
        })
    }
}

async fn read_grok(command: Vec<String>, home: PathBuf) -> Result<GrokRead, String> {
    let version = grok::version_in(command, &home)
        .await
        .map_err(|error| format!("cannot make {}: {error}", home.display()))??;
    Ok(GrokRead { version })
}

pub fn review_link(home: Option<OsString>) -> Option<PathBuf> {
    Some(crate::skills::hub::service_home(home)?.join(REVIEW_LINK))
}

pub(crate) fn review_check(home: Option<OsString>) -> Option<ReviewCheck> {
    review_link(home).map(|link| ReviewCheck {
        link,
        python: PathBuf::from(PYTHON),
    })
}

pub(crate) struct HeldConfig {
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) me: MachineId,
    pub(crate) secrets: Arc<dyn Secrets>,
    pub(crate) install: Option<String>,
    pub(crate) keys: Arc<crate::session_keys::SessionKeys>,
    pub(crate) reader: Arc<crate::gateway::Reader>,
    pub(crate) hub: Option<PathBuf>,
    pub(crate) review: Option<ReviewCheck>,
    pub(crate) sandbox: Option<SandboxCheck>,
    pub(crate) links: Option<LinkCheck>,
    pub(crate) login: Option<Arc<Login>>,
    pub(crate) claude: Vec<String>,
    pub(crate) codex: Vec<String>,
    pub(crate) agy: AntigravityWatch,
    pub(crate) grok: Vec<String>,
    pub(crate) updates: CliUpdates,
    pub(crate) data: Option<PathBuf>,
    pub(crate) builds: Option<ReadBuildSources>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) freshness: Option<Arc<Freshness>>,
}

/// Keeps this machine's [`MachineHeld`] record current, for ever.
pub(crate) async fn run(config: HeldConfig) {
    let HeldConfig {
        store,
        me,
        secrets,
        install,
        keys,
        reader,
        hub,
        review,
        sandbox,
        links,
        login,
        claude,
        codex,
        mut agy,
        grok,
        updates,
        data,
        builds,
        clock,
        freshness,
    } = config;
    let mut written: Option<MachineHeld> = None;
    let mut codex = CodexWatch::new(codex, data.as_deref(), builds);
    let mut grok = GrokWatch::new(grok, data.as_deref());
    let watch = Arc::new(Mutex::new(HubWatch {
        path: hub,
        switch: data,
        ..HubWatch::default()
    }));
    let mut probed: Option<Result<PathBuf, String>> = None;
    let mut probed_at: Option<Duration> = None;
    let mut probing: Option<tokio::task::JoinHandle<Result<PathBuf, String>>> = None;
    let mut unable: Option<String> = None;
    // When the record was last written, on the clock.
    let mut written_at = Duration::ZERO;
    // What the last failed check said, while checks keep failing.
    let mut failing: Option<String> = None;
    let mut claude_read = ClaudeRead::default();
    let search = std::env::var_os("PATH");
    let started = clock.now();
    claude_read.begun({
        let (claude, search) = (claude.clone(), search.clone());
        tokio::task::spawn_blocking(move || binary_of(&claude, search.as_deref()))
            .await
            .ok()
            .flatten()
    });
    let mut reading = Some(read_in_background(&claude, &clock));
    let mut sandbox = SandboxWatch::new(sandbox, links);
    sandbox.begin_when_due(&clock);
    while let Some(first) = reading.as_mut()
        && clock.now().saturating_sub(started) < CHECK_EVERY
    {
        let done = tokio::select! {
            done = first => Some(done),
            () = tokio::time::sleep(POLL) => None,
        };
        if let Some(done) = done {
            claude_read.read(joined(CLAUDE_READ, done), clock.now());
            reading = None;
        }
    }
    sandbox.first(&clock, started + CHECK_EVERY).await;
    loop {
        let checked = clock.now();
        if let Some(done) = reading.take_if(|reading| reading.is_finished()) {
            claude_read.read(joined(CLAUDE_READ, done.await), checked);
        }
        let rewrite = checked.saturating_sub(written_at) >= REWRITE_EVERY;
        if let Some(done) = probing.take_if(|probe| probe.is_finished()) {
            probed = Some(done.await.unwrap_or_else(|error| {
                Err(if error.is_panic() {
                    "the review probe panicked"
                } else {
                    "the review probe was cancelled"
                }
                .to_owned())
            }));
        }
        if let Some(review) = &review
            && probing.is_none()
            && probed_at.is_none_or(|at| checked.saturating_sub(at) >= REVIEW_PROBE_EVERY)
        {
            let (review, clock) = (review.clone(), clock.clone());
            probing = Some(tokio::task::spawn_blocking(move || probe(&review, &*clock)));
            probed_at = Some(checked);
        }
        codex.read_finished(checked).await;
        agy.read_finished(checked).await;
        grok.read_finished(checked).await;
        sandbox.read_finished().await;
        sandbox.begin_when_due(&clock);
        let noted = updates.note(
            checked,
            [
                (Provider::Claude, claude_read.seen(reading.is_some())),
                (Provider::Codex, codex.read.seen(codex.running.is_some())),
                (Provider::Antigravity, agy.read.seen(agy.running.is_some())),
                (Provider::Grok, grok.read.seen(grok.running.is_some())),
            ],
        );
        for provider in noted.read_again {
            match provider {
                Provider::Claude => claude_read.next_at = None,
                Provider::Codex => codex.read.next_at = None,
                Provider::Antigravity => agy.read.next_at = None,
                Provider::Grok => grok.read_again(),
                Provider::Unknown => {}
            }
        }
        let able = sandbox.able.as_ref().copied().map_err(Unable::said);
        // No `last` makes the check write whatever it finds.
        let (store, secrets, install, keys, watch, link, probed) = (
            store.clone(),
            secrets.clone(),
            install.clone(),
            keys.clone(),
            watch.clone(),
            review.as_ref().map(|review| review.link.clone()),
            probed.clone(),
        );
        let grok_models = grok.known_models();
        let (last, claude_code, agents, commands, path) = (
            written.clone().filter(|_| !rewrite),
            claude_read.held(),
            codex
                .held()
                .into_iter()
                .chain(agy.held())
                .chain(grok.held())
                .collect::<Vec<_>>(),
            [
                claude.clone(),
                codex.command.clone(),
                agy.command.clone(),
                grok.command.clone(),
            ],
            search.clone(),
        );
        let epoch = reader.pool_epoch();
        let claude_unnamed = login
            .as_ref()
            .map_or(Some(false), |login| login.signed_in_unnamed());
        let freshness = freshness.clone();
        match tokio::task::spawn_blocking(move || {
            let review = link.zip(probed).map(|(link, probed)| {
                probed.and_then(|probed| {
                    (crate::workspaces::review_checkout(&link) == Some(probed))
                        .then_some(())
                        .ok_or_else(|| {
                            format!(
                                "{} no longer leads to the checkout the last probe checked",
                                link.display()
                            )
                        })
                })
            });
            let (agents, grok_signed_in) =
                match with_grok_accounts(&store, me, agents, path.as_deref(), &grok_models) {
                    Ok((agents, signed_in)) => (Ok(agents), Some(signed_in)),
                    Err(error) => (Err(error), None),
                };
            let [_, codex_command, agy_command, grok_command] = &commands;
            let unread = unread_agents(
                agents.as_deref().unwrap_or_default(),
                [
                    (Provider::Codex, codex_command),
                    (Provider::Antigravity, agy_command),
                    (Provider::Grok, grok_command),
                ],
                path.as_deref(),
            );
            let held = agents.map_err(HeldError::from).and_then(|agents| {
                check(Check {
                    store: &store,
                    me,
                    secrets: &*secrets,
                    watch: &watch,
                    review: review_ok(&review),
                    sandbox: able,
                    install: install.as_deref(),
                    keys: keys.mode(),
                    refused: &|gateway| keys.refused(gateway),
                    epoch,
                    last,
                    claude: Some(claude_code),
                    claude_unnamed,
                    agents,
                    unread_agents: unread,
                    cli_updates: noted.updates,
                    freshness: freshness.as_deref(),
                })
            });
            let found = commands.map(|command| binary_of(&command, path.as_deref()));
            (review, held, found, grok_signed_in)
        })
        .await
        .map(
            |(review, held, [found, codex_found, agy_found, grok_found], grok_signed_in)| {
                note_review(&mut unable, review);
                if reading.is_none() && claude_read.due(checked, &found) {
                    claude_read.begun(found);
                    reading = Some(read_in_background(&claude, &clock));
                }
                codex.begin_when_due(checked, codex_found, &clock);
                agy.begin_when_due(checked, agy_found);
                if let Some(signed_in) = &grok_signed_in {
                    grok.begin_models_when_due(checked, grok_found.clone(), signed_in);
                }
                grok.begin_when_due(checked, grok_found);
                held
            },
        ) {
            Ok(Ok(held)) => {
                if failing.take().is_some() {
                    tracing::info!("what this machine holds can be read and written again");
                }
                if rewrite || written.as_ref() != Some(&held) {
                    written_at = checked;
                }
                written = Some(held);
            }
            Ok(Err(error)) => note_failure(&mut failing, error.to_string()),
            Err(error) => {
                // JoinError's text carries a task id that differs each time: key on a fixed one.
                let key = if error.is_panic() {
                    "the check panicked"
                } else {
                    "the check was cancelled"
                };
                if failing.as_deref() != Some(key) {
                    tracing::warn!(%error, "what this machine holds not written");
                }
                failing = Some(key.to_owned());
            }
        }
        while clock.now().saturating_sub(checked) < CHECK_EVERY
            && !probing
                .as_ref()
                .is_some_and(tokio::task::JoinHandle::is_finished)
            && !sandbox.finished()
            && !codex.finished()
            && !agy.finished()
            && !agy.asked()
            && !grok.finished()
            && !updates.woken()
        {
            let Some(read) = reading.as_mut() else {
                tokio::time::sleep(POLL).await;
                continue;
            };
            let done = tokio::select! {
                done = read => Some(done),
                () = tokio::time::sleep(POLL) => None,
            };
            if let Some(done) = done {
                let before = claude_read.held();
                claude_read.read(joined(CLAUDE_READ, done), clock.now());
                reading = None;
                if claude_read.held() != before {
                    break;
                }
            }
        }
    }
}

fn review_ok(review: &Option<Result<(), String>>) -> bool {
    review.as_ref().is_some_and(Result::is_ok)
}

fn note_review(unable: &mut Option<String>, review: Option<Result<(), String>>) {
    match review {
        Some(Err(why)) if unable.as_ref() != Some(&why) => {
            tracing::warn!(%why, "this machine cannot run review rounds");
            *unable = Some(why);
        }
        Some(Ok(())) if unable.take().is_some() => {
            tracing::info!("this machine can run review rounds again");
        }
        _ => {}
    }
}

/// Warns when checks start failing or the reason changes, not on every failed check.
fn note_failure(failing: &mut Option<String>, error: String) {
    if failing.as_ref() != Some(&error) {
        tracing::warn!(%error, "what this machine holds not written");
        *failing = Some(error);
    }
}

fn unread_agents(
    agents: &[AgentHeld],
    commands: [(Provider, &Vec<String>); 3],
    search: Option<&OsStr>,
) -> Vec<Provider> {
    commands
        .into_iter()
        .filter(|(provider, command)| {
            let read = agents.iter().any(|agent| agent.provider == *provider);
            !read && !command.is_empty() && !crate::process::lacks_program(command, search)
        })
        .map(|(provider, _)| provider)
        .collect()
}

struct Check<'a> {
    store: &'a Mutex<Store>,
    me: MachineId,
    secrets: &'a dyn Secrets,
    watch: &'a Mutex<HubWatch>,
    review: bool,
    sandbox: Result<(), Option<String>>,
    install: Option<&'a str>,
    keys: KeysMode,
    refused: &'a dyn Fn(&str) -> Option<String>,
    epoch: Option<(String, u64)>,
    last: Option<MachineHeld>,
    claude: Option<ClaudeCode>,
    claude_unnamed: Option<bool>,
    agents: Vec<AgentHeld>,
    unread_agents: Vec<Provider>,
    cli_updates: Vec<CliUpdate>,
    freshness: Option<&'a Freshness>,
}

/// One check: what is held now, written when it is not what `last` says was written. Gives
/// what the record holds.
fn check(check: Check<'_>) -> Result<MachineHeld, HeldError> {
    let Check {
        store,
        me,
        secrets,
        watch,
        review,
        sandbox,
        install,
        keys,
        refused,
        epoch,
        last,
        claude,
        claude_unnamed,
        agents,
        unread_agents,
        cli_updates,
        freshness,
    } = check;
    let claude_unnamed = match claude_unnamed {
        Some(unnamed) => unnamed,
        None => lock(store)
            .held(me)?
            .is_some_and(|held| held.claude_unnamed),
    };
    let logins = secrets::github_logins(secrets)?;
    let gateway = crate::gateway::url_from(install.map(str::to_owned), Some(secrets))?;
    let session_keys = gateway.as_ref().map(|(url, _)| SessionKeys {
        mode: keys,
        epoch: epoch
            .filter(|(from, _)| from == url)
            .map(|(_, epoch)| epoch),
        refused: refused(url),
    });
    let url = gateway.map_or(GatewayUrlSource::None, |(_, source)| source);
    // The list read again for the keys: when only this read fails, they are unknown.
    let names = secrets.names().ok();
    let (listing, skill, writes_lessons) = {
        let mut watch = lock(watch);
        let HubWatch {
            path,
            switch,
            hub,
            seen,
        } = &mut *watch;
        let listing = path.as_deref().and_then(|path| hub.check(path));
        let has = listing
            .as_ref()
            .is_some_and(|listing| listing.has(crate::skills::hub::FACTORY_BUILD));
        let writes_lessons = switch.as_deref().is_some_and(crate::lessons::writes_here);
        (listing, seen.note(has), writes_lessons)
    };
    let unheard = match freshness {
        Some(freshness) => unheard(&lock(store), me, freshness)?,
        None => Vec::new(),
    };
    let held = MachineHeld {
        agents,
        unread_agents,
        logins,
        skill,
        writes_lessons,
        hub: listing.as_ref().map(|listing| {
            listing
                .skills
                .iter()
                .map(|found| found.skill.clone())
                .collect()
        }),
        skipped: listing.map(|listing| listing.skipped).unwrap_or_default(),
        // Read so that a failed read fails the check rather than being written as no default.
        default: secrets::try_github_default(secrets)?,
        gateway: names.as_ref().and_then(|names| {
            let named = |key: &str| names.iter().any(|name| name == key);
            let set = |key: &str| {
                if !named(key) {
                    return Some(false);
                }
                secrets
                    .get(key)
                    .ok()
                    .map(|value| value.is_some_and(|value| !value.is_empty()))
            };
            Some(GatewayKeys {
                key: match keys {
                    KeysMode::Issued => named(secrets::GATEWAY),
                    KeysMode::IssuedOrStatic | KeysMode::Static => set(secrets::GATEWAY)?,
                },
                management: match keys {
                    KeysMode::Issued | KeysMode::IssuedOrStatic => {
                        named(secrets::GATEWAY_MANAGEMENT)
                    }
                    KeysMode::Static => set(secrets::GATEWAY_MANAGEMENT)?,
                },
                url,
            })
        }),
        vims: names.as_ref().map(|names| {
            names
                .iter()
                .any(|name| secrets::host_token(name) == Some(HostKind::Vims))
        }),
        service_tokens: Some(secrets::service_tokens(secrets)?),
        review,
        sandbox: Some(sandbox.is_ok()),
        sandbox_reason: sandbox.err().flatten(),
        notify_webhook: names
            .as_ref()
            .map(|names| names.iter().any(|name| name == secrets::NOTIFY_WEBHOOK)),
        session_keys,
        claude,
        claude_unnamed,
        unheard,
        cli_updates,
    };
    if last.as_ref() == Some(&held) {
        return Ok(held);
    }
    let mut store = lock(store);
    match store
        .write_own_factory(me, FactoryBody::Held(held.clone()))?
        .1
    {
        Applied::Stored => Ok(held),
        other => Err(HeldError::NotStored(other)),
    }
}

pub(super) fn unheard(
    store: &Store,
    me: MachineId,
    freshness: &Freshness,
) -> Result<Vec<ProjectId>, StoreError> {
    let listed = store.held(me)?.map(|held| held.unheard).unwrap_or_default();
    let settings = store.settings_shared()?;
    let on = factory_on(&settings).map(|project| project.id).collect();
    Ok(freshness
        .since_holding_while_on(&on)
        .into_iter()
        .filter(|(project, since)| {
            let never = freshness.since_heard(*project).is_none();
            (never && listed.contains(project)) || *since >= UNHEARD_AFTER
        })
        .map(|(project, _)| project)
        .collect())
}

fn probe(review: &ReviewCheck, clock: &dyn Clock) -> Result<PathBuf, String> {
    let checkout = crate::workspaces::review_checkout(&review.link).ok_or_else(|| {
        format!(
            "{} does not lead to a folder two levels below a checkout holding review_gate/__main__.py",
            review.link.display()
        )
    })?;
    let version = ran(
        "python3 --version",
        Command::new(&review.python).arg("--version"),
        clock,
    )?;
    if !python_can_review(&version) {
        return Err(format!("{} is older than 3.11", version.trim()));
    }
    let help = ran(
        "python3 -P -m review_gate pr-state --help",
        Command::new(&review.python)
            .args(["-P", "-m", "review_gate", "pr-state", "--help"])
            .current_dir(&checkout)
            .env("PYTHONPATH", &checkout),
        clock,
    )?;
    if help.contains("--poster") {
        Ok(checkout)
    } else {
        Err("review_gate pr-state --help does not name --poster".to_owned())
    }
}

fn read_in_background(
    claude: &[String],
    clock: &Arc<dyn Clock>,
) -> tokio::task::JoinHandle<Result<ClaudeVersion, String>> {
    let (claude, clock) = (claude.to_vec(), clock.clone());
    tokio::task::spawn_blocking(move || read_claude(&claude, &*clock))
}

fn joined<T>(
    what: &str,
    done: Result<Result<T, String>, tokio::task::JoinError>,
) -> Result<T, String> {
    done.unwrap_or_else(|error| {
        Err(if error.is_panic() {
            format!("{what} panicked")
        } else {
            format!("{what} was cancelled")
        })
    })
}

fn read_claude(claude: &[String], clock: &dyn Clock) -> Result<ClaudeVersion, String> {
    let (program, args) = claude
        .split_first()
        .ok_or_else(|| "no claude command is set".to_owned())?;
    let output = ran(
        CLAUDE_READ,
        Command::new(program).args(args).arg("--version"),
        clock,
    )?;
    output
        .split_whitespace()
        .next()
        .and_then(ClaudeVersion::parse)
        .ok_or_else(|| {
            let line: String = output
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .chars()
                .take(100)
                .collect();
            format!("claude --version printed {line:?}, which is no version")
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Binary {
    path: PathBuf,
    stamp: FileStamp,
}

fn with_grok_accounts(
    store: &Mutex<Store>,
    me: MachineId,
    mut agents: Vec<AgentHeld>,
    search: Option<&OsStr>,
    known: &BTreeMap<PathBuf, Vec<String>>,
) -> Result<(Vec<AgentHeld>, GrokSignIns), StoreError> {
    let mut signed_in = GrokSignIns::new();
    if let Some(grok) = agents
        .iter_mut()
        .find(|agent| agent.provider == Provider::Grok)
    {
        let (accounts, settings) = {
            let store = lock(store);
            (store.accounts()?, store.settings()?)
        };
        let version = grok.version.as_deref().unwrap_or_default();
        grok.seat = grok_seat(&accounts, &settings, me, version, has_bwrap(search));
        signed_in = signed_in_grok(&accounts, me);
        grok.models = offered_by(&signed_in, known);
    }
    Ok((agents, signed_in))
}

fn signed_in_grok(accounts: &[AccountRecord], me: MachineId) -> GrokSignIns {
    let live = crate::accounts::live_of(me, Provider::Grok);
    accounts
        .iter()
        .filter(|record| live(record) && record.status != AccountStatus::SignedOut)
        .filter_map(|record| {
            let folder = PathBuf::from(&record.directory);
            let file = sign_in_file(&folder).ok().flatten()?;
            file.holds_a_sign_in().then_some((folder, file))
        })
        .collect()
}

fn offered_by(
    signed_in: &GrokSignIns,
    known: &BTreeMap<PathBuf, Vec<String>>,
) -> Vec<AgentHeldModel> {
    let mut seen = BTreeSet::new();
    signed_in
        .keys()
        .filter_map(|folder| known.get(folder))
        .flatten()
        .filter(|model| seen.insert(*model))
        .map(|model| AgentHeldModel {
            model: model.clone(),
            efforts: Vec::new(),
        })
        .collect()
}

fn has_bwrap(search: Option<&OsStr>) -> bool {
    !cfg!(target_os = "linux") || !crate::process::lacks_program(&["bwrap".to_owned()], search)
}

fn grok_seat(
    accounts: &[AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    version: &str,
    bwrap: bool,
) -> AgentCan {
    let machine = account_choice::machine_name(settings, me);
    let too_old = crate::grok_auth::too_old(version, &machine);
    let account = account_choice::grok_seat_account(accounts, settings, me, None)
        .err()
        .map(|(refusal, email)| refusal.sentence(&email, &machine));
    let no_bwrap = (!bwrap)
        .then(|| format!("A Grok seat needs `bwrap` on {machine}, and it is not installed."));
    let account_only = too_old.is_none() && no_bwrap.is_none() && account.is_some();
    let why = too_old.or(account).or(no_bwrap);
    AgentCan {
        can: why.is_none(),
        why,
        account_only,
    }
}

fn binary_of(command: &[String], search: Option<&OsStr>) -> Option<Binary> {
    let path = crate::process::program_file(command, search)?;
    let metadata = std::fs::metadata(&path).ok()?;
    Some(Binary {
        stamp: FileStamp::of(&metadata),
        path,
    })
}

trait Kept {
    const WHAT: &'static str;

    fn version(&self) -> String;
}

impl Kept for ClaudeVersion {
    const WHAT: &'static str = "Claude Code's version";

    fn version(&self) -> String {
        self.to_string()
    }
}

impl Kept for AgyRead {
    const WHAT: &'static str = "Antigravity's version";

    fn version(&self) -> String {
        self.version.clone()
    }
}

impl Kept for GrokRead {
    const WHAT: &'static str = "Grok's version";

    fn version(&self) -> String {
        self.version.clone()
    }
}

impl Kept for CodexRead {
    const WHAT: &'static str = "Codex's version";

    fn version(&self) -> String {
        self.version.clone()
    }
}

type ClaudeRead = CliRead<ClaudeVersion>;
type CodexKept = CliRead<CodexRead>;

#[derive(Debug)]
struct CliRead<T> {
    known: Option<T>,
    failing_since: Option<Duration>,
    unable: Option<String>,
    next_at: Option<Duration>,
    binary: Option<Binary>,
}

impl<T> Default for CliRead<T> {
    fn default() -> Self {
        Self {
            known: None,
            failing_since: None,
            unable: None,
            next_at: None,
            binary: None,
        }
    }
}

impl<T: Kept> CliRead<T> {
    fn begun(&mut self, binary: Option<Binary>) {
        self.binary = binary;
    }

    fn seen(&self, reading: bool) -> Seen {
        Seen {
            version: self.known.as_ref().map(Kept::version),
            reading,
            unread: self.unable.is_some(),
            asked: self.next_at.is_none(),
        }
    }

    fn due(&self, now: Duration, binary: &Option<Binary>) -> bool {
        self.next_at.is_none_or(|next| now >= next) || self.binary != *binary
    }

    fn read(&mut self, result: Result<T, String>, at: Duration) {
        match result {
            Ok(read) => {
                if self.unable.take().is_some() {
                    tracing::info!(version = %read.version(), "{} can be read again", T::WHAT);
                }
                self.known = Some(read);
                self.failing_since = None;
                self.next_at = Some(at + CLAUDE_READ_EVERY);
            }
            Err(why) => {
                if self.unable.as_ref() != Some(&why) {
                    tracing::warn!(%why, "{} cannot be read", T::WHAT);
                    self.unable = Some(why);
                }
                self.next_at = Some(at + UNKNOWN_AFTER);
                let since = *self.failing_since.get_or_insert(at);
                if at.saturating_sub(since) >= UNKNOWN_AFTER {
                    self.known = None;
                }
            }
        }
    }
}

impl ClaudeRead {
    fn held(&self) -> ClaudeCode {
        ClaudeCode {
            version: self.known.map(|version| version.to_string()),
        }
    }
}

fn python_can_review(version: &str) -> bool {
    let mut words = version.split_whitespace();
    if words.next() != Some("Python") {
        return false;
    }
    let mut parts = words.next().unwrap_or_default().split('.');
    let major = parts.next().and_then(|major| major.parse::<u32>().ok());
    let minor = parts.next().and_then(|minor| {
        minor
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse::<u32>().ok())
    });
    major.zip(minor).is_some_and(|version| version >= (3, 11))
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::factory::{
        ClaudeCode, FactoryRecord, GatewayKeys, GatewayUrlSource, MachineHeld,
    };
    use foundry_proto::ids::MachineId;

    use super::*;
    use crate::clock::FakeClock;
    use crate::secrets::{FileSecrets, Secrets, set_from};
    use crate::store::Store;

    struct Rig {
        dir: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        secrets: Arc<FileSecrets>,
        clock: Arc<FakeClock>,
        freshness: Arc<Freshness>,
        me: MachineId,
        skill: PathBuf,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// Counts how many times a check has listed the names, and gives what the file gives.
    struct Counting {
        inner: Arc<FileSecrets>,
        lists: Arc<AtomicUsize>,
    }

    impl Secrets for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.lists.fetch_add(1, Ordering::SeqCst);
            self.inner.names()
        }
    }

    fn rig() -> Rig {
        rig_counting().0
    }

    /// A rig, and the number of checks that have started listing names.
    fn rig_counting() -> (Rig, Arc<AtomicUsize>) {
        rig_in(tempfile::tempdir().unwrap(), None)
    }

    fn rig_in(dir: tempfile::TempDir, review: Option<ReviewCheck>) -> (Rig, Arc<AtomicUsize>) {
        let claude = fake_claude(dir.path());
        rig_with(dir, review, vec![claude.display().to_string()])
    }

    fn rig_with(
        dir: tempfile::TempDir,
        review: Option<ReviewCheck>,
        claude: Vec<String>,
    ) -> (Rig, Arc<AtomicUsize>) {
        rig_checking(dir, review, None, claude, Vec::new())
    }

    fn fake_claude(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("claude");
        std::fs::write(dir.join("claude-version"), "2.1.322 (Claude Code)\n").unwrap();
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\ncat '{}'\n",
                dir.join("claude-version").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn keys_in(mode: KeysMode) -> Arc<crate::session_keys::SessionKeys> {
        struct Unasked;

        impl crate::session_keys::Transport for Unasked {
            fn post(
                &self,
                _: &str,
                _: &[(&'static str, String)],
                _: &[u8],
            ) -> Result<crate::session_keys::Answer, crate::session_keys::Unreached> {
                panic!("the held loop asked the gateway for a session key")
            }
        }

        let keys = crate::join::Keys::open(Arc::new(crate::secrets::MemorySecrets::default()));
        Arc::new(
            crate::session_keys::SessionKeys::new(
                Arc::new(FakeClock::new()),
                Arc::new(Unasked),
                keys.unwrap(),
            )
            .with_mode(mode, Path::new("unused")),
        )
    }

    fn rig_checking(
        dir: tempfile::TempDir,
        review: Option<ReviewCheck>,
        sandbox: Option<SandboxCheck>,
        claude: Vec<String>,
        codex: Vec<String>,
    ) -> (Rig, Arc<AtomicUsize>) {
        rig_looking(dir, review, sandbox, None, claude, codex)
    }

    fn build_sources(dir: &Path) -> ReadBuildSources {
        let (user, unread) = (dir.join("user"), dir.join("unread"));
        Arc::new(move || {
            let read = match std::fs::read_to_string(&unread) {
                Ok(why) => Err(why),
                Err(_) => crate::codex_models::tests::of_user(user.clone()),
            };
            Box::pin(async move { read })
        })
    }

    fn rig_looking(
        dir: tempfile::TempDir,
        review: Option<ReviewCheck>,
        sandbox: Option<SandboxCheck>,
        links: Option<LinkCheck>,
        claude: Vec<String>,
        codex: Vec<String>,
    ) -> (Rig, Arc<AtomicUsize>) {
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let secrets = Arc::new(FileSecrets::new(dir.path().join("secrets.json")));
        let lists = Arc::new(AtomicUsize::new(0));
        let counting = Arc::new(Counting {
            inner: secrets.clone(),
            lists: lists.clone(),
        });
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let me = MachineId::random();
        let skill = dir.path().join("hub");
        let task = tokio::spawn(run(HeldConfig {
            secrets: counting,
            hub: Some(skill.clone()),
            review,
            sandbox,
            links,
            claude,
            codex,
            data: Some(dir.path().to_path_buf()),
            builds: Some(build_sources(dir.path())),
            clock: clock.clone(),
            freshness: Some(freshness.clone()),
            ..bare_config(store.clone(), me)
        }));
        let rig = Rig {
            dir,
            store,
            secrets,
            clock,
            freshness,
            me,
            skill,
            task,
        };
        (rig, lists)
    }

    fn unread() -> Arc<crate::gateway::Reader> {
        let secrets = Arc::new(crate::secrets::MemorySecrets::default());
        Arc::new(crate::gateway::Reader::new(None, secrets))
    }

    fn bare_config(store: Arc<Mutex<Store>>, me: MachineId) -> HeldConfig {
        HeldConfig {
            store,
            me,
            secrets: Arc::new(crate::secrets::MemorySecrets::default()),
            install: None,
            keys: keys_in(KeysMode::Static),
            reader: unread(),
            hub: None,
            review: None,
            sandbox: None,
            links: None,
            login: None,
            claude: Vec::new(),
            codex: Vec::new(),
            agy: AntigravityWatch::new(Vec::new(), Arc::default()),
            grok: Vec::new(),
            updates: CliUpdates::none(),
            data: None,
            builds: None,
            clock: Arc::new(FakeClock::new()),
            freshness: None,
        }
    }

    fn bare_check<'a>(
        store: &'a Mutex<Store>,
        me: MachineId,
        secrets: &'a dyn Secrets,
    ) -> Check<'a> {
        Check {
            store,
            me,
            secrets,
            watch: Box::leak(Box::default()),
            review: false,
            sandbox: Err(None),
            install: None,
            keys: KeysMode::Static,
            refused: &|_| None,
            epoch: None,
            last: None,
            claude: None,
            claude_unnamed: Some(false),
            agents: Vec::new(),
            unread_agents: Vec::new(),
            cli_updates: Vec::new(),
            freshness: None,
        }
    }

    fn held(rig: &Rig) -> Option<MachineHeld> {
        let store = lock(&rig.store);
        store.held(rig.me).unwrap()
    }

    fn version(rig: &Rig) -> Option<u64> {
        let store = lock(&rig.store);
        store.factory_versions().unwrap().get(&rig.me).copied()
    }

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    /// Each check runs on the blocking pool: wait in real time, up to 5 s, for the version.
    async fn version_after(rig: &Rig, before: Option<u64>) -> Option<u64> {
        wait_for(|| version(rig) != before).await;
        version(rig)
    }

    /// Moves the fake clock by `by` and lets the loop's pacing sleep fire once.
    async fn pass(rig: &Rig, by: Duration) {
        rig.clock.advance(by);
        tokio::time::advance(POLL * 2).await;
        settle().await;
    }

    /// Time to let a check that writes nothing run.
    fn let_a_check_run() {
        std::thread::sleep(Duration::from_millis(300));
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_a_record_at_start() {
        let rig = rig();
        version_after(&rig, None).await.expect("a record at once");
        assert_eq!(
            held(&rig),
            Some(MachineHeld {
                agents: Vec::new(),
                unread_agents: Vec::new(),
                writes_lessons: false,
                vims: Some(false),
                logins: vec![],
                skill: false,
                default: None,
                gateway: Some(GatewayKeys {
                    key: false,
                    management: false,
                    url: GatewayUrlSource::None,
                }),
                review: false,
                sandbox: Some(true),
                sandbox_reason: None,
                session_keys: None,
                claude: Some(ClaudeCode {
                    version: Some("2.1.322".into()),
                }),
                claude_unnamed: false,
                hub: None,
                skipped: Vec::new(),
                unheard: Vec::new(),
                cli_updates: Vec::new(),
                notify_webhook: Some(false),
                service_tokens: Some(Vec::new()),
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn run_reports_the_vims_token_as_set_once_it_is_and_never_its_value() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert_eq!(held(&rig).unwrap().vims, Some(false));
        set_from(&*rig.secrets, secrets::VIMS, "vims_held_tok\n".as_bytes()).unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        let record = held(&rig).unwrap();
        assert_eq!(record.vims, Some(true));
        assert!(!format!("{record:?}").contains("vims_held_tok"));
    }

    #[tokio::test(start_paused = true)]
    async fn run_lists_a_login_within_5_seconds_of_a_secret_set() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        set_from(&*rig.secrets, "github:octocat", "ghp_held_one\n".as_bytes()).unwrap();

        pass(&rig, Duration::from_millis(4_900)).await;
        let_a_check_run();
        assert_eq!(version(&rig), first, "nothing yet at 4.9 s");

        pass(&rig, Duration::from_millis(100)).await;
        let second = version_after(&rig, first).await;
        assert!(second > first, "{second:?} after {first:?}");
        assert_eq!(held(&rig).unwrap().logins, ["octocat"]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_flips_skill_when_the_skill_file_appears() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert!(!held(&rig).unwrap().skill);
        std::fs::create_dir_all(rig.skill.join("factory-build")).unwrap();
        std::fs::write(rig.skill.join("factory-build/SKILL.md"), "skill").unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert!(held(&rig).unwrap().skill);
    }

    mod host_tokens {
        use super::*;

        fn listed(rig: &Rig) -> serde_json::Value {
            serde_json::to_value(held(rig).unwrap()).unwrap()["service_tokens"].clone()
        }

        #[tokio::test(start_paused = true)]
        async fn the_record_lists_their_names_sorted_and_never_a_value() {
            let rig = rig();
            let mut last = version_after(&rig, None).await;
            assert_eq!(listed(&rig), serde_json::json!([]));
            let stored = [
                ("service:git.example.test", vec!["service:git.example.test"]),
                (
                    "gitlab:alice",
                    vec!["gitlab:alice", "service:git.example.test"],
                ),
                (
                    "bitbucket:acme",
                    vec!["bitbucket:acme", "gitlab:alice", "service:git.example.test"],
                ),
            ];
            for (name, names) in stored {
                set_from(&*rig.secrets, name, "glpat_held_tok\n".as_bytes()).unwrap();
                pass(&rig, CHECK_EVERY).await;
                let next = version_after(&rig, last).await;
                assert!(next > last, "{name}");
                last = next;
                assert_eq!(listed(&rig), serde_json::json!(names));
                assert!(!format!("{:?}", held(&rig).unwrap()).contains("glpat_held_tok"));
            }
            secrets::clear_value(&*rig.secrets, "gitlab:alice").unwrap();
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, last).await > last);
            assert_eq!(
                listed(&rig),
                serde_json::json!(["bitbucket:acme", "service:git.example.test"])
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_held_name_no_store_would_take_is_not_listed() {
            let rig = rig();
            rig.secrets.set("gitlab:Not A Login", "glpat").unwrap();
            rig.secrets.set("service:github.com", "glpat").unwrap();
            version_after(&rig, None).await;
            assert_eq!(listed(&rig), serde_json::json!([]));
        }
    }

    mod a_login_that_names_no_account {
        use std::os::unix::fs::PermissionsExt as _;

        use super::*;

        const UNNAMED: &str = r#"{"loggedIn": true}"#;
        const NAMED: &str =
            r#"{"loggedIn": true, "email": "a@a.dev", "orgId": "org", "subscriptionType": "max"}"#;

        struct Machine {
            dir: tempfile::TempDir,
            store: Arc<Mutex<Store>>,
            me: MachineId,
            clock: Arc<FakeClock>,
        }

        impl Machine {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let store = Store::open(dir.path().join("foundry.db")).unwrap();
                Self {
                    store: Arc::new(Mutex::new(store)),
                    me: MachineId::random(),
                    clock: Arc::new(FakeClock::new()),
                    dir,
                }
            }

            fn answers(&self, answer: &str) {
                std::fs::write(self.dir.path().join("answer"), answer).unwrap();
            }

            fn login(&self) -> Arc<Login> {
                let claude = self.dir.path().join("claude");
                let answer = self.dir.path().join("answer");
                std::fs::write(&claude, format!("#!/bin/sh\ncat '{}'\n", answer.display()))
                    .unwrap();
                std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
                let command = vec![claude.to_string_lossy().into_owned()];
                Arc::new(Login::new(command, None))
            }

            fn runs(&self, login: &Arc<Login>) -> tokio::task::JoinHandle<()> {
                tokio::spawn(run(HeldConfig {
                    login: Some(login.clone()),
                    clock: self.clock.clone(),
                    ..bare_config(self.store.clone(), self.me)
                }))
            }

            fn held(&self) -> Option<MachineHeld> {
                lock(&self.store).held(self.me).unwrap()
            }

            async fn writes_again(&self) -> bool {
                for _ in 0..2 {
                    let before = version_of(&self.store, self.me);
                    let deadline = std::time::Instant::now() + Duration::from_secs(10);
                    while version_of(&self.store, self.me) == before {
                        assert!(std::time::Instant::now() < deadline, "no record written");
                        self.clock.advance(REWRITE_EVERY);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
                self.held().unwrap().claude_unnamed
            }
        }

        #[tokio::test]
        async fn the_record_follows_the_sign_in_check_and_keeps_its_last_answer() {
            let machine = Machine::new();
            machine.answers(UNNAMED);
            let login = machine.login();
            login.round().await;
            let task = machine.runs(&login);
            assert!(machine.writes_again().await);

            machine.answers("not json");
            login.round().await;
            assert!(machine.writes_again().await);
            task.abort();

            let restarted = machine.login();
            let task = machine.runs(&restarted);
            assert!(machine.writes_again().await);
            restarted.round().await;
            assert!(machine.writes_again().await);

            machine.answers(NAMED);
            restarted.round().await;
            assert!(!machine.writes_again().await);
            task.abort();
        }

        #[tokio::test]
        async fn a_machine_that_never_had_an_answer_names_its_login() {
            let machine = Machine::new();
            let task = machine.runs(&machine.login());
            assert!(!machine.writes_again().await);
            task.abort();
        }
    }

    mod skills_hub {
        use super::*;

        fn add(rig: &Rig, name: &str, text: &str) {
            std::fs::create_dir_all(rig.skill.join(name)).unwrap();
            std::fs::write(rig.skill.join(name).join("SKILL.md"), text).unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_with_no_hub_reports_no_hub_and_no_skill() {
            let rig = rig();
            version_after(&rig, None).await;
            let held = held(&rig).unwrap();
            assert_eq!(held.hub, None);
            assert!(held.skipped.is_empty());
            assert!(!held.skill);
        }

        #[tokio::test(start_paused = true)]
        async fn the_hub_and_the_skipped_names_are_reported() {
            let rig = rig();
            add(
                &rig,
                "factory-build",
                "---\nname: factory-build\ndescription: builds\n---\n",
            );
            add(&rig, "Bad_Name", "x");
            let first = version_after(&rig, None).await;
            assert!(first.is_some());
            let held = held(&rig).unwrap();
            assert!(held.skill);
            assert_eq!(held.skipped, ["Bad_Name"]);
            let hub = held.hub.unwrap();
            assert_eq!(hub.len(), 1);
            assert_eq!(hub[0].name, "factory-build");
            assert_eq!(hub[0].description, "builds");
        }

        #[tokio::test(start_paused = true)]
        async fn skill_stays_true_through_one_missing_check_and_goes_false_on_the_second() {
            let rig = rig();
            add(&rig, "factory-build", "x");
            let first = version_after(&rig, None).await;
            assert!(held(&rig).unwrap().skill);
            std::fs::remove_dir_all(rig.skill.join("factory-build")).unwrap();

            pass(&rig, CHECK_EVERY).await;
            let second = version_after(&rig, first).await;
            assert!(second > first);
            let held_now = held(&rig).unwrap();
            assert!(held_now.skill);
            assert_eq!(held_now.hub, Some(Vec::new()));

            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, second).await > second);
            assert!(!held(&rig).unwrap().skill);
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_first_check_misses_reports_false() {
            let rig = rig();
            std::fs::create_dir_all(&rig.skill).unwrap();
            version_after(&rig, None).await;
            assert!(!held(&rig).unwrap().skill);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_no_new_version_when_nothing_changed() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        pass(&rig, CHECK_EVERY).await;
        let_a_check_run();
        pass(&rig, CHECK_EVERY).await;
        let_a_check_run();
        assert_eq!(version(&rig), first);
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_the_same_record_again_after_ten_minutes_and_not_before() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        let body = held(&rig);

        pass(&rig, Duration::from_secs(599)).await;
        let_a_check_run();
        assert_eq!(version(&rig), first, "nothing changed, so nothing yet");

        pass(&rig, CHECK_EVERY).await;
        let second = version_after(&rig, first).await;
        assert!(second > first, "{second:?} after {first:?}");
        assert_eq!(held(&rig), body, "the same body, at a new version");

        for _ in 0..2 {
            pass(&rig, CHECK_EVERY).await;
            let_a_check_run();
        }
        assert_eq!(
            version(&rig),
            second,
            "a rewrite starts the ten minutes again"
        );
        pass(&rig, Duration::from_secs(580)).await;
        let_a_check_run();
        assert_eq!(version(&rig), second, "not before the next ten minutes");
    }

    #[tokio::test(start_paused = true)]
    async fn run_does_not_list_a_name_that_is_no_login() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        rig.secrets.set("github:bad/name", "ghp_held_two").unwrap();
        rig.secrets.set("github:alice", "ghp_held_three").unwrap();
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert_eq!(held(&rig).unwrap().logins, ["alice"]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_retries_after_a_read_fails_and_logs_no_token() {
        let logged = crate::test_log::Logged::everywhere();
        let rig = rig();
        let first = version_after(&rig, None).await;
        rig.secrets.set("github:octocat", "ghp_held_four").unwrap();
        let path = rig.dir.path().join("secrets.json");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        pass(&rig, CHECK_EVERY).await;
        let_a_check_run();
        assert_eq!(version(&rig), first, "a failed read writes nothing");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert_eq!(held(&rig).unwrap().logins, ["octocat"]);
        let text = logged.text();
        for token in [
            "ghp_held_one",
            "ghp_held_two",
            "ghp_held_three",
            "ghp_held_four",
        ] {
            assert!(!text.contains(token), "{text}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_the_default_login_once_github_default_names_one() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert_eq!(held(&rig).unwrap().default, None);
        set_from(
            &*rig.secrets,
            "github:octocat",
            "ghp_held_eight\n".as_bytes(),
        )
        .unwrap();
        rig.secrets.set(secrets::GITHUB_DEFAULT, "octocat").unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        let held = held(&rig).unwrap();
        assert_eq!(held.default.as_deref(), Some("octocat"));
        assert_eq!(held.logins, ["octocat"]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_says_which_gateway_keys_are_set_and_logs_no_key() {
        let logged = crate::test_log::Logged::everywhere();
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert_eq!(
            held(&rig).unwrap().gateway,
            Some(GatewayKeys {
                key: false,
                management: false,
                url: GatewayUrlSource::None,
            })
        );
        set_from(
            &*rig.secrets,
            "gateway-management",
            "sk-mgmt-unique\n".as_bytes(),
        )
        .unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert_eq!(
            held(&rig).unwrap().gateway,
            Some(GatewayKeys {
                key: false,
                management: true,
                url: GatewayUrlSource::None,
            })
        );
        set_from(&*rig.secrets, "gateway", "sk-key-unique\n".as_bytes()).unwrap();
        let second = version(&rig);
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, second).await > second);
        assert_eq!(
            held(&rig).unwrap().gateway,
            Some(GatewayKeys {
                key: true,
                management: true,
                url: GatewayUrlSource::None,
            })
        );
        let text = logged.text();
        for value in ["sk-mgmt-unique", "sk-key-unique"] {
            assert!(!text.contains(value), "{text}");
        }
    }

    fn rig_without_a_task() -> (tempfile::TempDir, Mutex<Store>, FileSecrets, MachineId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        let secrets = FileSecrets::new(dir.path().join("secrets.json"));
        (dir, store, secrets, MachineId::random())
    }

    fn version_of(store: &Mutex<Store>, me: MachineId) -> Option<u64> {
        store
            .lock()
            .unwrap()
            .factory_versions()
            .unwrap()
            .get(&me)
            .copied()
    }

    #[test]
    fn the_record_says_when_the_default_login_names_no_account() {
        let (_dir, store, secrets, me) = rig_without_a_task();
        for claude_unnamed in [true, false] {
            let held = check(Check {
                claude_unnamed: Some(claude_unnamed),
                ..bare_check(&store, me, &secrets)
            })
            .unwrap();
            assert_eq!(held.claude_unnamed, claude_unnamed);
        }
    }

    #[test]
    fn check_writes_nothing_when_what_is_held_is_what_was_written() {
        let (_dir, store, secrets, me) = rig_without_a_task();
        let first = check(bare_check(&store, me, &secrets)).unwrap();
        let version = version_of(&store, me);
        assert!(version.is_some());
        let again = check(Check {
            last: Some(first.clone()),
            ..bare_check(&store, me, &secrets)
        })
        .unwrap();
        assert_eq!(again, first);
        assert_eq!(version_of(&store, me), version);
    }

    /// Lists the names on every first call and fails on every second, as a store that fails
    /// between two reads does.
    struct EverySecondListFails {
        inner: FileSecrets,
        lists: AtomicUsize,
    }

    impl Secrets for EverySecondListFails {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            if self.lists.fetch_add(1, Ordering::SeqCst) % 2 == 1 {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("secrets.json"),
                });
            }
            self.inner.names()
        }
    }

    #[test]
    fn check_leaves_gateway_none_when_only_the_gateway_names_read_fails() {
        let (dir, store, _, me) = rig_without_a_task();
        let secrets = EverySecondListFails {
            inner: FileSecrets::new(dir.path().join("secrets.json")),
            lists: AtomicUsize::new(0),
        };
        secrets.set("github:octocat", "ghp_held_nine").unwrap();

        let held = check(bare_check(&store, me, &secrets)).unwrap();

        assert_eq!(held.logins, ["octocat"]);
        assert_eq!(held.gateway, None);
        assert_eq!(held.vims, None);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(held));
    }

    /// Reads every secret but the default login, which it cannot read.
    struct DefaultUnreadable {
        inner: FileSecrets,
    }

    impl Secrets for DefaultUnreadable {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == secrets::GITHUB_DEFAULT {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("secrets.json"),
                });
            }
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.inner.names()
        }
    }

    #[test]
    fn check_writes_no_default_when_github_default_holds_no_login() {
        let (_dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_ten").unwrap();
        secrets.set(secrets::GITHUB_DEFAULT, "not a/login").unwrap();

        let held = check(bare_check(&store, me, &secrets)).unwrap();

        assert_eq!(held.default, None);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(held));
    }

    #[test]
    fn check_with_a_default_login_it_cannot_read_writes_nothing_and_keeps_the_default() {
        let (dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_six").unwrap();
        secrets.set(secrets::GITHUB_DEFAULT, "octocat").unwrap();
        let first = check(bare_check(&store, me, &secrets)).unwrap();
        assert_eq!(first.default.as_deref(), Some("octocat"));
        let version = version_of(&store, me);

        let unreadable = DefaultUnreadable {
            inner: FileSecrets::new(dir.path().join("secrets.json")),
        };
        assert!(
            check(Check {
                last: Some(first.clone()),
                ..bare_check(&store, me, &unreadable)
            })
            .is_err()
        );

        assert_eq!(version_of(&store, me), version);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(first));
    }

    #[test]
    fn check_with_a_failed_read_writes_nothing_and_errors() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_five").unwrap();
        let path = dir.path().join("secrets.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(check(bare_check(&store, me, &secrets)).is_err());
        assert_eq!(version_of(&store, me), None);
    }

    #[test]
    fn check_writes_a_new_version_with_no_logins_when_the_last_login_is_gone() {
        let (dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_six").unwrap();
        let first = check(bare_check(&store, me, &secrets)).unwrap();
        assert_eq!(first.logins, ["octocat"]);
        let version = version_of(&store, me);

        let path = dir.path().join("secrets.json");
        std::fs::write(&path, "{}").unwrap();
        let second = check(Check {
            last: Some(first),
            ..bare_check(&store, me, &secrets)
        })
        .unwrap();
        assert!(second.logins.is_empty());
        assert!(version_of(&store, me) > version);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(second));
    }

    #[tokio::test(start_paused = true)]
    async fn run_warns_once_while_the_store_stays_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let logged = crate::test_log::Logged::everywhere();
        let (rig, lists) = rig_counting();
        let first = version_after(&rig, None).await;
        rig.secrets.set("github:octocat", "ghp_held_seven").unwrap();
        let path = rig.dir.path().join("secrets.json");
        let mark = path.display().to_string();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let warnings = |logged: &crate::test_log::Logged| {
            logged
                .text()
                .lines()
                .filter(|line| line.contains(&mark) && line.contains("WARN"))
                .count()
        };
        let before = lists.load(Ordering::SeqCst);
        // Three checks fail; a fourth starting means the third has been handled. Each pass waits
        // for its check to start, so two passes never fold into one check.
        for checks in 1..=4 {
            pass(&rig, CHECK_EVERY).await;
            wait_for(|| lists.load(Ordering::SeqCst) >= before + checks).await;
        }
        assert!(lists.load(Ordering::SeqCst) >= before + 4, "checks ran");
        assert_eq!(warnings(&logged), 1, "{}", logged.text());

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        pass(&rig, CHECK_EVERY).await;
        wait_for(|| warnings(&logged) >= 2).await;
        assert_eq!(warnings(&logged), 2, "a new failure warns again");
    }

    /// A store whose listing panics while `panicking` is set, and counts the listings.
    struct Panicking {
        panicking: Arc<std::sync::atomic::AtomicBool>,
        lists: Arc<AtomicUsize>,
    }

    const PANIC_MARK: &str = "held-test-unique-panic-mark";

    impl Secrets for Panicking {
        fn get(&self, _name: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }
        fn set(&self, _name: &str, _value: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _name: &str, _edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.lists.fetch_add(1, Ordering::SeqCst);
            if self.panicking.load(Ordering::SeqCst) {
                panic!("{PANIC_MARK}");
            }
            Ok(vec![])
        }
    }

    #[tokio::test(start_paused = true)]
    async fn run_warns_once_while_the_check_keeps_panicking() {
        let logged = crate::test_log::Logged::everywhere();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let panicking = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let lists = Arc::new(AtomicUsize::new(0));
        let clock = Arc::new(FakeClock::new());
        let me = MachineId::random();
        let task = tokio::spawn(run(HeldConfig {
            secrets: Arc::new(Panicking {
                panicking: panicking.clone(),
                lists: lists.clone(),
            }),
            clock: clock.clone(),
            ..bare_config(store.clone(), me)
        }));
        let rig = Rig {
            dir,
            store,
            secrets: Arc::new(FileSecrets::new(PathBuf::from("unused"))),
            freshness: Arc::new(Freshness::new(clock.clone())),
            clock,
            me,
            skill: PathBuf::from("unused"),
            task,
        };
        let warnings = || {
            logged
                .text()
                .lines()
                .filter(|line| {
                    line.contains(PANIC_MARK)
                        && line.contains("WARN")
                        && line.contains("not written")
                })
                .count()
        };
        // Three checks panic; each pass waits for its check to start.
        wait_for(|| lists.load(Ordering::SeqCst) >= 1).await;
        for checks in 2..=4 {
            pass(&rig, CHECK_EVERY).await;
            wait_for(|| lists.load(Ordering::SeqCst) >= checks).await;
        }
        assert!(lists.load(Ordering::SeqCst) >= 4, "checks ran");
        wait_for(|| warnings() >= 1).await;
        assert_eq!(warnings(), 1, "{}", logged.text());

        panicking.store(false, Ordering::SeqCst);
        pass(&rig, CHECK_EVERY).await;
        assert!(
            version_after(&rig, None).await.is_some(),
            "a later check writes"
        );
    }

    /// Waits in real time, up to 5 s, for `done`.
    async fn wait_for(done: impl Fn() -> bool) {
        for _ in 0..1_000 {
            if done() {
                return;
            }
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn check_gives_not_stored_for_a_record_that_is_not_stored_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        let secrets = FileSecrets::new(dir.path().join("secrets.json"));
        let me = MachineId::random();
        let stale = MachineHeld {
            logins: vec!["old".into()],
            skill: true,
            ..Default::default()
        };
        let applied = store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner: me,
                    version: 1_000,
                    body: FactoryBody::Held(stale.clone()),
                },
                me,
            )
            .unwrap();
        assert_eq!(applied, Applied::Stored);

        let result = check(bare_check(&store, me, &secrets));

        assert!(matches!(result, Err(HeldError::NotStored(_))), "{result:?}");
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(stale));
    }

    mod sandbox {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        struct Tools {
            bwrap: PathBuf,
            socat: PathBuf,
            nested: PathBuf,
            log: PathBuf,
        }

        fn script(path: &Path, text: &str) {
            std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn tools(dir: &Path) -> Tools {
            let tools = Tools {
                bwrap: dir.join("bwrap"),
                socat: dir.join("socat"),
                nested: dir.join("nested"),
                log: dir.join("sandbox-calls"),
            };
            std::fs::write(&tools.nested, "0").unwrap();
            script(
                &tools.bwrap,
                &format!(
                    "echo \"bwrap $*\" >> '{}'\ncase \" $* \" in *' unshare '*) echo 'unshare: write failed' >&2; exit $(cat '{}');; esac",
                    tools.log.display(),
                    tools.nested.display(),
                ),
            );
            script(
                &tools.socat,
                &format!("echo \"socat $*\" >> '{}'", tools.log.display()),
            );
            tools
        }

        fn sandbox_rig(edit: impl FnOnce(&Tools)) -> (Rig, Tools) {
            let dir = tempfile::tempdir().unwrap();
            let tools = tools(dir.path());
            edit(&tools);
            let check = SandboxCheck {
                bwrap: tools.bwrap.clone(),
                socat: tools.socat.clone(),
            };
            let claude = fake_claude(dir.path()).display().to_string();
            let (rig, _) = rig_checking(dir, None, Some(check), vec![claude], Vec::new());
            (rig, tools)
        }

        async fn first_sandbox(edit: impl FnOnce(&Tools)) -> Option<bool> {
            let (rig, _tools) = sandbox_rig(edit);
            version_after(&rig, None).await.expect("a record at once");
            held(&rig).unwrap().sandbox
        }

        #[tokio::test(start_paused = true)]
        async fn the_first_record_says_a_machine_whose_check_passes_can_start_it() {
            let (rig, tools) = sandbox_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(held(&rig).unwrap().sandbox, Some(true));
            assert_eq!(
                std::fs::read_to_string(&tools.log).unwrap(),
                "bwrap --unshare-user --unshare-pid --dev-bind / / --proc /proc unshare -Ur true\nsocat -V\n"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_bwrap_starts_but_makes_no_second_user_namespace_cannot() {
            assert_eq!(
                first_sandbox(|tools| std::fs::write(&tools.nested, "1").unwrap()).await,
                Some(false)
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_without_bwrap_cannot() {
            assert_eq!(
                first_sandbox(|tools| std::fs::remove_file(&tools.bwrap).unwrap()).await,
                Some(false)
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_without_socat_cannot() {
            assert_eq!(
                first_sandbox(|tools| std::fs::remove_file(&tools.socat).unwrap()).await,
                Some(false)
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_socat_is_there_and_does_not_run_cannot() {
            assert_eq!(
                first_sandbox(|tools| script(&tools.socat, "exit 127")).await,
                Some(false)
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_is_not_checked_can() {
            let rig = rig();
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(held(&rig).unwrap().sandbox, Some(true));
        }

        #[test]
        fn a_linux_machine_is_checked_with_its_own_bwrap_and_socat_and_a_mac_is_not() {
            let tools = SandboxCheck::of_this_machine().map(|check| (check.bwrap, check.socat));
            let expected = cfg!(target_os = "linux").then(|| ("bwrap".into(), "socat".into()));
            assert_eq!(tools, expected);
        }

        #[tokio::test(start_paused = true)]
        async fn a_change_is_written_after_the_next_check_with_no_restart() {
            let (rig, tools) = sandbox_rig(|tools| std::fs::write(&tools.nested, "1").unwrap());
            let first = version_after(&rig, None).await;
            assert_eq!(held(&rig).unwrap().sandbox, Some(false));

            std::fs::write(&tools.nested, "0").unwrap();
            pass(&rig, SANDBOX_CHECK_EVERY).await;
            let second = changed(&rig, first).await;
            assert_eq!(held(&rig).unwrap().sandbox, Some(true));

            std::fs::write(&tools.nested, "1").unwrap();
            pass(&rig, SANDBOX_CHECK_EVERY).await;
            changed(&rig, second).await;
            assert_eq!(held(&rig).unwrap().sandbox, Some(false));
        }

        async fn changed(rig: &Rig, before: Option<u64>) -> Option<u64> {
            for _ in 0..1_000 {
                if version(rig) != before {
                    break;
                }
                pass(rig, Duration::ZERO).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_ne!(version(rig), before, "a new record");
            version(rig)
        }

        #[tokio::test(start_paused = true)]
        async fn it_is_not_checked_again_before_the_interval() {
            let (rig, tools) = sandbox_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            for _ in 0..3 {
                pass(&rig, CHECK_EVERY).await;
                let_a_check_run();
            }
            let calls = std::fs::read_to_string(&tools.log).unwrap();
            assert_eq!(calls.lines().count(), 2, "{calls}");
        }

        #[tokio::test(start_paused = true)]
        async fn a_check_that_hangs_holds_up_no_record_and_counts_as_unable() {
            let (rig, _tools) = sandbox_rig(|tools| script(&tools.bwrap, "exec sleep 38"));
            for _ in 0..1_000 {
                if version(&rig).is_some() {
                    break;
                }
                pass(&rig, Duration::from_secs(1)).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(held(&rig).expect("a record").sandbox, Some(false));
        }

        #[tokio::test(start_paused = true)]
        async fn a_check_that_hangs_after_it_has_passed_counts_as_unable() {
            let (rig, tools) = sandbox_rig(|_| {});
            let first = version_after(&rig, None).await;
            assert_eq!(held(&rig).unwrap().sandbox, Some(true));

            let hangs = tools.bwrap.with_extension("hangs");
            script(&hangs, "exec sleep 39");
            std::fs::rename(&hangs, &tools.bwrap).unwrap();
            pass(&rig, SANDBOX_CHECK_EVERY).await;
            for _ in 0..1_000 {
                if version(&rig) != first {
                    break;
                }
                pass(&rig, Duration::from_secs(1)).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(held(&rig).unwrap().sandbox, Some(false));
        }
    }

    mod credential_links {
        use std::os::unix::fs::{PermissionsExt, symlink};

        use super::*;
        use crate::sandbox::{CREDENTIALS_REASON, SANDBOX_REASON};
        use crate::sessions::account_choice::Login;

        struct Home {
            dir: tempfile::TempDir,
            walking: Arc<tokio::sync::Mutex<()>>,
        }

        impl Home {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                std::fs::create_dir_all(dir.path().join(".aws")).unwrap();
                std::fs::write(dir.path().join("hidden-name"), "made-up").unwrap();
                Self {
                    dir,
                    walking: Arc::default(),
                }
            }

            fn link(&self) -> PathBuf {
                let link = self.dir.path().join(".aws/credentials");
                symlink(self.dir.path().join("hidden-name"), &link).unwrap();
                link
            }

            fn rig(&self, sandbox: Option<SandboxCheck>) -> Rig {
                let links = LinkCheck::new(
                    Some(self.dir.path().as_os_str().to_owned()),
                    self.dir.path().join("data"),
                    Arc::new(Login::new(Vec::new(), None)),
                    self.walking.clone(),
                );
                let dir = tempfile::tempdir().unwrap();
                let claude = fake_claude(dir.path()).display().to_string();
                rig_looking(dir, None, sandbox, Some(links), vec![claude], Vec::new()).0
            }
        }

        fn said(rig: &Rig) -> (Option<bool>, Option<String>) {
            let held = held(rig).unwrap();
            (held.sandbox, held.sandbox_reason)
        }

        fn link_named() -> (Option<bool>, Option<String>) {
            let reason = format!(
                "{CREDENTIALS_REASON}: the link ~/.aws/credentials leads out to a place the sandbox does not close"
            );
            (Some(false), Some(reason))
        }

        async fn changed(rig: &Rig, before: Option<u64>) -> Option<u64> {
            for _ in 0..1_000 {
                if version(rig) != before {
                    break;
                }
                pass(rig, Duration::ZERO).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_ne!(version(rig), before, "a new record");
            version(rig)
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_with_no_sandbox_check_is_looked_at_and_a_fixed_link_clears_it() {
            let home = Home::new();
            let link = home.link();
            let rig = home.rig(None);
            let first = version_after(&rig, None).await;
            assert_eq!(said(&rig), link_named());

            std::fs::remove_file(link).unwrap();
            pass(&rig, SANDBOX_CHECK_EVERY).await;
            let second = changed(&rig, first).await;
            assert_eq!(said(&rig), (Some(true), None));

            home.link();
            pass(&rig, SANDBOX_CHECK_EVERY).await;
            changed(&rig, second).await;
            assert_eq!(said(&rig), link_named());
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_folder_cannot_be_read_says_so() {
            let home = Home::new();
            let folder = home.dir.path().join(".aws");
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
            let rig = home.rig(None);
            version_after(&rig, None).await.expect("a record at once");
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                said(&rig),
                (
                    Some(false),
                    Some(format!(
                        "{CREDENTIALS_REASON}: the folder ~/.aws cannot be read, so a link in it cannot be ruled out"
                    ))
                )
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_passes_the_sandbox_check_is_still_looked_at() {
            let home = Home::new();
            home.link();
            let rig = home.rig(Some(SandboxCheck {
                bwrap: "true".into(),
                socat: "true".into(),
            }));
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(said(&rig), link_named());
        }

        #[tokio::test(start_paused = true)]
        async fn a_sandbox_that_cannot_start_is_said_as_before_when_there_is_a_link_too() {
            let home = Home::new();
            home.link();
            let rig = home.rig(Some(SandboxCheck {
                bwrap: "false".into(),
                socat: "true".into(),
            }));
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(said(&rig), (Some(false), None));
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_look_has_not_ended_takes_nothing_yet_and_does_not_blame_bwrap() {
            let home = Home::new();
            let walking = home.walking.clone();
            let held_up = walking.lock().await;
            let rig = home.rig(None);
            for _ in 0..1_000 {
                if version(&rig).is_some() {
                    break;
                }
                pass(&rig, Duration::from_secs(1)).await;
                std::thread::sleep(Duration::from_millis(1));
            }
            let (able, reason) = said(&rig);
            assert_eq!(able, Some(false));
            let reason = reason.expect("a reason");
            assert!(reason.starts_with(CREDENTIALS_REASON), "{reason}");
            assert!(!reason.contains(SANDBOX_REASON), "{reason}");
            drop(held_up);
        }
    }

    mod writes_lessons {
        use super::*;

        #[tokio::test(start_paused = true)]
        async fn the_lessons_switch_is_reported_and_its_change_writes_a_new_record() {
            let rig = rig();
            let first = version_after(&rig, None).await;
            assert!(!held(&rig).unwrap().writes_lessons);

            crate::lessons::set_write_here(rig.dir.path(), true).unwrap();
            pass(&rig, CHECK_EVERY).await;
            let second = version_after(&rig, first).await;
            assert!(second > first);
            assert!(held(&rig).unwrap().writes_lessons);

            crate::lessons::set_write_here(rig.dir.path(), false).unwrap();
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, second).await > second);
            assert!(!held(&rig).unwrap().writes_lessons);
        }
    }

    mod not_heard_from_the_coordinator {
        use foundry_proto::factory::{FactoryStatus, ProjectFactory};
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::{Project, SharedSettings};

        use super::*;
        use crate::factory::status::{Freshness, PassResults, build};

        const MINUTE: Duration = Duration::from_secs(60);

        struct Worker {
            _dir: tempfile::TempDir,
            store: Mutex<Store>,
            secrets: FileSecrets,
            me: MachineId,
            clock: Arc<FakeClock>,
            freshness: Freshness,
            on: ProjectId,
        }

        fn one_of_two_factories_on(on: ProjectId) -> SharedSettings {
            let off = ProjectId::random();
            let mut settings = SharedSettings {
                seq: 9,
                projects: [on, off]
                    .map(|id| Project {
                        id,
                        name: "foundry".into(),
                        repo: "https://github.com/o/foundry.git".into(),
                        login: None,
                    })
                    .into(),
                ..SharedSettings::default()
            };
            settings.project_factory.insert(
                on,
                ProjectFactory {
                    on: true,
                    ..ProjectFactory::default()
                },
            );
            settings
        }

        #[tokio::test(start_paused = true)]
        async fn the_running_loop_publishes_the_list_and_clears_it_once_heard() {
            let rig = rig();
            let first = version_after(&rig, None).await;
            assert_eq!(held(&rig).unwrap().unheard, []);
            let on = ProjectId::random();
            let settings = one_of_two_factories_on(on);
            assert!(rig.store.lock().unwrap().apply_settings(settings).unwrap());

            pass(&rig, CHECK_EVERY).await;
            let_a_check_run();
            pass(&rig, UNHEARD_AFTER).await;
            let second = version_after(&rig, first).await;
            assert_eq!(held(&rig).unwrap().unheard, [on]);

            rig.freshness.received(&build(PassResults {
                generation: 1,
                pass: 1,
                ..PassResults::new(on)
            }));
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, second).await > second);
            assert_eq!(held(&rig).unwrap().unheard, []);
        }

        fn worker() -> Worker {
            let (dir, store, secrets, me) = rig_without_a_task();
            let on = ProjectId::random();
            let settings = one_of_two_factories_on(on);
            assert!(store.lock().unwrap().apply_settings(settings).unwrap());
            let clock = Arc::new(FakeClock::new());
            let freshness = Freshness::new(clock.clone());
            let worker = Worker {
                _dir: dir,
                store,
                secrets,
                me,
                clock,
                freshness,
                on,
            };
            assert_eq!(worker.unheard(), []);
            worker
        }

        impl Worker {
            fn unheard(&self) -> Vec<ProjectId> {
                let last = self.store.lock().unwrap().held(self.me).unwrap();
                check(Check {
                    sandbox: Ok(()),
                    last,
                    freshness: Some(&self.freshness),
                    ..bare_check(&self.store, self.me, &self.secrets)
                })
                .unwrap();
                let held = self.store.lock().unwrap().held(self.me).unwrap();
                held.unwrap().unheard
            }

            fn status(&self, generation: u64, pass: u64) -> FactoryStatus {
                build(PassResults {
                    generation,
                    pass,
                    ..PassResults::new(self.on)
                })
            }

            fn turns_the_factory(&self, on: bool) {
                let mut store = self.store.lock().unwrap();
                let mut settings = (*store.settings_shared().unwrap()).clone();
                settings.seq += 1;
                settings.project_factory.get_mut(&self.on).unwrap().on = on;
                assert!(store.apply_settings(settings).unwrap());
            }

            fn restarted(&mut self) {
                self.freshness = Freshness::new(self.clock.clone());
            }
        }

        #[test]
        fn a_project_is_listed_well_before_the_cut_off_would_end_its_sessions() {
            assert!(UNHEARD_AFTER < crate::factory::cutoff::CUT_OFF_AFTER);
            let worker = worker();
            worker.freshness.received(&worker.status(1, 1));
            worker.clock.advance(UNHEARD_AFTER - Duration::from_secs(1));
            assert_eq!(worker.unheard(), []);

            worker.clock.advance(Duration::from_secs(1));

            assert_eq!(worker.unheard(), [worker.on]);
        }

        #[test]
        fn the_first_new_holding_status_takes_it_off_the_list_and_an_old_one_does_not() {
            let worker = worker();
            worker.freshness.received(&worker.status(1, 1));
            worker.clock.advance(40 * MINUTE);
            assert_eq!(worker.unheard(), [worker.on]);
            worker.freshness.received(&worker.status(1, 1));
            assert_eq!(worker.unheard(), [worker.on]);

            worker.freshness.received(&worker.status(1, 2));

            assert_eq!(worker.unheard(), []);
        }

        #[test]
        fn holding_the_lease_itself_takes_it_off_the_list() {
            let worker = worker();
            worker.clock.advance(40 * MINUTE);
            assert_eq!(worker.unheard(), [worker.on]);

            worker.freshness.held(worker.on);

            assert_eq!(worker.unheard(), []);
        }

        #[test]
        fn a_project_whose_factory_is_turned_on_is_listed_only_after_the_whole_time() {
            let worker = worker();
            worker.freshness.received(&worker.status(1, 1));
            for _ in 0..2 {
                worker.turns_the_factory(false);
                worker.clock.advance(40 * MINUTE);
                assert_eq!(worker.unheard(), []);

                worker.turns_the_factory(true);
                assert_eq!(worker.unheard(), []);
                worker.clock.advance(UNHEARD_AFTER - Duration::from_secs(1));
                assert_eq!(worker.unheard(), []);
                worker.clock.advance(Duration::from_secs(1));
                assert_eq!(worker.unheard(), [worker.on]);
            }
        }

        #[test]
        fn a_project_never_heard_of_is_listed_only_after_its_factory_was_on_the_whole_time() {
            let mut worker = worker();
            worker.turns_the_factory(false);
            assert_eq!(worker.unheard(), []);
            worker.restarted();
            worker.clock.advance(40 * MINUTE);

            worker.turns_the_factory(true);
            assert_eq!(worker.unheard(), []);
            worker.clock.advance(UNHEARD_AFTER);

            assert_eq!(worker.unheard(), [worker.on]);
        }

        #[test]
        fn a_daemon_started_again_while_not_heard_keeps_it_on_the_list_until_it_hears() {
            let mut worker = worker();
            worker.clock.advance(40 * MINUTE);
            assert_eq!(worker.unheard(), [worker.on]);

            worker.restarted();
            assert_eq!(worker.unheard(), [worker.on]);
            worker.freshness.received(&worker.status(1, 1));

            assert_eq!(worker.unheard(), []);
        }

        #[test]
        fn a_daemon_started_again_after_hearing_waits_the_whole_time_before_it_lists() {
            let mut worker = worker();
            worker.freshness.received(&worker.status(1, 1));
            assert_eq!(worker.unheard(), []);

            worker.restarted();
            assert_eq!(worker.unheard(), []);
            worker.clock.advance(UNHEARD_AFTER);

            assert_eq!(worker.unheard(), [worker.on]);
        }
    }

    mod gateway_url {
        use super::*;
        use crate::secrets::{GATEWAY_URL, MemorySecrets};

        const STORED: &str = "http://stored-unique.test/gateway";
        const INSTALL: &str = "http://install-unique.test/gateway";

        fn url_of(secrets: &MemorySecrets, install: Option<&str>) -> GatewayUrlSource {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            check(Check {
                install,
                ..bare_check(&store, MachineId::random(), secrets)
            })
            .unwrap()
            .gateway
            .unwrap()
            .url
        }

        #[test]
        fn no_url_in_either_place_is_none() {
            let secrets = MemorySecrets::default();
            assert_eq!(url_of(&secrets, None), GatewayUrlSource::None);
            assert_eq!(url_of(&secrets, Some("")), GatewayUrlSource::None);
            secrets.set(GATEWAY_URL, "").unwrap();
            assert_eq!(url_of(&secrets, None), GatewayUrlSource::None);
        }

        #[test]
        fn a_stored_url_with_no_install_url_is_stored() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            assert_eq!(url_of(&secrets, None), GatewayUrlSource::Stored);
        }

        #[test]
        fn the_install_url_is_install_and_wins_over_a_stored_one() {
            let secrets = MemorySecrets::default();
            assert_eq!(url_of(&secrets, Some(INSTALL)), GatewayUrlSource::Install);
            secrets.set(GATEWAY_URL, STORED).unwrap();
            assert_eq!(url_of(&secrets, Some(INSTALL)), GatewayUrlSource::Install);
        }

        #[test]
        fn the_record_holds_where_the_url_comes_from_and_never_the_url() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            for install in [None, Some(INSTALL)] {
                let held = check(Check {
                    install,
                    ..bare_check(&store, MachineId::random(), &secrets)
                })
                .unwrap();
                let json = serde_json::to_string(&held).unwrap();
                assert!(!json.contains("unique.test"), "{json}");
            }
        }
    }

    mod session_keys {
        use foundry_proto::factory::{KeysMode, SessionKeys};

        use super::*;
        use crate::secrets::{GATEWAY_URL, MemorySecrets};

        const STORED: &str = "http://stored-unique.test/gateway";
        const INSTALL: &str = "http://install-unique.test/gateway";
        const MODES: [KeysMode; 3] = [KeysMode::Issued, KeysMode::IssuedOrStatic, KeysMode::Static];

        fn keys_of(
            secrets: &MemorySecrets,
            install: Option<&str>,
            keys: KeysMode,
        ) -> Option<SessionKeys> {
            refused_of(secrets, install, keys, None)
        }

        fn refused_of(
            secrets: &MemorySecrets,
            install: Option<&str>,
            keys: KeysMode,
            refused: Option<&str>,
        ) -> Option<SessionKeys> {
            refused_by(secrets, install, keys, |_| refused.map(str::to_owned))
        }

        fn refused_by(
            secrets: &MemorySecrets,
            install: Option<&str>,
            keys: KeysMode,
            refused: impl Fn(&str) -> Option<String>,
        ) -> Option<SessionKeys> {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            check(Check {
                install,
                keys,
                refused: &refused,
                ..bare_check(&store, MachineId::random(), secrets)
            })
            .unwrap()
            .session_keys
        }

        fn reported(mode: KeysMode) -> Option<SessionKeys> {
            Some(SessionKeys {
                mode,
                epoch: None,
                refused: None,
            })
        }

        #[test]
        fn a_machine_with_an_install_url_reports_its_mode_with_no_epoch_and_no_refusal() {
            let secrets = MemorySecrets::default();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, Some(INSTALL), mode), reported(mode));
            }
        }

        #[test]
        fn a_machine_with_a_stored_url_reports_its_mode() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, None, mode), reported(mode));
            }
        }

        #[test]
        fn a_machine_with_no_gateway_url_reports_none_in_every_mode() {
            let secrets = MemorySecrets::default();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, None, mode), None);
                assert_eq!(keys_of(&secrets, Some(""), mode), None);
            }
            secrets.set(GATEWAY_URL, "").unwrap();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, None, mode), None);
            }
        }

        #[test]
        fn a_refusal_that_stands_is_reported_by_its_code_and_only_with_a_gateway() {
            let secrets = MemorySecrets::default();
            for mode in MODES {
                assert_eq!(
                    refused_of(&secrets, Some(INSTALL), mode, Some("not-enrolled")),
                    Some(SessionKeys {
                        mode,
                        epoch: None,
                        refused: Some("not-enrolled".to_owned()),
                    })
                );
                assert_eq!(refused_of(&secrets, None, mode, Some("not-enrolled")), None);
            }
        }

        #[test]
        fn the_refusal_reported_is_the_one_of_the_url_in_use() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            let refused = |install| {
                refused_by(&secrets, install, KeysMode::Issued, |url| {
                    Some(format!("refused by {url}"))
                })
                .unwrap()
                .refused
            };
            assert_eq!(refused(None), Some(format!("refused by {STORED}")));
            assert_eq!(
                refused(Some(INSTALL)),
                Some(format!("refused by {INSTALL}"))
            );
        }

        struct Answers(Mutex<bool>);

        impl crate::session_keys::Transport for Answers {
            fn post(
                &self,
                _: &str,
                _: &[(&'static str, String)],
                _: &[u8],
            ) -> Result<crate::session_keys::Answer, crate::session_keys::Unreached> {
                let issues = *self.0.lock().unwrap();
                let (status, body) = if issues {
                    let key = format!("fsk_{}", "a".repeat(43));
                    let body = serde_json::json!({
                        "key": key,
                        "expires_at": "2026-12-22T12:00:00Z",
                        "ttl_seconds": 3000,
                        "epoch": 1,
                    });
                    (200, body)
                } else {
                    (403, serde_json::json!({ "error": "not-enrolled" }))
                };
                Ok(crate::session_keys::Answer {
                    status,
                    retry_after: None,
                    body: body.to_string().into_bytes(),
                })
            }
        }

        #[tokio::test(start_paused = true)]
        async fn the_loop_reports_a_refusal_and_drops_it_once_a_key_is_issued() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Mutex::new(
                Store::open(dir.path().join("foundry.db")).unwrap(),
            ));
            let me = MachineId::random();
            let clock = Arc::new(FakeClock::new());
            let answers = Arc::new(Answers(Mutex::new(false)));
            let keys = Arc::new(
                crate::session_keys::SessionKeys::new(
                    clock.clone(),
                    answers.clone(),
                    crate::join::Keys::open(Arc::new(MemorySecrets::default())).unwrap(),
                )
                .with_mode(KeysMode::Issued, dir.path()),
            );
            let task = tokio::spawn(run(HeldConfig {
                install: Some(INSTALL.to_owned()),
                keys: keys.clone(),
                clock: clock.clone(),
                ..bare_config(store.clone(), me)
            }));
            let refused = || {
                let store = lock(&store);
                let held = store.held(me).unwrap()?;
                Some(held.session_keys.unwrap().refused)
            };
            wait_for(|| refused() == Some(None)).await;
            for (issues, expected) in [(false, Some("not-enrolled".to_owned())), (true, None)] {
                *answers.0.lock().unwrap() = issues;
                clock.advance(crate::session_keys::BACK_OFF);
                assert_eq!(keys.start(INSTALL, "s-1", None).is_ok(), issues);
                clock.advance(CHECK_EVERY);
                tokio::time::advance(POLL * 2).await;
                wait_for(|| refused().as_ref() == Some(&expected)).await;
                assert_eq!(refused(), Some(expected));
            }
            task.abort();
        }

        #[tokio::test(start_paused = true)]
        async fn the_loop_writes_the_mode_into_the_record() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Mutex::new(
                Store::open(dir.path().join("foundry.db")).unwrap(),
            ));
            let me = MachineId::random();
            let task = tokio::spawn(run(HeldConfig {
                install: Some(INSTALL.to_owned()),
                keys: keys_in(KeysMode::Issued),
                ..bare_config(store.clone(), me)
            }));
            let read = || lock(&store).held(me).unwrap();
            wait_for(|| read().is_some()).await;
            task.abort();
            assert_eq!(read().unwrap().session_keys, reported(KeysMode::Issued));
        }
    }

    mod claude_code_version {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        fn script(dir: &Path, body: &str) -> PathBuf {
            let path = dir.join("claude-under-test");
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        async fn recorded(body: &str) -> Option<String> {
            let dir = tempfile::tempdir().unwrap();
            let path = script(dir.path(), body);
            let (rig, _lists) = rig_with(dir, None, vec![path.display().to_string()]);
            version_after(&rig, None).await.expect("a record at once");
            held(&rig).unwrap().claude.expect("a claude read").version
        }

        #[tokio::test(start_paused = true)]
        async fn the_version_claude_prints_is_recorded() {
            assert_eq!(
                recorded("echo '2.1.330 (Claude Code)'").await.as_deref(),
                Some("2.1.330")
            );
        }

        #[tokio::test(start_paused = true)]
        async fn output_that_is_no_version_is_recorded_as_unknown() {
            assert_eq!(recorded("echo 'not a version'").await, None);
            assert_eq!(recorded("echo 'v2.1.330'").await, None);
            assert_eq!(recorded("true").await, None);
        }

        #[tokio::test(start_paused = true)]
        async fn a_claude_that_exits_non_zero_is_unknown() {
            assert_eq!(recorded("echo '2.1.330 (Claude Code)'; exit 3").await, None);
        }

        #[tokio::test(start_paused = true)]
        async fn a_program_that_is_missing_is_unknown() {
            let dir = tempfile::tempdir().unwrap();
            let missing = dir.path().join("no-such-claude");
            let (rig, _lists) = rig_with(dir, None, vec![missing.display().to_string()]);
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(
                held(&rig).unwrap().claude,
                Some(ClaudeCode { version: None })
            );
        }

        #[tokio::test(start_paused = true)]
        async fn an_empty_command_is_unknown() {
            let (rig, _lists) = rig_with(tempfile::tempdir().unwrap(), None, Vec::new());
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(
                held(&rig).unwrap().claude,
                Some(ClaudeCode { version: None })
            );
        }

        #[tokio::test(start_paused = true)]
        async fn the_prefix_arguments_are_kept_and_version_is_appended() {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("calls");
            let path = script(
                dir.path(),
                &format!(
                    "echo \"$*\" >> '{}'\necho '2.1.400 (Claude Code)'",
                    log.display()
                ),
            );
            let (rig, _lists) = rig_with(
                dir,
                None,
                vec!["sh".into(), path.display().to_string(), "extra".into()],
            );
            version_after(&rig, None).await.expect("a record at once");
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.400")
            );
            let calls = std::fs::read_to_string(&log).unwrap();
            assert_eq!(calls.lines().next(), Some("extra --version"), "{calls:?}");
        }

        #[tokio::test(start_paused = true)]
        async fn a_claude_that_hangs_is_stopped_after_30_seconds_and_is_unknown() {
            let dir = tempfile::tempdir().unwrap();
            let pid = dir.path().join("pid");
            let path = script(
                dir.path(),
                &format!(
                    "echo $$ > '{}'\nsleep 41\necho '2.1.400 (Claude Code)'",
                    pid.display()
                ),
            );
            let (rig, _lists) = rig_with(dir, None, vec![path.display().to_string()]);
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            let pid: i32 = std::fs::read_to_string(&pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let alive = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            let_a_check_run();
            assert_eq!(
                version(&rig),
                None,
                "no record in the first 5 s while the first read waits"
            );

            pass(&rig, CHECK_EVERY).await;
            let first = version_after(&rig, None).await;
            assert!(
                first.is_some(),
                "a record at 5 s while the read still waits"
            );
            assert_eq!(
                held(&rig).unwrap().claude,
                Some(ClaudeCode { version: None })
            );
            assert!(alive(), "the read still waits at 5 s");

            set_from(
                &*rig.secrets,
                "github:octocat",
                "ghp_held_hang\n".as_bytes(),
            )
            .unwrap();
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, first).await > first);
            assert_eq!(held(&rig).unwrap().logins, ["octocat"]);
            assert!(alive(), "the login is written while the read still waits");

            pass(&rig, Duration::from_millis(19_900)).await;
            let_a_check_run();
            assert!(alive(), "still running at 29.9 s");

            pass(&rig, Duration::from_millis(100)).await;
            wait_for(|| !alive()).await;
            assert!(!alive(), "stopped at 30 s");
            assert_eq!(
                held(&rig).unwrap().claude,
                Some(ClaudeCode { version: None })
            );
        }

        fn calls(dir: &Path) -> usize {
            std::fs::read_to_string(dir.join("calls")).map_or(0, |calls| calls.lines().count())
        }

        fn counted(dir: &Path, prints: &str) -> PathBuf {
            script(
                dir,
                &format!(
                    "echo x >> '{}'\necho '{prints}'",
                    dir.join("calls").display()
                ),
            )
        }

        #[tokio::test(start_paused = true)]
        async fn a_healthy_claude_is_started_again_only_after_five_minutes() {
            let dir = tempfile::tempdir().unwrap();
            let path = counted(dir.path(), "2.1.330 (Claude Code)");
            let (rig, _lists) = rig_with(dir, None, vec![path.display().to_string()]);
            version_after(&rig, None).await.expect("a record at once");
            for _ in 0..12 {
                let_a_check_run();
                pass(&rig, CHECK_EVERY).await;
            }
            let_a_check_run();
            assert_eq!(calls(rig.dir.path()), 1, "one read in the first minute");

            pass(&rig, Duration::from_secs(4 * 60)).await;
            wait_for(|| calls(rig.dir.path()) == 2).await;
            assert_eq!(calls(rig.dir.path()), 2, "read again after five minutes");
        }

        #[tokio::test(start_paused = true)]
        async fn a_version_switched_behind_an_unchanged_shim_is_read_within_five_minutes() {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("target");
            std::fs::write(&target, "#!/bin/sh\necho '2.1.322 (Claude Code)'\n").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
            let shim = script(dir.path(), &format!("exec '{}'", target.display()));
            let (rig, _lists) = rig_with(dir, None, vec![shim.display().to_string()]);
            let first = version_after(&rig, None).await;
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.322")
            );
            std::fs::write(&target, "#!/bin/sh\necho '2.1.300 (Claude Code)'\n").unwrap();
            let_a_check_run();
            pass(&rig, Duration::from_secs(5 * 60)).await;
            let_a_check_run();
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, first).await > first);
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.300")
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_new_claude_binary_is_read_at_the_next_check() {
            let dir = tempfile::tempdir().unwrap();
            let path = counted(dir.path(), "2.1.322 (Claude Code)");
            let (rig, _lists) = rig_with(dir, None, vec![path.display().to_string()]);
            let first = version_after(&rig, None).await;
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.322")
            );
            counted(rig.dir.path(), "2.2.0 (Claude Code) upgraded");
            for _ in 0..2 {
                let_a_check_run();
                pass(&rig, CHECK_EVERY).await;
            }
            assert!(version_after(&rig, first).await > first);
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.2.0")
            );
            assert_eq!(calls(rig.dir.path()), 2);
        }

        #[tokio::test(start_paused = true)]
        async fn a_failed_read_keeps_the_version_and_is_tried_again_a_minute_later() {
            let dir = tempfile::tempdir().unwrap();
            let path = counted(dir.path(), "2.1.322 (Claude Code)");
            let (rig, _lists) = rig_with(dir, None, vec![path.display().to_string()]);
            let first = version_after(&rig, None).await;
            counted(rig.dir.path(), "garbage");
            for _ in 0..13 {
                let_a_check_run();
                pass(&rig, CHECK_EVERY).await;
            }
            let_a_check_run();
            assert_eq!(
                calls(rig.dir.path()),
                2,
                "the changed binary is read once and its failure is not retried within a minute"
            );
            assert_eq!(
                version(&rig),
                first,
                "the version is kept after one failed read"
            );
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.322")
            );

            pass(&rig, CHECK_EVERY).await;
            wait_for(|| calls(rig.dir.path()) == 3).await;
            let_a_check_run();
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, first).await > first);
            assert_eq!(
                held(&rig).unwrap().claude,
                Some(ClaudeCode { version: None })
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_failed_read_is_logged_with_its_reason_once() {
            let logged = crate::test_log::Logged::everywhere();
            let dir = tempfile::tempdir().unwrap();
            let path = script(dir.path(), "echo 'not a version'");
            let (rig, _lists) = rig_with(dir, None, vec![path.display().to_string()]);
            version_after(&rig, None).await.expect("a record at once");
            for _ in 0..3 {
                let_a_check_run();
                pass(&rig, CHECK_EVERY).await;
            }
            let_a_check_run();
            let warnings: Vec<String> = logged
                .warnings()
                .into_iter()
                .filter(|line| line.contains("Claude Code"))
                .collect();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains("not a version"), "{warnings:?}");
        }

        mod reading {
            use super::*;

            #[test]
            fn an_empty_command_is_an_error_that_says_so() {
                let error = read_claude(&[], &FakeClock::new()).unwrap_err();
                assert!(error.contains("no claude command"), "{error}");
            }

            #[test]
            fn output_that_is_no_version_is_an_error_naming_the_output() {
                let dir = tempfile::tempdir().unwrap();
                let path = script(dir.path(), "echo 'not a version'");
                let error =
                    read_claude(&[path.display().to_string()], &FakeClock::new()).unwrap_err();
                assert!(error.contains("not a version"), "{error}");
            }

            #[test]
            fn a_long_output_is_cut_in_the_error() {
                let dir = tempfile::tempdir().unwrap();
                let long = "x".repeat(5_000);
                let path = script(dir.path(), &format!("echo '{long}'"));
                let error =
                    read_claude(&[path.display().to_string()], &FakeClock::new()).unwrap_err();
                assert!(error.len() < 300, "{} bytes", error.len());
            }

            #[test]
            fn a_non_zero_exit_is_an_error_naming_the_code() {
                let dir = tempfile::tempdir().unwrap();
                let path = script(dir.path(), "echo oops >&2; exit 3");
                let error =
                    read_claude(&[path.display().to_string()], &FakeClock::new()).unwrap_err();
                assert_eq!(error, "claude --version exited with code 3: oops");
            }

            #[test]
            fn a_version_is_read() {
                let dir = tempfile::tempdir().unwrap();
                let path = script(dir.path(), "echo '2.1.330 (Claude Code)'");
                assert_eq!(
                    read_claude(&[path.display().to_string()], &FakeClock::new()),
                    Ok(ClaudeVersion(2, 1, 330))
                );
            }
        }

        mod binary {
            use std::ffi::OsStr;

            use super::*;

            fn executable(path: &Path, body: &str) {
                std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            #[test]
            fn a_path_names_its_own_file() {
                let dir = tempfile::tempdir().unwrap();
                let path = script(dir.path(), "true");
                let found = binary_of(&[path.display().to_string()], None).unwrap();
                assert_eq!(found.path, std::fs::canonicalize(&path).unwrap());
            }

            #[test]
            fn a_bare_name_is_found_on_the_path_skipping_files_that_are_not_executable() {
                let dir = tempfile::tempdir().unwrap();
                let (first, second) = (dir.path().join("first"), dir.path().join("second"));
                std::fs::create_dir_all(&first).unwrap();
                std::fs::create_dir_all(&second).unwrap();
                std::fs::write(first.join("claude"), "not executable").unwrap();
                executable(&second.join("claude"), "true");
                let path = std::env::join_paths([
                    dir.path().join("missing"),
                    first.clone(),
                    second.clone(),
                ])
                .unwrap();
                let found = binary_of(&["claude".into()], Some(&path)).unwrap();
                assert_eq!(
                    found.path,
                    std::fs::canonicalize(second.join("claude")).unwrap()
                );
            }

            #[test]
            fn rewriting_the_file_changes_what_is_found() {
                let dir = tempfile::tempdir().unwrap();
                let path = script(dir.path(), "echo '2.1.322 (Claude Code)'");
                let command = [path.display().to_string()];
                let before = binary_of(&command, None);
                assert_eq!(binary_of(&command, None), before);
                script(dir.path(), "echo '2.2.0 (Claude Code)' upgraded");
                assert_ne!(binary_of(&command, None), before);
            }

            #[test]
            fn a_file_swapped_in_with_the_same_size_and_modification_time_changes_what_is_found() {
                let dir = tempfile::tempdir().unwrap();
                let path = script(dir.path(), "echo '2.1.322 (Claude Code)'");
                let first = std::fs::metadata(&path).unwrap();
                let modified = first.modified().unwrap();
                let command = [path.display().to_string()];
                let before = binary_of(&command, None);
                let staged = dir.path().join("staged");
                executable(&staged, "echo '2.1.399 (Claude Code)'");
                std::fs::File::options()
                    .write(true)
                    .open(&staged)
                    .unwrap()
                    .set_modified(modified)
                    .unwrap();
                std::fs::rename(&staged, &path).unwrap();
                let after = std::fs::metadata(&path).unwrap();
                assert_eq!(after.modified().unwrap(), modified);
                assert_eq!(after.len(), first.len());
                assert_ne!(binary_of(&command, None), before);
            }

            #[test]
            fn a_link_pointed_at_another_version_changes_what_is_found() {
                let dir = tempfile::tempdir().unwrap();
                let (old, new) = (dir.path().join("2.1.322"), dir.path().join("2.2.000"));
                executable(&old, "echo same");
                executable(&new, "echo same");
                let link = dir.path().join("claude");
                std::os::unix::fs::symlink(&old, &link).unwrap();
                let command = [link.display().to_string()];
                let before = binary_of(&command, None);
                std::fs::remove_file(&link).unwrap();
                std::os::unix::fs::symlink(&new, &link).unwrap();
                assert_ne!(binary_of(&command, None), before);
            }

            #[test]
            fn a_missing_program_and_an_empty_command_find_nothing() {
                let dir = tempfile::tempdir().unwrap();
                assert_eq!(binary_of(&[], None), None);
                assert_eq!(
                    binary_of(
                        &["no-such-claude".into()],
                        Some(OsStr::new(dir.path().as_os_str()))
                    ),
                    None
                );
                assert_eq!(
                    binary_of(&[dir.path().join("gone").display().to_string()], None),
                    None
                );
            }
        }

        mod known {
            use super::*;

            const SECOND: Duration = Duration::from_secs(1);

            fn version_of(read: &ClaudeRead) -> Option<String> {
                read.held().version
            }

            #[test]
            fn nothing_read_yet_is_unknown() {
                assert_eq!(version_of(&ClaudeRead::default()), None);
            }

            #[test]
            fn a_failure_with_no_version_read_before_is_unknown_at_once() {
                let mut read = ClaudeRead::default();
                read.read(Err("claude --version did not start".into()), Duration::ZERO);
                assert_eq!(version_of(&read), None);
            }

            #[test]
            fn failures_keep_the_last_version_until_they_have_lasted_a_minute() {
                let mut read = ClaudeRead::default();
                read.read(Ok(ClaudeVersion(2, 1, 322)), Duration::ZERO);
                assert_eq!(version_of(&read).as_deref(), Some("2.1.322"));
                read.read(Err("failed".into()), 5 * SECOND);
                assert_eq!(version_of(&read).as_deref(), Some("2.1.322"));
                read.read(Err("failed".into()), 64 * SECOND);
                assert_eq!(
                    version_of(&read).as_deref(),
                    Some("2.1.322"),
                    "59 s of failures"
                );
                read.read(Err("failed".into()), 65 * SECOND);
                assert_eq!(version_of(&read), None, "a minute of failures");
                read.read(Ok(ClaudeVersion(2, 1, 330)), 70 * SECOND);
                assert_eq!(version_of(&read).as_deref(), Some("2.1.330"));
            }

            #[test]
            fn a_good_read_starts_the_minute_again() {
                let mut read = ClaudeRead::default();
                read.read(Ok(ClaudeVersion(2, 1, 322)), Duration::ZERO);
                read.read(Err("failed".into()), 5 * SECOND);
                read.read(Ok(ClaudeVersion(2, 1, 322)), 30 * SECOND);
                read.read(Err("failed".into()), 40 * SECOND);
                read.read(Err("failed".into()), 90 * SECOND);
                assert_eq!(
                    version_of(&read).as_deref(),
                    Some("2.1.322"),
                    "50 s since 40 s"
                );
                read.read(Err("failed".into()), 100 * SECOND);
                assert_eq!(version_of(&read), None);
            }

            #[test]
            fn a_new_version_replaces_the_old_at_once() {
                let mut read = ClaudeRead::default();
                read.read(Ok(ClaudeVersion(2, 1, 322)), Duration::ZERO);
                read.read(Ok(ClaudeVersion(2, 2, 0)), 5 * SECOND);
                assert_eq!(version_of(&read).as_deref(), Some("2.2.0"));
            }

            #[test]
            fn a_read_is_due_when_none_has_finished() {
                assert!(ClaudeRead::default().due(Duration::ZERO, &None));
            }

            #[test]
            fn after_a_good_read_the_next_is_due_five_minutes_later() {
                let mut read = ClaudeRead::default();
                read.read(Ok(ClaudeVersion(2, 1, 322)), 10 * SECOND);
                assert!(!read.due(10 * SECOND + CLAUDE_READ_EVERY - SECOND, &None));
                assert!(read.due(10 * SECOND + CLAUDE_READ_EVERY, &None));
            }

            #[test]
            fn after_a_failed_read_the_next_is_due_a_minute_later() {
                let mut read = ClaudeRead::default();
                read.read(Ok(ClaudeVersion(2, 1, 322)), Duration::ZERO);
                read.read(Err("failed".into()), 10 * SECOND);
                assert!(!read.due(69 * SECOND, &None));
                assert!(read.due(70 * SECOND, &None));
            }

            #[test]
            fn a_changed_binary_is_due_at_once() {
                let dir = tempfile::tempdir().unwrap();
                let found = |name: &str| {
                    let file = dir.path().join(name);
                    std::fs::write(&file, "claude").unwrap();
                    Some(Binary {
                        path: PathBuf::from("/usr/local/bin/claude"),
                        stamp: FileStamp::of(&std::fs::metadata(&file).unwrap()),
                    })
                };
                let (first, second) = (found("first"), found("second"));
                let mut read = ClaudeRead::default();
                read.begun(first.clone());
                read.read(Ok(ClaudeVersion(2, 1, 322)), Duration::ZERO);
                assert!(!read.due(5 * SECOND, &first));
                assert!(read.due(5 * SECOND, &second));
                assert!(read.due(5 * SECOND, &None));
            }

            #[test]
            fn each_new_reason_is_warned_once_and_a_return_is_noted_once() {
                let logged = crate::test_log::Logged::default();
                let _capture = logged.capture();
                let mut read = ClaudeRead::default();
                read.read(Err("first reason".into()), Duration::ZERO);
                read.read(Err("first reason".into()), 5 * SECOND);
                read.read(Err("second reason".into()), 10 * SECOND);
                read.read(Ok(ClaudeVersion(2, 1, 322)), 15 * SECOND);
                read.read(Ok(ClaudeVersion(2, 1, 322)), 20 * SECOND);
                let warnings = logged.warnings();
                assert_eq!(warnings.len(), 2, "{warnings:?}");
                assert!(warnings[0].contains("first reason"), "{warnings:?}");
                assert!(warnings[1].contains("second reason"), "{warnings:?}");
                let text = logged.text();
                assert_eq!(text.matches("can be read again").count(), 1, "{text}");
            }
        }
    }

    pub(crate) mod antigravity_agent {
        use super::*;
        use crate::accounts::antigravity_sign_in::{EMAIL, StandIn, until};
        use crate::test_log::Logged;

        pub(crate) struct Machine {
            store: Arc<Mutex<Store>>,
            me: MachineId,
            clock: Arc<FakeClock>,
            task: tokio::task::JoinHandle<()>,
        }

        impl Drop for Machine {
            fn drop(&mut self) {
                self.task.abort();
            }
        }

        impl Machine {
            pub(crate) fn new(
                store: Arc<Mutex<Store>>,
                me: MachineId,
                agy: Vec<String>,
                changed: Arc<AtomicBool>,
            ) -> Self {
                let clock = Arc::new(FakeClock::new());
                let task = tokio::spawn(run(HeldConfig {
                    agy: AntigravityWatch::new(agy, changed),
                    clock: clock.clone(),
                    ..bare_config(store.clone(), me)
                }));
                Self {
                    store,
                    me,
                    clock,
                    task,
                }
            }

            fn agents(&self) -> Option<Vec<AgentHeld>> {
                let held = lock(&self.store).held(self.me).unwrap();
                held.map(|held| held.agents)
            }

            fn unread(&self) -> Option<Vec<Provider>> {
                let held = lock(&self.store).held(self.me).unwrap();
                held.map(|held| held.unread_agents)
            }

            pub(crate) fn record(&self) -> String {
                serde_json::to_string(&lock(&self.store).held(self.me).unwrap()).unwrap()
            }

            pub(crate) async fn holds(&self, wanted: &[AgentHeld]) {
                until(&format!("{wanted:?}"), || {
                    self.agents().as_deref() == Some(wanted)
                })
                .await;
            }

            async fn still_holds(&self, wanted: &[AgentHeld]) {
                tokio::time::sleep(POLL * 5).await;
                assert_eq!(self.agents().as_deref(), Some(wanted));
            }
        }

        struct Rig {
            _dir: tempfile::TempDir,
            agy: StandIn,
            changed: Arc<AtomicBool>,
            machine: Machine,
        }

        fn rig(prepare: impl FnOnce(&StandIn)) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path().join("foundry.db")).unwrap();
            let agy = StandIn::new(dir.path());
            prepare(&agy);
            let changed = Arc::<AtomicBool>::default();
            let machine = Machine::new(
                Arc::new(Mutex::new(store)),
                MachineId::random(),
                agy.command(),
                changed.clone(),
            );
            Rig {
                _dir: dir,
                agy,
                changed,
                machine,
            }
        }

        pub(crate) fn entry(
            version: Option<&str>,
            models: &[&str],
            signed_in: Option<bool>,
        ) -> AgentHeld {
            let why = match version {
                Some(version) => format!(
                    "Antigravity CLI is {version}. A council seat needs 1.6.4 or later. Run `agy update`."
                ),
                None => "Antigravity's version could not be read.".to_owned(),
            };
            AgentHeld {
                provider: Provider::Antigravity,
                version: version.map(str::to_owned),
                models: models
                    .iter()
                    .map(|model| AgentHeldModel {
                        model: (*model).to_owned(),
                        efforts: Vec::new(),
                    })
                    .collect(),
                seat: AgentCan {
                    can: false,
                    why: Some(why),
                    account_only: false,
                },
                build: AgentCan::default(),
                signed_in,
                accounts: false,
            }
        }

        pub(crate) fn signed_in() -> AgentHeld {
            entry(Some("1.4.2"), &["gemini-a", "gemini-b"], Some(true))
        }

        pub(crate) fn signed_out() -> AgentHeld {
            entry(Some("1.4.2"), &[], Some(false))
        }

        mod antigravity_seat {
            use super::*;

            fn with_seat(version: &str, signed_in: Option<bool>, seat: AgentCan) -> AgentHeld {
                let models: &[&str] = match signed_in {
                    Some(true) => &["gemini-a", "gemini-b"],
                    _ => &[],
                };
                AgentHeld {
                    seat,
                    ..entry(Some(version), models, signed_in)
                }
            }

            fn cannot(why: &str) -> AgentCan {
                AgentCan {
                    can: false,
                    why: Some(why.to_owned()),
                    account_only: false,
                }
            }

            #[tokio::test]
            async fn a_signed_in_agy_at_its_oldest_version_can_hold_a_seat() {
                let rig = rig(|agy| {
                    agy.signs_in();
                    agy.prints_version("agy 1.6.4");
                });
                let able = AgentCan {
                    can: true,
                    why: None,
                    account_only: false,
                };

                rig.machine
                    .holds(&[with_seat("1.6.4", Some(true), able)])
                    .await;
            }

            #[tokio::test]
            async fn an_agy_below_its_oldest_version_cannot_and_says_which_it_needs() {
                let rig = rig(|agy| {
                    agy.signs_in();
                    agy.prints_version("agy 1.6.3");
                });
                let old = cannot(
                    "Antigravity CLI is 1.6.3. A council seat needs 1.6.4 or later. Run `agy update`.",
                );

                rig.machine
                    .holds(&[with_seat("1.6.3", Some(true), old)])
                    .await;
            }

            #[tokio::test]
            async fn a_signed_out_agy_cannot_until_it_signs_in() {
                let rig = rig(|agy| agy.prints_version("agy 1.7.0"));
                let out = cannot("Antigravity is not signed in.");

                rig.machine
                    .holds(&[with_seat("1.7.0", Some(false), out)])
                    .await;
            }

            #[tokio::test]
            async fn a_sign_in_that_could_not_be_checked_is_not_taken_for_one() {
                let rig = rig(|agy| {
                    agy.status_exits(7);
                    agy.prints_version("agy 1.7.0");
                });
                let unknown = cannot("Antigravity's sign-in could not be checked.");

                rig.machine
                    .holds(&[with_seat("1.7.0", None, unknown)])
                    .await;
            }
        }

        mod added_accounts {
            use foundry_proto::factory::{
                AccountKind, AccountRecord, AccountStatus, IdentityKey, Plan,
            };
            use foundry_proto::ids::AccountId;

            use super::*;

            #[tokio::test]
            async fn a_ready_account_does_not_sign_the_machine_in_or_give_it_a_seat() {
                let rig = rig(|agy| agy.prints_version("agy 1.7.0"));
                let id = AccountId::random();
                let account = AccountRecord {
                    kind: AccountKind::Subscription,
                    id,
                    owner: rig.machine.me,
                    provider: Provider::Antigravity,
                    identity: IdentityKey::new("antigravity", &id.to_string()),
                    email: "Work".into(),
                    plan: Plan::default(),
                    directory: "/accounts/work".into(),
                    default_login: false,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed: false,
                };
                lock(&rig.machine.store)
                    .write_own_factory(rig.machine.me, FactoryBody::Account(account))
                    .unwrap();
                rig.changed.store(true, Ordering::SeqCst);
                let signed_out = AgentHeld {
                    seat: AgentCan {
                        can: false,
                        why: Some("Antigravity is not signed in.".to_owned()),
                        account_only: false,
                    },
                    ..entry(Some("1.7.0"), &[], Some(false))
                };

                rig.machine.holds(std::slice::from_ref(&signed_out)).await;
                rig.machine.still_holds(&[signed_out]).await;
            }
        }

        #[tokio::test]
        async fn agy_is_one_entry_with_its_version_models_and_sign_in() {
            let logged = Logged::everywhere();
            let rig = rig(StandIn::signs_in);

            rig.machine.holds(&[signed_in()]).await;

            assert!(!rig.machine.record().contains(EMAIL));
            assert!(!logged.text().contains(EMAIL));
        }

        #[tokio::test]
        async fn a_machine_without_agy_has_no_entry() {
            let rig = rig(StandIn::is_removed);

            rig.machine.holds(&[]).await;
            rig.changed.store(true, Ordering::SeqCst);

            rig.machine.still_holds(&[]).await;
            assert_eq!(rig.agy.asked(), 0);
        }

        #[tokio::test]
        async fn a_sign_in_that_is_not_known_is_absent() {
            let rig = rig(|agy| agy.status_exits(7));

            rig.machine.holds(&[entry(Some("1.4.2"), &[], None)]).await;

            assert!(!rig.machine.record().contains("signed_in"));
        }

        #[tokio::test]
        async fn a_sign_in_made_elsewhere_is_seen_in_the_five_minute_round_with_its_models() {
            let rig = rig(|_| ());
            rig.machine.holds(&[signed_out()]).await;
            rig.agy.signs_in();

            rig.machine
                .clock
                .advance(CLAUDE_READ_EVERY - Duration::from_secs(1));
            rig.machine.still_holds(&[signed_out()]).await;
            rig.machine.clock.advance(CHECK_EVERY);

            rig.machine.holds(&[signed_in()]).await;
        }

        #[tokio::test]
        async fn a_change_that_is_said_is_read_with_the_models_at_once() {
            let rig = rig(|_| ());
            rig.machine.holds(&[signed_out()]).await;
            rig.agy.signs_in();
            rig.machine.still_holds(&[signed_out()]).await;

            rig.changed.store(true, Ordering::SeqCst);

            rig.machine.holds(&[signed_in()]).await;
            let asked = rig.agy.asked();
            rig.machine.still_holds(&[signed_in()]).await;
            assert_eq!(rig.agy.asked(), asked, "it is read once");
        }

        #[tokio::test]
        async fn a_change_said_during_a_read_is_read_after_it() {
            let rig = rig(|agy| {
                agy.signs_in();
                agy.holds_its_answer();
            });
            until("the status is asked", || rig.agy.asked() == 1).await;
            rig.agy.signs_out();
            rig.changed.store(true, Ordering::SeqCst);
            tokio::time::sleep(POLL * 3).await;

            rig.agy.answers();

            rig.machine.holds(&[signed_out()]).await;
        }

        #[tokio::test]
        async fn a_failed_read_of_the_models_while_signed_in_is_tried_after_a_minute() {
            let rig = rig(|agy| {
                agy.signs_in();
                agy.loses_its_models();
            });
            let without = entry(Some("1.4.2"), &[], Some(true));
            rig.machine.holds(std::slice::from_ref(&without)).await;
            rig.agy.finds_its_models();

            rig.machine
                .clock
                .advance(UNKNOWN_AFTER - Duration::from_secs(1));
            rig.machine.still_holds(&[without]).await;
            rig.machine.clock.advance(CHECK_EVERY);

            rig.machine.holds(&[signed_in()]).await;
        }

        #[tokio::test]
        async fn a_status_that_cannot_be_read_keeps_the_last_known() {
            let rig = rig(StandIn::signs_in);
            rig.machine.holds(&[signed_in()]).await;
            rig.agy.status_exits(7);
            rig.agy.prints_version("agy 1.5.0");

            rig.machine.clock.advance(CLAUDE_READ_EVERY);

            let kept = entry(Some("1.5.0"), &["gemini-a", "gemini-b"], Some(true));
            rig.machine.holds(&[kept]).await;
        }

        #[tokio::test]
        async fn a_version_that_cannot_be_read_keeps_the_last_known_sign_in() {
            let rig = rig(StandIn::signs_in);
            rig.machine.holds(&[signed_in()]).await;
            rig.agy.status_exits(7);
            rig.agy.prints_version("no version here");
            let asked = rig.agy.asked();
            rig.machine.clock.advance(CLAUDE_READ_EVERY);
            until("the status is asked", || rig.agy.asked() > asked).await;
            rig.machine.still_holds(&[signed_in()]).await;

            rig.machine.clock.advance(UNKNOWN_AFTER);

            rig.machine.holds(&[entry(None, &[], Some(true))]).await;
        }

        #[tokio::test]
        async fn an_agy_that_is_removed_takes_its_entry_with_it() {
            let rig = rig(StandIn::signs_in);
            rig.machine.holds(&[signed_in()]).await;
            rig.agy.is_removed();

            until("its entry is gone", || {
                rig.machine.clock.advance(CHECK_EVERY);
                rig.machine.agents().as_deref() == Some(&[])
            })
            .await;
        }

        mod unread {
            use super::*;

            #[tokio::test]
            async fn an_agy_not_yet_read_is_said_in_the_record_and_no_more_once_read() {
                let rig = rig(|agy| {
                    agy.signs_in();
                    agy.holds_its_answer();
                });
                until("the status is asked", || rig.agy.asked() == 1).await;
                rig.machine.still_holds(&[]).await;
                assert_eq!(rig.machine.unread(), Some(vec![Provider::Antigravity]));

                rig.agy.answers();

                rig.machine.holds(&[signed_in()]).await;
                assert_eq!(rig.machine.unread(), Some(Vec::new()));
            }

            #[tokio::test]
            async fn an_agy_that_tells_nothing_stays_unread_until_it_is_removed() {
                let rig = rig(|agy| {
                    agy.status_exits(7);
                    agy.prints_version("no version here");
                });
                until("the status is asked", || rig.agy.asked() >= 1).await;
                rig.machine.still_holds(&[]).await;
                rig.machine.clock.advance(CHECK_EVERY);
                rig.machine.still_holds(&[]).await;
                assert_eq!(rig.machine.unread(), Some(vec![Provider::Antigravity]));

                rig.agy.is_removed();

                until("it is not said to be there", || {
                    rig.machine.clock.advance(CHECK_EVERY);
                    rig.machine.unread() == Some(Vec::new())
                })
                .await;
            }

            #[tokio::test]
            async fn a_machine_without_agy_says_nothing_is_unread() {
                let rig = rig(StandIn::is_removed);
                rig.machine.holds(&[]).await;
                rig.machine.clock.advance(CHECK_EVERY);
                rig.machine.still_holds(&[]).await;
                assert_eq!(rig.machine.unread(), Some(Vec::new()));
            }
        }
    }

    mod grok_agent {
        use std::os::unix::fs::PermissionsExt as _;

        use super::*;
        use crate::accounts::antigravity_sign_in::until;

        const PRINTED: &str = "grok 1.0.116 (d45bc0d81417)";

        struct Machine {
            dir: tempfile::TempDir,
            store: Arc<Mutex<Store>>,
            me: MachineId,
            clock: Arc<FakeClock>,
            task: tokio::task::JoinHandle<()>,
        }

        impl Drop for Machine {
            fn drop(&mut self) {
                self.task.abort();
            }
        }

        impl Machine {
            fn new(prepare: impl FnOnce(&Path)) -> Self {
                let dir = tempfile::tempdir().unwrap();
                prepare(dir.path());
                let store = Store::open(dir.path().join("foundry.db")).unwrap();
                let store = Arc::new(Mutex::new(store));
                let (me, clock) = (MachineId::random(), Arc::new(FakeClock::new()));
                let task = tokio::spawn(run(HeldConfig {
                    grok: vec![dir.path().join("grok").display().to_string()],
                    data: Some(dir.path().join("data")),
                    clock: clock.clone(),
                    ..bare_config(store.clone(), me)
                }));
                Self {
                    dir,
                    store,
                    me,
                    clock,
                    task,
                }
            }

            fn agents(&self) -> Option<Vec<AgentHeld>> {
                let held = lock(&self.store).held(self.me).unwrap();
                held.map(|held| held.agents)
            }

            async fn holds(&self, wanted: &[AgentHeld]) {
                until(&format!("{wanted:?}"), || {
                    self.agents().as_deref() == Some(wanted)
                })
                .await;
            }

            fn unread(&self) -> Option<Vec<Provider>> {
                let held = lock(&self.store).held(self.me).unwrap();
                held.map(|held| held.unread_agents)
            }

            fn home(&self) -> PathBuf {
                self.dir.path().join("data").join(GROK_READ_HOME)
            }

            fn asked(&self) -> Vec<String> {
                std::fs::read_to_string(self.dir.path().join("asked"))
                    .map(|text| text.lines().map(str::to_owned).collect())
                    .unwrap_or_default()
            }
        }

        fn stand_in(dir: &Path, prints: &str) {
            let at = dir.join("grok");
            let script = format!(
                "#!/bin/sh\n\
                 here=$(dirname \"$0\")\n\
                 echo \"$*|$GROK_HOME|$GROK_DISABLE_AUTOUPDATER|$(ls -A \"$GROK_HOME\" | wc -l | tr -d ' ')\" >> \"$here/asked\"\n\
                 : > \"$GROK_HOME/left-by-grok\"\n\
                 echo '{prints}'\n"
            );
            std::fs::write(&at, script).unwrap();
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn entry(version: &str) -> AgentHeld {
            AgentHeld {
                provider: Provider::Grok,
                version: Some(version.to_owned()),
                models: Vec::new(),
                seat: AgentCan {
                    can: false,
                    why: Some("No Grok account on this machine.".into()),
                    account_only: has_bwrap(None),
                },
                build: AgentCan::default(),
                signed_in: None,
                accounts: false,
            }
        }

        mod grok_seat {
            use foundry_proto::factory::{AccountKind, AccountStatus, IdentityKey, Plan};
            use foundry_proto::ids::AccountId;
            use foundry_proto::settings::Machine as Listed;

            use super::*;

            fn account(owner: MachineId, status: AccountStatus) -> AccountRecord {
                AccountRecord {
                    id: AccountId::random(),
                    owner,
                    provider: Provider::Grok,
                    kind: AccountKind::Subscription,
                    identity: IdentityKey::new("grok", "ada@example.com"),
                    email: "ada@example.com".into(),
                    plan: Plan::default(),
                    directory: "/accounts/ada".into(),
                    default_login: false,
                    status,
                    at_limit: None,
                    removed: false,
                }
            }

            fn on_w1(me: MachineId) -> SharedSettings {
                SharedSettings {
                    machines: vec![Listed {
                        id: me,
                        name: "w1".into(),
                        address: "w1".into(),
                        key: Default::default(),
                    }],
                    ..SharedSettings::default()
                }
            }

            #[test]
            fn a_seat_needs_the_version_a_ready_account_of_this_machine_and_bwrap() {
                let me = MachineId::random();
                let settings = on_w1(me);
                let ready = [account(me, AccountStatus::Ready)];
                let seat = |accounts: &[AccountRecord], version, bwrap| {
                    grok_seat(accounts, &settings, me, version, bwrap)
                };

                assert_eq!(seat(&ready, "1.0.116", true).why, None);
                assert_eq!(seat(&ready, "1.0.121", true).why, None);
                assert_eq!(
                    seat(&ready, "1.0.115", true).why.as_deref(),
                    Some(
                        "Grok on w1 is 1.0.115. Foundry needs 1.0.116 or later. Run `grok update` there."
                    )
                );
                for none in [
                    Vec::new(),
                    vec![account(MachineId::random(), AccountStatus::Ready)],
                ] {
                    assert_eq!(
                        seat(&none, "1.0.116", true).why.as_deref(),
                        Some("No Grok account on w1.")
                    );
                }
                assert_eq!(
                    seat(&[account(me, AccountStatus::SignedOut)], "1.0.116", true)
                        .why
                        .as_deref(),
                    Some("ada@example.com is signed out on w1.")
                );
                assert_eq!(
                    seat(&ready, "1.0.116", false).why.as_deref(),
                    Some("A Grok seat needs `bwrap` on w1, and it is not installed.")
                );
            }

            #[test]
            fn a_seat_waits_on_its_account_alone_when_nothing_else_is_missing() {
                let me = MachineId::random();
                let settings = on_w1(me);
                let limited = [account(me, AccountStatus::AtLimit)];
                let ready = [account(me, AccountStatus::Ready)];
                for (accounts, version, bwrap, account_only) in [
                    (&limited, "1.0.116", true, true),
                    (&limited, "1.0.116", false, false),
                    (&limited, "1.0.115", true, false),
                    (&ready, "1.0.116", true, false),
                    (&ready, "1.0.116", false, false),
                ] {
                    let seat = grok_seat(accounts, &settings, me, version, bwrap);
                    assert_eq!(seat.account_only, account_only, "{seat:?}");
                }
            }

            fn grok_of(agents: &[AgentHeld]) -> AgentCan {
                agents
                    .iter()
                    .find(|agent| agent.provider == Provider::Grok)
                    .unwrap()
                    .seat
                    .clone()
            }

            #[test]
            fn bwrap_is_looked_for_on_path_on_linux_and_not_asked_for_elsewhere() {
                let dir = tempfile::tempdir().unwrap();
                let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
                let me = MachineId::random();
                let body = FactoryBody::Account(account(me, AccountStatus::Ready));
                store.write_own_factory(me, body).unwrap();
                let store = Mutex::new(store);
                let read = || {
                    let agents = vec![entry("1.0.116")];
                    let path = dir.path().as_os_str();
                    grok_of(
                        &with_grok_accounts(&store, me, agents, Some(path), &BTreeMap::new())
                            .unwrap()
                            .0,
                    )
                };

                let without = read();
                std::fs::write(dir.path().join("bwrap"), "").unwrap();
                let with = read();

                assert_eq!(without.can, !cfg!(target_os = "linux"), "{without:?}");
                let able = AgentCan {
                    can: true,
                    why: None,
                    account_only: false,
                };
                assert_eq!(with, able);
            }

            #[tokio::test]
            async fn the_record_follows_the_account_as_it_signs_in_and_out() {
                let machine = Machine::new(|dir| stand_in(dir, "grok 1.0.115 (d45bc0d81417)"));
                let old = AgentHeld {
                    seat: AgentCan {
                        can: false,
                        why: Some(
                            "Grok on this machine is 1.0.115. Foundry needs 1.0.116 or later. Run `grok update` there."
                                .into(),
                        ),
                        account_only: false,
                    },
                    ..entry("1.0.115")
                };
                machine.holds(&[old]).await;
                stand_in(machine.dir.path(), PRINTED);
                until("the update is read", || {
                    machine.clock.advance(CHECK_EVERY);
                    machine.agents().as_deref() == Some(&[entry("1.0.116")])
                })
                .await;
                let signed_out = account(machine.me, AccountStatus::SignedOut);
                lock(&machine.store)
                    .write_own_factory(machine.me, FactoryBody::Account(signed_out))
                    .unwrap();

                until("the account is read", || {
                    machine.clock.advance(CHECK_EVERY);
                    let said = machine.agents().map(|agents| grok_of(&agents));
                    said.and_then(|seat| seat.why).as_deref()
                        == Some("ada@example.com is signed out on this machine.")
                })
                .await;
            }
        }

        mod grok_models {
            use foundry_proto::factory::{AccountKind, AccountStatus, IdentityKey, Plan};
            use foundry_proto::ids::AccountId;

            use super::*;
            use crate::test_log::Logged;

            const FOUR: [&str; 4] = ["grok-4.7", "grok-4.7-build-fast", "grok-4.6", "grok-4.5"];

            fn signed_in(models: &[&str]) -> String {
                let listed: String = models.iter().map(|m| format!("  - {m}\n")).collect();
                format!("You are logged in with grok.com.\n\nAvailable models:\n{listed}")
            }

            fn stands_in(dir: &Path) {
                let at = dir.join("grok");
                let script = format!(
                    "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     echo \"$*|$GROK_HOME|$GROK_SHARED_DAEMON|$GROK_DISABLE_AUTOUPDATER\" >> \"$here/asked\"\n\
                     [ \"$*\" = models ] || {{ echo '{PRINTED}'; exit 0; }}\n\
                     [ ! -e \"$GROK_HOME/hangs\" ] || exec sleep 61.476\n\
                     [ ! -e \"$GROK_HOME/fails\" ] || exit 7\n\
                     cat \"$GROK_HOME/prints\"\n"
                );
                std::fs::write(&at, script).unwrap();
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            fn machine() -> Machine {
                Machine::new(stands_in)
            }

            impl Machine {
                fn account(&self, name: &str, prints: &str) -> AccountRecord {
                    let folder = self.dir.path().join("data/accounts").join(name);
                    std::fs::create_dir_all(&folder).unwrap();
                    std::fs::write(folder.join("prints"), prints).unwrap();
                    std::fs::write(folder.join("auth.json"), "a credential").unwrap();
                    let record = AccountRecord {
                        id: AccountId::random(),
                        owner: self.me,
                        provider: Provider::Grok,
                        kind: AccountKind::Subscription,
                        identity: IdentityKey::new("grok", name),
                        email: format!("{name}@example.com"),
                        plan: Plan::default(),
                        directory: folder.display().to_string(),
                        default_login: false,
                        status: AccountStatus::Ready,
                        at_limit: None,
                        removed: false,
                    };
                    self.write(&record);
                    record
                }

                fn write(&self, record: &AccountRecord) {
                    lock(&self.store)
                        .write_own_factory(self.me, FactoryBody::Account(record.clone()))
                        .unwrap();
                }

                fn models(&self) -> Option<Vec<String>> {
                    let agents = self.agents()?;
                    let grok = agents.into_iter().find(|a| a.provider == Provider::Grok)?;
                    assert_eq!(grok.version.as_deref(), Some("1.0.116"));
                    assert!(grok.models.iter().all(|model| model.efforts.is_empty()));
                    Some(grok.models.into_iter().map(|model| model.model).collect())
                }

                async fn offers(&self, wanted: &[&str]) {
                    until(&format!("{wanted:?}"), || {
                        self.clock.advance(CHECK_EVERY);
                        self.models().is_some_and(|models| models == wanted)
                    })
                    .await;
                }

                async fn offers_at_the_next_check(&self, wanted: &[&str]) {
                    self.clock.advance(CHECK_EVERY);
                    until(&format!("{wanted:?} at the next check"), || {
                        self.models().is_some_and(|models| models == wanted)
                    })
                    .await;
                }

                async fn rests(&self) {
                    for _ in 0..4 {
                        self.clock.advance(CHECK_EVERY);
                        tokio::time::sleep(POLL * 3).await;
                    }
                }

                fn reads(&self, record: &AccountRecord) -> usize {
                    let line = format!("models|{}|0|1", record.directory);
                    self.asked().iter().filter(|asked| **asked == line).count()
                }

                fn model_reads(&self) -> usize {
                    let asked = self.asked();
                    asked.iter().filter(|a| a.starts_with("models|")).count()
                }
            }

            fn file(record: &AccountRecord, name: &str) -> PathBuf {
                Path::new(&record.directory).join(name)
            }

            #[tokio::test]
            async fn a_signed_in_accounts_models_are_read_as_the_account() {
                let machine = machine();
                machine.offers(&[]).await;
                let ada = machine.account("ada", &signed_in(&FOUR));

                machine.offers(&FOUR).await;
                machine.rests().await;

                assert_eq!(machine.reads(&ada), 1);
                assert_eq!(machine.model_reads(), 1);
                assert!(file(&ada, "prints").exists());
            }

            #[tokio::test]
            async fn each_model_of_two_accounts_is_reported_once() {
                let machine = machine();
                machine.account("ada", &signed_in(&["grok-4.7", "grok-4.6"]));
                machine.account("bob", &signed_in(&["grok-4.6", "grok-5"]));

                machine.offers(&["grok-4.7", "grok-4.6", "grok-5"]).await;
            }

            #[tokio::test]
            async fn no_model_is_read_for_an_account_that_is_not_signed_in_here() {
                let machine = machine();
                let elsewhere = MachineId::random();
                let ada = machine.account("ada", &signed_in(&FOUR));
                let listed = [
                    AccountRecord {
                        status: AccountStatus::SignedOut,
                        ..ada.clone()
                    },
                    AccountRecord {
                        removed: true,
                        ..ada.clone()
                    },
                    AccountRecord {
                        provider: Provider::Antigravity,
                        ..ada.clone()
                    },
                    AccountRecord {
                        owner: elsewhere,
                        ..ada.clone()
                    },
                ];
                for record in listed {
                    assert!(signed_in_grok(&[record], machine.me).is_empty());
                }
                assert_eq!(
                    signed_in_grok(std::slice::from_ref(&ada), machine.me).len(),
                    1
                );
                std::fs::write(file(&ada, "auth.json"), "{}").unwrap();
                assert!(signed_in_grok(std::slice::from_ref(&ada), machine.me).is_empty());
                std::fs::remove_file(file(&ada, "auth.json")).unwrap();
                assert!(signed_in_grok(std::slice::from_ref(&ada), machine.me).is_empty());
            }

            #[tokio::test]
            async fn an_account_that_is_signed_out_or_removed_takes_its_models_with_it() {
                let machine = machine();
                let ada = machine.account("ada", &signed_in(&["grok-4.7"]));
                let bob = machine.account("bob", &signed_in(&["grok-4.6"]));
                let cy = machine.account("cy", &signed_in(&["grok-4.5"]));
                machine.offers(&["grok-4.7", "grok-4.6", "grok-4.5"]).await;

                machine.write(&AccountRecord {
                    removed: true,
                    ..ada
                });
                machine.offers(&["grok-4.6", "grok-4.5"]).await;
                machine.write(&AccountRecord {
                    status: AccountStatus::SignedOut,
                    ..bob.clone()
                });
                machine.offers(&["grok-4.5"]).await;
                std::fs::remove_file(file(&cy, "auth.json")).unwrap();
                machine.offers(&[]).await;

                machine.write(&bob);
                machine.offers(&["grok-4.6"]).await;
                assert_eq!(machine.reads(&bob), 2);
            }

            #[tokio::test]
            async fn a_new_sign_in_a_new_grok_and_the_regular_round_each_read_again() {
                let machine = machine();
                let ada = machine.account("ada", &signed_in(&["grok-4.5"]));
                machine.offers(&["grok-4.5"]).await;

                std::fs::write(file(&ada, "prints"), signed_in(&["grok-4.6"])).unwrap();
                machine.rests().await;
                assert_eq!(machine.models().unwrap(), ["grok-4.5"]);
                std::fs::write(file(&ada, "auth.json"), "another credential").unwrap();
                machine.offers_at_the_next_check(&["grok-4.6"]).await;

                std::fs::write(file(&ada, "prints"), signed_in(&["grok-4.7"])).unwrap();
                let grok = machine.dir.path().join("grok");
                let script = std::fs::read_to_string(&grok).unwrap();
                std::fs::write(&grok, format!("{script}# newer\n")).unwrap();
                machine.offers_at_the_next_check(&["grok-4.7"]).await;
                machine.rests().await;
                assert_eq!(machine.reads(&ada), 3);

                std::fs::write(file(&ada, "prints"), signed_in(&["grok-5"])).unwrap();
                machine.clock.advance(CLAUDE_READ_EVERY);
                until("the regular round", || {
                    machine.models().is_some_and(|models| models == ["grok-5"])
                })
                .await;
            }

            #[tokio::test]
            async fn a_sign_in_that_lands_during_the_read_is_read_next() {
                for old in [
                    signed_in(&["grok-4.5"]),
                    "You are not authenticated.\n".to_owned(),
                ] {
                    let machine = Machine::new(|dir| {
                        stands_in(dir);
                        let at = dir.join("grok");
                        let script = std::fs::read_to_string(&at).unwrap();
                        let (asks, _) = script.rsplit_once("cat ").unwrap();
                        let waits = format!(
                            "{asks}printed=$(cat \"$GROK_HOME/prints\")\n\
                             : > \"$GROK_HOME/started\"\n\
                             while [ ! -e \"$GROK_HOME/goes-on\" ]; do sleep 0.05; done\n\
                             echo \"$printed\"\n"
                        );
                        std::fs::write(&at, waits).unwrap();
                    });
                    let ada = machine.account("ada", &old);
                    until("the read of the old sign-in", || {
                        machine.clock.advance(CHECK_EVERY);
                        file(&ada, "started").exists()
                    })
                    .await;

                    std::fs::write(file(&ada, "prints"), signed_in(&["grok-4.7"])).unwrap();
                    std::fs::write(file(&ada, "auth.json"), "another credential").unwrap();
                    std::fs::write(file(&ada, "goes-on"), "").unwrap();

                    machine.offers_at_the_next_check(&["grok-4.7"]).await;
                    machine.rests().await;
                    assert_eq!(machine.reads(&ada), 2, "{old}");
                }
            }

            #[tokio::test]
            async fn a_credential_that_grok_renews_during_every_read_starts_one_other_read_a_round()
            {
                let machine = Machine::new(|dir| {
                    stands_in(dir);
                    let at = dir.join("grok");
                    let script = std::fs::read_to_string(&at).unwrap();
                    let renews = format!("{script}echo renewed >> \"$GROK_HOME/auth.json\"\n");
                    std::fs::write(&at, renews).unwrap();
                });
                let ada = machine.account("ada", &signed_in(&FOUR));

                machine.offers(&FOUR).await;
                machine.rests().await;
                assert_eq!(machine.reads(&ada), 2);

                machine.clock.advance(CLAUDE_READ_EVERY);
                until("the regular round", || machine.reads(&ada) > 2).await;
                machine.rests().await;
                assert_eq!(machine.reads(&ada), 4);
            }

            #[tokio::test]
            async fn one_accounts_failure_hides_no_others_models_and_is_tried_again() {
                let logged = Logged::default();
                let _capture = logged.capture();
                let machine = machine();
                let ada = machine.account("ada", &signed_in(&["grok-4.7"]));
                let bob = machine.account("bob", &signed_in(&["grok-4.6"]));
                machine.offers(&["grok-4.7", "grok-4.6"]).await;
                std::fs::write(file(&ada, "fails"), "").unwrap();
                machine.clock.advance(CLAUDE_READ_EVERY);
                machine.offers(&["grok-4.6"]).await;
                let failed = machine.reads(&ada);
                until("the failure is tried again", || {
                    machine.clock.advance(CHECK_EVERY);
                    machine.reads(&ada) > failed + 1
                })
                .await;
                machine.rests().await;

                let warnings = logged.warnings();
                let told: Vec<&String> = warnings
                    .iter()
                    .filter(|line| line.contains("Grok offers"))
                    .collect();
                assert_eq!(told.len(), 1, "{warnings:?}");
                assert!(
                    told[0].contains("grok models exited with code 7"),
                    "{told:?}"
                );
                for private in ["ada", &ada.directory, "accounts"] {
                    assert!(!told[0].contains(private), "{told:?}");
                }

                std::fs::remove_file(file(&ada, "fails")).unwrap();
                machine.offers(&["grok-4.7", "grok-4.6"]).await;
                assert!(
                    logged
                        .text()
                        .contains("the models Grok offers can be read again")
                );
                let kept = lock(&machine.store).accounts().unwrap();
                assert!([&ada, &bob].iter().all(|record| kept.contains(record)));
            }

            #[tokio::test]
            async fn a_read_that_hangs_keeps_the_version_and_the_other_models() {
                let machine = machine();
                let ada = machine.account("ada", &signed_in(&["grok-4.7"]));
                std::fs::write(file(&ada, "hangs"), "").unwrap();
                machine.account("bob", &signed_in(&["grok-4.6"]));

                machine.offers(&["grok-4.6"]).await;

                assert_eq!(machine.reads(&ada), 1);
            }

            #[tokio::test]
            async fn output_that_is_not_signed_in_gives_no_models_and_changes_no_status() {
                let machine = machine();
                let printed = "You are not authenticated.\n\nAvailable models:\n  * grok-4.6 (default)\n  - grok-4.5\n";
                let ada = machine.account("ada", printed);

                until("the account is read", || {
                    machine.clock.advance(CHECK_EVERY);
                    machine.reads(&ada) > 0
                })
                .await;
                machine.rests().await;

                assert_eq!(machine.models().unwrap(), Vec::<String>::new());
                assert_eq!(lock(&machine.store).accounts().unwrap(), [ada]);
            }

            #[tokio::test]
            async fn the_sign_in_file_is_never_opened() {
                let machine = machine();
                let ada = machine.account("ada", &signed_in(&FOUR));
                let closed = std::fs::Permissions::from_mode(0o000);
                std::fs::set_permissions(file(&ada, "auth.json"), closed).unwrap();

                machine.offers(&FOUR).await;
            }
        }

        #[tokio::test]
        async fn grok_without_an_account_is_one_entry_with_its_version_and_no_models() {
            let machine = Machine::new(|dir| stand_in(dir, PRINTED));

            machine.holds(&[entry("1.0.116")]).await;
        }

        #[tokio::test]
        async fn a_machine_without_grok_has_no_entry() {
            let machine = Machine::new(|_| ());

            machine.holds(&[]).await;
            tokio::time::sleep(POLL * 5).await;

            assert_eq!(machine.agents().as_deref(), Some(&[][..]));
            assert!(!machine.home().exists());
        }

        #[tokio::test]
        async fn each_read_runs_with_a_private_folder_of_foundrys_own_that_is_empty() {
            let machine = Machine::new(|dir| stand_in(dir, PRINTED));
            machine.holds(&[entry("1.0.116")]).await;
            let mode = std::fs::metadata(machine.home()).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o700);
            stand_in(machine.dir.path(), "grok 1.0.117 (0123456789ab)");

            machine.clock.advance(CLAUDE_READ_EVERY);
            machine.holds(&[entry("1.0.117")]).await;

            let once = format!("--version|{}|1|0", machine.home().display());
            assert_eq!(machine.asked(), [once.clone(), once]);
        }

        #[tokio::test]
        async fn a_version_that_is_not_printed_gives_no_entry() {
            let machine = Machine::new(|dir| stand_in(dir, "no version here"));

            until("grok is asked", || !machine.asked().is_empty()).await;
            tokio::time::sleep(POLL * 5).await;

            assert_eq!(machine.agents().as_deref(), Some(&[][..]));
        }

        #[tokio::test]
        async fn a_grok_that_is_removed_takes_its_entry_with_it() {
            let machine = Machine::new(|dir| stand_in(dir, PRINTED));
            machine.holds(&[entry("1.0.116")]).await;
            std::fs::remove_file(machine.dir.path().join("grok")).unwrap();

            until("its entry is gone", || {
                machine.clock.advance(CHECK_EVERY);
                machine.agents().as_deref() == Some(&[])
            })
            .await;
        }

        mod unread {
            use super::*;

            #[tokio::test]
            async fn a_grok_that_tells_no_version_is_said_in_the_record_and_no_more_once_read() {
                let machine = Machine::new(|dir| stand_in(dir, "no version here"));
                until("grok is asked", || !machine.asked().is_empty()).await;
                until("it is said to be there", || {
                    machine.unread() == Some(vec![Provider::Grok])
                })
                .await;
                assert_eq!(machine.agents().as_deref(), Some(&[][..]));
                stand_in(machine.dir.path(), PRINTED);

                until("it is read", || {
                    machine.clock.advance(CHECK_EVERY);
                    machine.agents().as_deref() == Some(&[entry("1.0.116")])
                })
                .await;

                assert_eq!(machine.unread(), Some(Vec::new()));
            }

            #[tokio::test]
            async fn a_grok_that_tells_no_version_is_unread_until_it_is_removed() {
                let machine = Machine::new(|dir| stand_in(dir, "no version here"));
                until("it is said to be there", || {
                    machine.unread() == Some(vec![Provider::Grok])
                })
                .await;

                std::fs::remove_file(machine.dir.path().join("grok")).unwrap();

                until("it is not said to be there", || {
                    machine.clock.advance(CHECK_EVERY);
                    machine.unread() == Some(Vec::new())
                })
                .await;
            }

            #[tokio::test]
            async fn a_machine_without_grok_says_nothing_is_unread() {
                let machine = Machine::new(|_| ());

                machine.holds(&[]).await;
                tokio::time::sleep(POLL * 5).await;

                assert_eq!(machine.unread(), Some(Vec::new()));
            }
        }
    }

    mod codex_agent {
        use foundry_proto::factory::{AgentCan, AgentHeld, AgentHeldModel, Provider};

        use super::*;
        use crate::codex_models::tests::{PRINTED, calls, listed, printing, stand_in, stood_in};

        const VERSION: &str = "echo 'codex-cli 0.179.0'";

        fn rig_running(dir: tempfile::TempDir) -> Rig {
            let claude = fake_claude(dir.path()).display().to_string();
            let codex = stood_in(dir.path()).display().to_string();
            rig_checking(dir, None, None, vec![claude], vec![codex]).0
        }

        fn rig_of(version: &str) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let models = printing(dir.path(), PRINTED);
            stand_in(dir.path(), version, &models);
            rig_running(dir)
        }

        fn agents(rig: &Rig) -> Vec<AgentHeld> {
            held(rig).map(|held| held.agents).unwrap_or_default()
        }

        const CAN: AgentCan = AgentCan {
            can: true,
            why: None,
            account_only: false,
        };

        fn codex(version: &str, models: Vec<AgentHeldModel>) -> AgentHeld {
            AgentHeld {
                provider: Provider::Codex,
                version: Some(version.to_owned()),
                models,
                seat: AgentCan {
                    can: true,
                    why: None,
                    account_only: false,
                },
                build: if cfg!(target_os = "linux") {
                    CAN
                } else {
                    AgentCan {
                        can: false,
                        why: Some(crate::codex_models::NO_BUILD_ON_A_MAC.to_owned()),
                        account_only: false,
                    }
                },
                signed_in: None,
                accounts: false,
            }
        }

        async fn polled(done: impl Fn() -> bool) {
            for _ in 0..1_000 {
                if done() {
                    return;
                }
                tokio::time::advance(POLL).await;
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        async fn agents_become(rig: &Rig, wanted: &[AgentHeld]) {
            polled(|| agents(rig) == wanted).await;
            assert_eq!(agents(rig), wanted);
        }

        async fn checks(rig: &Rig, count: usize) {
            for _ in 0..count {
                let_a_check_run();
                settle().await;
                pass(rig, CHECK_EVERY).await;
            }
            let_a_check_run();
        }

        #[tokio::test(start_paused = true)]
        async fn codex_is_one_entry_that_says_what_it_can_do_and_claude_keeps_its_field() {
            let rig = rig_of(VERSION);
            agents_become(&rig, &[codex("0.179.0", listed())]).await;
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.322")
            );
            let home = rig.dir.path().join("codex-models").display().to_string();
            assert_eq!(
                calls(rig.dir.path()),
                [format!("--version|{home}"), format!("debug models|{home}")]
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_sandbox_does_not_start_reports_no_seat_and_why() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("seat-check"),
                "echo 'no user namespace' >&2; exit 1",
            )
            .unwrap();
            let models = printing(dir.path(), PRINTED);
            stand_in(dir.path(), VERSION, &models);
            let rig = rig_running(dir);
            let wanted = AgentHeld {
                seat: AgentCan {
                    can: false,
                    why: Some("codex sandbox exited with code 1: no user namespace".into()),
                    account_only: false,
                },
                ..codex("0.179.0", listed())
            };

            agents_become(&rig, &[wanted]).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_failed_seat_check_is_warned_once_and_tried_again_after_a_minute() {
            let logged = crate::test_log::Logged::everywhere();
            let dir = tempfile::tempdir().unwrap();
            let check = dir.path().join("seat-check");
            std::fs::write(&check, "echo 'no namespace 2158' >&2; exit 1").unwrap();
            let models = printing(dir.path(), PRINTED);
            stand_in(dir.path(), VERSION, &models);
            let rig = rig_running(dir);
            polled(|| agents(&rig).len() == 1).await;
            assert!(!agents(&rig)[0].seat.can);
            checks(&rig, 1).await;
            assert_eq!(calls(rig.dir.path()).len(), 2, "not tried at each check");
            read_after(&rig, UNKNOWN_AFTER, 4).await;
            assert!(!agents(&rig)[0].seat.can);
            let warnings: Vec<String> = logged
                .warnings()
                .into_iter()
                .filter(|line| line.contains("no namespace 2158"))
                .collect();
            assert_eq!(warnings.len(), 1, "{warnings:?}");

            std::fs::remove_file(&check).unwrap();
            read_after(&rig, UNKNOWN_AFTER, 6).await;
            assert_eq!(agents(&rig), [codex("0.179.0", listed())]);
        }

        #[cfg(target_os = "linux")]
        #[tokio::test(start_paused = true)]
        async fn a_failed_build_check_is_warned_once_and_tried_again_after_a_minute() {
            let logged = crate::test_log::Logged::everywhere();
            let dir = tempfile::tempdir().unwrap();
            let check = dir.path().join("build-check");
            std::fs::write(&check, "echo 'no namespace 2160' >&2; exit 1").unwrap();
            let models = printing(dir.path(), PRINTED);
            stand_in(dir.path(), VERSION, &models);
            let rig = rig_running(dir);
            polled(|| agents(&rig).len() == 1).await;
            let wanted = AgentHeld {
                build: AgentCan {
                    can: false,
                    why: Some("codex sandbox exited with code 1: no namespace 2160".into()),
                    account_only: false,
                },
                ..codex("0.179.0", listed())
            };
            assert_eq!(agents(&rig), std::slice::from_ref(&wanted));
            checks(&rig, 1).await;
            assert_eq!(calls(rig.dir.path()).len(), 2, "not tried at each check");
            read_after(&rig, UNKNOWN_AFTER, 4).await;
            assert_eq!(agents(&rig), [wanted]);
            let warnings: Vec<String> = logged
                .warnings()
                .into_iter()
                .filter(|line| line.contains("no namespace 2160"))
                .collect();
            assert_eq!(warnings.len(), 1, "{warnings:?}");

            std::fs::remove_file(&check).unwrap();
            read_after(&rig, UNKNOWN_AFTER, 6).await;
            assert_eq!(agents(&rig), [codex("0.179.0", listed())]);
            checks(&rig, 12).await;
            assert_eq!(calls(rig.dir.path()).len(), 6, "a good read lasts");
        }

        #[cfg(target_os = "linux")]
        #[tokio::test(start_paused = true)]
        async fn a_build_whose_folders_and_names_are_unread_is_not_reported_until_they_are_read() {
            let dir = tempfile::tempdir().unwrap();
            let unread = dir.path().join("unread");
            std::fs::write(&unread, "the store is closed").unwrap();
            let models = printing(dir.path(), PRINTED);
            stand_in(dir.path(), VERSION, &models);
            let rig = rig_running(dir);
            let wanted = AgentHeld {
                build: AgentCan {
                    can: false,
                    why: Some("the store is closed".into()),
                    account_only: false,
                },
                ..codex("0.179.0", listed())
            };
            agents_become(&rig, &[wanted]).await;

            std::fs::remove_file(&unread).unwrap();
            read_after(&rig, UNKNOWN_AFTER, 4).await;
            assert_eq!(agents(&rig), [codex("0.179.0", listed())]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_with_no_codex_has_no_entry_and_no_folder_for_it() {
            let rig = rig_running(tempfile::tempdir().unwrap());
            version_after(&rig, None).await.expect("a record at once");
            checks(&rig, 2).await;
            assert_eq!(agents(&rig), []);
            assert!(!rig.dir.path().join("codex-models").exists());
        }

        #[tokio::test(start_paused = true)]
        async fn a_codex_that_names_no_version_has_no_entry() {
            let rig = rig_of("echo 'codex-cli'");
            polled(|| !calls(rig.dir.path()).is_empty()).await;
            checks(&rig, 2).await;
            assert_eq!(agents(&rig), []);
            assert_eq!(calls(rig.dir.path()).len(), 1);
        }

        #[tokio::test(start_paused = true)]
        async fn a_codex_whose_models_cannot_be_read_has_its_version_and_no_models() {
            let logged = crate::test_log::Logged::everywhere();
            let dir = tempfile::tempdir().unwrap();
            stand_in(dir.path(), VERSION, "exit 41");
            let rig = rig_running(dir);
            agents_become(&rig, &[codex("0.179.0", Vec::new())]).await;
            checks(&rig, 1).await;
            assert_eq!(calls(rig.dir.path()).len(), 2, "not tried at each check");
            pass(&rig, UNKNOWN_AFTER).await;
            polled(|| calls(rig.dir.path()).len() == 4).await;
            checks(&rig, 1).await;
            assert_eq!(calls(rig.dir.path()).len(), 4, "tried after a minute");
            assert_eq!(agents(&rig), [codex("0.179.0", Vec::new())]);
            let home = rig.dir.path().display().to_string();
            let warnings: Vec<String> = logged
                .warnings()
                .into_iter()
                .filter(|line| {
                    line.contains("codex debug models exited with code 41") && !line.contains(&home)
                })
                .collect();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
        }

        async fn read_after(rig: &Rig, by: Duration, wanted: usize) {
            pass(rig, by).await;
            polled(|| calls(rig.dir.path()).len() == wanted).await;
            checks(rig, 1).await;
            assert_eq!(calls(rig.dir.path()).len(), wanted);
        }

        #[tokio::test(start_paused = true)]
        async fn a_failed_read_of_known_models_empties_the_list_at_once_and_is_tried_after_a_minute()
         {
            let rig = rig_of(VERSION);
            agents_become(&rig, &[codex("0.179.0", listed())]).await;
            let printed = rig.dir.path().join("printed.json");
            let aside = rig.dir.path().join("aside.json");
            std::fs::rename(&printed, &aside).unwrap();
            read_after(&rig, CLAUDE_READ_EVERY, 4).await;
            assert_eq!(agents(&rig), [codex("0.179.0", Vec::new())]);
            std::fs::rename(&aside, &printed).unwrap();
            read_after(&rig, UNKNOWN_AFTER, 6).await;
            assert_eq!(agents(&rig), [codex("0.179.0", listed())]);
            checks(&rig, 12).await;
            assert_eq!(calls(rig.dir.path()).len(), 6, "a good read lasts");
        }

        #[tokio::test(start_paused = true)]
        async fn codex_is_read_again_only_after_five_minutes() {
            let rig = rig_of(VERSION);
            agents_become(&rig, &[codex("0.179.0", listed())]).await;
            checks(&rig, 12).await;
            assert_eq!(calls(rig.dir.path()).len(), 2, "one read in a minute");
            pass(&rig, Duration::from_secs(4 * 60)).await;
            polled(|| calls(rig.dir.path()).len() == 4).await;
            assert_eq!(calls(rig.dir.path()).len(), 4, "read after five minutes");
        }

        #[tokio::test(start_paused = true)]
        async fn a_new_codex_binary_is_read_at_the_next_check() {
            let rig = rig_of(VERSION);
            agents_become(&rig, &[codex("0.179.0", listed())]).await;
            stand_in(rig.dir.path(), "echo 'codex-cli 0.180.0'", "exit 2");
            checks(&rig, 1).await;
            agents_become(&rig, &[codex("0.180.0", Vec::new())]).await;
            assert_eq!(calls(rig.dir.path()).len(), 4);
        }

        #[tokio::test(start_paused = true)]
        async fn a_codex_that_is_removed_loses_its_entry_and_one_put_back_is_read_at_once() {
            let rig = rig_of(VERSION);
            agents_become(&rig, &[codex("0.179.0", listed())]).await;
            let path = stood_in(rig.dir.path());
            let aside = rig.dir.path().join("aside");
            std::fs::rename(&path, &aside).unwrap();
            checks(&rig, 2).await;
            assert_eq!(agents(&rig), []);
            assert_eq!(calls(rig.dir.path()).len(), 2);
            std::fs::rename(&aside, &path).unwrap();
            checks(&rig, 1).await;
            agents_become(&rig, &[codex("0.179.0", listed())]).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_codex_that_hangs_holds_up_no_login_no_skill_and_no_claude_version() {
            let rig = rig_of("exec sleep 47");
            let first = version_after(&rig, None).await;
            assert_eq!(
                held(&rig).unwrap().claude.unwrap().version.as_deref(),
                Some("2.1.322"),
                "the first record has Claude's version"
            );
            polled(|| !calls(rig.dir.path()).is_empty()).await;
            assert_eq!(calls(rig.dir.path()).len(), 1, "codex --version is running");

            set_from(
                &*rig.secrets,
                "github:octocat",
                "ghp_held_codex\n".as_bytes(),
            )
            .unwrap();
            let skill = rig.skill.join(crate::skills::hub::FACTORY_BUILD);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: factory-build\ndescription: Builds.\n---\n",
            )
            .unwrap();
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, first).await > first);
            let now = held(&rig).unwrap();
            assert_eq!(now.logins, ["octocat"]);
            assert!(now.skill);
            assert_eq!(now.agents, []);
        }

        mod unread {
            use std::os::unix::fs::PermissionsExt;

            use super::*;

            fn unread(rig: &Rig) -> Option<Vec<Provider>> {
                held(rig).map(|held| held.unread_agents)
            }

            #[tokio::test(start_paused = true)]
            async fn a_codex_not_yet_read_is_said_in_the_first_record_and_no_more_once_read() {
                let rig = rig_of(VERSION);
                version_after(&rig, None).await.expect("a record at once");
                assert_eq!(unread(&rig), Some(vec![Provider::Codex]));
                assert_eq!(agents(&rig), []);
                agents_become(&rig, &[codex("0.179.0", listed())]).await;
                assert_eq!(unread(&rig), Some(Vec::new()));
            }

            #[tokio::test(start_paused = true)]
            async fn a_codex_that_names_no_version_fails_or_hangs_is_said_to_be_unread() {
                for version in ["echo 'codex-cli'", "exit 3", "exec sleep 47"] {
                    let rig = rig_of(version);
                    polled(|| !calls(rig.dir.path()).is_empty()).await;
                    checks(&rig, 2).await;
                    assert_eq!(unread(&rig), Some(vec![Provider::Codex]), "{version}");
                    assert_eq!(agents(&rig), [], "{version}");
                }
            }

            #[tokio::test(start_paused = true)]
            async fn a_codex_that_may_not_be_run_is_there_and_unread() {
                let dir = tempfile::tempdir().unwrap();
                let path = stood_in(dir.path());
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, "").unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
                let rig = rig_running(dir);
                version_after(&rig, None).await.expect("a record at once");
                assert_eq!(unread(&rig), Some(vec![Provider::Codex]));
            }

            #[tokio::test(start_paused = true)]
            async fn a_machine_with_no_codex_or_whose_codex_is_removed_says_nothing_is_unread() {
                let none = rig_running(tempfile::tempdir().unwrap());
                version_after(&none, None).await.expect("a record at once");
                assert_eq!(unread(&none), Some(Vec::new()));

                let rig = rig_of("exit 3");
                version_after(&rig, None).await.expect("a record at once");
                assert_eq!(unread(&rig), Some(vec![Provider::Codex]));
                std::fs::remove_file(stood_in(rig.dir.path())).unwrap();
                checks(&rig, 2).await;
                assert_eq!(unread(&rig), Some(Vec::new()));
            }

            #[tokio::test(start_paused = true)]
            async fn a_bare_name_is_looked_up_on_the_daemons_path() {
                for (name, wanted) in [
                    ("a-codex-nobody-installed", Vec::new()),
                    ("false", vec![Provider::Codex]),
                ] {
                    let dir = tempfile::tempdir().unwrap();
                    let claude = fake_claude(dir.path()).display().to_string();
                    let (rig, _) =
                        rig_checking(dir, None, None, vec![claude], vec![name.to_owned()]);
                    version_after(&rig, None).await.expect("a record at once");
                    assert_eq!(unread(&rig), Some(wanted.clone()), "{name} at first");
                    checks(&rig, 2).await;
                    assert_eq!(unread(&rig), Some(wanted), "{name} once tried");
                }
            }
        }
    }

    mod pool_epoch {
        use axum::Router;
        use axum::routing::get;
        use foundry_proto::factory::{GatewayKeys, SessionKeys};
        use serde_json::json;

        use super::*;
        use crate::gateway::Reader;
        use crate::join::Keys;
        use crate::secrets::{GATEWAY, GATEWAY_MANAGEMENT, GATEWAY_URL, MemorySecrets};

        const URL: &str = "http://gateway.test";

        #[derive(Default)]
        struct Watched {
            inner: MemorySecrets,
            failing: Vec<&'static str>,
            read: Mutex<Vec<String>>,
        }

        impl Watched {
            fn failing(failing: &[&'static str]) -> Self {
                let watched = Self {
                    failing: failing.to_vec(),
                    ..Self::default()
                };
                watched.set(GATEWAY, "sk-1").unwrap();
                watched.set(GATEWAY_MANAGEMENT, "m-1").unwrap();
                watched
            }

            fn read(&self, name: &str) -> bool {
                self.read.lock().unwrap().iter().any(|read| read == name)
            }
        }

        impl Secrets for Watched {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                self.read.lock().unwrap().push(name.to_owned());
                if self.failing.contains(&name) {
                    return Err(SecretsError::Unreadable {
                        path: PathBuf::from("secrets.json"),
                    });
                }
                self.inner.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
                self.inner.set(name, value)
            }
            fn update(
                &self,
                name: &str,
                edit: crate::secrets::Edit<'_>,
            ) -> Result<(), SecretsError> {
                self.inner.update(name, edit)
            }
            fn names(&self) -> Result<Vec<String>, SecretsError> {
                self.inner.names()
            }
        }

        fn checked(
            secrets: &dyn Secrets,
            install: Option<&str>,
            mode: KeysMode,
            epoch: Option<u64>,
        ) -> MachineHeld {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            check(Check {
                install,
                keys: mode,
                epoch: epoch.map(|epoch| (URL.to_owned(), epoch)),
                ..bare_check(&store, MachineId::random(), secrets)
            })
            .unwrap()
        }

        fn keys(secrets: &dyn Secrets, mode: KeysMode) -> Option<(bool, bool)> {
            checked(secrets, Some(URL), mode, None).gateway.map(
                |GatewayKeys {
                     key, management, ..
                 }| (key, management),
            )
        }

        #[test]
        fn the_epoch_of_the_last_pool_reading_is_reported_only_with_a_gateway() {
            let secrets = MemorySecrets::default();
            for epoch in [None, Some(0), Some(7)] {
                let held = checked(&secrets, Some(URL), KeysMode::Issued, epoch);
                assert_eq!(
                    held.session_keys,
                    Some(SessionKeys {
                        mode: KeysMode::Issued,
                        epoch,
                        refused: None,
                    })
                );
            }
            let held = checked(&secrets, None, KeysMode::Issued, Some(7));
            assert_eq!(held.session_keys, None);
        }

        #[test]
        fn issued_mode_reports_both_keys_from_their_names_and_reads_neither() {
            let secrets = Watched::failing(&[GATEWAY, GATEWAY_MANAGEMENT]);
            assert_eq!(keys(&secrets, KeysMode::Issued), Some((true, true)));
            secrets.set(GATEWAY, "").unwrap();
            secrets.set(GATEWAY_MANAGEMENT, "").unwrap();
            assert_eq!(keys(&secrets, KeysMode::Issued), Some((true, true)));
            assert!(!secrets.read(GATEWAY));
            assert!(!secrets.read(GATEWAY_MANAGEMENT));
            assert_eq!(
                keys(&MemorySecrets::default(), KeysMode::Issued),
                Some((false, false))
            );
        }

        #[test]
        fn issued_or_static_mode_reads_the_gateway_key_and_never_the_management_key() {
            let secrets = Watched::failing(&[GATEWAY_MANAGEMENT]);
            assert_eq!(keys(&secrets, KeysMode::IssuedOrStatic), Some((true, true)));
            secrets.set(GATEWAY, "").unwrap();
            assert_eq!(
                keys(&secrets, KeysMode::IssuedOrStatic),
                Some((false, true))
            );
            assert!(secrets.read(GATEWAY));
            assert!(!secrets.read(GATEWAY_MANAGEMENT));

            let unreadable = Watched::failing(&[GATEWAY]);
            assert_eq!(keys(&unreadable, KeysMode::IssuedOrStatic), None);
        }

        #[test]
        fn a_cleared_key_keeps_its_name_so_only_a_mode_that_reads_its_value_reports_it_not_set() {
            for (mode, cleared) in [
                (KeysMode::Issued, (true, true)),
                (KeysMode::IssuedOrStatic, (false, true)),
                (KeysMode::Static, (false, false)),
            ] {
                let home = tempfile::tempdir().unwrap();
                let secrets = crate::secrets::for_this_machine(home.path()).unwrap();
                assert_eq!(keys(&*secrets, mode), Some((false, false)), "{mode:?}");
                secrets.set(GATEWAY, "sk-1").unwrap();
                secrets.set(GATEWAY_MANAGEMENT, "m-1").unwrap();
                assert_eq!(keys(&*secrets, mode), Some((true, true)), "{mode:?}");
                crate::secrets::clear_value(&*secrets, GATEWAY).unwrap();
                crate::secrets::clear_value(&*secrets, GATEWAY_MANAGEMENT).unwrap();
                assert_eq!(keys(&*secrets, mode), Some(cleared), "{mode:?}");
            }
        }

        async fn pool_at(epoch: Arc<AtomicUsize>) -> String {
            let app = Router::new().route(
                "/v0/foundry/pool",
                get(move || {
                    let epoch = epoch.load(Ordering::SeqCst);
                    async move {
                        axum::Json(json!({
                            "version": 1,
                            "keys_epoch": epoch,
                            "enrolled_machines": [],
                            "fleet": { "state": "free", "horizon": null },
                        }))
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            url
        }

        struct Watching {
            _dir: tempfile::TempDir,
            store: Arc<Mutex<Store>>,
            me: MachineId,
            reader: Arc<Reader>,
            clock: Arc<FakeClock>,
            task: Option<tokio::task::JoinHandle<()>>,
        }

        impl Watching {
            fn of(install: Option<String>, secrets: &Arc<MemorySecrets>) -> Self {
                let clock = Arc::new(FakeClock::new());
                let keys = Keys::open(secrets.clone()).unwrap();
                let session_keys = Arc::new(crate::session_keys::SessionKeys::new(
                    clock.clone(),
                    Arc::new(crate::session_keys::Http),
                    keys.clone(),
                ));
                let reader = Arc::new(Reader::new(install, secrets.clone()).with_keys(
                    KeysMode::Issued,
                    keys,
                    session_keys,
                ));
                let dir = tempfile::tempdir().unwrap();
                let store = Store::open(dir.path().join("foundry.db")).unwrap();
                Self {
                    _dir: dir,
                    store: Arc::new(Mutex::new(store)),
                    me: MachineId::random(),
                    reader,
                    clock,
                    task: None,
                }
            }

            async fn begin(&mut self, install: Option<String>, secrets: &Arc<MemorySecrets>) {
                tokio::time::pause();
                self.task = Some(tokio::spawn(run(HeldConfig {
                    secrets: secrets.clone(),
                    install,
                    keys: keys_in(KeysMode::Issued),
                    reader: self.reader.clone(),
                    clock: self.clock.clone(),
                    ..bare_config(self.store.clone(), self.me)
                })));
                wait_for(|| self.reported().is_some()).await;
            }

            fn reported(&self) -> Option<Option<u64>> {
                let store = lock(&self.store);
                let held = store.held(self.me).unwrap()?;
                Some(held.session_keys.unwrap().epoch)
            }

            async fn reports(&self, expected: Option<u64>) {
                for _ in 0..100 {
                    self.clock.advance(CHECK_EVERY);
                    tokio::time::advance(CHECK_EVERY).await;
                    if self.reported() == Some(expected) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(self.reported(), Some(expected));
            }
        }

        impl Drop for Watching {
            fn drop(&mut self) {
                if let Some(task) = &self.task {
                    task.abort();
                }
            }
        }

        #[tokio::test]
        async fn the_record_follows_a_higher_epoch_on_a_machine_that_issues_no_key() {
            let epoch = Arc::new(AtomicUsize::new(3));
            let url = pool_at(epoch.clone()).await;
            let secrets = Arc::new(MemorySecrets::default());
            let mut watching = Watching::of(Some(url.clone()), &secrets);
            watching.begin(Some(url), &secrets).await;
            assert_eq!(watching.reported(), Some(None));
            for expected in [3, 4] {
                epoch.store(expected, Ordering::SeqCst);
                watching.reader.read_once().await;
                watching.reports(Some(expected as u64)).await;
            }
        }

        #[tokio::test]
        async fn a_changed_gateway_url_reports_no_epoch_of_the_gateway_before_it() {
            let before = pool_at(Arc::new(AtomicUsize::new(7))).await;
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(GATEWAY_URL, &before).unwrap();
            let mut watching = Watching::of(None, &secrets);
            watching.reader.read_once().await;
            watching.begin(None, &secrets).await;
            assert_eq!(watching.reported(), Some(Some(7)));
            secrets.set(GATEWAY_URL, URL).unwrap();
            watching.reports(None).await;
            secrets.set(GATEWAY_URL, &before).unwrap();
            watching.reports(Some(7)).await;
        }
    }

    mod clearing_gateway_keys {
        use super::*;
        use crate::secrets::{GATEWAY, GATEWAY_MANAGEMENT, MemorySecrets};

        fn keys_of(secrets: &MemorySecrets) -> (bool, bool) {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            let keys = check(bare_check(&store, MachineId::random(), secrets))
                .unwrap()
                .gateway
                .unwrap();
            (keys.key, keys.management)
        }

        #[test]
        fn a_cleared_gateway_key_is_reported_not_set() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY, "sk-1").unwrap();
            secrets.set(GATEWAY_MANAGEMENT, "m-1").unwrap();
            assert_eq!(keys_of(&secrets), (true, true));
            secrets.set(GATEWAY, "").unwrap();
            assert_eq!(keys_of(&secrets), (false, true));
        }

        #[test]
        fn a_cleared_management_key_is_reported_not_set() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY, "sk-1").unwrap();
            secrets.set(GATEWAY_MANAGEMENT, "").unwrap();
            assert_eq!(keys_of(&secrets), (true, false));
        }

        struct KeyUnreadable {
            inner: MemorySecrets,
            key: &'static str,
        }

        impl Secrets for KeyUnreadable {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                if name == self.key {
                    return Err(SecretsError::Unreadable {
                        path: PathBuf::from("secrets.json"),
                    });
                }
                self.inner.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
                self.inner.set(name, value)
            }
            fn update(
                &self,
                name: &str,
                edit: crate::secrets::Edit<'_>,
            ) -> Result<(), SecretsError> {
                self.inner.update(name, edit)
            }
            fn names(&self) -> Result<Vec<String>, SecretsError> {
                self.inner.names()
            }
        }

        #[test]
        fn a_gateway_key_that_cannot_be_read_leaves_both_keys_unknown() {
            for key in [GATEWAY, GATEWAY_MANAGEMENT] {
                let inner = MemorySecrets::default();
                inner.set(GATEWAY, "sk-1").unwrap();
                inner.set(GATEWAY_MANAGEMENT, "m-1").unwrap();
                let secrets = KeyUnreadable { inner, key };
                let dir = tempfile::tempdir().unwrap();
                let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
                let held = check(bare_check(&store, MachineId::random(), &secrets)).unwrap();
                assert_eq!(held.gateway, None, "{key}");
            }
        }
    }
    mod review {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        struct Paths {
            checkout: PathBuf,
            link: PathBuf,
            version: PathBuf,
            help: PathBuf,
            log: PathBuf,
            python: PathBuf,
        }

        const HELP: &str =
            "usage: review_gate pr-state [-h] --repo REPO --pr PR [--poster LOGIN]\n";

        fn paths(dir: &Path) -> Paths {
            let checkout = dir.join("checkout");
            std::fs::create_dir_all(checkout.join("review_gate")).unwrap();
            std::fs::write(checkout.join("review_gate/__main__.py"), "").unwrap();
            let folder = checkout.join("skills/review-gate");
            std::fs::create_dir_all(&folder).unwrap();
            let link = dir.join("review-gate");
            std::os::unix::fs::symlink(&folder, &link).unwrap();
            let paths = Paths {
                checkout,
                link,
                version: dir.join("version"),
                help: dir.join("help"),
                log: dir.join("calls"),
                python: dir.join("python3"),
            };
            std::fs::write(&paths.version, "Python 3.11.4\n").unwrap();
            std::fs::write(&paths.help, HELP).unwrap();
            std::fs::write(
                &paths.python,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$PWD\" \"$PYTHONPATH\" \"$*\" >> '{}'\nif [ \"$1\" = --version ]; then cat '{}'; else cat '{}'; fi\n",
                    paths.log.display(),
                    paths.version.display(),
                    paths.help.display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&paths.python, std::fs::Permissions::from_mode(0o755))
                .unwrap();
            paths
        }

        fn review_rig(edit: impl FnOnce(&Paths)) -> (Rig, Paths, Arc<AtomicUsize>) {
            let dir = tempfile::tempdir().unwrap();
            let paths = paths(dir.path());
            edit(&paths);
            let review = ReviewCheck {
                link: paths.link.clone(),
                python: paths.python.clone(),
            };
            let (rig, lists) = rig_in(dir, Some(review));
            (rig, paths, lists)
        }

        fn calls(paths: &Paths) -> Vec<String> {
            std::fs::read_to_string(&paths.log)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        async fn first_review(edit: impl FnOnce(&Paths)) -> bool {
            let (rig, _paths, lists) = review_rig(edit);
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            held(&rig).unwrap().review
        }

        async fn after_the_probe(rig: &Rig, lists: &AtomicUsize, before: usize) {
            let woken = before + 4;
            for _ in 0..1_000 {
                if lists.load(Ordering::SeqCst) >= woken {
                    break;
                }
                pass(rig, Duration::ZERO).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                lists.load(Ordering::SeqCst) >= woken,
                "a check ran after the probe"
            );
            let_a_check_run();
        }

        async fn a_check_runs(rig: &Rig, lists: &AtomicUsize, by: Duration) {
            let before = lists.load(Ordering::SeqCst);
            pass(rig, by).await;
            wait_for(|| lists.load(Ordering::SeqCst) > before).await;
            assert!(lists.load(Ordering::SeqCst) > before, "a check ran");
            let_a_check_run();
        }

        fn hanging_python(paths: &Paths) {
            std::fs::write(
                &paths.python,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$PWD\" \"$PYTHONPATH\" \"$*\" >> '{}'\nif [ \"$1\" = --version ]; then echo 'Python 3.12.1'; exit 0; fi\necho $$ > '{}'\nsleep 37\necho '{}'\n",
                    paths.log.display(),
                    paths.log.with_extension("pid").display(),
                    HELP.trim(),
                ),
            )
            .unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_with_the_checkout_a_cli_naming_poster_and_python_3_11_can_review() {
            assert!(first_review(|_| {}).await);
        }

        #[tokio::test(start_paused = true)]
        async fn the_probe_runs_the_cli_from_the_checkout_with_it_on_pythonpath_and_minus_p() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            let checkout = paths.checkout.canonicalize().unwrap();
            let checkout = checkout.display();
            let calls = calls(&paths);
            assert_eq!(calls.len(), 2, "{calls:?}");
            assert!(calls[0].ends_with("|--version"), "{calls:?}");
            assert_eq!(
                calls[1],
                format!("{checkout}|{checkout}|-P -m review_gate pr-state --help")
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_whose_checkout_has_no_review_gate_main_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::remove_file(paths.checkout.join("review_gate/__main__.py")).unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_to_a_folder_one_level_below_the_checkout_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::remove_file(&paths.link).unwrap();
                    std::os::unix::fs::symlink(paths.checkout.join("skills"), &paths.link).unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_to_a_file_two_levels_below_the_checkout_cannot_review_and_runs_no_cli() {
            let (rig, paths, lists) = review_rig(|paths| {
                let folder = paths.checkout.join("skills/review-gate");
                std::fs::remove_dir(&folder).unwrap();
                std::fs::write(&folder, "").unwrap();
            });
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(!held(&rig).unwrap().review);
            assert!(calls(&paths).is_empty(), "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn no_link_cannot_review_and_runs_no_cli() {
            let (rig, paths, lists) =
                review_rig(|paths| std::fs::remove_file(&paths.link).unwrap());
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(!held(&rig).unwrap().review);
            assert!(calls(&paths).is_empty(), "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_whose_pr_state_help_does_not_name_poster_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::write(
                        &paths.help,
                        "usage: review_gate pr-state [-h] --repo REPO\n",
                    )
                    .unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_fails_cannot_review_even_when_it_names_poster() {
            assert!(
                !first_review(|paths| {
                    std::fs::write(
                        &paths.python,
                        format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'Python 3.12.1'; exit 0; fi\necho '{}'\nexit 2\n", HELP.trim()),
                    )
                    .unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn python_3_10_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::write(&paths.version, "Python 3.10.14\n").unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_without_python3_cannot_review() {
            assert!(!first_review(|paths| std::fs::remove_file(&paths.python).unwrap()).await);
        }

        #[tokio::test(start_paused = true)]
        async fn the_python_and_cli_checks_run_at_start_and_not_again_on_a_tick_before_an_hour() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2);

            std::fs::write(&paths.help, "usage: review_gate pr-state [-h]\n").unwrap();
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, Duration::from_secs(3_589)).await;
            assert_eq!(rig.clock.now(), Duration::from_secs(3_599));
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
            assert!(held(&rig).unwrap().review, "the last probe still stands");
        }

        #[tokio::test(start_paused = true)]
        async fn the_python_and_cli_checks_run_again_on_the_tick_an_hour_after_the_last() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);

            std::fs::write(&paths.help, "usage: review_gate pr-state [-h]\n").unwrap();
            let before = lists.load(Ordering::SeqCst);
            pass(&rig, Duration::from_secs(3_600)).await;
            after_the_probe(&rig, &lists, before).await;
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 4, "{:?}", calls(&paths));

            std::fs::write(&paths.help, HELP).unwrap();
            a_check_runs(&rig, &lists, Duration::from_secs(3_599)).await;
            assert_eq!(calls(&paths).len(), 4, "{:?}", calls(&paths));
            assert!(
                !held(&rig).unwrap().review,
                "the failed probe stands for the hour"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn the_last_finished_probe_stands_while_the_hourly_probe_runs() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);

            hanging_python(&paths);
            let checks = lists.load(Ordering::SeqCst);
            pass(&rig, Duration::from_secs(3_600)).await;
            let pid = paths.log.with_extension("pid");
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            let pid: i32 = std::fs::read_to_string(&pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let alive = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            wait_for(|| lists.load(Ordering::SeqCst) >= checks + 2).await;
            let_a_check_run();
            assert!(alive(), "the hourly probe still runs");
            assert!(
                lists.load(Ordering::SeqCst) >= checks + 2,
                "the hour's check ran"
            );
            assert!(
                held(&rig).unwrap().review,
                "the last finished probe stands while the next runs"
            );

            rig.clock.advance(crate::process::PROBE_LIMIT);
            wait_for(|| !alive()).await;
            assert!(!alive());
        }

        #[tokio::test(start_paused = true)]
        async fn a_second_probe_never_starts_while_one_still_runs() {
            let (rig, paths, lists) = review_rig(|paths| {
                std::fs::write(
                    &paths.python,
                    format!(
                        "#!/bin/sh\nP='{pid}'\nif [ \"$1\" = --version ]; then\n  if [ -s \"$P\" ] && kill -0 \"$(cat \"$P\")\" 2>/dev/null; then echo overlap >> '{overlap}'; fi\n  echo 'Python 3.12.1'; exit 0\nfi\necho $$ > \"$P\"\nsleep 37\n",
                        pid = paths.log.with_extension("pid").display(),
                        overlap = paths.log.with_extension("overlap").display(),
                    ),
                )
                .unwrap();
            });
            let pid_file = paths.log.with_extension("pid");
            let pid = || {
                std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|pid| pid.trim().parse::<i32>().ok())
            };
            let alive =
                |pid: i32| nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            wait_for(|| pid().is_some()).await;
            let first = pid().unwrap();
            version_after(&rig, None).await.expect("a record at once");
            assert!(alive(first));

            pass(&rig, Duration::from_secs(3_600)).await;
            wait_for(|| !alive(first)).await;
            for _ in 0..1_000 {
                if pid().is_some_and(|pid| pid != first) {
                    break;
                }
                pass(&rig, Duration::ZERO).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            let second = pid().unwrap();
            assert_ne!(
                second, first,
                "the hour's probe started once the first ended"
            );
            assert!(
                !paths.log.with_extension("overlap").exists(),
                "a probe started while the last one still ran"
            );
            assert!(lists.load(Ordering::SeqCst) >= 4);

            rig.clock.advance(crate::process::PROBE_LIMIT);
            wait_for(|| !alive(second)).await;
            assert!(!alive(second));
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_hangs_holds_back_no_record_and_is_stopped_after_30_seconds_on_the_clock()
         {
            let (rig, paths, lists) = review_rig(hanging_python);
            let pid = paths.log.with_extension("pid");
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            let pid: i32 = std::fs::read_to_string(&pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let alive = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            assert!(
                version_after(&rig, None).await.is_some(),
                "the record is written while the probe hangs"
            );
            assert!(!held(&rig).unwrap().review);

            rig.clock.advance(Duration::from_millis(29_900));
            let_a_check_run();
            assert!(alive(), "the probe still runs at 29.9 s");

            rig.clock.advance(Duration::from_millis(100));
            wait_for(|| !alive()).await;
            assert!(!alive(), "the probe is stopped at 30 s");
            after_the_probe(&rig, &lists, 0).await;
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_pointed_at_another_checkout_stops_review_at_the_next_tick_without_a_probe()
        {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            let other = rig.dir.path().join("other");
            std::fs::create_dir_all(other.join("review_gate")).unwrap();
            std::fs::write(other.join("review_gate/__main__.py"), "").unwrap();
            std::fs::create_dir_all(other.join("skills/review-gate")).unwrap();
            std::fs::remove_file(&paths.link).unwrap();
            std::os::unix::fs::symlink(other.join("skills/review-gate"), &paths.link).unwrap();

            let before = version(&rig);
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, before).await > before);
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn a_removed_link_stops_review_at_the_next_tick_without_a_probe() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            std::fs::remove_file(&paths.link).unwrap();

            let before = version(&rig);
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, before).await > before);
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
        }

        async fn warned(edit: impl FnOnce(&Paths)) -> String {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let (rig, _paths, lists) = review_rig(edit);
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            assert!(!held(&rig).unwrap().review);
            logged.text()
        }

        fn warned_once(text: &str, why: &str) {
            assert_eq!(
                text.matches("this machine cannot run review rounds")
                    .count(),
                1,
                "{text}"
            );
            assert!(text.contains("WARN"), "{text}");
            assert!(text.contains(why), "{text}");
        }

        #[tokio::test(start_paused = true)]
        async fn python_3_10_warns_once_naming_the_version_it_found() {
            let text = warned(|paths| {
                std::fs::write(&paths.version, "Python 3.10.14\n").unwrap();
            })
            .await;
            warned_once(&text, "Python 3.10.14");
        }

        #[tokio::test(start_paused = true)]
        async fn a_missing_python_warns_that_it_did_not_start() {
            let text = warned(|paths| std::fs::remove_file(&paths.python).unwrap()).await;
            warned_once(&text, "did not start");
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_fails_warns_with_its_exit_code_and_last_error_line() {
            let text = warned(|paths| {
                std::fs::write(
                    &paths.python,
                    "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'Python 3.12.1'; exit 0; fi\necho 'Traceback' >&2\necho \"ModuleNotFoundError: No module named 'review_gate'\" >&2\nexit 1\n",
                )
                .unwrap();
            })
            .await;
            warned_once(&text, "exited with code 1");
            assert!(
                text.contains("ModuleNotFoundError: No module named 'review_gate'"),
                "{text}"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn help_without_poster_warns_that_it_names_no_poster() {
            let text = warned(|paths| {
                std::fs::write(&paths.help, "usage: review_gate pr-state [-h]\n").unwrap();
            })
            .await;
            warned_once(&text, "does not name --poster");
        }

        #[tokio::test(start_paused = true)]
        async fn a_missing_link_warns_naming_the_link() {
            let mut link = PathBuf::new();
            let text = warned(|paths| {
                link.clone_from(&paths.link);
                std::fs::remove_file(&paths.link).unwrap();
            })
            .await;
            warned_once(&text, &link.display().to_string());
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_hangs_warns_that_it_did_not_finish_in_30_seconds() {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let (rig, paths, lists) = review_rig(hanging_python);
            let pid = paths.log.with_extension("pid");
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            version_after(&rig, None).await.expect("a record at once");
            settle().await;
            assert!(
                !logged.text().contains("review rounds"),
                "{}",
                logged.text()
            );

            rig.clock.advance(crate::process::PROBE_LIMIT);
            after_the_probe(&rig, &lists, 0).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            warned_once(&logged.text(), "did not finish in 30 s");
        }

        #[tokio::test(start_paused = true)]
        async fn a_removed_link_warns_and_its_return_is_logged() {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            settle().await;
            assert!(held(&rig).unwrap().review);
            assert!(
                !logged.text().contains("review rounds"),
                "{}",
                logged.text()
            );

            let folder = std::fs::read_link(&paths.link).unwrap();
            std::fs::remove_file(&paths.link).unwrap();
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            assert!(!held(&rig).unwrap().review);
            warned_once(&logged.text(), &paths.link.display().to_string());

            std::os::unix::fs::symlink(folder, &paths.link).unwrap();
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            assert!(held(&rig).unwrap().review);
            assert!(
                logged
                    .text()
                    .contains("this machine can run review rounds again"),
                "{}",
                logged.text()
            );
        }

        #[test]
        fn python_3_11_and_later_is_new_enough() {
            for (text, new_enough) in [
                ("Python 3.11.0\n", true),
                ("Python 3.11.4", true),
                ("Python 3.12.1\n", true),
                ("Python 3.13.0a1\n", true),
                ("Python 4.0.0\n", true),
                ("Python 3.10.14\n", false),
                ("Python 3.9.18\n", false),
                ("Python 2.7.18\n", false),
                ("Python\n", false),
                ("", false),
                ("3.12.1\n", false),
            ] {
                assert_eq!(python_can_review(text), new_enough, "{text:?}");
            }
        }

        #[test]
        fn review_check_runs_python3_for_the_link_under_the_given_home() {
            let review = review_check(Some("/home/svc".into())).unwrap();
            assert_eq!(
                review.link,
                Path::new("/home/svc/.claude/skills/review-gate")
            );
            assert_eq!(review.python, Path::new("python3"));
        }

        #[test]
        fn review_link_is_under_the_given_home() {
            assert_eq!(
                review_link(Some("/home/svc".into())),
                Some(Path::new("/home/svc/.claude/skills/review-gate").to_path_buf())
            );
        }
    }

    mod notify_webhook {
        use super::*;
        use crate::secrets::MemorySecrets;

        const URL: &str = "https://hooks.example.test/unique-hook-mark";

        fn reported(store: &Mutex<Store>, me: MachineId, secrets: &dyn Secrets) -> MachineHeld {
            check(Check {
                sandbox: Ok(()),
                ..bare_check(store, me, secrets)
            })
            .unwrap()
        }

        #[test]
        fn the_record_says_not_set_then_set_and_never_holds_the_url() {
            let (_dir, store, _, me) = rig_without_a_task();
            let secrets = MemorySecrets::default();
            secrets.set("gateway", "gw-key").unwrap();
            assert_eq!(reported(&store, me, &secrets).notify_webhook, Some(false));
            secrets.set("notify-webhook", URL).unwrap();
            let held = reported(&store, me, &secrets);
            assert_eq!(held.notify_webhook, Some(true));
            assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(held.clone()));
            let json = serde_json::to_string(&held).unwrap();
            assert!(!json.contains("unique-hook-mark"), "{json}");
        }

        #[test]
        fn names_that_cannot_be_read_leave_it_none() {
            let (dir, store, _, me) = rig_without_a_task();
            let secrets = EverySecondListFails {
                inner: FileSecrets::new(dir.path().join("secrets.json")),
                lists: AtomicUsize::new(0),
            };
            secrets.set("notify-webhook", URL).unwrap();
            assert_eq!(reported(&store, me, &secrets).notify_webhook, None);
        }

        #[tokio::test(start_paused = true)]
        async fn a_secret_set_while_the_daemon_runs_is_reported_at_the_next_check() {
            let rig = rig();
            let first = version_after(&rig, None).await;
            assert_eq!(held(&rig).unwrap().notify_webhook, Some(false));
            set_from(
                &*rig.secrets,
                "notify-webhook",
                format!("{URL}\n").as_bytes(),
            )
            .unwrap();
            pass(&rig, CHECK_EVERY).await;
            version_after(&rig, first).await;
            assert_eq!(held(&rig).unwrap().notify_webhook, Some(true));
        }
    }
}
