use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use foundry_proto::factory::IdentityKey;
use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, Plan, Provider, SignIn,
};
use foundry_proto::ids::{AccountId, MachineId, TerminalId};
use foundry_proto::messages::AGENT_PROVIDERS_SINCE;
use foundry_proto::settings::{Edit, ReAddId, SharedSettings};
use futures::StreamExt as _;
use futures::future::BoxFuture;
use serde::Serialize;

use crate::antigravity::{agy_env, in_folder};
use crate::claude_auth::{self, LoggedOut};
use crate::cli_install::{INSTALLERS, Installer, Installers};
use crate::codex_auth::{self, LoginFile};
use crate::grok_auth::{self, SignInFile};
use crate::lock::lock;
use crate::secrets::{PROVIDER_KEY_PREFIX, PROVIDER_URL_PREFIX, Secrets, SecretsError};
use crate::store::{Store, StoreError};
use crate::sync::on_store;
use crate::terminals::{Output, TerminalError, Terminals};

pub(crate) const PROVIDERS: [Provider; 2] = [Provider::Claude, Provider::Codex];

pub(crate) fn removed_of(settings: &SharedSettings, provider: Provider) -> BTreeSet<IdentityKey> {
    settings
        .accounts
        .providers
        .get(&provider)
        .map(|held| held.removed.clone())
        .unwrap_or_default()
}

pub(crate) fn is_default_login(record: &AccountRecord, default_dir: Option<&Path>) -> bool {
    record.default_login && is_at(&record.directory, default_dir)
}

pub(crate) fn is_at(directory: &str, dir: Option<&Path>) -> bool {
    dir.is_some_and(|dir| dir.display().to_string() == directory)
}

pub(crate) fn removed_claude(settings: &SharedSettings) -> BTreeSet<IdentityKey> {
    removed_of(settings, Provider::Claude)
}

pub(crate) fn live_here(me: MachineId) -> impl Fn(&AccountRecord) -> bool {
    live_of(me, Provider::Claude)
}

pub(crate) fn live_any(me: MachineId) -> impl Fn(&AccountRecord) -> bool {
    move |record| {
        PROVIDERS
            .iter()
            .any(|provider| live_of(me, *provider)(record))
    }
}

pub(crate) fn live_of(me: MachineId, provider: Provider) -> impl Fn(&AccountRecord) -> bool {
    let kept = kept_of(me, provider);
    move |record| kept(record) && record.kind.is_subscription()
}

pub(crate) fn kept_of(me: MachineId, provider: Provider) -> impl Fn(&AccountRecord) -> bool {
    move |record| record.owner == me && record.provider == provider && !record.removed
}

pub const WHICH_ACCOUNT: &str = "Anthropic signs in the account your browser is signed in to. To add a different account, open the sign-in link in a private window.";

pub const TOO_LATE: &str =
    "The sign-in was not finished within 15 minutes, so it was ended. Start it again.";

pub const NOT_SIGNED_IN: &str = "The sign-in ended before Claude Code was logged in, so no account was added. Start it again and finish the login in its terminal.";

pub const NOT_CHECKED: &str = "The sign-in could not be checked, so no account was added. Start it again; if it fails again, this machine's daemon log says why.";

pub const NOT_KEPT: &str = "The login worked, but the account could not be kept on this machine, so it was not added. Start the sign-in again; if it fails again, this machine's daemon log says why.";

pub const CODEX_NOT_SIGNED_IN: &str = "The sign-in ended before Codex was signed in, so no account was added. Start it again and finish the sign-in in its terminal.";

pub const GROK_NOT_SIGNED_IN: &str = "The sign-in ended before Grok was signed in, so no account was added. Start it again and finish the sign-in in its terminal.";

pub const GROK_AGAIN_NOT_SIGNED_IN: &str =
    "The sign-in ended before Grok was signed in, so nothing changed.";

pub const GROK_AGAIN_NOT_CONFIRMED: &str = "Grok wrote a new login for this account, but the sign-in ended before Grok confirmed it, so the account's status did not change. Start the sign-in again and finish it in its terminal.";

pub const GROK_AGAIN_LOGIN_GONE: &str = "The account's old Grok login is gone, and Grok wrote no new one. Start the sign-in again and finish it in its terminal.";

pub const GROK_AGAIN_NOT_CHECKED: &str = "The sign-in could not be checked, so the account's status did not change. Start it again; if it fails again, this machine's daemon log says why.";

pub const AGAIN_NOT_SIGNED_IN: &str =
    "The sign-in ended before Codex was signed in, so nothing changed.";

pub const AGAIN_UNCHANGED_NOT_CHECKED: &str = "The sign-in could not be checked, so nothing changed. Start it again; if it fails again, this machine's daemon log says why.";

pub const AGAIN_NOT_ACCEPTED: &str = "Codex wrote a new login for this account, but reports that it is not signed in. Start the sign-in again and finish it in its terminal.";

pub const AGAIN_NOT_CHECKED: &str = "Codex wrote a new login for this account, but the login could not be checked, so the account's status did not change. Start the sign-in again; if it fails again, this machine's daemon log says why.";

pub const ANTIGRAVITY_NOT_SIGNED_IN: &str =
    "The sign-in ended before Antigravity was signed in, so nothing changed.";

pub const ANTIGRAVITY_TOO_LATE: &str = "The sign-in was not finished within 15 minutes, so it was ended and nothing changed. Start it again.";

pub const ANTIGRAVITY_NOT_CHECKED: &str = "Antigravity's sign-in could not be checked, so this machine may or may not be signed in. Nothing changed in Foundry. Start it again; if it fails again, this machine's daemon log says why.";

const SIGNING_IN: &str = ".signing-in";

const ADDING: &str = ".adding";

const REMOVING: &str = ".removing";

pub(crate) const SAY_FIRST: &str = "printf '%s\\n' \"$0\"; exec \"$@\"";

const REATTACH_AFTER: Duration = Duration::from_millis(200);

const REATTACH_MOST: Duration = Duration::from_secs(5);

const EDIT_MOST: Duration = Duration::from_secs(60);

const APPEND_WITHIN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug)]
struct Timing {
    deadline: Duration,
    kept: Duration,
    again: Duration,
    settle: Duration,
    recheck: Duration,
    status: Duration,
}

impl Timing {
    const DAEMON: Self = Self {
        deadline: Duration::from_secs(15 * 60),
        kept: Duration::from_secs(60 * 60),
        again: Duration::from_secs(1),
        settle: Duration::from_secs(2 * 60),
        recheck: Duration::from_secs(60),
        status: Duration::from_secs(10),
    };
}

pub(crate) trait Watched: Send + Sync {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>>;
    fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>>;
    fn exit_code(&self, _terminal: TerminalId) -> Option<i32> {
        None
    }
}

impl Watched for Terminals {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
        Box::pin(async move {
            Terminals::attach(self, terminal)
                .await
                .map(|(_, output)| output)
        })
    }

    fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
        Box::pin(Terminals::close(self, terminal))
    }

    fn exit_code(&self, terminal: TerminalId) -> Option<i32> {
        Terminals::exit_code(self, terminal)
    }
}

pub(crate) trait Holds: Watched {
    fn hold<'a>(
        &'a self,
        argv: &'a [String],
        env: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<TerminalId, TerminalError>>;
}

impl Holds for Terminals {
    fn hold<'a>(
        &'a self,
        argv: &'a [String],
        env: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
        Box::pin(Terminals::hold(self, argv, env))
    }
}

pub trait Orders: Send + Sync {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>>;
}

#[derive(Debug, thiserror::Error)]
pub enum NotOrdered {
    #[error("{0}")]
    Passing(String),
    #[error("{0}")]
    Older(String),
    #[error("{0}")]
    Refused(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    Ended,
    Late,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancelled {
    Unknown,
    Ended,
    StillOpen,
    TooLate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    SignedIn { email: String, plan: Plan },
    MachineSignedIn,
    Duplicate { email: String },
    Failed { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("the sign-in's folder could not be made: {0}")]
    Folder(io::ErrorKind),
    #[error(transparent)]
    Terminal(#[from] TerminalError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Order(#[from] NotOrdered),
    #[error("Foundry could not reach the rest of the fleet. Try again.")]
    Unreached,
    #[error("this Foundry was given no way to run Grok")]
    GrokUnset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrokRemoval {
    Removed,
    Unknown,
    NotGrok,
}

type Set = Vec<(String, String)>;

type Wrap = fn(Vec<String>, &[(String, String)]) -> Vec<String>;

fn unwrapped(argv: Vec<String>, _: &[(String, String)]) -> Vec<String> {
    argv
}

#[derive(Clone, Copy)]
pub struct GrokHome {
    pub env: fn(&Path) -> Set,
    pub wrapped: Wrap,
    pub write_hooks: fn(&Path) -> io::Result<()>,
}

struct Grok {
    command: Vec<String>,
    home: GrokHome,
}

pub(crate) fn lacks_program(command: &[String], search: Option<&OsStr>) -> bool {
    let there = |path: &Path| match std::fs::metadata(path) {
        Ok(found) => found.is_file(),
        Err(error) => error.kind() == io::ErrorKind::PermissionDenied,
    };
    match (command.first(), search) {
        (Some(program), _) if program.contains('/') => !there(Path::new(program)),
        (Some(program), Some(search)) => !std::env::split_paths(search)
            .filter(|dir| !dir.as_os_str().is_empty())
            .any(|dir| there(&dir.join(program))),
        (None, _) | (_, None) => false,
    }
}

async fn not_installed(command: &[String]) -> bool {
    let command = command.to_vec();
    tokio::task::spawn_blocking(move || {
        lacks_program(&command, std::env::var_os("PATH").as_deref())
    })
    .await
    .unwrap_or(false)
}

#[derive(Clone)]
pub struct SignIns {
    inner: Arc<Inner>,
}

struct Inner {
    me: MachineId,
    dir: PathBuf,
    claude: Vec<String>,
    codex: OnceLock<Vec<String>>,
    agy: OnceLock<Vec<String>>,
    grok: OnceLock<Grok>,
    installers: OnceLock<Installers>,
    default_dir: OnceLock<PathBuf>,
    agy_changed: Arc<AtomicBool>,
    store: Arc<Mutex<Store>>,
    terminals: Arc<dyn Holds>,
    orders: Arc<dyn Orders>,
    timing: Timing,
    entries: Mutex<HashMap<AccountId, Entry>>,
    finishing: tokio::sync::Mutex<()>,
    codex_finishing: Mutex<HashMap<IdentityKey, Arc<tokio::sync::Mutex<()>>>>,
    re_adding: Mutex<BTreeSet<IdentityKey>>,
    re_removing: tokio::sync::Mutex<()>,
}

struct Entry {
    terminal: TerminalId,
    outcome: Outcome,
    cancelled: bool,
    keeping: bool,
    standing: Option<Standing>,
    code: Option<i32>,
}

impl Entry {
    fn last_code(&mut self, terminals: &dyn Holds) -> Option<i32> {
        if !self.cancelled && self.code.is_none() {
            self.code = terminals.exit_code(self.terminal);
        }
        self.code
    }
}

#[derive(Clone)]
enum Standing {
    Codex(StandingLogin),
    Grok(GrokLogin),
}

impl Standing {
    async fn signed_in(&self, code: Option<i32>) -> bool {
        match self {
            Self::Codex(login) => login.now().await == LoginNow::New,
            Self::Grok(login) => login
                .now()
                .await
                .is_ok_and(|now| grok_auth::signed_in(login.before, now, code)),
        }
    }
}

#[derive(Clone)]
struct GrokLogin {
    dir: PathBuf,
    before: Option<SignInFile>,
}

impl GrokLogin {
    async fn now(&self) -> io::Result<Option<SignInFile>> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || grok_auth::sign_in_file(&dir))
            .await
            .map_err(io::Error::other)?
    }
}

#[derive(Clone)]
struct StandingLogin {
    dir: PathBuf,
    before: Option<LoginFile>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoginNow {
    Unchanged,
    New,
    Missing,
}

impl StandingLogin {
    async fn now(&self) -> LoginNow {
        let dir = self.dir.clone();
        let now = tokio::task::spawn_blocking(move || codex_auth::login_file(&dir))
            .await
            .unwrap_or_default();
        match now {
            None => LoginNow::Missing,
            Some(_) if now == self.before => LoginNow::Unchanged,
            Some(_) => LoginNow::New,
        }
    }
}

struct ReAdding<'a> {
    held: &'a Mutex<BTreeSet<IdentityKey>>,
    identity: IdentityKey,
}

impl Drop for ReAdding<'_> {
    fn drop(&mut self) {
        lock(self.held).remove(&self.identity);
    }
}

enum Signing {
    Claude,
    Codex(SignIn),
    Again(AccountRecord, StandingLogin),
}

impl Signing {
    fn not_signed_in(&self) -> Outcome {
        let reason = match self {
            Self::Claude => NOT_SIGNED_IN,
            Self::Codex(_) => CODEX_NOT_SIGNED_IN,
            Self::Again(..) => AGAIN_NOT_SIGNED_IN,
        };
        failed(reason)
    }

    fn not_installed(&self, name: &str) -> Outcome {
        failed(&could_not_be_installed(
            name,
            match self {
                Self::Claude | Self::Codex(_) => "no account was added",
                Self::Again(..) => "nothing changed",
            },
        ))
    }
}

fn could_not_be_installed(name: &str, so: &str) -> String {
    format!("{name} could not be installed on this machine, so {so}. Its terminal says why.")
}

struct Install {
    name: &'static str,
    scratch: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Installed {
    Yes,
    Failed(&'static str),
    CutShort,
}

impl Install {
    async fn result(self, program: &[String]) -> Installed {
        let scratch = self.scratch.clone();
        let failed = tokio::task::spawn_blocking(move || matches!(scratch.try_exists(), Ok(false)))
            .await
            .unwrap_or(false);
        remove(self.scratch).await;
        if failed {
            Installed::Failed(self.name)
        } else if not_installed(program).await {
            Installed::CutShort
        } else {
            Installed::Yes
        }
    }
}

fn failed(reason: &str) -> Outcome {
    Outcome::Failed {
        reason: reason.to_owned(),
    }
}

enum Held {
    Here(AccountRecord),
    Removed(AccountRecord),
    New { removed: bool },
}

impl SignIns {
    pub fn new(
        me: MachineId,
        home: &Path,
        claude: Vec<String>,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        orders: Arc<dyn Orders>,
    ) -> Self {
        Self::build(me, home, claude, store, terminals, orders, Timing::DAEMON)
    }

    fn build(
        me: MachineId,
        home: &Path,
        claude: Vec<String>,
        store: Arc<Mutex<Store>>,
        terminals: Arc<dyn Holds>,
        orders: Arc<dyn Orders>,
        timing: Timing,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                me,
                dir: home.join("accounts"),
                claude,
                codex: OnceLock::new(),
                agy: OnceLock::new(),
                grok: OnceLock::new(),
                installers: OnceLock::new(),
                default_dir: OnceLock::new(),
                agy_changed: Arc::default(),
                store,
                terminals,
                orders,
                timing,
                entries: Mutex::new(HashMap::new()),
                finishing: tokio::sync::Mutex::new(()),
                codex_finishing: Mutex::new(HashMap::new()),
                re_adding: Mutex::new(BTreeSet::new()),
                re_removing: tokio::sync::Mutex::new(()),
            }),
        }
    }

    #[must_use]
    pub fn with_codex(self, codex: Vec<String>) -> Self {
        let _ = self.inner.codex.set(codex);
        self
    }

    #[cfg(test)]
    pub(crate) fn codex(&self) -> Option<&[String]> {
        self.inner.codex.get().map(Vec::as_slice)
    }

    #[must_use]
    pub fn with_agy(self, agy: Vec<String>) -> Self {
        let _ = self.inner.agy.set(agy);
        self
    }

    #[cfg(test)]
    pub(crate) fn agy(&self) -> Option<&[String]> {
        self.inner.agy.get().map(Vec::as_slice)
    }

    #[must_use]
    pub fn with_grok(self, command: Vec<String>, home: GrokHome) -> Self {
        let _ = self.inner.grok.set(Grok { command, home });
        self
    }

    #[must_use]
    pub fn with_default_dir(self, default_dir: Option<PathBuf>) -> Self {
        if let Some(dir) = default_dir {
            let _ = self.inner.default_dir.set(dir);
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn default_dir(&self) -> Option<&Path> {
        self.inner.default_dir.get().map(PathBuf::as_path)
    }

    #[must_use]
    pub fn with_installers(self, installers: Installers) -> Self {
        let _ = self.inner.installers.set(installers);
        self
    }

    #[cfg(test)]
    pub(crate) fn grok(&self) -> Option<&[String]> {
        self.inner.grok.get().map(|grok| grok.command.as_slice())
    }

    #[cfg(test)]
    pub(crate) fn installers(&self) -> Option<&Installers> {
        self.inner.installers.get()
    }

    pub(crate) fn agy_changed(&self) -> Arc<AtomicBool> {
        self.inner.agy_changed.clone()
    }

    pub fn me(&self) -> MachineId {
        self.inner.me
    }

    pub async fn start(&self) -> Result<(AccountId, TerminalId), SignInError> {
        let id = AccountId::random();
        let dir = self.inner.dir.join(id.to_string());
        let made = dir.clone();
        tokio::task::spawn_blocking(move || marked_folder(&made))
            .await
            .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
            .map_err(|error| SignInError::Folder(error.kind()))?;
        let mut argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            SAY_FIRST.to_owned(),
            WHICH_ACCOUNT.to_owned(),
        ];
        argv.extend(self.inner.claude.iter().cloned());
        argv.extend(["auth".to_owned(), "login".to_owned()]);
        self.open(id, dir, argv, claude_auth::CONFIG_DIR_VAR, Signing::Claude)
            .await
    }

    pub async fn start_codex(
        &self,
        label: &str,
        device_auth: bool,
    ) -> Result<(AccountId, TerminalId), SignInError> {
        let inner = &self.inner;
        let id = AccountId::random();
        let sign_in = SignIn {
            identity: IdentityKey::new("chatgpt", label),
            email: label.to_owned(),
            plan: Plan::default(),
        };
        let held = inner.standing(Provider::Codex, &sign_in.identity).await?;
        let (dir, again) = match held {
            Held::Here(record) => (PathBuf::from(&record.directory), Some(record)),
            Held::Removed(_) | Held::New { .. } => {
                let append = inner.ordered(id, appended(Provider::Codex, &sign_in.identity));
                tokio::time::timeout(APPEND_WITHIN, append)
                    .await
                    .map_err(|_| SignInError::Unreached)??;
                (inner.dir.join(id.to_string()), None)
            }
        };
        let (made, first) = (dir.clone(), again.is_none());
        let before = tokio::task::spawn_blocking(move || {
            codex_folder(&made, first).map(|()| codex_auth::login_file(&made))
        })
        .await
        .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
        .map_err(|error| SignInError::Folder(error.kind()))?;
        let signing = match again {
            Some(record) => {
                let dir = dir.clone();
                Signing::Again(record, StandingLogin { dir, before })
            }
            None => Signing::Codex(sign_in),
        };
        let argv = codex_auth::login_argv(inner.codex(), device_auth);
        self.open(id, dir, argv, codex_auth::HOME_VAR, signing)
            .await
    }

    pub async fn start_antigravity(&self) -> Result<(AccountId, TerminalId), SignInError> {
        let id = AccountId::random();
        let dir = self.inner.dir.join(id.to_string());
        let made = dir.clone();
        let (workspace, settings) = tokio::task::spawn_blocking(move || antigravity_folder(&made))
            .await
            .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
            .map_err(|error| SignInError::Folder(error.kind()))?;
        let mut argv = in_folder(workspace);
        argv.extend(self.inner.agy().iter().cloned());
        argv.extend(["--no-server".to_owned(), "--settings".to_owned(), settings]);
        let env: &[(String, String)] = if cfg!(target_os = "linux") {
            &[("SSH_CONNECTION".to_owned(), "1".to_owned())]
        } else {
            &[]
        };
        let (installer, agy) = (&self.inner.installers().antigravity, self.inner.agy());
        let (terminal, install) = match self.hold(installer, agy, argv, env, unwrapped).await {
            Ok(held) => held,
            Err(error) => {
                remove(dir).await;
                return Err(error);
            }
        };
        self.inner.opened(id, terminal, None);
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let outcome = inner.follow_antigravity(id, terminal, install).await;
            remove(dir).await;
            inner.settled(id, outcome).await;
        });
        Ok((id, terminal))
    }

    pub async fn start_grok(
        &self,
        label: &str,
        device_auth: bool,
    ) -> Result<(AccountId, TerminalId), SignInError> {
        let inner = &self.inner;
        let Grok { command, home } = inner.grok.get().ok_or(SignInError::GrokUnset)?;
        let id = AccountId::random();
        let again = inner.grok_labelled(label).await?;
        let dir = match &again {
            Some(record) => PathBuf::from(&record.directory),
            None => inner.dir.join(id.to_string()),
        };
        let (made, first, write_hooks) = (dir.clone(), again.is_none(), home.write_hooks);
        let before = tokio::task::spawn_blocking(move || {
            grok_folder(&made, first, write_hooks)?;
            grok_auth::sign_in_file(&made)
        })
        .await
        .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
        .map_err(|error| SignInError::Folder(error.kind()))?;
        let env = (home.env)(&dir);
        let mut argv = command.clone();
        let way = if device_auth {
            "--device-auth"
        } else {
            "--oauth"
        };
        argv.extend(["login".to_owned(), way.to_owned()]);
        let installer = &inner.installers().grok;
        let held = self
            .hold(installer, command, argv, &env, home.wrapped)
            .await;
        let (terminal, install) = match held {
            Ok(held) => held,
            Err(error) => {
                if first {
                    remove(dir).await;
                }
                return Err(error);
            }
        };
        let login = GrokLogin { dir, before };
        let standing = again.is_some().then(|| Standing::Grok(login.clone()));
        inner.opened(id, terminal, standing);
        let (inner, label) = (inner.clone(), label.to_owned());
        tokio::spawn(async move {
            let ended = inner.grok_ends(id, terminal, &login, install).await;
            let outcome = match again {
                Some(record) => inner.follow_grok_again(id, ended, record).await,
                None => inner.follow_new_grok(id, ended, login.dir, label).await,
            };
            inner.settled(id, outcome).await;
        });
        Ok((id, terminal))
    }

    pub async fn remove_grok(&self, account: AccountId) -> Result<GrokRemoval, StoreError> {
        let me = self.inner.me;
        on_store(&self.inner.store, move |store| {
            let held = store
                .accounts()?
                .into_iter()
                .find(|record| record.id == account && record.owner == me);
            let Some(record) = held else {
                return Ok(GrokRemoval::Unknown);
            };
            if record.provider != Provider::Grok {
                return Ok(GrokRemoval::NotGrok);
            }
            if !record.removed {
                let removed = AccountRecord {
                    removed: true,
                    ..record
                };
                store.write_own_factory(me, FactoryBody::Account(removed))?;
            }
            Ok(GrokRemoval::Removed)
        })
        .await
    }

    async fn hold(
        &self,
        installer: &Installer,
        program: &[String],
        argv: Vec<String>,
        env: &[(String, String)],
        wrap: Wrap,
    ) -> Result<(TerminalId, Option<Install>), SignInError> {
        let terminals = &self.inner.terminals;
        let missing = match program.first() {
            Some(name) if not_installed(program).await => name,
            _ => return Ok((terminals.hold(&wrap(argv, env), env).await?, None)),
        };
        let scratch = self.inner.dir.join(AccountId::random().to_string());
        let made = scratch.clone();
        tokio::task::spawn_blocking(move || marked_folder(&made))
            .await
            .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
            .map_err(|error| SignInError::Folder(error.kind()))?;
        let argv = wrap(installer.then(missing, &scratch, &argv, env), env);
        match terminals.hold(&argv, env).await {
            Ok(terminal) => {
                let name = installer.name;
                Ok((terminal, Some(Install { name, scratch })))
            }
            Err(error) => {
                remove(scratch).await;
                Err(error.into())
            }
        }
    }

    async fn open(
        &self,
        id: AccountId,
        dir: PathBuf,
        argv: Vec<String>,
        home_var: &str,
        signing: Signing,
    ) -> Result<(AccountId, TerminalId), SignInError> {
        let env = [(home_var.to_owned(), dir.display().to_string())];
        let standing = match &signing {
            Signing::Again(_, login) => Some(Standing::Codex(login.clone())),
            Signing::Claude | Signing::Codex(_) => None,
        };
        let made_here = standing.is_none();
        let (installer, program) = self.inner.cli(&signing);
        let (terminal, install) = match self.hold(installer, program, argv, &env, unwrapped).await {
            Ok(held) => held,
            Err(error) => {
                if made_here {
                    remove(dir).await;
                }
                return Err(error);
            }
        };
        self.inner.opened(id, terminal, standing);
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let terminals: &dyn Holds = inner.terminals.as_ref();
            let watched = watch(terminals, terminal, inner.timing.deadline).await;
            let installed = match install {
                Some(install) => install.result(inner.cli(&signing).1).await,
                None => Installed::Yes,
            };
            let outcome = match watched {
                Watch::Ended if made_here && inner.cancelled(id) => {
                    remove(dir).await;
                    signing.not_signed_in()
                }
                _ if let Installed::Failed(name) = installed => {
                    if made_here {
                        remove(dir).await;
                    }
                    signing.not_installed(name)
                }
                Watch::Ended if installed == Installed::CutShort => {
                    if made_here {
                        remove(dir).await;
                    }
                    signing.not_signed_in()
                }
                Watch::Ended => inner.finish(id, dir, signing).await,
                Watch::Late => {
                    if made_here {
                        remove(dir).await;
                    }
                    Outcome::Failed {
                        reason: TOO_LATE.to_owned(),
                    }
                }
            };
            inner.settled(id, outcome).await;
        });
        Ok((id, terminal))
    }

    pub async fn cancel(&self, id: AccountId) -> Cancelled {
        let (terminal, standing, code) = {
            let mut entries = lock(&self.inner.entries);
            let Some(entry) = entries.get_mut(&id) else {
                return Cancelled::Unknown;
            };
            match entry.outcome {
                Outcome::Failed { .. } | Outcome::MachineSignedIn => return Cancelled::Ended,
                Outcome::Pending if !entry.keeping => {}
                _ => return Cancelled::TooLate,
            }
            let code = entry.last_code(self.inner.terminals.as_ref());
            entry.cancelled = true;
            (entry.terminal, entry.standing.clone(), code)
        };
        let closed = close(self.inner.terminals.as_ref(), terminal).await;
        match standing {
            Some(login) if closed == Cancelled::Ended && login.signed_in(code).await => {
                Cancelled::TooLate
            }
            _ => closed,
        }
    }

    pub fn outcome(&self, id: AccountId) -> Option<Outcome> {
        lock(&self.inner.entries)
            .get(&id)
            .map(|entry| entry.outcome.clone())
    }

    pub async fn keep_order(self) {
        loop {
            self.inner.reconcile().await;
            tokio::time::sleep(self.inner.timing.recheck).await;
        }
    }
}

pub(crate) async fn watch(
    terminals: &dyn Watched,
    terminal: TerminalId,
    deadline: Duration,
) -> Watch {
    let watched = match tokio::time::timeout(deadline, follow(terminals, terminal)).await {
        Ok(()) => Watch::Ended,
        Err(_) => Watch::Late,
    };
    close(terminals, terminal).await;
    watched
}

pub(crate) async fn close(terminals: &dyn Watched, terminal: TerminalId) -> Cancelled {
    match terminals.close(terminal).await {
        Ok(()) | Err(TerminalError::Unknown(_)) => Cancelled::Ended,
        Err(error) => {
            tracing::warn!(%terminal, %error, "the sign-in terminal could not be closed");
            Cancelled::StillOpen
        }
    }
}

async fn follow(terminals: &dyn Watched, terminal: TerminalId) {
    let mut wait = REATTACH_AFTER;
    loop {
        match terminals.attach(terminal).await {
            Ok(mut output) => {
                wait = REATTACH_AFTER;
                let mut cut = None;
                while let Some(read) = output.next().await {
                    if let Err(error) = read {
                        cut = Some(error);
                        break;
                    }
                }
                drop(output);
                let Some(error) = cut else {
                    return;
                };
                tracing::debug!(%terminal, %error, "the sign-in terminal's output was cut; following it again");
            }
            Err(TerminalError::Unknown(_) | TerminalError::Gone(_)) => return,
            Err(error) => {
                tracing::debug!(%terminal, %error, "the sign-in terminal could not be followed; trying again");
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(REATTACH_MOST);
    }
}

impl Inner {
    fn opened(&self, id: AccountId, terminal: TerminalId, standing: Option<Standing>) {
        let entry = Entry {
            terminal,
            outcome: Outcome::Pending,
            cancelled: false,
            keeping: false,
            standing,
            code: None,
        };
        lock(&self.entries).insert(id, entry);
    }

    fn say(&self, id: AccountId, outcome: Outcome) {
        if let Some(entry) = lock(&self.entries).get_mut(&id) {
            entry.outcome = outcome;
        }
    }

    async fn settled(&self, id: AccountId, outcome: Outcome) {
        self.say(id, outcome);
        tokio::time::sleep(self.timing.kept).await;
        lock(&self.entries).remove(&id);
    }

    fn cancelled(&self, id: AccountId) -> bool {
        lock(&self.entries)
            .get(&id)
            .is_none_or(|entry| entry.cancelled)
    }

    fn begins_keeping(&self, id: AccountId) -> bool {
        match lock(&self.entries).get_mut(&id) {
            Some(entry) if !entry.cancelled => {
                entry.keeping = true;
                true
            }
            _ => false,
        }
    }

    fn codex(&self) -> &[String] {
        self.codex.get_or_init(|| vec!["codex".to_owned()])
    }

    fn installers(&self) -> &Installers {
        self.installers.get_or_init(|| INSTALLERS)
    }

    fn agy(&self) -> &[String] {
        self.agy.get_or_init(|| vec!["agy".to_owned()])
    }

    async fn grok_labelled(&self, label: &str) -> Result<Option<AccountRecord>, StoreError> {
        let (me, label) = (self.me, label.to_owned());
        on_store(&self.store, move |store| {
            let mut held: Vec<_> = store
                .accounts()?
                .into_iter()
                .filter(|record| is_grok_labelled(me, &label, record))
                .collect();
            held.sort_by_key(|record| record.removed);
            Ok(held.into_iter().next())
        })
        .await
    }

    async fn grok_ends(
        &self,
        id: AccountId,
        terminal: TerminalId,
        login: &GrokLogin,
        install: Option<Install>,
    ) -> Result<(), GrokEnd> {
        let terminals: &dyn Holds = self.terminals.as_ref();
        let late = tokio::time::timeout(self.timing.deadline, follow(terminals, terminal))
            .await
            .is_err();
        let code = lock(&self.entries)
            .get_mut(&id)
            .and_then(|entry| entry.last_code(terminals));
        close(terminals, terminal).await;
        if let (Some(install), Some(grok)) = (install, self.grok.get())
            && let Installed::Failed(name) = install.result(&grok.command).await
        {
            return Err(GrokEnd::NotInstalled(name));
        }
        match login.now().await {
            Ok(now) if grok_auth::signed_in(login.before, now, code) => Ok(()),
            Ok(now) if grok_auth::new_sign_in(login.before, now) => {
                Err(GrokEnd::NotConfirmed { late })
            }
            Ok(now) if grok_auth::lost_sign_in(login.before, now) => Err(GrokEnd::LoginGone),
            _ if late => Err(GrokEnd::Late),
            Ok(_) => Err(GrokEnd::NotSignedIn),
            Err(error) => {
                tracing::warn!(sign_in = %id, %error, "Grok's sign-in file could not be looked at");
                Err(GrokEnd::NotChecked)
            }
        }
    }

    async fn follow_new_grok(
        &self,
        id: AccountId,
        ended: Result<(), GrokEnd>,
        dir: PathBuf,
        label: String,
    ) -> Outcome {
        let refused = match ended {
            Ok(()) if self.begins_keeping(id) => None,
            Err(GrokEnd::NotInstalled(name)) if !self.cancelled(id) => {
                Some(could_not_be_installed(name, "no account was added"))
            }
            Err(GrokEnd::Late | GrokEnd::NotConfirmed { late: true }) => Some(TOO_LATE.to_owned()),
            Ok(())
            | Err(
                GrokEnd::NotInstalled(_)
                | GrokEnd::NotSignedIn
                | GrokEnd::NotConfirmed { late: false }
                | GrokEnd::LoginGone,
            ) => Some(GROK_NOT_SIGNED_IN.to_owned()),
            Err(GrokEnd::NotChecked) => Some(NOT_CHECKED.to_owned()),
        };
        if let Some(reason) = refused {
            remove(dir).await;
            return failed(&reason);
        }
        let sign_in = SignIn {
            identity: IdentityKey::new("grok", &id.to_string()),
            email: label.clone(),
            plan: Plan::default(),
        };
        let record = self.fresh(id, &dir, Provider::Grok, &sign_in);
        let me = self.me;
        let kept = on_store(&self.store, move |store| {
            let twice = store
                .accounts()?
                .iter()
                .any(|held| !held.removed && is_grok_labelled(me, &record.email, held));
            if !twice {
                store.write_own_factory(me, FactoryBody::Account(record))?;
            }
            Ok(!twice)
        })
        .await;
        match kept {
            Ok(true) => {
                clear(dir.join(SIGNING_IN)).await;
                Outcome::SignedIn {
                    email: label,
                    plan: sign_in.plan,
                }
            }
            Ok(false) => {
                remove(dir).await;
                Outcome::Duplicate { email: label }
            }
            Err(error) => self.unwritten(id, dir, &error).await,
        }
    }

    async fn follow_grok_again(
        &self,
        id: AccountId,
        ended: Result<(), GrokEnd>,
        started: AccountRecord,
    ) -> Outcome {
        if let Err(end) = ended {
            return failed(match end {
                GrokEnd::NotInstalled(name) => {
                    return failed(&could_not_be_installed(name, "nothing changed"));
                }
                GrokEnd::NotSignedIn => GROK_AGAIN_NOT_SIGNED_IN,
                GrokEnd::NotConfirmed { .. } => GROK_AGAIN_NOT_CONFIRMED,
                GrokEnd::LoginGone => GROK_AGAIN_LOGIN_GONE,
                GrokEnd::Late => TOO_LATE,
                GrokEnd::NotChecked => GROK_AGAIN_NOT_CHECKED,
            });
        }
        self.begins_keeping(id);
        let (me, account, was_removed) = (self.me, started.id, started.removed);
        let kept = on_store(&self.store, move |store| {
            let held = store.accounts()?.into_iter().find(|record| {
                record.id == account && record.owner == me && (was_removed || !record.removed)
            });
            let Some(record) = held else {
                return Ok(false);
            };
            let ready = AccountRecord {
                status: AccountStatus::Ready,
                removed: false,
                ..record
            };
            store.write_own_factory(me, FactoryBody::Account(ready))?;
            Ok::<_, StoreError>(true)
        })
        .await;
        match kept {
            Ok(true) => Outcome::SignedIn {
                email: started.email,
                plan: started.plan,
            },
            Ok(false) => {
                tracing::warn!(sign_in = %id, "the Grok account was removed while it signed in again");
                failed(NOT_KEPT)
            }
            Err(error) => {
                tracing::warn!(sign_in = %id, %error, "the signed-in account's record could not be written");
                failed(NOT_KEPT)
            }
        }
    }

    fn cli(&self, signing: &Signing) -> (&Installer, &[String]) {
        let installers = self.installers();
        match signing {
            Signing::Claude => (&installers.claude, &self.claude),
            Signing::Codex(_) | Signing::Again(..) => (&installers.codex, self.codex()),
        }
    }

    async fn follow_antigravity(
        &self,
        id: AccountId,
        terminal: TerminalId,
        install: Option<Install>,
    ) -> Outcome {
        let installs = install.is_some();
        let read = async || {
            if installs && not_installed(self.agy()).await {
                Some(false)
            } else {
                agy_env(self.agy()).await.signed_in
            }
        };
        let mut signed_in = None;
        let watched = {
            let terminals: &dyn Holds = self.terminals.as_ref();
            let watched = watch(terminals, terminal, self.timing.deadline);
            tokio::pin!(watched);
            loop {
                let status = async {
                    tokio::time::sleep(self.timing.status).await;
                    read().await
                };
                tokio::select! {
                    biased;
                    watched = &mut watched => break watched,
                    read = status => {
                        if read == Some(true) && signed_in != read {
                            self.agy_changed.store(true, Ordering::SeqCst);
                        }
                        signed_in = read.or(signed_in);
                    }
                }
            }
        };
        let ended = read().await;
        let signed_in = ended.or(signed_in.filter(|signed_in| *signed_in));
        self.agy_changed.store(true, Ordering::SeqCst);
        let installed = match install {
            Some(install) => install.result(self.agy()).await,
            None => Installed::Yes,
        };
        let reason = match (signed_in, watched) {
            (Some(true), _) => return Outcome::MachineSignedIn,
            _ if let Installed::Failed(name) = installed
                && !self.cancelled(id) =>
            {
                return failed(&could_not_be_installed(name, "nothing changed"));
            }
            (None, _) => ANTIGRAVITY_NOT_CHECKED,
            (Some(false), Watch::Late) => ANTIGRAVITY_TOO_LATE,
            (Some(false), Watch::Ended) => ANTIGRAVITY_NOT_SIGNED_IN,
        };
        Outcome::Failed {
            reason: reason.to_owned(),
        }
    }

    async fn finish(&self, id: AccountId, dir: PathBuf, signing: Signing) -> Outcome {
        match signing {
            Signing::Claude => self.finish_claude(id, dir).await,
            Signing::Codex(sign_in) => self.finish_codex(id, dir, sign_in).await,
            Signing::Again(record, login) => self.finish_again(id, record, login).await,
        }
    }

    async fn finish_codex(&self, id: AccountId, dir: PathBuf, sign_in: SignIn) -> Outcome {
        if let Err(logged_out) = codex_auth::signed_in(self.codex(), &dir).await {
            remove(dir).await;
            return Outcome::Failed {
                reason: match logged_out {
                    LoggedOut::NotLoggedIn => CODEX_NOT_SIGNED_IN,
                    LoggedOut::Unchecked => NOT_CHECKED,
                }
                .to_owned(),
            };
        }
        if !self.begins_keeping(id) {
            remove(dir).await;
            return failed(CODEX_NOT_SIGNED_IN);
        }
        let one = self.finishing_codex(&sign_in.identity);
        let _one = one.lock().await;
        self.signed_in(id, dir, Provider::Codex, sign_in).await
    }

    fn finishing_codex(&self, identity: &IdentityKey) -> Arc<tokio::sync::Mutex<()>> {
        let mut labels = lock(&self.codex_finishing);
        labels.retain(|_, one| Arc::strong_count(one) > 1);
        Arc::clone(labels.entry(identity.clone()).or_default())
    }

    async fn finish_again(
        &self,
        id: AccountId,
        record: AccountRecord,
        login: StandingLogin,
    ) -> Outcome {
        let now = login.now().await;
        if now == LoginNow::Unchanged {
            return failed(AGAIN_NOT_SIGNED_IN);
        }
        let is_new = now == LoginNow::New;
        match codex_auth::signed_in(self.codex(), &login.dir).await {
            Ok(()) if self.begins_keeping(id) || is_new => self.signed_in_again(id, record).await,
            Err(LoggedOut::NotLoggedIn) if is_new => failed(AGAIN_NOT_ACCEPTED),
            Err(LoggedOut::Unchecked) if is_new => failed(AGAIN_NOT_CHECKED),
            Err(LoggedOut::Unchecked) => failed(AGAIN_UNCHANGED_NOT_CHECKED),
            Ok(()) | Err(LoggedOut::NotLoggedIn) => failed(AGAIN_NOT_SIGNED_IN),
        }
    }

    async fn signed_in_again(&self, id: AccountId, record: AccountRecord) -> Outcome {
        let (me, account) = (self.me, record.id);
        let still_here = on_store(&self.store, move |store| works_again(store, me, account)).await;
        match still_here {
            Ok(true) => {}
            Ok(false) => {
                tracing::warn!(sign_in = %id, "the account was removed while it was signed in again");
                return Outcome::Failed {
                    reason: NOT_KEPT.to_owned(),
                };
            }
            Err(error) => {
                tracing::warn!(sign_in = %id, %error, "the account's status could not be written; the next check writes it");
            }
        }
        Outcome::SignedIn {
            email: record.email,
            plan: record.plan,
        }
    }

    async fn adopted_here(&self, id: AccountId, dir: PathBuf, record: AccountRecord) -> Outcome {
        let (from, into) = (dir.clone(), PathBuf::from(&record.directory));
        let adopted = tokio::task::spawn_blocking(move || {
            std::fs::remove_file(from.join(SIGNING_IN))?;
            adopt_codex(&from, &into)
        })
        .await
        .unwrap_or_else(|_| Err(io::Error::other("the move did not finish")));
        if let Err(error) = adopted {
            tracing::warn!(sign_in = %id, %error, "the fresh login was not moved into the account's folder");
            remove(dir).await;
            return Outcome::Failed {
                reason: NOT_KEPT.to_owned(),
            };
        }
        self.signed_in_again(id, record).await
    }

    async fn standing(
        &self,
        provider: Provider,
        identity: &IdentityKey,
    ) -> Result<Held, StoreError> {
        let (me, identity) = (self.me, identity.clone());
        on_store(&self.store, move |store| {
            let mine = store.accounts()?.into_iter().filter(|record| {
                record.owner == me && record.provider == provider && record.identity == identity
            });
            let mut removed = None;
            for record in mine {
                if !record.removed {
                    return Ok(Held::Here(record));
                }
                removed.get_or_insert(record);
            }
            let listed = removed_of(&store.settings()?, provider).contains(&identity);
            Ok(removed.map_or(Held::New { removed: listed }, Held::Removed))
        })
        .await
    }

    async fn is_lapsed_default(&self, record: &AccountRecord) -> bool {
        let default_dir = self.default_dir.get().map(PathBuf::as_path);
        is_default_login(record, default_dir)
            && (record.status == AccountStatus::SignedOut
                || matches!(
                    claude_auth::logged_in(&self.claude, None).await,
                    Err(LoggedOut::NotLoggedIn)
                ))
    }

    async fn finish_claude(&self, id: AccountId, dir: PathBuf) -> Outcome {
        match claude_auth::logged_in(&self.claude, Some(&dir)).await {
            Err(logged_out) => {
                remove(dir).await;
                Outcome::Failed {
                    reason: match logged_out {
                        LoggedOut::NotLoggedIn => NOT_SIGNED_IN,
                        LoggedOut::Unchecked => NOT_CHECKED,
                    }
                    .to_owned(),
                }
            }
            Ok(Err(error)) => {
                tracing::warn!(sign_in = %id, %error, "the sign-in's login could not be read");
                remove(dir).await;
                Outcome::Failed {
                    reason: NOT_CHECKED.to_owned(),
                }
            }
            Ok(Ok(sign_in)) if self.begins_keeping(id) => {
                self.signed_in(id, dir, Provider::Claude, sign_in).await
            }
            Ok(Ok(_)) => {
                remove(dir).await;
                failed(NOT_SIGNED_IN)
            }
        }
    }

    async fn signed_in(
        &self,
        id: AccountId,
        dir: PathBuf,
        provider: Provider,
        sign_in: SignIn,
    ) -> Outcome {
        let mut one = Some(self.finishing.lock().await);
        let me = self.me;
        let held = self.standing(provider, &sign_in.identity).await;
        let held = match held {
            Ok(held) => held,
            Err(error) => return self.unwritten(id, dir, &error).await,
        };
        let mut lapsed = None;
        let (kept, aside) = match held {
            Held::Here(record) if provider == Provider::Codex => {
                return self.adopted_here(id, dir, record).await;
            }
            Held::Here(record) if self.is_lapsed_default(&record).await => {
                lapsed = Some(record);
                (None, false)
            }
            Held::Here(record) => {
                remove(dir).await;
                return Outcome::Duplicate {
                    email: record.email,
                };
            }
            Held::Removed(kept) => (Some(kept), false),
            Held::New { removed: true } => (
                Some(AccountRecord {
                    removed: true,
                    ..self.fresh(id, &dir, provider, &sign_in)
                }),
                true,
            ),
            Held::New { removed: false } => (None, false),
        };
        if let Some(kept) = &kept
            && !lock(&self.re_adding).insert(sign_in.identity.clone())
        {
            remove(dir).await;
            return Outcome::Duplicate {
                email: kept.email.clone(),
            };
        }
        let re_adding = kept.as_ref().map(|_| ReAdding {
            held: &self.re_adding,
            identity: sign_in.identity.clone(),
        });
        if aside && let Some(kept) = kept.clone() {
            let written = on_store(&self.store, move |store| {
                store.write_own_factory(me, FactoryBody::Account(kept))
            })
            .await;
            if let Err(error) = written {
                return self.unwritten(id, dir, &error).await;
            }
        }
        let (marker, owing) = (dir.join(SIGNING_IN), dir.join(ADDING));
        let unmarked =
            tokio::task::spawn_blocking(move || match std::fs::rename(&marker, &owing) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::write(&owing, ""),
                done => done,
            })
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the marker was not replaced")));
        if let Err(error) = unmarked {
            tracing::warn!(sign_in = %id, %error, "the sign-in's folder could not be unmarked");
            remove(dir).await;
            return Outcome::Failed {
                reason: NOT_KEPT.to_owned(),
            };
        }
        let mut home = dir.clone();
        let record = match kept {
            Some(kept) => {
                let into = self.dir.join(folder_name(&kept));
                home.clone_from(&into);
                let directory = into.display().to_string();
                let from = dir.clone();
                let adopted = tokio::task::spawn_blocking(move || match provider {
                    Provider::Codex => adopt_codex(&from, &into),
                    _ => adopt(&from, &into),
                })
                .await
                .unwrap_or_else(|_| Err(io::Error::other("the move did not finish")));
                if let Err(error) = adopted {
                    tracing::warn!(sign_in = %id, %error, "the fresh login was not moved into the kept folder");
                    remove(dir).await;
                    return Outcome::Failed {
                        reason: NOT_KEPT.to_owned(),
                    };
                }
                drop(one.take());
                let removing = home.join(REMOVING);
                let waited = self.re_removing.lock().await;
                let marker = removing.clone();
                let marked = tokio::task::spawn_blocking(move || {
                    let owed_before = marker.exists();
                    let re_add = re_add_of(&marker).unwrap_or_else(ReAddId::random);
                    std::fs::write(&marker, re_add.to_string()).map(|()| (owed_before, re_add))
                })
                .await
                .unwrap_or_else(|_| Err(io::Error::other("the marker was not written")));
                drop(waited);
                let (owed_before, re_add) = match marked {
                    Ok(marked) => marked,
                    Err(error) => {
                        tracing::warn!(sign_in = %id, %error, "the account folder could not record that a return to the removed accounts may be owed, so the account stays removed; sign in again");
                        sent(home).await;
                        return Outcome::Failed {
                            reason: NOT_KEPT.to_owned(),
                        };
                    }
                };
                let back = Edit::RemoveAccount {
                    provider,
                    identity: sign_in.identity.clone(),
                    removed: false,
                    re_add: Some(re_add),
                };
                let mut unanswered = false;
                let un_removed = tokio::time::timeout(self.timing.settle, async {
                    self.tried(id, back, &mut unanswered).await?;
                    self.left_removed(provider, &sign_in.identity).await;
                    Ok::<(), NotOrdered>(())
                })
                .await;
                match un_removed {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        if owed_before {
                            tracing::warn!(sign_in = %id, %error, "the shared settings refused to take the account out of the removed accounts; a return to the removed accounts is still owed and the order keeper keeps trying; sign in again");
                        } else if unanswered {
                            tracing::warn!(sign_in = %id, %error, "the shared settings refused to take the account out of the removed accounts after an earlier try went unanswered and may have taken it out; a return to the removed accounts is owed and the order keeper keeps trying; sign in again");
                        } else {
                            tracing::warn!(sign_in = %id, %error, "the shared settings refused to take the account out of the removed accounts, so it stays removed; sign in again");
                            clear(removing).await;
                        }
                        sent(home).await;
                        return Outcome::Failed {
                            reason: NOT_KEPT.to_owned(),
                        };
                    }
                    Err(_) => {
                        tracing::warn!(sign_in = %id, "the account was not taken out of the removed accounts in time");
                        return self.put_back(id, provider, &sign_in.identity, home).await;
                    }
                }
                AccountRecord {
                    email: sign_in.email.clone(),
                    plan: sign_in.plan.clone(),
                    directory,
                    default_login: false,
                    status: match kept.status {
                        kept @ (AccountStatus::AtLimit | AccountStatus::Failed) => kept,
                        _ => AccountStatus::Ready,
                    },
                    removed: false,
                    ..kept
                }
            }
            None => {
                let fresh = self.fresh(id, &dir, provider, &sign_in);
                match lapsed {
                    Some(lapsed) if lapsed.status == AccountStatus::AtLimit => AccountRecord {
                        id: lapsed.id,
                        status: lapsed.status,
                        at_limit: lapsed.at_limit,
                        ..fresh
                    },
                    Some(lapsed) => AccountRecord {
                        id: lapsed.id,
                        ..fresh
                    },
                    None => fresh,
                }
            }
        };
        let written = on_store(&self.store, move |store| {
            store.write_own_factory(me, FactoryBody::Account(record))
        })
        .await;
        if let Err(error) = written {
            if re_adding.is_some() {
                tracing::warn!(sign_in = %id, %error, "the signed-in account's record could not be written");
                return self.put_back(id, provider, &sign_in.identity, home).await;
            }
            return self.unwritten(id, dir, &error).await;
        }
        if re_adding.is_some() {
            clear(home.join(REMOVING)).await;
        }
        drop(one);
        let append = self.ordered(id, appended(provider, &sign_in.identity));
        match tokio::time::timeout(self.timing.settle, append).await {
            Ok(Ok(())) => sent(home).await,
            Ok(Err(error @ NotOrdered::Older(_))) => {
                tracing::warn!(sign_in = %id, %error, "the account cannot join the shared order until the acting coordinator is upgraded; the order keeper keeps trying");
            }
            Ok(Err(error @ (NotOrdered::Refused(_) | NotOrdered::Passing(_)))) => {
                tracing::warn!(sign_in = %id, %error, "the shared settings refused to add the account to the order; it is not tried again");
                sent(home).await;
            }
            Err(_) => {
                tracing::warn!(sign_in = %id, "the account was not added to the shared order in time; the order keeper keeps trying");
            }
        }
        Outcome::SignedIn {
            email: sign_in.email,
            plan: sign_in.plan,
        }
    }

    fn fresh(
        &self,
        id: AccountId,
        dir: &Path,
        provider: Provider,
        sign_in: &SignIn,
    ) -> AccountRecord {
        AccountRecord {
            kind: foundry_proto::factory::AccountKind::Subscription,
            id,
            owner: self.me,
            provider,
            identity: sign_in.identity.clone(),
            email: sign_in.email.clone(),
            plan: sign_in.plan.clone(),
            directory: dir.display().to_string(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }
    }

    async fn left_removed(&self, provider: Provider, identity: &IdentityKey) {
        let mut changes = lock(&self.store).changes();
        loop {
            let held = identity.clone();
            let still = on_store(&self.store, move |store| {
                store
                    .settings()
                    .map(|settings| removed_of(&settings, provider).contains(&held))
            })
            .await;
            if let Ok(false) = still {
                return;
            }
            if changes.changed().await.is_err() {
                tokio::time::sleep(self.timing.again).await;
            }
        }
    }

    async fn put_back(
        &self,
        id: AccountId,
        provider: Provider,
        identity: &IdentityKey,
        home: PathBuf,
    ) -> Outcome {
        let marker = home.join(REMOVING);
        let re_add = tokio::task::spawn_blocking(move || re_add_of(&marker))
            .await
            .ok()
            .flatten();
        let again = Edit::RemoveAccount {
            provider,
            identity: identity.clone(),
            removed: true,
            re_add,
        };
        let owed = match tokio::time::timeout(self.timing.settle, self.ordered(id, again)).await {
            Ok(Ok(())) => {
                tracing::warn!(sign_in = %id, "the account was not re-added, so it stays removed; sign in again");
                false
            }
            Ok(Err(error @ NotOrdered::Older(_))) => {
                tracing::warn!(sign_in = %id, %error, "the account was not re-added and cannot be put back in the removed accounts until the acting coordinator is upgraded; the order keeper keeps trying");
                true
            }
            Ok(Err(error @ (NotOrdered::Refused(_) | NotOrdered::Passing(_)))) => {
                tracing::warn!(sign_in = %id, %error, "the account was not re-added and may have left the removed accounts; remove it again or sign in again");
                false
            }
            Err(_) => {
                tracing::warn!(sign_in = %id, "the account was not re-added and was not put back in the removed accounts in time; the order keeper keeps trying");
                true
            }
        };
        if !owed {
            clear(home.join(REMOVING)).await;
        }
        sent(home).await;
        Outcome::Failed {
            reason: NOT_KEPT.to_owned(),
        }
    }

    async fn ordered(&self, id: AccountId, edit: Edit) -> Result<(), NotOrdered> {
        self.tried(id, edit, &mut false).await
    }

    async fn tried(
        &self,
        id: AccountId,
        edit: Edit,
        unanswered: &mut bool,
    ) -> Result<(), NotOrdered> {
        let mut wait = self.timing.again;
        let mut said: Option<String> = None;
        loop {
            match self.orders.edit(edit.clone()).await {
                Ok(()) => return Ok(()),
                Err(error @ (NotOrdered::Older(_) | NotOrdered::Refused(_))) => return Err(error),
                Err(error @ NotOrdered::Passing(_)) => {
                    *unanswered = true;
                    let text = error.to_string();
                    if said.as_deref() != Some(text.as_str()) {
                        tracing::warn!(sign_in = %id, %error, "the shared account order was not changed; trying again");
                        said = Some(text);
                    }
                }
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(EDIT_MOST);
        }
    }

    async fn reconcile(&self) {
        self.re_remove().await;
        let (me, accounts) = (self.me, self.dir.clone());
        let read = on_store(&self.store, move |store| -> Result<_, StoreError> {
            Ok(store
                .accounts()?
                .into_iter()
                .filter(live_any(me))
                .filter_map(|record| {
                    let home = accounts.join(folder_name(&record));
                    home.join(ADDING)
                        .exists()
                        .then_some((record.provider, record.identity, home))
                })
                .collect::<Vec<_>>())
        })
        .await;
        let owing = match read {
            Ok(owing) => owing,
            Err(error) => {
                tracing::debug!(%error, "the accounts were not read to keep the shared order");
                return;
            }
        };
        for (provider, identity, home) in owing {
            match self.orders.edit(appended(provider, &identity)).await {
                Ok(()) => {}
                Err(error @ NotOrdered::Passing(_)) => {
                    tracing::debug!(%error, "the shared account order was not kept; trying again later");
                    return;
                }
                Err(error @ NotOrdered::Older(_)) => {
                    tracing::debug!(%error, "an account is not in the shared order yet; trying again later");
                    continue;
                }
                Err(error @ NotOrdered::Refused(_)) => {
                    tracing::warn!(%error, "the shared settings refused to add an account to the order; it is not tried again");
                }
            }
            sent(home).await;
        }
    }

    async fn re_remove(&self) {
        let _held = self.re_removing.lock().await;
        let (me, accounts) = (self.me, self.dir.clone());
        let read = on_store(&self.store, move |store| -> Result<_, StoreError> {
            let records = store.accounts()?;
            let live: BTreeSet<(Provider, IdentityKey)> = records
                .iter()
                .filter(|record| !record.removed)
                .map(|record| (record.provider, record.identity.clone()))
                .collect();
            Ok(records
                .into_iter()
                .filter(|record| {
                    record.owner == me && PROVIDERS.contains(&record.provider) && record.removed
                })
                .filter_map(|record| {
                    let marker = accounts.join(folder_name(&record)).join(REMOVING);
                    marker.exists().then(|| {
                        let re_add = re_add_of(&marker);
                        (
                            live.contains(&(record.provider, record.identity.clone())),
                            record.provider,
                            record.identity,
                            re_add,
                            marker,
                        )
                    })
                })
                .collect::<Vec<_>>())
        })
        .await;
        let owed = match read {
            Ok(owed) => owed,
            Err(error) => {
                tracing::debug!(%error, "the accounts were not read to put them back in the removed accounts");
                return;
            }
        };
        for (live, provider, identity, re_add, marker) in owed {
            if lock(&self.re_adding).contains(&identity) {
                continue;
            }
            if !live {
                let again = Edit::RemoveAccount {
                    provider,
                    identity,
                    removed: true,
                    re_add,
                };
                match self.orders.edit(again).await {
                    Ok(()) => {}
                    Err(error @ NotOrdered::Passing(_)) => {
                        tracing::debug!(%error, "an account was not put back in the removed accounts; trying again later");
                        return;
                    }
                    Err(error @ NotOrdered::Older(_)) => {
                        tracing::debug!(%error, "an account is not back in the removed accounts yet; trying again later");
                        continue;
                    }
                    Err(error @ NotOrdered::Refused(_)) => {
                        tracing::warn!(%error, "the shared settings refused to put an account back in the removed accounts; it is not tried again");
                    }
                }
            }
            clear(marker).await;
        }
    }

    async fn unwritten(&self, id: AccountId, dir: PathBuf, error: &StoreError) -> Outcome {
        tracing::warn!(sign_in = %id, %error, "the signed-in account's record could not be written");
        remove(dir).await;
        Outcome::Failed {
            reason: NOT_KEPT.to_owned(),
        }
    }
}

enum GrokEnd {
    NotInstalled(&'static str),
    NotSignedIn,
    NotConfirmed { late: bool },
    LoginGone,
    Late,
    NotChecked,
}

fn is_grok_labelled(me: MachineId, label: &str, record: &AccountRecord) -> bool {
    record.owner == me && record.provider == Provider::Grok && record.email == label
}

fn appended(provider: Provider, identity: &IdentityKey) -> Edit {
    Edit::AppendAccount {
        provider,
        identity: identity.clone(),
    }
}

fn re_add_of(marker: &Path) -> Option<ReAddId> {
    std::fs::read_to_string(marker).ok()?.trim().parse().ok()
}

async fn clear(marker: PathBuf) {
    let cleared =
        tokio::task::spawn_blocking(move || crate::removal::gone(std::fs::remove_file(marker)))
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the folder was not cleared")));
    if let Err(error) = cleared {
        tracing::warn!(%error, "an account folder still says it is owed a return to the removed accounts");
    }
}

async fn sent(home: PathBuf) {
    let cleared = tokio::task::spawn_blocking(move || {
        crate::removal::gone(std::fs::remove_file(home.join(ADDING)))
    })
    .await
    .unwrap_or_else(|_| Err(io::Error::other("the folder was not cleared")));
    if let Err(error) = cleared {
        tracing::warn!(%error, "an account folder still says its place in the order is owed");
    }
}

fn folder_name(record: &AccountRecord) -> OsString {
    Path::new(&record.directory)
        .file_name()
        .map_or_else(|| OsString::from(record.id.to_string()), OsString::from)
}

fn adopt(from: &Path, into: &Path) -> io::Result<()> {
    if from == into {
        return Ok(());
    }
    if std::fs::symlink_metadata(into).is_err() {
        return std::fs::rename(from, into);
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), into.join(entry.file_name()));
        let kept = std::fs::symlink_metadata(&target).ok();
        if entry.file_type()?.is_dir() && kept.as_ref().is_some_and(|kept| kept.is_dir()) {
            adopt(&source, &target)?;
            continue;
        }
        match kept {
            Some(kept) if kept.is_dir() => std::fs::remove_dir_all(&target)?,
            Some(_) => std::fs::remove_file(&target)?,
            None => {}
        }
        std::fs::rename(&source, &target)?;
    }
    std::fs::remove_dir(from)
}

fn works_again(store: &mut Store, me: MachineId, id: AccountId) -> Result<bool, StoreError> {
    let held = store
        .accounts()?
        .into_iter()
        .find(|record| record.id == id && live_of(me, Provider::Codex)(record));
    let Some(record) = held else {
        return Ok(false);
    };
    if matches!(
        record.status,
        AccountStatus::SignedOut | AccountStatus::Unknown
    ) {
        let record = AccountRecord {
            status: AccountStatus::Ready,
            ..record
        };
        store.write_own_factory(me, FactoryBody::Account(record))?;
    }
    Ok(true)
}

fn adopt_codex(from: &Path, into: &Path) -> io::Result<()> {
    if from != into && into.join(codex_auth::CONFIG_FILE).exists() {
        std::fs::remove_file(from.join(codex_auth::CONFIG_FILE))?;
    }
    adopt(from, into)
}

pub fn sweep(accounts: &Path, store: &Arc<Mutex<Store>>) {
    let Ok(entries) = std::fs::read_dir(accounts) else {
        return;
    };
    let named: BTreeSet<OsString> = match lock(store).accounts() {
        Ok(records) => records
            .into_iter()
            .flat_map(|record| {
                let folder = Path::new(&record.directory).file_name().map(OsString::from);
                [Some(OsString::from(record.id.to_string())), folder]
            })
            .flatten()
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "the account folders were not swept");
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let marked =
            std::fs::symlink_metadata(path.join(SIGNING_IN)).is_ok_and(|kind| kind.is_file());
        if named.contains(&entry.file_name())
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
            || !marked
        {
            continue;
        }
        if let Err(error) = std::fs::remove_dir_all(&path) {
            tracing::warn!(folder = %path.display(), %error, "an unnamed account folder was not swept");
        }
    }
}

pub(crate) struct Hidden(String);

impl Hidden {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }

    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Debug)]
pub(crate) struct NewKey {
    pub(crate) provider: Provider,
    pub(crate) identity: IdentityKey,
    pub(crate) label: String,
    pub(crate) key: Hidden,
    pub(crate) url: Option<Hidden>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum KeyError {
    #[error("{0}")]
    Behind(String),
    #[error("{label} is already on {machine}. Remove it to use another key.")]
    Held { label: String, machine: String },
    #[error("{0} was removed. Add the key as a new account.")]
    Removed(String),
    #[error("the account's folder could not be made: {0}")]
    Folder(io::ErrorKind),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error("the add stopped before it ended")]
    Stopped,
}

pub(crate) type Behind =
    fn(&SharedSettings, MachineId, &BTreeMap<MachineId, u16>, u16) -> Option<String>;

pub struct Keys {
    me: MachineId,
    behind: Behind,
    accounts: PathBuf,
    store: Arc<Mutex<Store>>,
    secrets: Arc<dyn Secrets>,
    changing: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) fn key_name(id: AccountId) -> String {
    format!("{PROVIDER_KEY_PREFIX}{id}")
}

pub(crate) fn url_name(id: AccountId) -> String {
    format!("{PROVIDER_URL_PREFIX}{id}")
}

impl Keys {
    pub(crate) fn new(
        me: MachineId,
        home: &Path,
        store: Arc<Mutex<Store>>,
        secrets: Arc<dyn Secrets>,
        behind: Behind,
    ) -> Self {
        Self {
            me,
            behind,
            accounts: home.join("accounts"),
            store,
            secrets,
            changing: Arc::default(),
        }
    }

    pub(crate) fn me(&self) -> MachineId {
        self.me
    }

    pub(crate) async fn add(self: Arc<Self>, new: NewKey) -> Result<AccountRecord, KeyError> {
        let turn = Arc::clone(&self.changing).lock_owned();
        let adding = tokio::spawn(async move {
            let turn = turn.await;
            tokio::task::spawn_blocking(move || {
                let _turn = turn;
                self.add_now(&new)
            })
            .await
        });
        match adding.await {
            Ok(Ok(added)) => added,
            _ => Err(KeyError::Stopped),
        }
    }

    fn add_now(&self, new: &NewKey) -> Result<AccountRecord, KeyError> {
        self.may_add(new)?;
        let id = AccountId::random();
        let dir = self.accounts.join(id.to_string());
        key_folder(&dir, new.provider).map_err(|error| KeyError::Folder(error.kind()))?;
        let added = self.keep(id, &dir, new);
        if added.is_err() {
            self.undo(id, &dir);
        } else if let Err(error) = std::fs::remove_file(dir.join(SIGNING_IN)) {
            tracing::warn!(%error, "a key account's folder still says it is being added");
        }
        added
    }

    fn may_add(&self, new: &NewKey) -> Result<(), KeyError> {
        let store = lock(&self.store);
        let settings = store.settings()?;
        let protocols = store.last_links()?;
        if let Some(behind) = (self.behind)(&settings, self.me, &protocols, AGENT_PROVIDERS_SINCE) {
            return Err(KeyError::Behind(behind));
        }
        let records = store.accounts()?;
        let held = records
            .iter()
            .filter(|record| record.owner == self.me && record.identity == new.identity);
        let (removed, live): (Vec<_>, Vec<_>) = held.partition(|record| record.removed);
        let barred = PROVIDERS
            .into_iter()
            .any(|provider| removed_of(&settings, provider).contains(&new.identity));
        if barred || !removed.is_empty() {
            return Err(KeyError::Removed(new.label.clone()));
        }
        match live.first() {
            Some(record) => Err(KeyError::Held {
                label: record.email.clone(),
                machine: settings.machine_name(self.me),
            }),
            None => Ok(()),
        }
    }

    fn keep(&self, id: AccountId, dir: &Path, new: &NewKey) -> Result<AccountRecord, KeyError> {
        self.secrets.set(&key_name(id), new.key.text())?;
        if let Some(url) = &new.url {
            self.secrets.set(&url_name(id), url.text())?;
        }
        let record = AccountRecord {
            kind: if new.url.is_some() {
                AccountKind::Endpoint
            } else {
                AccountKind::ApiKey
            },
            id,
            owner: self.me,
            provider: new.provider,
            identity: new.identity.clone(),
            email: new.label.clone(),
            plan: Plan::default(),
            directory: dir.display().to_string(),
            default_login: false,
            status: if new.provider.is_claude() {
                AccountStatus::Failed
            } else {
                AccountStatus::Ready
            },
            at_limit: None,
            removed: false,
        };
        lock(&self.store).write_own_factory(self.me, FactoryBody::Account(record.clone()))?;
        Ok(record)
    }

    fn undo(&self, id: AccountId, dir: &Path) {
        for name in [key_name(id), url_name(id)] {
            self.forget(&name);
        }
        if let Err(error) = std::fs::remove_dir_all(dir) {
            tracing::warn!(folder = %dir.display(), %error, "the folder of a key that was not added was not deleted");
        }
    }

    fn forget(&self, name: &str) {
        if let Err(error) = self.secrets.remove(name) {
            tracing::warn!(name, %error, "a stored key with no account was not deleted; trying again at the next removal or start");
        }
    }

    pub(crate) async fn after(self: Arc<Self>, marking: impl Future<Output = ()>) {
        let turn = Arc::clone(&self.changing).lock_owned().await;
        marking.await;
        let tidied = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            self.tidy();
        });
        if tidied.await.is_err() {
            tracing::warn!("the stored keys were not checked against the accounts");
        }
    }

    fn tidy(&self) {
        let names = match self.secrets.names() {
            Ok(names) => names,
            Err(error) => {
                tracing::warn!(%error, "the stored keys were not checked against the accounts");
                return;
            }
        };
        let mut stored = names
            .iter()
            .filter_map(|name| {
                let id = name
                    .strip_prefix(PROVIDER_KEY_PREFIX)
                    .or_else(|| name.strip_prefix(PROVIDER_URL_PREFIX))?;
                Some((name, id))
            })
            .peekable();
        if stored.peek().is_none() {
            return;
        }
        let kept: BTreeSet<String> = match lock(&self.store).accounts_and_unreadable() {
            Ok((records, unreadable)) => records
                .into_iter()
                .filter(|record| record.owner == self.me && !record.removed)
                .map(|record| record.id.to_string())
                .chain(unreadable)
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "the stored keys were not checked against the accounts");
                return;
            }
        };
        for (name, id) in stored {
            if !kept.contains(id) {
                self.forget(name);
            }
        }
    }
}

fn key_folder(dir: &Path, provider: Provider) -> io::Result<()> {
    marked_folder(dir)?;
    if provider != Provider::Codex {
        return Ok(());
    }
    std::fs::write(
        dir.join("config.toml"),
        "cli_auth_credentials_store = \"file\"\n",
    )
    .inspect_err(|_| {
        let _ = std::fs::remove_dir_all(dir);
    })
}

fn marked_folder(dir: &Path) -> io::Result<()> {
    private_folder(dir)?;
    std::fs::write(dir.join(SIGNING_IN), "").inspect_err(|_| {
        let _ = std::fs::remove_dir_all(dir);
    })
}

fn antigravity_folder(dir: &Path) -> io::Result<(String, String)> {
    marked_folder(dir)?;
    antigravity_files(dir).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(dir);
    })
}

fn antigravity_files(dir: &Path) -> io::Result<(String, String)> {
    let text = |path: PathBuf| {
        path.into_os_string()
            .into_string()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    };
    let dir = dir.canonicalize()?;
    let workspace = dir.join("workspace");
    std::fs::create_dir(&workspace)?;
    let workspace = text(workspace)?;
    let settings = dir.join("settings.json");
    let trusted = serde_json::json!({ "trustedWorkspaces": [&workspace] });
    std::fs::write(&settings, trusted.to_string())?;
    Ok((workspace, text(settings)?))
}

fn codex_folder(dir: &Path, first: bool) -> io::Result<()> {
    if first {
        marked_folder(dir)?;
    } else if !dir.is_dir() {
        private_folder(dir)?;
    }
    let config = dir.join(codex_auth::CONFIG_FILE);
    if config.exists() {
        return Ok(());
    }
    std::fs::write(config, codex_auth::CONFIG).inspect_err(|_| {
        if first {
            let _ = std::fs::remove_dir_all(dir);
        }
    })
}

fn grok_folder(
    dir: &Path,
    first: bool,
    write_hooks: fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if first {
        marked_folder(dir)?;
    } else if !dir.is_dir() {
        private_folder(dir)?;
    }
    write_hooks(dir).inspect_err(|_| {
        if first {
            let _ = std::fs::remove_dir_all(dir);
        }
    })
}

pub(crate) const GITHUB_SIGN_INS: &str = "github-sign-ins";

pub(crate) fn private_folder(dir: &Path) -> io::Result<()> {
    if let Some(parent) = dir.parent() {
        crate::private_folder::make(parent)?;
    }
    crate::private_folder::make_new(dir)?;
    crate::private_folder::close_to_others(dir)
}

pub(crate) async fn remove(dir: PathBuf) {
    let gone = tokio::task::spawn_blocking(move || {
        crate::removal::gone(std::fs::remove_dir_all(&dir)).map_err(|error| (dir, error))
    })
    .await;
    if let Ok(Err((dir, error))) = gone {
        tracing::warn!(folder = %dir.display(), %error, "a sign-in folder was not deleted");
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use foundry_proto::factory::{
        AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
    };
    use foundry_proto::settings::{Edit, Machine, SharedSettings};
    use futures::future::BoxFuture;
    use tempfile::TempDir;

    use super::*;
    use crate::coordinator::{Coordinator, CoordinatorError};
    use crate::sync::{Conn, Dialer, Peers};
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(20);

    fn classified<'a>(
        sent: impl Future<Output = Result<(), CoordinatorError>> + Send + 'a,
    ) -> BoxFuture<'a, Result<(), NotOrdered>> {
        Box::pin(async move { sent.await.map_err(NotOrdered::from) })
    }

    const TOKEN: &str = "sk-ant-oat01-SignInFixtureToken0123456789abcdefABCDEF";

    const CODE: &str = "ONE-TIME-CODE-7f3e9a";

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    fn holder() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        exe.parent()
            .and_then(Path::parent)
            .unwrap()
            .join("foundry-holder")
    }

    fn signed_in(email: &str) -> String {
        serde_json::json!({
            "loggedIn": true,
            "authMethod": "claude.ai",
            "apiProvider": "firstParty",
            "email": email,
            "orgId": "ORG",
            "orgName": "Org",
            "subscriptionType": "max",
            "planTier": "default_claude_max_5x",
            "accessToken": TOKEN,
        })
        .to_string()
    }

    fn identity(email: &str) -> IdentityKey {
        IdentityKey::new("ORG", email)
    }

    fn plan() -> Plan {
        Plan {
            subscription: Some("max".into()),
            tier: Some("default_claude_max_5x".into()),
        }
    }

    struct Rig {
        data: TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        _peers: Peers,
        coordinator: Arc<Coordinator>,
        terminals: Arc<Terminals>,
        sign_ins: SignIns,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            use std::io::Write as _;
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals").join("held"))
            else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
                }
            }
        }
    }

    impl Rig {
        fn new() -> Self {
            let data = tempfile::Builder::new()
                .prefix("fa")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held: SharedSettings = store.settings().unwrap();
            held.seq += 1;
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder()));
            let bin = data.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let claude = bin.join("claude");
            std::fs::write(
                &claude,
                format!(
                    "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     case \"$1 $2\" in\n\
                     \"auth login\")\n\
                       printf '%s\\n%s\\n' \"$*\" \"$CLAUDE_CONFIG_DIR\" > \"$here/login-seen\"\n\
                       printf 'login started\\n'\n\
                       printf 'Paste this code: {CODE}\\n'\n\
                       while [ ! -f \"$here/go\" ]; do sleep 0.05; done\n\
                       if [ -f \"$here/answer\" ]; then cp \"$here/answer\" \"$CLAUDE_CONFIG_DIR/status.json\"; fi\n\
                       exit 0 ;;\n\
                     \"auth status\")\n\
                       touch \"$here/checked\"\n\
                       while [ -f \"$here/checking\" ]; do sleep 0.02; done\n\
                       case \"$CLAUDE_CONFIG_DIR\" in */accounts/*) at=\"$CLAUDE_CONFIG_DIR\" ;; *) at=\"$here/default\" ;; esac\n\
                       if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi\n\
                       printf '{{\"loggedIn\": false}}'\n\
                       exit 1 ;;\n\
                     esac\n\
                     exit 2\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sign_ins = SignIns::new(
                me,
                &data.path().join("home"),
                vec![claude.display().to_string()],
                store.clone(),
                terminals.clone(),
                coordinator.clone(),
            )
            .with_installers(Installers::stand_in(&data.path().join("install.sh")))
            .with_default_dir(Some(bin.join("default")));
            Self {
                data,
                me,
                store,
                _peers: peers,
                coordinator,
                terminals,
                sign_ins,
            }
        }

        fn bin(&self) -> PathBuf {
            self.data.path().join("bin")
        }

        fn rebuilt(&mut self, orders: Arc<dyn Orders>, timing: Timing) {
            self.sign_ins = SignIns::build(
                self.me,
                &self.data.path().join("home"),
                vec![self.bin().join("claude").display().to_string()],
                self.store.clone(),
                self.terminals.clone(),
                orders,
                timing,
            )
            .with_installers(Installers::stand_in(&self.data.path().join("install.sh")));
        }

        fn accounts(&self) -> PathBuf {
            self.data.path().join("home").join("accounts")
        }

        fn answer(&self, text: &str) {
            std::fs::write(self.bin().join("answer"), text).unwrap();
        }

        fn go(&self) {
            std::fs::write(self.bin().join("go"), "").unwrap();
        }

        async fn ended(&self, id: AccountId) -> Outcome {
            tokio::time::timeout(WAIT, async {
                loop {
                    match self.sign_ins.outcome(id) {
                        Some(Outcome::Pending) => {}
                        Some(outcome) => return outcome,
                        None => panic!("the sign-in is not known"),
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the sign-in ends within the wait")
        }

        async fn shown(&self, terminal: TerminalId, wanted: &str) -> String {
            tokio::time::timeout(WAIT, async {
                loop {
                    let text = self
                        .terminals
                        .tail(terminal, 64 * 1024)
                        .await
                        .unwrap_or_default();
                    if text.contains(wanted) {
                        return text;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{wanted:?} is shown within the wait"))
        }

        fn records(&self) -> Vec<AccountRecord> {
            self.store.lock().unwrap().accounts().unwrap()
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        fn order(&self) -> Vec<IdentityKey> {
            self.settings()
                .accounts
                .providers
                .get(&Provider::Claude)
                .map(|held| held.order.clone())
                .unwrap_or_default()
        }

        fn removed(&self) -> Vec<IdentityKey> {
            self.settings()
                .accounts
                .providers
                .get(&Provider::Claude)
                .map(|held| held.removed.iter().cloned().collect())
                .unwrap_or_default()
        }

        fn write(&self, record: AccountRecord) -> u64 {
            let mut store = self.store.lock().unwrap();
            store
                .write_own_factory(self.me, FactoryBody::Account(record))
                .unwrap()
                .0
        }

        fn kept(&self, id: AccountId, email: &str, removed: bool) -> AccountRecord {
            let directory = self.accounts().join(id.to_string());
            std::fs::create_dir_all(&directory).unwrap();
            AccountRecord {
                kind: foundry_proto::factory::AccountKind::Subscription,
                id,
                owner: self.me,
                provider: Provider::Claude,
                identity: identity(email),
                email: email.into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed,
            }
        }

        async fn signed_in_as(&self, email: &str) -> (AccountId, Outcome) {
            self.answer(&signed_in(email));
            self.go();
            let (id, _) = self.sign_ins.start().await.unwrap();
            (id, self.ended(id).await)
        }
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        tokio::time::timeout(WAIT, async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} within the wait"));
    }

    #[test]
    fn each_outcome_answers_in_the_shape_the_web_reads() {
        let json = |outcome: Outcome| serde_json::to_value(outcome).unwrap();
        assert_eq!(
            json(Outcome::Pending),
            serde_json::json!({"state": "pending"})
        );
        assert_eq!(
            json(Outcome::SignedIn {
                email: "a@example.com".into(),
                plan: plan(),
            }),
            serde_json::json!({
                "state": "signed_in",
                "email": "a@example.com",
                "plan": {"subscription": "max", "tier": "default_claude_max_5x"},
            })
        );
        assert_eq!(
            json(Outcome::Duplicate {
                email: "a@example.com".into()
            }),
            serde_json::json!({"state": "duplicate", "email": "a@example.com"})
        );
        assert_eq!(
            json(Outcome::Failed {
                reason: "why".into()
            }),
            serde_json::json!({"state": "failed", "reason": "why"})
        );
    }

    #[tokio::test]
    async fn a_sign_in_makes_a_private_folder_and_holds_claude_auth_login_under_it() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        let dir = rig.accounts().join(id.to_string());
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        let seen = rig.bin().join("login-seen");
        until("the login runs", || seen.exists()).await;
        let seen = std::fs::read_to_string(&seen).unwrap();
        assert_eq!(seen, format!("auth login\n{}\n", dir.display()));
        assert!(rig.terminals.attach(terminal).await.is_ok());
        assert_eq!(rig.sign_ins.outcome(AccountId::random()), None);
        rig.go();
        rig.ended(id).await;
    }

    #[tokio::test]
    async fn the_terminal_says_which_account_is_signed_in_before_the_login_runs() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        let text = rig.shown(terminal, "login started").await;
        let said = text.find(WHICH_ACCOUNT).expect("the line is shown");
        assert!(said < text.find("login started").unwrap(), "{text}");
        rig.go();
        rig.ended(id).await;
    }

    #[tokio::test]
    async fn a_sign_in_that_ends_logged_in_writes_its_record_and_appends_the_identity() {
        let rig = Rig::new();
        let (id, outcome) = rig.signed_in_as("a@example.com").await;
        assert_eq!(
            outcome,
            Outcome::SignedIn {
                email: "a@example.com".into(),
                plan: plan(),
            }
        );
        let dir = rig.accounts().join(id.to_string());
        assert!(dir.is_dir());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        let record = &records[0];
        assert_eq!(record.id, id);
        assert_eq!(record.owner, rig.me);
        assert_eq!(record.provider, Provider::Claude);
        assert_eq!(record.identity, identity("a@example.com"));
        assert_eq!(record.email, "a@example.com");
        assert_eq!(record.plan, plan());
        assert_eq!(record.directory, dir.display().to_string());
        assert_eq!(record.status, AccountStatus::Ready);
        assert!(!record.removed && !record.default_login);
        assert_eq!(rig.order(), vec![identity("a@example.com")]);
    }

    #[tokio::test]
    async fn a_sign_in_that_ends_logged_out_writes_nothing_and_its_folder_goes() {
        let rig = Rig::new();
        rig.go();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        assert_eq!(
            rig.ended(id).await,
            Outcome::Failed {
                reason: NOT_SIGNED_IN.into()
            }
        );
        assert!(!rig.accounts().join(id.to_string()).exists());
        assert!(rig.records().is_empty());
        assert!(rig.order().is_empty());
    }

    #[tokio::test]
    async fn an_answer_with_no_identity_or_none_at_all_fails_with_the_unchecked_sentence() {
        for answer in [
            r#"{"loggedIn": true, "authMethod": "oauth_token", "orgId": "ORG"}"#.to_owned(),
            "not json".to_owned(),
        ] {
            let rig = Rig::new();
            rig.answer(&answer);
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            assert_eq!(
                rig.ended(id).await,
                Outcome::Failed {
                    reason: NOT_CHECKED.into()
                },
                "{answer}"
            );
            assert!(!rig.accounts().join(id.to_string()).exists(), "{answer}");
            assert!(rig.records().is_empty(), "{answer}");
        }
    }

    #[tokio::test]
    async fn a_second_sign_in_of_an_identity_held_here_is_a_duplicate_and_its_folder_goes() {
        let rig = Rig::new();
        let (first, _) = rig.signed_in_as("a@example.com").await;
        let version = rig
            .store
            .lock()
            .unwrap()
            .highest_factory_version(rig.me)
            .unwrap();
        let (second, outcome) = rig.signed_in_as("a@example.com").await;
        assert_eq!(
            outcome,
            Outcome::Duplicate {
                email: "a@example.com".into()
            }
        );
        assert!(rig.accounts().join(first.to_string()).is_dir());
        assert!(!rig.accounts().join(second.to_string()).exists());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].id, first);
        assert_eq!(
            rig.store
                .lock()
                .unwrap()
                .highest_factory_version(rig.me)
                .unwrap(),
            version
        );
    }

    mod a_lapsed_default_login {
        use foundry_proto::factory::AtLimit;
        use foundry_proto::ids::SessionId;

        use super::*;

        fn default_login(rig: &Rig, status: AccountStatus) -> AccountRecord {
            let directory = rig.bin().join("default");
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("transcript"), "kept").unwrap();
            let at_limit = (status == AccountStatus::AtLimit).then(|| AtLimit {
                session: SessionId::random(),
                name: "work".into(),
            });
            let record = AccountRecord {
                directory: directory.display().to_string(),
                default_login: true,
                status,
                at_limit,
                ..rig.kept(AccountId::random(), "a@example.com", false)
            };
            rig.write(record.clone());
            record
        }

        fn default_answers(rig: &Rig, answer: &str) {
            std::fs::write(rig.bin().join("default").join("status.json"), answer).unwrap();
        }

        #[tokio::test]
        async fn signed_in_again_moves_its_record_to_the_new_folder() {
            for (before, after) in [
                (AccountStatus::SignedOut, AccountStatus::Ready),
                (AccountStatus::Ready, AccountStatus::Ready),
                (AccountStatus::AtLimit, AccountStatus::AtLimit),
            ] {
                let rig = Rig::new();
                let held = default_login(&rig, before);

                let (new, outcome) = rig.signed_in_as("a@example.com").await;

                assert!(
                    matches!(&outcome, Outcome::SignedIn { email, .. } if email == "a@example.com"),
                    "{before:?}: {outcome:?}"
                );
                let folder = rig.accounts().join(new.to_string());
                let expected = AccountRecord {
                    directory: folder.display().to_string(),
                    default_login: false,
                    status: after,
                    plan: plan(),
                    ..held.clone()
                };
                assert_eq!(rig.records(), vec![expected], "{before:?}");
                assert_eq!(
                    std::fs::read_to_string(folder.join("status.json")).unwrap(),
                    signed_in("a@example.com")
                );
                assert!(!folder.join(SIGNING_IN).exists());
                assert_eq!(rig.order(), vec![identity("a@example.com")]);
                let old = Path::new(&held.directory);
                assert_eq!(
                    std::fs::read_to_string(old.join("transcript")).unwrap(),
                    "kept"
                );
                assert!(!old.join("status.json").exists());
            }
        }

        #[tokio::test]
        async fn its_new_folder_outlives_the_sweep() {
            let rig = Rig::new();
            default_login(&rig, AccountStatus::SignedOut);
            let (new, _) = rig.signed_in_as("a@example.com").await;

            sweep(&rig.accounts(), &rig.store);

            assert!(rig.accounts().join(new.to_string()).is_dir());
        }

        #[tokio::test]
        async fn that_still_works_or_cannot_be_read_keeps_its_record() {
            for answer in [signed_in("a@example.com"), "not json".to_owned()] {
                let rig = Rig::new();
                let held = default_login(&rig, AccountStatus::Ready);
                default_answers(&rig, &answer);

                let (new, outcome) = rig.signed_in_as("a@example.com").await;

                assert!(
                    matches!(&outcome, Outcome::Duplicate { email } if email == "a@example.com"),
                    "{answer}: {outcome:?}"
                );
                assert_eq!(rig.records(), vec![held], "{answer}");
                assert!(!rig.accounts().join(new.to_string()).exists());
            }
        }

        #[tokio::test]
        async fn listed_as_signed_out_moves_even_when_it_cannot_be_read() {
            let rig = Rig::new();
            default_login(&rig, AccountStatus::SignedOut);
            default_answers(&rig, "not json");

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert_eq!(rig.records()[0].status, AccountStatus::Ready);
        }

        #[tokio::test]
        async fn recorded_in_a_folder_that_is_no_longer_the_default_location_keeps_its_record() {
            for status in [AccountStatus::Ready, AccountStatus::SignedOut] {
                let rig = Rig::new();
                let held = AccountRecord {
                    default_login: true,
                    status,
                    ..rig.kept(AccountId::random(), "a@example.com", false)
                };
                rig.write(held.clone());

                let (_, outcome) = rig.signed_in_as("a@example.com").await;

                assert!(matches!(outcome, Outcome::Duplicate { .. }), "{outcome:?}");
                assert_eq!(rig.records(), vec![held], "{status:?}");
            }
        }

        #[tokio::test]
        async fn is_the_only_signed_out_account_that_moves() {
            let rig = Rig::new();
            let held = AccountRecord {
                status: AccountStatus::SignedOut,
                ..rig.kept(AccountId::random(), "a@example.com", false)
            };
            rig.write(held.clone());

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::Duplicate { .. }), "{outcome:?}");
            assert_eq!(rig.records(), vec![held]);
        }
    }

    #[tokio::test]
    async fn another_identity_signed_in_here_is_a_second_record_after_the_first_in_order() {
        let rig = Rig::new();
        rig.signed_in_as("a@example.com").await;
        let (_, outcome) = rig.signed_in_as("b@example.com").await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert_eq!(rig.records().len(), 2);
        assert_eq!(
            rig.order(),
            vec![identity("a@example.com"), identity("b@example.com")]
        );
    }

    #[tokio::test]
    async fn a_re_added_identity_reuses_its_removed_folder_and_leaves_the_removed_set() {
        let rig = Rig::new();
        let old = AccountId::random();
        let kept = rig.kept(old, "a@example.com", true);
        let before = rig.write(kept.clone());
        for edit in [
            Edit::AppendAccount {
                provider: Provider::Claude,
                identity: identity("a@example.com"),
            },
            Edit::RemoveAccount {
                provider: Provider::Claude,
                identity: identity("a@example.com"),
                removed: true,
                re_add: None,
            },
        ] {
            rig.coordinator.edit(edit).await.unwrap();
        }
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);

        let (new, outcome) = rig.signed_in_as("a@example.com").await;
        assert_eq!(
            outcome,
            Outcome::SignedIn {
                email: "a@example.com".into(),
                plan: plan(),
            }
        );
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert!(rig.accounts().join(old.to_string()).is_dir());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].id, old);
        assert!(!records[0].removed);
        assert_eq!(records[0].directory, kept.directory);
        assert_eq!(records[0].plan, plan());
        assert!(
            rig.store
                .lock()
                .unwrap()
                .highest_factory_version(rig.me)
                .unwrap()
                > Some(before)
        );
        assert!(rig.removed().is_empty());
        assert_eq!(rig.order(), vec![identity("a@example.com")]);
    }

    #[tokio::test]
    async fn the_sweep_deletes_only_the_folders_no_record_of_this_machine_names() {
        let rig = Rig::new();
        let (named, removed, stray) = (
            AccountId::random(),
            AccountId::random(),
            AccountId::random(),
        );
        rig.write(rig.kept(named, "a@example.com", false));
        rig.write(rig.kept(removed, "b@example.com", true));
        let stray = rig.accounts().join(stray.to_string());
        std::fs::create_dir_all(stray.join("inside")).unwrap();
        std::fs::write(stray.join("inside").join("file"), "x").unwrap();
        std::fs::write(stray.join(SIGNING_IN), "").unwrap();

        sweep(&rig.accounts(), &rig.store);

        assert!(rig.accounts().join(named.to_string()).is_dir());
        assert!(rig.accounts().join(removed.to_string()).is_dir());
        assert!(!stray.exists());
    }

    #[tokio::test]
    async fn the_sweep_of_a_machine_with_no_accounts_folder_does_nothing() {
        let rig = Rig::new();
        sweep(&rig.accounts(), &rig.store);
        assert!(!rig.accounts().exists());
    }

    #[tokio::test]
    async fn the_sign_in_terminal_is_dropped_when_it_ends_and_neither_its_output_nor_the_token_is_kept()
     {
        let logged = Logged::everywhere();
        let rig = Rig::new();
        rig.answer(&signed_in("a@example.com"));
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, CODE).await;
        rig.go();
        let outcome = rig.ended(id).await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(matches!(
            rig.terminals.attach(terminal).await,
            Err(TerminalError::Unknown(_))
        ));
        let mut kept = Vec::new();
        let mut walk = vec![rig.data.path().join("terminals")];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    kept.push((path, bytes));
                }
            }
        }
        for (path, bytes) in kept {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(CODE), "{} keeps the code", path.display());
            assert!(!text.contains(TOKEN), "{} keeps the token", path.display());
        }
        for record in rig.records() {
            let text = serde_json::to_string(&record).unwrap();
            assert!(!text.contains(TOKEN), "{text}");
        }
        assert!(!serde_json::to_string(&outcome).unwrap().contains(TOKEN));
        let log = logged.text();
        assert!(!log.contains(CODE), "the log holds the code");
        assert!(!log.contains(TOKEN), "the log holds the token");
    }

    mod a_machine_without_claude {
        use std::io::{Read as _, Write as _};

        use super::*;

        const FAILED: &str = "Claude could not be installed on this machine, so no account was added. Its terminal says why.";

        fn without_claude() -> Rig {
            let rig = Rig::new();
            std::fs::rename(rig.bin().join("claude"), rig.bin().join("away")).unwrap();
            rig
        }

        impl Rig {
            fn installs(&self, script: &str) {
                let bin = self.bin();
                std::fs::write(
                    self.data.path().join("install.sh"),
                    format!("bin='{}'\n{script}\n", bin.display()),
                )
                .unwrap();
            }

            fn installs_from(&mut self, url: &str) {
                self.sign_ins = SignIns::new(
                    self.me,
                    &self.data.path().join("home"),
                    vec![self.bin().join("claude").display().to_string()],
                    self.store.clone(),
                    self.terminals.clone(),
                    self.coordinator.clone(),
                )
                .with_installers(Installers::from(url));
            }

            fn folders(&self) -> Vec<PathBuf> {
                std::fs::read_dir(self.accounts())
                    .map(|found| found.map(|entry| entry.unwrap().path()).collect())
                    .unwrap_or_default()
            }

            fn assert_nothing_kept(&self) {
                assert_eq!(self.folders(), [] as [PathBuf; 0]);
                assert!(self.records().is_empty());
                assert!(self.order().is_empty());
                assert!(!self.bin().join("login-seen").exists());
            }

            async fn explains(&self, said: &str) {
                let (id, terminal) = self.sign_ins.start().await.unwrap();
                let text = self.shown(terminal, "Press Enter to close.").await;
                assert!(text.contains(said), "{text}");
                assert!(
                    text.contains("Claude could not be installed. Press Enter to close."),
                    "{text}"
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
                assert_eq!(self.sign_ins.outcome(id), Some(Outcome::Pending));

                self.terminals
                    .input(terminal, bytes::Bytes::from_static(b"\r"))
                    .await
                    .unwrap();

                let reason = FAILED.to_owned();
                assert_eq!(self.ended(id).await, Outcome::Failed { reason });
                self.assert_nothing_kept();
            }
        }

        #[tokio::test]
        async fn installs_it_in_the_same_terminal_and_then_signs_in() {
            let rig = without_claude();
            rig.installs(
                "[ -t 0 ] || echo 'nothing to answer with'\n\
                 env > \"$bin/installer-env\"\n\
                 echo 'the installer ran'\n\
                 mv \"$bin/away\" \"$bin/claude\"",
            );
            rig.answer(&signed_in("a@example.com"));

            let (id, terminal) = rig.sign_ins.start().await.unwrap();

            let text = rig.shown(terminal, "login started").await;
            let script = rig.data.path().join("install.sh");
            let first = format!(
                "Claude is not installed on this machine. Installing it from file://{}.",
                script.display()
            );
            let at: Vec<_> = [
                first.as_str(),
                "nothing to answer with",
                "the installer ran",
                WHICH_ACCOUNT,
                "login started",
            ]
            .map(|said| text.find(said).unwrap_or_else(|| panic!("{said}: {text}")))
            .into();
            assert!(at.is_sorted(), "{text}");
            let dir = rig.accounts().join(id.to_string());
            assert_eq!(
                std::fs::read_to_string(rig.bin().join("login-seen")).unwrap(),
                format!("auth login\n{}\n", dir.display())
            );
            let env = std::fs::read_to_string(rig.bin().join("installer-env")).unwrap();
            assert!(!env.contains("CLAUDE_CONFIG_DIR"), "{env}");
            rig.go();
            assert!(matches!(rig.ended(id).await, Outcome::SignedIn { .. }));
            assert_eq!(rig.folders(), [dir]);
        }

        #[tokio::test]
        async fn downloads_nothing_once_claude_is_there() {
            let rig = Rig::new();
            rig.installs("touch \"$bin/downloaded\"");

            let (id, terminal) = rig.sign_ins.start().await.unwrap();

            let text = rig.shown(terminal, "login started").await;
            assert!(text.starts_with(WHICH_ACCOUNT), "{text}");
            assert!(!rig.bin().join("downloaded").exists());
            rig.go();
            rig.ended(id).await;
        }

        #[tokio::test]
        async fn explains_an_installer_that_fails() {
            let rig = without_claude();
            rig.installs("echo 'no space left'\nmv \"$bin/away\" \"$bin/claude\"\nexit 7");
            rig.explains("no space left").await;
        }

        #[tokio::test]
        async fn explains_an_installer_that_installs_nothing() {
            let rig = without_claude();
            rig.installs("echo 'all done'");
            rig.explains("all done").await;
        }

        #[tokio::test]
        async fn explains_a_download_that_is_not_there() {
            without_claude().explains("curl: ").await;
        }

        #[tokio::test]
        async fn runs_nothing_of_a_download_that_is_cut_short() {
            let mut rig = without_claude();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/install.sh", listener.local_addr().unwrap());
            let ran = rig.bin().join("ran");
            let script = format!("touch '{}'\n", ran.display());
            let served = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                let length = script.len() + 100;
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{script}"
                )
                .unwrap();
            });
            rig.installs_from(&url);

            rig.explains("curl: ").await;

            served.join().unwrap();
            assert!(!ran.exists());
        }

        #[tokio::test]
        async fn runs_nothing_that_a_redirect_to_plain_http_leads_to() {
            let mut rig = without_claude();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/install.sh", listener.local_addr().unwrap());
            let ran = rig.bin().join("ran");
            let script = format!("touch '{}'\n", ran.display());
            let moved = format!(
                "HTTP/1.1 302 Found\r\nLocation: {url}?moved\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let served = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}",
                script.len()
            );
            std::thread::spawn(move || {
                for answer in [moved, served] {
                    let (mut stream, _) = listener.accept().unwrap();
                    let _ = stream.read(&mut [0; 4096]).unwrap();
                    stream.write_all(answer.as_bytes()).unwrap();
                }
            });
            rig.installs_from(&url);

            rig.explains("curl: ").await;

            assert!(!ran.exists());
        }

        #[tokio::test]
        async fn enter_pressed_during_the_install_does_not_close_the_explanation() {
            let rig = without_claude();
            rig.installs(
                "echo installing\nuntil [ -e \"$bin/typed\" ]; do sleep 0.1; done\necho 'no space left'\nexit 7",
            );
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "\ninstalling").await;
            let enter = || bytes::Bytes::from_static(b"\r");
            rig.terminals.input(terminal, enter()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
            std::fs::write(rig.bin().join("typed"), "").unwrap();

            rig.shown(terminal, "Press Enter to close.").await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));

            rig.terminals.input(terminal, enter()).await.unwrap();
            let reason = FAILED.to_owned();
            assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn a_cancel_during_the_install_closes_the_terminal_and_leaves_nothing() {
            let rig = without_claude();
            rig.installs("echo installing\nsleep 600");
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "\ninstalling").await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert!(rig.terminals.tail(terminal, 1024).await.is_err());
            let reason = NOT_SIGNED_IN.to_owned();
            assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn an_install_stopped_in_its_terminal_is_a_sign_in_that_ended() {
            let rig = without_claude();
            rig.installs("echo installing\nsleep 600");
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "\ninstalling").await;

            rig.terminals
                .input(terminal, bytes::Bytes::from_static(b"\x03"))
                .await
                .unwrap();

            let reason = NOT_SIGNED_IN.to_owned();
            assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn a_cancel_after_a_failed_install_leaves_nothing() {
            let rig = without_claude();
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "Press Enter to close.").await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            let reason = NOT_SIGNED_IN.to_owned();
            assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn the_limit_covers_the_install_and_the_sign_in_together() {
            for (script, reason) in [
                ("echo installing; sleep 600", TOO_LATE),
                ("sleep 1; mv \"$bin/away\" \"$bin/claude\"", TOO_LATE),
                ("exit 1", FAILED),
            ] {
                let mut rig = without_claude();
                rig.installs(script);
                rig.rebuilt(
                    rig.coordinator.clone(),
                    Timing {
                        deadline: Duration::from_secs(2),
                        ..Timing::DAEMON
                    },
                );

                let started = std::time::Instant::now();
                let (id, terminal) = rig.sign_ins.start().await.unwrap();

                let reason = reason.to_owned();
                assert_eq!(rig.ended(id).await, Outcome::Failed { reason }, "{script}");
                assert!(started.elapsed() < Duration::from_millis(2900), "{script}");
                assert!(rig.terminals.tail(terminal, 1024).await.is_err());
                assert_eq!(rig.folders(), [] as [PathBuf; 0], "{script}");
                assert!(rig.records().is_empty());
            }
        }
    }

    mod cancelled_sign_in {
        use super::*;

        fn not_signed_in() -> Outcome {
            Outcome::Failed {
                reason: NOT_SIGNED_IN.into(),
            }
        }

        #[tokio::test]
        async fn a_cancel_ends_the_terminal_and_leaves_no_folder_and_no_account() {
            let rig = Rig::new();
            rig.answer(&signed_in("me@example.com"));
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "login started").await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert!(rig.terminals.tail(terminal, 1024).await.is_err());
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.ended(id).await, not_signed_in());
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert!(!rig.accounts().join(id.to_string()).exists());
            assert!(rig.records().is_empty());
            assert!(rig.order().is_empty());
        }

        #[tokio::test]
        async fn a_cancel_while_the_login_is_checked_adds_no_account() {
            let rig = Rig::new();
            rig.answer(&signed_in("me@example.com"));
            std::fs::write(rig.bin().join("checking"), "").unwrap();
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            until("the login is checked", || {
                rig.bin().join("checked").exists()
            })
            .await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            std::fs::remove_file(rig.bin().join("checking")).unwrap();

            assert_eq!(rig.ended(id).await, not_signed_in());
            assert!(!rig.accounts().join(id.to_string()).exists());
            assert!(rig.records().is_empty());
            assert!(rig.order().is_empty());
        }

        #[tokio::test]
        async fn a_cancel_of_a_finished_sign_in_changes_nothing() {
            let rig = Rig::new();
            let (first, signed) = rig.signed_in_as("me@example.com").await;
            let (second, duplicate) = rig.signed_in_as("me@example.com").await;
            assert!(matches!(signed, Outcome::SignedIn { .. }), "{signed:?}");
            assert!(
                matches!(duplicate, Outcome::Duplicate { .. }),
                "{duplicate:?}"
            );
            let (records, order) = (rig.records(), rig.order());
            assert_eq!(records.len(), 1, "{records:?}");

            assert_eq!(rig.sign_ins.cancel(first).await, Cancelled::TooLate);
            assert_eq!(rig.sign_ins.cancel(second).await, Cancelled::TooLate);

            assert_eq!(rig.sign_ins.outcome(first), Some(signed));
            assert_eq!(rig.sign_ins.outcome(second), Some(duplicate));
            assert_eq!(rig.records(), records);
            assert_eq!(rig.order(), order);
            assert!(rig.accounts().join(first.to_string()).is_dir());
        }

        #[tokio::test]
        async fn a_cancel_of_a_failed_sign_in_keeps_its_reason() {
            let rig = Rig::new();
            let (id, failed) = {
                rig.answer("not json");
                rig.go();
                let (id, _) = rig.sign_ins.start().await.unwrap();
                (id, rig.ended(id).await)
            };
            assert_eq!(
                failed,
                Outcome::Failed {
                    reason: NOT_CHECKED.into()
                }
            );

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert_eq!(rig.sign_ins.outcome(id), Some(failed));
        }

        #[tokio::test]
        async fn a_cancel_of_an_unknown_sign_in_leaves_the_running_one_alone() {
            let rig = Rig::new();
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "login started").await;

            let unknown = rig.sign_ins.cancel(AccountId::random()).await;

            assert_eq!(unknown, Cancelled::Unknown);
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
            assert!(rig.terminals.tail(terminal, 1024).await.is_ok());
        }
    }

    mod sign_in_hardening {
        use std::collections::VecDeque;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use bytes::Bytes;
        use futures::stream;

        use super::*;
        use crate::store::Op;

        pub(super) struct Shut {
            pub(super) coordinator: Arc<Coordinator>,
            pub(super) open: AtomicBool,
            pub(super) tries: AtomicUsize,
        }

        impl Orders for Shut {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    self.tries.fetch_add(1, Ordering::SeqCst);
                    if !self.open.load(Ordering::SeqCst) {
                        return Err(CoordinatorError::NotLinked(MachineId::random()));
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        enum Step {
            Ends(Vec<Result<Bytes, TerminalError>>),
            Hangs,
            Fails(TerminalError),
        }

        struct Script {
            steps: Mutex<VecDeque<Step>>,
            seen: Mutex<Vec<&'static str>>,
        }

        impl Script {
            fn new(steps: Vec<Step>) -> Self {
                Self {
                    steps: Mutex::new(steps.into()),
                    seen: Mutex::new(Vec::new()),
                }
            }

            fn seen(&self) -> Vec<&'static str> {
                lock(&self.seen).clone()
            }
        }

        impl Watched for Script {
            fn attach(
                &self,
                _: TerminalId,
            ) -> BoxFuture<'_, Result<crate::terminals::Output, TerminalError>> {
                Box::pin(async move {
                    lock(&self.seen).push("attach");
                    let step = lock(&self.steps).pop_front();
                    match step.expect("every attach is scripted") {
                        Step::Ends(items) => Ok(stream::iter(items).boxed()),
                        Step::Hangs => Ok(stream::pending().boxed()),
                        Step::Fails(error) => Err(error),
                    }
                })
            }

            fn close(&self, _: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
                Box::pin(async move {
                    lock(&self.seen).push("close");
                    Ok(())
                })
            }
        }

        pub(super) fn quick() -> Timing {
            Timing {
                deadline: Duration::from_secs(60),
                kept: Duration::from_secs(3600),
                again: Duration::from_millis(50),
                settle: Duration::from_secs(60),
                recheck: Duration::from_millis(100),
                status: Duration::from_secs(10),
            }
        }

        fn chunk() -> Result<Bytes, TerminalError> {
            Ok(Bytes::from_static(b"Paste this code"))
        }

        #[tokio::test(start_paused = true)]
        async fn a_watcher_cut_off_attaches_again_and_closes_only_when_the_login_ends() {
            let terminal = TerminalId::random();
            let script = Script::new(vec![
                Step::Ends(vec![chunk(), Err(TerminalError::Detached(terminal))]),
                Step::Ends(vec![Err(TerminalError::Refused {
                    id: terminal,
                    reason: "busy".into(),
                })]),
                Step::Fails(TerminalError::NotConnected {
                    id: terminal,
                    source: io::Error::other("the socket did not answer"),
                }),
                Step::Fails(TerminalError::Refused {
                    id: terminal,
                    reason: "busy".into(),
                }),
                Step::Ends(vec![chunk()]),
            ]);
            assert_eq!(
                watch(&script, terminal, quick().deadline).await,
                Watch::Ended
            );
            assert_eq!(
                script.seen(),
                vec!["attach", "attach", "attach", "attach", "attach", "close"]
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_watcher_whose_terminal_is_gone_or_unknown_stops_and_closes_it() {
            let terminal = TerminalId::random();
            for gone in [
                TerminalError::Gone(terminal),
                TerminalError::Unknown(terminal),
            ] {
                let script = Script::new(vec![Step::Fails(gone)]);
                assert_eq!(
                    watch(&script, terminal, quick().deadline).await,
                    Watch::Ended
                );
                assert_eq!(script.seen(), vec!["attach", "close"]);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_login_not_finished_by_the_deadline_is_late_and_its_terminal_is_closed() {
            let terminal = TerminalId::random();
            let script = Script::new(vec![Step::Hangs]);
            let timing = Timing {
                deadline: Duration::from_secs(5),
                ..quick()
            };
            assert_eq!(watch(&script, terminal, timing.deadline).await, Watch::Late);
            assert_eq!(script.seen(), vec!["attach", "close"]);
        }

        #[tokio::test]
        async fn a_sign_in_not_finished_by_its_deadline_fails_closes_its_terminal_and_leaves_nothing()
         {
            let mut rig = Rig::new();
            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(
                orders,
                Timing {
                    deadline: Duration::from_secs(1),
                    ..quick()
                },
            );
            rig.answer(&signed_in("a@example.com"));
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            assert_eq!(
                rig.ended(id).await,
                Outcome::Failed {
                    reason: TOO_LATE.into()
                }
            );
            assert!(!rig.accounts().join(id.to_string()).exists());
            assert!(matches!(
                rig.terminals.attach(terminal).await,
                Err(TerminalError::Unknown(_))
            ));
            assert!(rig.records().is_empty());
            assert!(rig.order().is_empty());
        }

        #[tokio::test]
        async fn a_finished_outcome_is_forgotten_once_it_has_been_kept() {
            let mut rig = Rig::new();
            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(
                orders,
                Timing {
                    kept: Duration::from_millis(300),
                    ..quick()
                },
            );
            let (id, outcome) = rig.signed_in_as("a@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            until("the outcome is forgotten", || {
                rig.sign_ins.outcome(id).is_none()
            })
            .await;
        }

        #[tokio::test]
        async fn two_sign_ins_of_one_identity_at_once_end_in_one_record_and_one_duplicate() {
            let rig = Rig::new();
            rig.answer(&signed_in("a@example.com"));
            let (first, _) = rig.sign_ins.start().await.unwrap();
            let (second, _) = rig.sign_ins.start().await.unwrap();
            rig.go();
            let outcomes = [rig.ended(first).await, rig.ended(second).await];
            let signed = outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Outcome::SignedIn { .. }))
                .count();
            let duplicate = Outcome::Duplicate {
                email: "a@example.com".into(),
            };
            assert_eq!(signed, 1, "{outcomes:?}");
            assert!(outcomes.contains(&duplicate), "{outcomes:?}");
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            let folders: Vec<PathBuf> = std::fs::read_dir(rig.accounts())
                .unwrap()
                .flatten()
                .map(|entry| entry.path())
                .collect();
            assert_eq!(folders, vec![PathBuf::from(&records[0].directory)]);
            assert_eq!(rig.order(), vec![identity("a@example.com")]);
        }

        #[tokio::test]
        async fn a_re_added_identity_takes_the_fresh_login_into_its_kept_folder_and_is_ready() {
            let rig = Rig::new();
            let old = AccountId::random();
            let kept = AccountRecord {
                status: AccountStatus::SignedOut,
                ..rig.kept(old, "a@example.com", true)
            };
            let folder = PathBuf::from(&kept.directory);
            std::fs::write(folder.join("status.json"), r#"{"loggedIn": false}"#).unwrap();
            std::fs::create_dir_all(folder.join("projects")).unwrap();
            std::fs::write(folder.join("projects").join("transcript"), "kept").unwrap();
            rig.write(kept.clone());

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert_eq!(
                std::fs::read_to_string(folder.join("status.json")).unwrap(),
                signed_in("a@example.com")
            );
            assert_eq!(
                std::fs::read_to_string(folder.join("projects").join("transcript")).unwrap(),
                "kept"
            );
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert_eq!(records[0].id, old);
            assert_eq!(records[0].directory, kept.directory);
            assert_eq!(records[0].status, AccountStatus::Ready);
            assert!(!records[0].removed);
        }

        #[tokio::test]
        async fn the_sweep_keeps_a_folder_its_record_names_under_another_path() {
            let rig = Rig::new();
            let (moved, linked) = (AccountId::random(), AccountId::random());
            std::fs::create_dir_all(rig.accounts().join(moved.to_string())).unwrap();
            std::fs::create_dir_all(rig.accounts().join(linked.to_string())).unwrap();
            let link = rig.data.path().join("link");
            std::os::unix::fs::symlink(rig.accounts(), &link).unwrap();
            for (id, directory) in [
                (
                    moved,
                    PathBuf::from("/elsewhere/home/accounts").join(moved.to_string()),
                ),
                (linked, link.join(linked.to_string())),
            ] {
                rig.write(AccountRecord {
                    directory: directory.display().to_string(),
                    ..rig.kept(id, &format!("{id}@example.com"), false)
                });
            }

            for id in [moved, linked] {
                std::fs::write(rig.accounts().join(id.to_string()).join(SIGNING_IN), "").unwrap();
            }

            sweep(&rig.accounts(), &rig.store);

            assert!(rig.accounts().join(moved.to_string()).is_dir());
            assert!(rig.accounts().join(linked.to_string()).is_dir());
        }

        #[tokio::test]
        async fn a_record_that_cannot_be_written_fails_the_sign_in_and_its_folder_goes() {
            let rig = Rig::new();
            rig.answer(&signed_in("a@example.com"));
            let (id, _) = rig.sign_ins.start().await.unwrap();
            rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);
            rig.go();
            assert_eq!(
                rig.ended(id).await,
                Outcome::Failed {
                    reason: NOT_KEPT.into()
                }
            );
            assert!(!rig.accounts().join(id.to_string()).exists());
            assert!(rig.records().is_empty());
            assert!(rig.order().is_empty());
        }

        #[tokio::test]
        async fn order_edits_that_fail_are_tried_again_and_the_outcome_waits_for_them() {
            let mut rig = Rig::new();
            let old = AccountId::random();
            rig.write(rig.kept(old, "a@example.com", true));
            for edit in [
                Edit::AppendAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                },
                Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                    removed: true,
                    re_add: None,
                },
            ] {
                rig.coordinator.edit(edit).await.unwrap();
            }
            let shut = Arc::new(Shut {
                coordinator: rig.coordinator.clone(),
                open: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = shut.clone();
            rig.rebuilt(orders, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            until("the edit is tried twice", || {
                shut.tries.load(Ordering::SeqCst) >= 2
            })
            .await;
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);

            shut.open.store(true, Ordering::SeqCst);

            assert!(matches!(rig.ended(id).await, Outcome::SignedIn { .. }));
            assert!(rig.removed().is_empty());
            assert_eq!(rig.order(), vec![identity("a@example.com")]);
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
        }
    }

    mod sign_in_round_two {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use foundry_proto::factory::AtLimit;
        use foundry_proto::ids::SessionId;

        use super::sign_in_hardening::{Shut, quick};
        use super::*;

        struct Refusing {
            tries: AtomicUsize,
        }

        impl Orders for Refusing {
            fn edit(&self, _: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    self.tries.fetch_add(1, Ordering::SeqCst);
                    Err(CoordinatorError::Refused {
                        reason: "refused in this test".into(),
                        field: None,
                    })
                })
            }
        }

        fn mark(folder: &Path) {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(SIGNING_IN), "").unwrap();
        }

        pub(super) fn shut(rig: &Rig) -> Arc<Shut> {
            Arc::new(Shut {
                coordinator: rig.coordinator.clone(),
                open: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            })
        }

        pub(super) async fn listed_then_removed(rig: &Rig, email: &str) {
            for edit in [
                Edit::AppendAccount {
                    provider: Provider::Claude,
                    identity: identity(email),
                },
                Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity(email),
                    removed: true,
                    re_add: None,
                },
            ] {
                rig.coordinator.edit(edit).await.unwrap();
            }
        }

        #[tokio::test]
        async fn a_sign_in_folder_is_marked_while_the_login_runs_and_unmarked_once_its_record_is_written()
         {
            let rig = Rig::new();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            let dir = rig.accounts().join(id.to_string());
            assert!(dir.join(SIGNING_IN).is_file());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let outcome = rig.ended(id).await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(dir.is_dir());
            assert!(!dir.join(SIGNING_IN).exists());
        }

        #[tokio::test]
        async fn the_sweep_keeps_every_folder_no_sign_in_marked_even_with_no_records() {
            let rig = Rig::new();
            let (first, second) = (AccountId::random(), AccountId::random());
            for id in [first, second] {
                let folder = rig.accounts().join(id.to_string());
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join(".credentials.json"), "kept").unwrap();
            }
            assert!(rig.records().is_empty());

            sweep(&rig.accounts(), &rig.store);

            for id in [first, second] {
                let folder = rig.accounts().join(id.to_string());
                assert_eq!(
                    std::fs::read_to_string(folder.join(".credentials.json")).unwrap(),
                    "kept"
                );
            }
        }

        #[tokio::test]
        async fn the_sweep_keeps_a_marked_folder_a_record_of_another_machine_names() {
            let rig = Rig::new();
            let (other, id) = (MachineId::random(), AccountId::random());
            let record = AccountRecord {
                owner: other,
                ..rig.kept(id, "a@example.com", false)
            };
            mark(&PathBuf::from(&record.directory));
            rig.store
                .lock()
                .unwrap()
                .write_own_factory(other, FactoryBody::Account(record))
                .unwrap();

            sweep(&rig.accounts(), &rig.store);

            assert!(rig.accounts().join(id.to_string()).is_dir());
        }

        #[tokio::test]
        async fn the_sweep_keeps_every_marked_folder_when_the_records_cannot_be_read() {
            let rig = Rig::new();
            let (first, second) = (AccountId::random(), AccountId::random());
            for id in [first, second] {
                mark(&rig.accounts().join(id.to_string()));
            }
            rusqlite::Connection::open(rig.data.path().join("foundry.db"))
                .unwrap()
                .execute_batch("ALTER TABLE factory_records RENAME TO factory_records_gone")
                .unwrap();
            assert!(rig.store.lock().unwrap().accounts().is_err());

            sweep(&rig.accounts(), &rig.store);

            for id in [first, second] {
                assert!(rig.accounts().join(id.to_string()).is_dir());
            }
        }

        #[tokio::test]
        async fn an_order_edit_refused_for_good_is_not_tried_again_and_the_sign_in_ends_signed_in()
        {
            let mut rig = Rig::new();
            let refusing = Arc::new(Refusing {
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = refusing.clone();
            rig.rebuilt(orders, quick());
            let (id, outcome) = rig.signed_in_as("a@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert_eq!(rig.records().len(), 1);
            tokio::time::sleep(quick().again * 6).await;
            assert_eq!(refusing.tries.load(Ordering::SeqCst), 1);
            assert!(!rig.accounts().join(id.to_string()).join(ADDING).exists());
        }

        #[tokio::test]
        async fn a_sign_in_whose_order_edits_never_land_ends_signed_in_once_it_has_waited_to_settle()
         {
            let mut rig = Rig::new();
            let shut = shut(&rig);
            let orders: Arc<dyn Orders> = shut.clone();
            rig.rebuilt(
                orders,
                Timing {
                    settle: Duration::from_millis(400),
                    ..quick()
                },
            );
            let (_, outcome) = rig.signed_in_as("a@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(shut.tries.load(Ordering::SeqCst) >= 2);
            assert_eq!(rig.records().len(), 1);
            assert!(rig.order().is_empty());
        }

        #[tokio::test]
        async fn a_re_added_identity_whose_record_names_a_moved_home_takes_the_login_into_the_folder_here()
         {
            let rig = Rig::new();
            let old = AccountId::random();
            let stale = PathBuf::from("/elsewhere/home/accounts").join(old.to_string());
            let kept = AccountRecord {
                directory: stale.display().to_string(),
                ..rig.kept(old, "a@example.com", true)
            };
            let folder = rig.accounts().join(old.to_string());
            std::fs::write(folder.join("transcript"), "kept").unwrap();
            rig.write(kept);

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert!(!Path::new("/elsewhere").exists());
            assert_eq!(
                std::fs::read_to_string(folder.join("status.json")).unwrap(),
                signed_in("a@example.com")
            );
            assert_eq!(
                std::fs::read_to_string(folder.join("transcript")).unwrap(),
                "kept"
            );
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert_eq!(records[0].directory, folder.display().to_string());
            assert!(!records[0].removed);
        }

        #[tokio::test]
        async fn a_re_add_whose_kept_folder_cannot_take_the_login_fails_and_the_account_stays_removed()
         {
            let rig = Rig::new();
            let old = AccountId::random();
            let kept = rig.kept(old, "a@example.com", true);
            let folder = PathBuf::from(&kept.directory);
            std::fs::remove_dir(&folder).unwrap();
            std::fs::write(&folder, "not a folder").unwrap();
            rig.write(kept);
            listed_then_removed(&rig, "a@example.com").await;

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(
                outcome,
                Outcome::Failed {
                    reason: NOT_KEPT.into()
                }
            );
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert_eq!(std::fs::read_to_string(&folder).unwrap(), "not a folder");
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].removed);
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        }

        #[tokio::test]
        async fn a_re_add_whose_kept_folder_is_gone_puts_the_login_back_in_a_private_folder_in_its_place()
         {
            let rig = Rig::new();
            let old = AccountId::random();
            let kept = rig.kept(old, "a@example.com", true);
            let folder = PathBuf::from(&kept.directory);
            std::fs::remove_dir(&folder).unwrap();
            rig.write(kept);

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert_eq!(
                std::fs::read_to_string(folder.join("status.json")).unwrap(),
                signed_in("a@example.com")
            );
            let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
            assert!(!folder.join(SIGNING_IN).exists());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert_eq!(records[0].directory, folder.display().to_string());
            assert!(!records[0].removed);
        }

        #[tokio::test]
        async fn a_re_added_identity_at_its_limit_stays_at_its_limit() {
            let rig = Rig::new();
            let old = AccountId::random();
            let limit = AtLimit {
                session: SessionId::random(),
                name: "session".into(),
            };
            rig.write(AccountRecord {
                status: AccountStatus::AtLimit,
                at_limit: Some(limit.clone()),
                ..rig.kept(old, "a@example.com", true)
            });

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert_eq!(records[0].status, AccountStatus::AtLimit);
            assert_eq!(records[0].at_limit, Some(limit));
            assert!(!records[0].removed);
        }
    }

    mod order_keeper {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::sign_in_hardening::quick;
        use super::sign_in_round_two::{listed_then_removed, shut};
        use super::*;

        struct Refuses {
            coordinator: Arc<Coordinator>,
            refused: IdentityKey,
            tries: AtomicUsize,
        }

        impl Orders for Refuses {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    let (Edit::AppendAccount { identity, .. }
                    | Edit::RemoveAccount { identity, .. }) = &edit
                    else {
                        panic!("{edit:?} is not an edit a sign-in sends");
                    };
                    if *identity == self.refused {
                        self.tries.fetch_add(1, Ordering::SeqCst);
                        return Err(CoordinatorError::Refused {
                            reason: "refused in this test".into(),
                            field: None,
                        });
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        fn refuses(rig: &Rig, email: &str) -> Arc<Refuses> {
            Arc::new(Refuses {
                coordinator: rig.coordinator.clone(),
                refused: identity(email),
                tries: AtomicUsize::new(0),
            })
        }

        #[tokio::test]
        async fn a_removal_made_after_a_re_add_that_could_not_leave_the_removed_set_is_kept_when_the_link_opens()
         {
            let mut rig = Rig::new();
            let old = AccountId::random();
            rig.write(rig.kept(old, "a@example.com", true));
            listed_then_removed(&rig, "a@example.com").await;
            let shut = shut(&rig);
            let orders: Arc<dyn Orders> = shut.clone();
            rig.rebuilt(
                orders,
                Timing {
                    settle: Duration::from_millis(300),
                    ..quick()
                },
            );

            let (new, outcome) = rig.signed_in_as("a@example.com").await;
            rig.coordinator
                .edit(Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                    removed: true,
                    re_add: None,
                })
                .await
                .unwrap();
            opened(&mut rig, quick());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            assert_eq!(
                outcome,
                Outcome::Failed {
                    reason: NOT_KEPT.into()
                }
            );
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert!(pending(&rig.accounts().join(old.to_string())).is_empty());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].removed);
        }

        #[tokio::test]
        async fn a_re_add_refused_its_way_out_of_the_removed_set_fails_once_and_the_account_stays_removed()
         {
            let mut rig = Rig::new();
            let old = AccountId::random();
            rig.write(rig.kept(old, "a@example.com", true));
            listed_then_removed(&rig, "a@example.com").await;
            let refuses = refuses(&rig, "a@example.com");
            let orders: Arc<dyn Orders> = refuses.clone();
            rig.rebuilt(orders, quick());

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(
                outcome,
                Outcome::Failed {
                    reason: NOT_KEPT.into()
                }
            );
            assert!(!rig.accounts().join(new.to_string()).exists());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            assert_eq!(refuses.tries.load(Ordering::SeqCst), 1);
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            assert!(pending(&rig.accounts().join(old.to_string())).is_empty());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].removed);
        }

        #[tokio::test]
        async fn the_order_keeper_drops_an_edit_the_coordinator_refuses_and_still_sends_the_next() {
            let mut rig = Rig::new();
            let mut folders = Vec::new();
            for email in ["a@example.com", "b@example.com"] {
                let record = rig.kept(AccountId::random(), email, false);
                let folder = PathBuf::from(&record.directory);
                std::fs::write(folder.join(ADDING), "").unwrap();
                rig.write(record);
                folders.push(folder);
            }
            let refuses = refuses(&rig, "a@example.com");
            let orders: Arc<dyn Orders> = refuses.clone();
            rig.rebuilt(orders, quick());

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper appends the account that is not refused", || {
                rig.order() == vec![identity("b@example.com")]
            })
            .await;
            until("the keeper clears both folders", || {
                folders.iter().all(|folder| pending(folder).is_empty())
            })
            .await;
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            assert_eq!(refuses.tries.load(Ordering::SeqCst), 1);
            assert_eq!(rig.order(), vec![identity("b@example.com")]);
        }

        fn opened(rig: &mut Rig, timing: Timing) {
            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(orders, timing);
        }

        fn pending(folder: &Path) -> Vec<&'static str> {
            [ADDING]
                .into_iter()
                .filter(|name| folder.join(name).exists())
                .collect()
        }

        #[tokio::test]
        async fn the_order_keeper_leaves_a_person_s_removal_and_order_as_they_set_them() {
            let mut rig = Rig::new();
            for email in ["a@example.com", "b@example.com"] {
                rig.coordinator
                    .edit(Edit::AppendAccount {
                        provider: Provider::Claude,
                        identity: identity(email),
                    })
                    .await
                    .unwrap();
            }
            rig.write(rig.kept(AccountId::random(), "a@example.com", false));
            rig.write(rig.kept(AccountId::random(), "b@example.com", false));
            rig.coordinator
                .edit(Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                    removed: true,
                    re_add: None,
                })
                .await
                .unwrap();
            rig.coordinator
                .edit(Edit::SetAccountOrder {
                    provider: Provider::Claude,
                    order: vec![identity("a@example.com")],
                })
                .await
                .unwrap();
            opened(&mut rig, quick());

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            assert_eq!(rig.order(), vec![identity("a@example.com")]);
        }

        #[tokio::test]
        async fn a_sign_in_whose_order_edits_landed_leaves_nothing_for_the_order_keeper() {
            let mut rig = Rig::new();
            opened(&mut rig, quick());
            let old = AccountId::random();
            rig.write(rig.kept(old, "b@example.com", true));
            listed_then_removed(&rig, "b@example.com").await;

            let (new, outcome) = rig.signed_in_as("a@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            let (_, outcome) = rig.signed_in_as("b@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");

            assert!(pending(&rig.accounts().join(new.to_string())).is_empty());
            assert!(pending(&rig.accounts().join(old.to_string())).is_empty());
            assert!(rig.removed().is_empty());
        }

        #[tokio::test]
        async fn edits_a_sign_in_could_not_send_are_sent_by_the_order_keeper_after_a_restart() {
            let mut rig = Rig::new();
            let shut = shut(&rig);
            let orders: Arc<dyn Orders> = shut.clone();
            rig.rebuilt(
                orders,
                Timing {
                    settle: Duration::from_millis(300),
                    ..quick()
                },
            );
            let mut folders = Vec::new();
            for email in ["a@example.com", "b@example.com"] {
                let (id, outcome) = rig.signed_in_as(email).await;
                assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
                folders.push(rig.accounts().join(id.to_string()));
            }
            for folder in &folders {
                assert_eq!(pending(folder), vec![ADDING]);
            }
            assert!(rig.order().is_empty());

            opened(&mut rig, quick());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper sends the edits the sign-ins left", || {
                rig.order().len() == 2
            })
            .await;
            until("the keeper clears what it sent", || {
                folders.iter().all(|folder| pending(folder).is_empty())
            })
            .await;
            keeper.abort();

            let mut order = rig.order();
            order.sort();
            assert_eq!(
                order,
                vec![identity("a@example.com"), identity("b@example.com")]
            );
            assert!(rig.removed().is_empty());
        }
    }

    mod re_add_off_the_lock {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use foundry_proto::factory::FactoryRecord;

        use super::sign_in_hardening::quick;
        use super::sign_in_round_two::listed_then_removed;
        use super::*;
        use crate::store::Op;

        fn named(edit: &Edit) -> &IdentityKey {
            let (Edit::AppendAccount { identity, .. } | Edit::RemoveAccount { identity, .. }) =
                edit
            else {
                panic!("{edit:?} is not an edit a sign-in sends");
            };
            identity
        }

        pub(super) struct Stalls {
            coordinator: Arc<Coordinator>,
            stalled: IdentityKey,
            pub(super) open: AtomicBool,
            pub(super) tries: AtomicUsize,
        }

        impl Orders for Stalls {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if *named(&edit) == self.stalled && !self.open.load(Ordering::SeqCst) {
                        self.tries.fetch_add(1, Ordering::SeqCst);
                        return Err(CoordinatorError::NotLinked(MachineId::random()));
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        pub(super) fn stalls(rig: &Rig, email: &str) -> Arc<Stalls> {
            Arc::new(Stalls {
                coordinator: rig.coordinator.clone(),
                stalled: identity(email),
                open: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            })
        }

        struct Unanswered {
            coordinator: Arc<Coordinator>,
        }

        impl Orders for Unanswered {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                        self.coordinator.edit(edit).await.unwrap();
                        return Err(CoordinatorError::NoAnswer {
                            acting: MachineId::random(),
                        });
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        struct NotYetUpgraded {
            coordinator: Arc<Coordinator>,
            upgraded: AtomicBool,
            tries: AtomicUsize,
        }

        impl Orders for NotYetUpgraded {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if !self.upgraded.load(Ordering::SeqCst) {
                        self.tries.fetch_add(1, Ordering::SeqCst);
                        return Err(CoordinatorError::Older {
                            acting: MachineId::random(),
                            speaks: 1,
                        });
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        struct OlderAtRemoves {
            coordinator: Arc<Coordinator>,
            upgraded: AtomicBool,
            tries: AtomicUsize,
        }

        impl Orders for OlderAtRemoves {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    let conditional = matches!(
                        edit,
                        Edit::RemoveAccount {
                            removed: true,
                            re_add: Some(_),
                            ..
                        }
                    );
                    if conditional && !self.upgraded.load(Ordering::SeqCst) {
                        self.tries.fetch_add(1, Ordering::SeqCst);
                        return Err(CoordinatorError::Older {
                            acting: MachineId::random(),
                            speaks: foundry_proto::messages::RE_ADDS_SINCE - 1,
                        });
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        pub(super) fn not_kept() -> Outcome {
            Outcome::Failed {
                reason: NOT_KEPT.into(),
            }
        }

        pub(super) async fn removed_here(rig: &Rig, email: &str) -> AccountId {
            let old = AccountId::random();
            rig.write(rig.kept(old, email, true));
            listed_then_removed(rig, email).await;
            old
        }

        pub(super) fn still_removed(rig: &Rig, old: AccountId) {
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].removed);
            assert!(!rig.accounts().join(old.to_string()).join(ADDING).exists());
        }

        #[tokio::test]
        async fn a_re_add_whose_record_cannot_be_written_puts_the_identity_back_in_the_removed_set()
        {
            let rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            rig.answer(&signed_in("a@example.com"));
            let (new, _) = rig.sign_ins.start().await.unwrap();
            rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);
            rig.go();

            assert_eq!(rig.ended(new).await, not_kept());
            assert!(!rig.accounts().join(new.to_string()).exists());
            still_removed(&rig, old);
        }

        #[tokio::test]
        async fn a_re_add_whose_un_remove_landed_unanswered_is_put_back_and_fails() {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let orders: Arc<dyn Orders> = Arc::new(Unanswered {
                coordinator: rig.coordinator.clone(),
            });
            rig.rebuilt(
                orders,
                Timing {
                    settle: Duration::from_millis(300),
                    ..quick()
                },
            );

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert!(!rig.accounts().join(new.to_string()).exists());
            still_removed(&rig, old);
        }

        #[tokio::test]
        async fn another_sign_in_ends_while_a_re_add_waits_on_its_un_remove() {
            let mut rig = Rig::new();
            removed_here(&rig, "a@example.com").await;
            let stalls = stalls(&rig, "a@example.com");
            let orders: Arc<dyn Orders> = stalls.clone();
            rig.rebuilt(orders, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (re_add, _) = rig.sign_ins.start().await.unwrap();
            until("the re-add sends its un-remove", || {
                stalls.tries.load(Ordering::SeqCst) >= 1
            })
            .await;

            let (other, outcome) = rig.signed_in_as("b@example.com").await;

            assert!(
                matches!(&outcome, Outcome::SignedIn { email, .. } if email == "b@example.com"),
                "{outcome:?}"
            );
            assert!(rig.accounts().join(other.to_string()).is_dir());
            assert_eq!(rig.sign_ins.outcome(re_add), Some(Outcome::Pending));
            stalls.open.store(true, Ordering::SeqCst);
            let outcome = rig.ended(re_add).await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(rig.removed().is_empty());
            assert_eq!(rig.records().iter().filter(|r| !r.removed).count(), 2);
        }

        #[tokio::test]
        async fn a_second_sign_in_of_an_identity_being_re_added_is_a_duplicate() {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let stalls = stalls(&rig, "a@example.com");
            let orders: Arc<dyn Orders> = stalls.clone();
            rig.rebuilt(orders, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (first, _) = rig.sign_ins.start().await.unwrap();
            until("the re-add sends its un-remove", || {
                stalls.tries.load(Ordering::SeqCst) >= 1
            })
            .await;

            let (second, _) = rig.sign_ins.start().await.unwrap();

            assert_eq!(
                rig.ended(second).await,
                Outcome::Duplicate {
                    email: "a@example.com".into()
                }
            );
            assert!(!rig.accounts().join(second.to_string()).exists());
            stalls.open.store(true, Ordering::SeqCst);
            let outcome = rig.ended(first).await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert_eq!(records[0].id, old);
        }

        struct LostAnswer {
            coordinator: Arc<Coordinator>,
            open: AtomicBool,
            tries: AtomicUsize,
        }

        impl Orders for LostAnswer {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    match edit {
                        Edit::RemoveAccount { removed: false, .. } => {
                            self.coordinator.edit(edit).await.unwrap();
                            Err(CoordinatorError::NoAnswer {
                                acting: MachineId::random(),
                            })
                        }
                        Edit::RemoveAccount { removed: true, .. }
                            if !self.open.load(Ordering::SeqCst) =>
                        {
                            self.tries.fetch_add(1, Ordering::SeqCst);
                            Err(CoordinatorError::NotLinked(MachineId::random()))
                        }
                        edit => self.coordinator.edit(edit).await.map(|_| ()),
                    }
                })
            }
        }

        pub(super) fn re_removal(rig: &Rig, old: AccountId) -> PathBuf {
            rig.accounts().join(old.to_string()).join(REMOVING)
        }

        async fn put_back_lost(rig: &mut Rig) -> (AccountId, Arc<LostAnswer>) {
            let old = removed_here(rig, "a@example.com").await;
            let lost = Arc::new(LostAnswer {
                coordinator: rig.coordinator.clone(),
                open: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = lost.clone();
            rig.rebuilt(
                orders,
                Timing {
                    settle: Duration::from_millis(300),
                    ..quick()
                },
            );
            let (new, outcome) = rig.signed_in_as("a@example.com").await;
            assert_eq!(outcome, not_kept());
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert!(rig.removed().is_empty());
            (old, lost)
        }

        fn opened(rig: &mut Rig) {
            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(orders, quick());
        }

        #[tokio::test]
        async fn a_put_back_that_cannot_land_is_owed_and_the_order_keeper_sends_it_until_it_lands()
        {
            let mut rig = Rig::new();
            let (old, lost) = put_back_lost(&mut rig).await;
            let owed = re_removal(&rig, old);
            assert!(owed.exists());

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            let before = lost.tries.load(Ordering::SeqCst);
            until("the keeper tries the owed re-removal", || {
                lost.tries.load(Ordering::SeqCst) >= before + 2
            })
            .await;
            assert!(owed.exists());
            assert!(rig.removed().is_empty());

            lost.open.store(true, Ordering::SeqCst);
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || !owed.exists()).await;
            keeper.abort();
            still_removed(&rig, old);
        }

        #[tokio::test]
        async fn an_identity_signed_in_again_after_a_put_back_that_could_not_land_stays_added() {
            let mut rig = Rig::new();
            let (old, _) = put_back_lost(&mut rig).await;
            opened(&mut rig);

            let (_, outcome) = rig.signed_in_as("a@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert_eq!(records[0].id, old);
            assert!(rig.removed().is_empty());
            assert!(!re_removal(&rig, old).exists());
        }

        #[tokio::test]
        async fn the_order_keeper_does_not_remove_an_identity_another_machine_re_added() {
            let mut rig = Rig::new();
            let (old, _) = put_back_lost(&mut rig).await;
            let other = MachineId::random();
            let elsewhere = AccountRecord {
                id: AccountId::random(),
                owner: other,
                removed: false,
                ..rig.kept(AccountId::random(), "a@example.com", false)
            };
            rig.store
                .lock()
                .unwrap()
                .apply_factory(
                    &FactoryRecord {
                        owner: other,
                        version: 1,
                        body: FactoryBody::Account(elsewhere),
                    },
                    other,
                )
                .unwrap();
            opened(&mut rig);

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            assert!(rig.removed().is_empty());
            assert!(!re_removal(&rig, old).exists());
        }

        #[tokio::test]
        async fn the_order_keeper_does_not_remove_an_identity_re_added_since_before_its_record_arrives()
         {
            let mut rig = Rig::new();
            let (old, _) = put_back_lost(&mut rig).await;
            rig.coordinator
                .edit(Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                    removed: false,
                    re_add: Some(foundry_proto::settings::ReAddId::random()),
                })
                .await
                .unwrap();
            opened(&mut rig);

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper clears what it owed", || {
                !re_removal(&rig, old).exists()
            })
            .await;
            keeper.abort();

            assert!(rig.removed().is_empty());
            assert!(rig.records().iter().all(|record| record.removed));
        }

        #[tokio::test]
        async fn an_owed_re_removal_with_no_id_in_its_marker_is_sent_unconditionally() {
            let mut rig = Rig::new();
            let (old, _) = put_back_lost(&mut rig).await;
            rig.coordinator
                .edit(Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                    removed: false,
                    re_add: Some(foundry_proto::settings::ReAddId::random()),
                })
                .await
                .unwrap();
            std::fs::write(re_removal(&rig, old), "").unwrap();
            opened(&mut rig);

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper clears what it owed", || {
                !re_removal(&rig, old).exists()
            })
            .await;
            keeper.abort();

            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        }

        #[tokio::test]
        async fn an_owed_re_removal_an_older_coordinator_answers_older_stays_owed() {
            let mut rig = Rig::new();
            let (old, _) = put_back_lost(&mut rig).await;
            let older = Arc::new(OlderAtRemoves {
                coordinator: rig.coordinator.clone(),
                upgraded: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = older.clone();
            rig.rebuilt(orders, quick());

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper meets the older coordinator twice", || {
                older.tries.load(Ordering::SeqCst) >= 2
            })
            .await;
            assert!(re_removal(&rig, old).exists());
            assert!(rig.removed().is_empty());

            older.upgraded.store(true, Ordering::SeqCst);
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || {
                !re_removal(&rig, old).exists()
            })
            .await;
            keeper.abort();
        }

        #[tokio::test]
        async fn a_re_add_that_failed_can_be_signed_in_again_and_brings_back_the_kept_record() {
            let rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            rig.answer(&signed_in("a@example.com"));
            let (failed, _) = rig.sign_ins.start().await.unwrap();
            rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);
            rig.go();
            assert_eq!(rig.ended(failed).await, not_kept());
            still_removed(&rig, old);

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(
                matches!(&outcome, Outcome::SignedIn { email, .. } if email == "a@example.com"),
                "{outcome:?}"
            );
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert_eq!(records[0].id, old);
            assert!(rig.removed().is_empty());
        }

        struct CutOff {
            coordinator: Arc<Coordinator>,
        }

        impl Orders for CutOff {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                        self.coordinator.edit(edit).await.unwrap();
                        return std::future::pending().await;
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        #[tokio::test]
        async fn a_re_add_cut_off_after_its_un_remove_landed_leaves_a_re_removal_the_keeper_sends()
        {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let orders: Arc<dyn Orders> = Arc::new(CutOff {
                coordinator: rig.coordinator.clone(),
            });
            rig.rebuilt(orders, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            rig.sign_ins.start().await.unwrap();
            until("the re-add's un-remove lands", || rig.removed().is_empty()).await;

            opened(&mut rig);
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || {
                !re_removal(&rig, old).exists()
            })
            .await;
            keeper.abort();
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].removed);
        }

        #[tokio::test]
        async fn a_re_add_an_older_coordinator_refuses_leaves_an_owed_re_removal_owed() {
            let mut rig = Rig::new();
            let (old, _) = put_back_lost(&mut rig).await;
            let older = Arc::new(NotYetUpgraded {
                coordinator: rig.coordinator.clone(),
                upgraded: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = older.clone();
            rig.rebuilt(orders, quick());

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            let owed = re_removal(&rig, old);
            assert!(owed.exists());
            older.upgraded.store(true, Ordering::SeqCst);
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || !owed.exists()).await;
            keeper.abort();
            still_removed(&rig, old);
        }

        struct PutBackRefused {
            coordinator: Arc<Coordinator>,
            refused: AtomicBool,
            tries: AtomicUsize,
        }

        impl Orders for PutBackRefused {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    match edit {
                        Edit::RemoveAccount { removed: false, .. } => {
                            self.coordinator.edit(edit).await.unwrap();
                            Err(CoordinatorError::NoAnswer {
                                acting: MachineId::random(),
                            })
                        }
                        Edit::RemoveAccount { removed: true, .. } => {
                            self.tries.fetch_add(1, Ordering::SeqCst);
                            if self.refused.load(Ordering::SeqCst) {
                                return Err(CoordinatorError::Refused {
                                    reason: "refused in this test".into(),
                                    field: None,
                                });
                            }
                            Err(CoordinatorError::Older {
                                acting: MachineId::random(),
                                speaks: 1,
                            })
                        }
                        edit => self.coordinator.edit(edit).await.map(|_| ()),
                    }
                })
            }
        }

        #[tokio::test]
        async fn a_put_back_answered_older_is_owed_kept_while_older_and_dropped_once_refused() {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let answers = Arc::new(PutBackRefused {
                coordinator: rig.coordinator.clone(),
                refused: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = answers.clone();
            rig.rebuilt(
                orders,
                Timing {
                    settle: Duration::from_millis(300),
                    ..quick()
                },
            );

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(answers.tries.load(Ordering::SeqCst), 1);
            let owed = re_removal(&rig, old);
            assert!(owed.exists());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper meets the older coordinator", || {
                answers.tries.load(Ordering::SeqCst) >= 3
            })
            .await;
            assert!(owed.exists());

            answers.refused.store(true, Ordering::SeqCst);
            until("the keeper drops what was refused", || !owed.exists()).await;
            let tries = answers.tries.load(Ordering::SeqCst);
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();
            assert_eq!(answers.tries.load(Ordering::SeqCst), tries);
            assert!(rig.removed().is_empty());
        }

        struct Gated {
            coordinator: Arc<Coordinator>,
            gate: tokio::sync::Semaphore,
            entered: AtomicBool,
            landed: Mutex<Vec<bool>>,
        }

        impl Orders for Gated {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    let un_removes = match edit {
                        Edit::RemoveAccount { removed, .. } => Some(removed),
                        _ => None,
                    };
                    if un_removes == Some(true) {
                        self.entered.store(true, Ordering::SeqCst);
                        drop(self.gate.acquire().await.unwrap());
                    }
                    let answer = self.coordinator.edit(edit).await.map(|_| ());
                    if let Some(removed) = un_removes {
                        self.landed.lock().unwrap().push(removed);
                    }
                    answer
                })
            }
        }

        fn gated(rig: &Rig) -> Arc<Gated> {
            Arc::new(Gated {
                coordinator: rig.coordinator.clone(),
                gate: tokio::sync::Semaphore::new(0),
                entered: AtomicBool::new(false),
                landed: Mutex::new(Vec::new()),
            })
        }

        async fn owed_here(rig: &Rig) -> AccountId {
            let old = removed_here(rig, "a@example.com").await;
            std::fs::write(re_removal(rig, old), "").unwrap();
            rig.coordinator
                .edit(Edit::RemoveAccount {
                    provider: Provider::Claude,
                    identity: identity("a@example.com"),
                    removed: false,
                    re_add: None,
                })
                .await
                .unwrap();
            old
        }

        #[tokio::test]
        async fn a_re_add_that_starts_while_the_keeper_re_removes_lands_after_it_and_stays_added() {
            let mut rig = Rig::new();
            let old = owed_here(&rig).await;
            let gated = gated(&rig);
            let orders: Arc<dyn Orders> = gated.clone();
            rig.rebuilt(orders, quick());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper sends the owed re-removal", || {
                gated.entered.load(Ordering::SeqCst)
            })
            .await;

            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (re_add, _) = rig.sign_ins.start().await.unwrap();
            until("the re-add starts", || {
                lock(&rig.sign_ins.inner.re_adding).contains(&identity("a@example.com"))
            })
            .await;
            tokio::time::sleep(quick().recheck * 3).await;
            gated.gate.add_permits(64);
            let outcome = rig.ended(re_add).await;
            tokio::time::sleep(quick().recheck * 6).await;
            keeper.abort();

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert_eq!(*gated.landed.lock().unwrap(), vec![true, false]);
            assert!(rig.removed().is_empty());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert_eq!(records[0].id, old);
            assert!(!re_removal(&rig, old).exists());
        }

        #[tokio::test]
        async fn the_order_keeper_sends_nothing_for_an_identity_being_re_added() {
            let mut rig = Rig::new();
            let old = owed_here(&rig).await;
            let gated = gated(&rig);
            gated.gate.add_permits(64);
            let orders: Arc<dyn Orders> = gated.clone();
            rig.rebuilt(orders, quick());
            lock(&rig.sign_ins.inner.re_adding).insert(identity("a@example.com"));

            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            tokio::time::sleep(quick().recheck * 6).await;
            assert!(gated.landed.lock().unwrap().is_empty());
            assert!(re_removal(&rig, old).exists());

            lock(&rig.sign_ins.inner.re_adding).remove(&identity("a@example.com"));
            until("the keeper sends the owed re-removal", || {
                rig.removed() == vec![identity("a@example.com")]
            })
            .await;
            until("the keeper clears what it sent", || {
                !re_removal(&rig, old).exists()
            })
            .await;
            keeper.abort();
            assert_eq!(*gated.landed.lock().unwrap(), vec![true]);
        }

        #[tokio::test]
        async fn an_append_an_older_coordinator_refuses_stays_owed_until_the_keeper_sends_it() {
            let mut rig = Rig::new();
            let older = Arc::new(NotYetUpgraded {
                coordinator: rig.coordinator.clone(),
                upgraded: AtomicBool::new(false),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = older.clone();
            rig.rebuilt(orders, quick());

            let (id, outcome) = rig.signed_in_as("a@example.com").await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            let owing = rig.accounts().join(id.to_string()).join(ADDING);
            assert!(owing.exists());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until("the keeper meets the older coordinator", || {
                older.tries.load(Ordering::SeqCst) >= 2
            })
            .await;
            assert!(owing.exists());
            assert!(rig.order().is_empty());

            older.upgraded.store(true, Ordering::SeqCst);
            until(
                "the keeper appends the account once the coordinator is upgraded",
                || rig.order() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || !owing.exists()).await;
            keeper.abort();
        }
    }

    mod un_remove_retried {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::re_add_off_the_lock::{not_kept, re_removal, removed_here, still_removed};
        use super::sign_in_hardening::quick;
        use super::*;

        struct LandedThenOlder {
            coordinator: Arc<Coordinator>,
            tries: AtomicUsize,
        }

        impl Orders for LandedThenOlder {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                        if self.tries.fetch_add(1, Ordering::SeqCst) == 0 {
                            self.coordinator.edit(edit).await.unwrap();
                            return Err(CoordinatorError::NoAnswer {
                                acting: MachineId::random(),
                            });
                        }
                        return Err(CoordinatorError::Older {
                            acting: MachineId::random(),
                            speaks: 1,
                        });
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        #[tokio::test]
        async fn an_un_remove_that_landed_unanswered_then_was_answered_older_leaves_a_re_removal_owed()
         {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let answers = Arc::new(LandedThenOlder {
                coordinator: rig.coordinator.clone(),
                tries: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = answers.clone();
            rig.rebuilt(orders, quick());

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(answers.tries.load(Ordering::SeqCst), 2);
            assert!(rig.removed().is_empty());
            let owed = re_removal(&rig, old);
            assert!(owed.exists());
            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(orders, quick());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || !owed.exists()).await;
            keeper.abort();
            still_removed(&rig, old);
        }

        struct Counted {
            coordinator: Arc<Coordinator>,
            removals: AtomicUsize,
        }

        impl Orders for Counted {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if matches!(edit, Edit::RemoveAccount { .. }) {
                        self.removals.fetch_add(1, Ordering::SeqCst);
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        #[tokio::test]
        async fn a_re_add_whose_re_removal_cannot_be_recorded_sends_nothing_and_stays_removed() {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            std::fs::create_dir(re_removal(&rig, old)).unwrap();
            let counted = Arc::new(Counted {
                coordinator: rig.coordinator.clone(),
                removals: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = counted.clone();
            rig.rebuilt(orders, quick());

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(counted.removals.load(Ordering::SeqCst), 0);
            still_removed(&rig, old);
        }
    }

    mod re_add_after_the_local_copy {
        use super::re_add_off_the_lock::{not_kept, removed_here, still_removed};
        use super::sign_in_hardening::quick;
        use super::sign_in_round_two::listed_then_removed;
        use super::*;

        pub(super) struct HeldBack {
            coordinator: Arc<Coordinator>,
            pub(super) held: Mutex<Option<Edit>>,
        }

        impl Orders for HeldBack {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                        *lock(&self.held) = Some(edit);
                        return Ok(());
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        pub(super) fn held_back(rig: &mut Rig, timing: Timing) -> Arc<HeldBack> {
            let held = Arc::new(HeldBack {
                coordinator: rig.coordinator.clone(),
                held: Mutex::new(None),
            });
            let orders: Arc<dyn Orders> = held.clone();
            rig.rebuilt(orders, timing);
            held
        }

        #[tokio::test]
        async fn a_re_add_writes_its_live_record_only_once_the_local_copy_has_left_the_removed_set()
        {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let held = held_back(&mut rig, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (new, _) = rig.sign_ins.start().await.unwrap();
            until("the un-remove is answered", || lock(&held.held).is_some()).await;
            tokio::time::sleep(Duration::from_millis(300)).await;

            assert_eq!(rig.sign_ins.outcome(new), Some(Outcome::Pending));
            assert!(rig.records().iter().all(|record| record.removed));

            let edit = lock(&held.held).take().unwrap();
            rig.coordinator.edit(edit).await.unwrap();

            assert!(matches!(rig.ended(new).await, Outcome::SignedIn { .. }));
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert_eq!(records[0].id, old);
            assert!(!records[0].removed);
        }

        #[tokio::test]
        async fn a_re_add_whose_local_copy_never_leaves_the_removed_set_puts_it_back() {
            let mut rig = Rig::new();
            let old = removed_here(&rig, "a@example.com").await;
            let timing = Timing {
                settle: Duration::from_millis(300),
                ..quick()
            };
            held_back(&mut rig, timing);

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            still_removed(&rig, old);
        }

        #[tokio::test]
        async fn a_re_added_default_login_is_an_account_folder_and_no_longer_the_default_login() {
            let rig = Rig::new();
            let old = AccountId::random();
            let kept = AccountRecord {
                directory: rig.data.path().join("dot-claude").display().to_string(),
                default_login: true,
                ..rig.kept(old, "a@example.com", true)
            };
            rig.write(kept);
            listed_then_removed(&rig, "a@example.com").await;

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert!(!records[0].default_login);
            assert_eq!(
                records[0].directory,
                rig.accounts().join("dot-claude").display().to_string()
            );
        }
    }

    mod fresh_sign_in_of_a_removed_identity {
        use super::re_add_after_the_local_copy::held_back;
        use super::re_add_off_the_lock::not_kept;
        use super::sign_in_hardening::quick;
        use super::sign_in_round_two::listed_then_removed;
        use super::*;

        #[tokio::test]
        async fn a_fresh_sign_in_of_an_identity_removed_elsewhere_takes_it_out_of_the_removed_set()
        {
            let rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(rig.removed().is_empty());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_of_a_removed_identity_writes_its_record_only_once_the_local_copy_has_left_the_removed_set()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let held = held_back(&mut rig, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (new, _) = rig.sign_ins.start().await.unwrap();
            until("the un-remove is answered", || lock(&held.held).is_some()).await;
            tokio::time::sleep(Duration::from_millis(300)).await;

            assert_eq!(rig.sign_ins.outcome(new), Some(Outcome::Pending));
            assert!(rig.records().iter().all(|record| record.removed));

            let edit = lock(&held.held).take().unwrap();
            rig.coordinator.edit(edit).await.unwrap();

            assert!(matches!(rig.ended(new).await, Outcome::SignedIn { .. }));
            assert!(rig.removed().is_empty());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_of_a_removed_identity_whose_local_copy_never_leaves_the_set_fails_and_keeps_it_removed()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let timing = Timing {
                settle: Duration::from_millis(300),
                ..quick()
            };
            held_back(&mut rig, timing);

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            kept_removed(&rig, new);
        }

        pub(super) fn kept_removed(rig: &Rig, new: AccountId) {
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].removed);
            assert_eq!(records[0].id, new);
            let folder = rig.accounts().join(new.to_string());
            assert_eq!(records[0].directory, folder.display().to_string());
            assert!(folder.join("status.json").is_file());
            assert!(!folder.join(ADDING).exists());
            assert!(!folder.join(REMOVING).exists());
        }
    }

    mod fresh_sign_in_round_three {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::fresh_sign_in_of_a_removed_identity::kept_removed;
        use super::re_add_off_the_lock::{not_kept, stalls};
        use super::sign_in_hardening::quick;
        use super::sign_in_round_two::listed_then_removed;
        use super::*;
        use crate::store::Op;

        enum After {
            Hangs,
            FailsTheWrite(Arc<Mutex<Store>>),
            Unanswered,
        }

        struct UnRemoved {
            coordinator: Arc<Coordinator>,
            after: After,
            sent: Mutex<usize>,
        }

        impl Orders for UnRemoved {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if !matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                        return self.coordinator.edit(edit).await.map(|_| ());
                    }
                    let first = {
                        let mut sent = lock(&self.sent);
                        *sent += 1;
                        *sent == 1
                    };
                    if !first {
                        return Err(CoordinatorError::Refused {
                            reason: "refused in this test".into(),
                            field: None,
                        });
                    }
                    self.coordinator.edit(edit).await.unwrap();
                    match &self.after {
                        After::Hangs => std::future::pending().await,
                        After::FailsTheWrite(store) => {
                            lock(store).fail(Op::ApplyFactory, 1);
                            Ok(())
                        }
                        After::Unanswered => Err(CoordinatorError::NoAnswer {
                            acting: MachineId::random(),
                        }),
                    }
                })
            }
        }

        fn un_removed(rig: &mut Rig, after: After, timing: Timing) -> Arc<UnRemoved> {
            let orders = Arc::new(UnRemoved {
                coordinator: rig.coordinator.clone(),
                after,
                sent: Mutex::new(0),
            });
            let dyn_orders: Arc<dyn Orders> = orders.clone();
            rig.rebuilt(dyn_orders, timing);
            orders
        }

        fn short() -> Timing {
            Timing {
                settle: Duration::from_millis(300),
                ..quick()
            }
        }

        fn none_live(rig: &Rig) {
            let records = rig.records();
            assert!(records.iter().all(|record| record.removed), "{records:?}");
        }

        #[tokio::test]
        async fn a_fresh_sign_in_whose_un_remove_landed_but_never_finished_puts_the_identity_back_and_fails()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            un_removed(&mut rig, After::Hangs, short());

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            none_live(&rig);
            kept_removed(&rig, new);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_whose_record_cannot_be_written_after_its_un_remove_puts_the_identity_back()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let store = rig.store.clone();
            un_removed(&mut rig, After::FailsTheWrite(store), quick());

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            none_live(&rig);
            kept_removed(&rig, new);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_whose_un_remove_is_refused_fails_and_the_identity_stays_removed() {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let orders = un_removed(&mut rig, After::Hangs, quick());
            *lock(&orders.sent) = 1;

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            none_live(&rig);
            kept_removed(&rig, new);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_refused_after_an_unanswered_un_remove_leaves_a_return_the_keeper_sends()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            un_removed(&mut rig, After::Unanswered, quick());

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            none_live(&rig);
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            until("the keeper clears what it sent", || {
                !rig.accounts().join(new.to_string()).join(REMOVING).exists()
            })
            .await;
            keeper.abort();
            kept_removed(&rig, new);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_cut_off_after_its_un_remove_landed_leaves_a_return_the_keeper_sends()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            un_removed(&mut rig, After::Hangs, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (new, _) = rig.sign_ins.start().await.unwrap();
            until("the un-remove lands", || rig.removed().is_empty()).await;

            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(orders, quick());
            let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
            until(
                "the keeper puts the identity back in the removed set",
                || rig.removed() == vec![identity("a@example.com")],
            )
            .await;
            keeper.abort();
            none_live(&rig);
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert_eq!(records[0].id, new);
        }

        #[tokio::test]
        async fn another_sign_in_ends_while_a_fresh_sign_in_of_a_removed_identity_waits_on_its_un_remove()
         {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let stalls = stalls(&rig, "a@example.com");
            let orders: Arc<dyn Orders> = stalls.clone();
            rig.rebuilt(orders, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (fresh, _) = rig.sign_ins.start().await.unwrap();
            until("the fresh sign-in sends its un-remove", || {
                stalls.tries.load(Ordering::SeqCst) >= 1
            })
            .await;

            let (other, outcome) = rig.signed_in_as("b@example.com").await;

            assert!(
                matches!(&outcome, Outcome::SignedIn { email, .. } if email == "b@example.com"),
                "{outcome:?}"
            );
            assert!(rig.accounts().join(other.to_string()).is_dir());
            assert_eq!(rig.sign_ins.outcome(fresh), Some(Outcome::Pending));
            stalls.open.store(true, Ordering::SeqCst);
            let outcome = rig.ended(fresh).await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(rig.removed().is_empty());
            let live: Vec<_> = rig.records().into_iter().filter(|r| !r.removed).collect();
            assert_eq!(live.len(), 2, "{live:?}");
        }

        #[tokio::test]
        async fn a_second_fresh_sign_in_of_a_removed_identity_being_brought_back_is_a_duplicate() {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let stalls = stalls(&rig, "a@example.com");
            let orders: Arc<dyn Orders> = stalls.clone();
            rig.rebuilt(orders, quick());
            rig.answer(&signed_in("a@example.com"));
            rig.go();
            let (first, _) = rig.sign_ins.start().await.unwrap();
            until("the fresh sign-in sends its un-remove", || {
                stalls.tries.load(Ordering::SeqCst) >= 1
            })
            .await;

            let (second, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(
                matches!(&outcome, Outcome::Duplicate { email } if email == "a@example.com"),
                "{outcome:?}"
            );
            assert!(!rig.accounts().join(second.to_string()).exists());
            stalls.open.store(true, Ordering::SeqCst);
            assert!(matches!(rig.ended(first).await, Outcome::SignedIn { .. }));
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert_eq!(records[0].id, first);
        }

        struct Counted {
            coordinator: Arc<Coordinator>,
            un_removes: AtomicUsize,
        }

        impl Orders for Counted {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                classified(async move {
                    if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                        self.un_removes.fetch_add(1, Ordering::SeqCst);
                    }
                    self.coordinator.edit(edit).await.map(|_| ())
                })
            }
        }

        #[tokio::test]
        async fn a_fresh_sign_in_whose_removed_record_cannot_be_written_stops_before_its_un_remove()
        {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let counted = Arc::new(Counted {
                coordinator: rig.coordinator.clone(),
                un_removes: AtomicUsize::new(0),
            });
            let orders: Arc<dyn Orders> = counted.clone();
            rig.rebuilt(orders, quick());
            rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert_eq!(outcome, not_kept());
            assert_eq!(rig.removed(), vec![identity("a@example.com")]);
            assert!(rig.records().is_empty());
            assert!(!rig.accounts().join(new.to_string()).exists());
            assert_eq!(counted.un_removes.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn a_fresh_sign_in_that_failed_is_re_added_by_the_next_sign_in() {
            let mut rig = Rig::new();
            listed_then_removed(&rig, "a@example.com").await;
            let orders = un_removed(&mut rig, After::Hangs, quick());
            *lock(&orders.sent) = 1;
            let (failed, _) = rig.signed_in_as("a@example.com").await;
            let orders: Arc<dyn Orders> = rig.coordinator.clone();
            rig.rebuilt(orders, quick());

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert!(rig.removed().is_empty());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
            assert_eq!(records[0].id, failed);
        }
    }

    mod sign_in_failure_words {
        use super::*;

        #[test]
        fn each_sign_in_failure_reads_as_the_spec_quotes_it() {
            assert_eq!(
                NOT_SIGNED_IN,
                "The sign-in ended before Claude Code was logged in, so no account was added. Start it again and finish the login in its terminal."
            );
            assert_eq!(
                NOT_CHECKED,
                "The sign-in could not be checked, so no account was added. Start it again; if it fails again, this machine's daemon log says why."
            );
            assert_eq!(
                NOT_KEPT,
                "The login worked, but the account could not be kept on this machine, so it was not added. Start the sign-in again; if it fails again, this machine's daemon log says why."
            );
            assert_eq!(
                TOO_LATE,
                "The sign-in was not finished within 15 minutes, so it was ended. Start it again."
            );
        }

        #[tokio::test]
        async fn a_login_whose_folder_cannot_be_unmarked_says_it_was_not_kept() {
            let rig = Rig::new();
            rig.answer(&signed_in("a@example.com"));
            let (id, _) = rig.sign_ins.start().await.unwrap();
            let dir = rig.accounts().join(id.to_string());
            std::fs::create_dir_all(dir.join(ADDING).join("in-the-way")).unwrap();
            rig.go();
            assert_eq!(
                rig.ended(id).await,
                Outcome::Failed {
                    reason: NOT_KEPT.into()
                }
            );
            assert!(!dir.exists());
            assert!(rig.records().is_empty());
            assert!(rig.order().is_empty());
        }

        #[tokio::test]
        async fn a_failed_sign_in_says_what_happened_to_the_sign_in_not_that_sessions_cannot_start()
        {
            let rig = Rig::new();
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            let not_signed_in = rig.ended(id).await;
            assert_eq!(
                not_signed_in,
                Outcome::Failed {
                    reason: NOT_SIGNED_IN.into()
                }
            );

            let rig = Rig::new();
            rig.answer("not json");
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            let not_checked = rig.ended(id).await;
            assert_eq!(
                not_checked,
                Outcome::Failed {
                    reason: NOT_CHECKED.into()
                }
            );

            for reason in [NOT_SIGNED_IN, NOT_CHECKED, NOT_KEPT, TOO_LATE] {
                assert!(!reason.contains("sessions cannot start"), "{reason}");
            }
        }
    }
}

#[cfg(test)]
mod agent_providers {
    use foundry_proto::factory::AccountKind;

    use super::*;

    #[test]
    fn only_a_claude_subscription_of_this_machine_is_live_here() {
        let me = MachineId::random();
        let record = |provider: &str, kind: &str| -> AccountRecord {
            serde_json::from_value(serde_json::json!({
                "owner": me,
                "id": foundry_proto::ids::AccountId::random(),
                "provider": provider,
                "kind": kind,
                "identity": "acme/dev1@acme.dev",
                "email": "dev1@acme.dev",
                "directory": "accounts/one",
                "status": "ready",
            }))
            .unwrap()
        };
        let live = live_here(me);
        assert!(live(&record("claude", "subscription")));
        for kind in ["api_key", "endpoint", "of_a_later_build"] {
            assert!(!live(&record("claude", kind)), "{kind}");
        }
        assert_eq!(
            record("claude", "of_a_later_build").kind,
            AccountKind::Unknown
        );
        assert!(!live(&record("codex", "subscription")));
        assert!(!live(&record("of_a_later_build", "subscription")));
    }
}

#[cfg(test)]
#[path = "accounts/key_tests.rs"]
mod key_accounts;

#[cfg(test)]
#[cfg_attr(macos_check, allow(dead_code))]
pub(crate) mod antigravity_sign_in {
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Stdio;

    use bytes::Bytes;
    use futures::stream;
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    use tokio::io::AsyncWriteExt as _;

    use super::*;
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(20);

    pub(crate) const EMAIL: &str = "someone.private@example.test";

    pub(crate) struct StandIn(PathBuf);

    impl StandIn {
        pub(crate) fn new(dir: &Path) -> Self {
            let here = dir.canonicalize().unwrap().join("agy-stand-in");
            std::fs::create_dir(&here).unwrap();
            let stand_in = Self(here);
            stand_in.write("version", "agy 1.4.2");
            stand_in.write("models", "gemini-a\tGemini A\ngemini-b\tGemini B\n");
            stand_in.write(
                "agy",
                &format!(
                    "#!/bin/sh\n\
                     here='{}'\n\
                     case \"$1\" in\n\
                     login)\n\
                       code=1\n\
                       if [ -f \"$here/signed-in\" ]; then code=0; fi\n\
                       if [ -f \"$here/code\" ]; then code=$(cat \"$here/code\"); fi\n\
                       echo x >> \"$here/asked\"\n\
                       while [ -f \"$here/held\" ]; do sleep 0.02; done\n\
                       echo 'Signed in as {EMAIL}'\n\
                       echo 'Signed in as {EMAIL}' >&2\n\
                       exit \"$code\" ;;\n\
                     --version)\n\
                       cat \"$here/version\" ;;\n\
                     models)\n\
                       [ -f \"$here/signed-in\" ] && cat \"$here/models\" ;;\n\
                     --no-server)\n\
                       pwd > \"$here/cwd\"\n\
                       ls -A > \"$here/listing\"\n\
                       printf '%s\\n' \"$@\" > \"$here/args\"\n\
                       echo \"${{SSH_CONNECTION-none}}\" > \"$here/ssh\"\n\
                       cp \"$3\" \"$here/settings\"\n\
                       echo 'Signed in as {EMAIL}'\n\
                       touch \"$here/up\"\n\
                       while read -r line; do\n\
                         case \"$line\" in /exit) exit 0 ;; esac\n\
                       done ;;\n\
                     esac\n",
                    stand_in.0.display()
                ),
            );
            let executable = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(stand_in.0.join("agy"), executable).unwrap();
            stand_in
        }

        pub(crate) fn command(&self) -> Vec<String> {
            vec![self.0.join("agy").display().to_string()]
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }

        fn wrote(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
        }

        pub(crate) fn signs_in(&self) {
            self.write("signed-in", "");
        }

        pub(crate) fn signs_out(&self) {
            std::fs::remove_file(self.0.join("signed-in")).unwrap();
        }

        pub(crate) fn status_exits(&self, code: i32) {
            self.write("code", &code.to_string());
        }

        pub(crate) fn holds_its_answer(&self) {
            self.write("held", "");
        }

        pub(crate) fn answers(&self) {
            std::fs::remove_file(self.0.join("held")).unwrap();
        }

        pub(crate) fn loses_its_models(&self) {
            std::fs::rename(self.0.join("models"), self.0.join("lost")).unwrap();
        }

        pub(crate) fn finds_its_models(&self) {
            std::fs::rename(self.0.join("lost"), self.0.join("models")).unwrap();
        }

        pub(crate) fn prints_version(&self, version: &str) {
            self.write("version", version);
        }

        pub(crate) fn is_removed(&self) {
            std::fs::rename(self.0.join("agy"), self.0.join("away")).unwrap();
        }

        pub(crate) fn asked(&self) -> usize {
            self.wrote("asked").lines().count()
        }

        pub(crate) async fn is_up(&self) {
            until("the stand-in is up", || self.0.join("up").exists()).await;
        }

        pub(crate) async fn is_asked_again(&self) {
            let before = self.asked();
            until("the status is read twice more", || {
                self.asked() >= before + 2 * TRIES
            })
            .await;
        }
    }

    const TRIES: usize = if cfg!(target_os = "linux") { 2 } else { 1 };

    pub(crate) async fn until(what: &str, done: impl Fn() -> bool) {
        let waited = tokio::time::timeout(WAIT, async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        waited.await.unwrap_or_else(|_| panic!("never: {what}"));
    }

    struct Seat {
        child: Option<tokio::process::Child>,
        keyboard: Option<tokio::process::ChildStdin>,
        group: i32,
    }

    #[derive(Default)]
    pub(crate) struct Desk {
        seats: Mutex<HashMap<TerminalId, Seat>>,
        envs: Mutex<Vec<Vec<(String, String)>>>,
        refuses: AtomicBool,
    }

    impl Desk {
        pub(crate) async fn types_exit(&self, terminal: TerminalId) {
            let keyboard = lock(&self.seats)
                .get_mut(&terminal)
                .unwrap()
                .keyboard
                .take();
            keyboard.unwrap().write_all(b"/exit\n").await.unwrap();
        }

        pub(crate) fn opened_nothing(&self) -> bool {
            lock(&self.envs).is_empty()
        }

        pub(crate) fn holds_open(&self, terminal: TerminalId) -> bool {
            lock(&self.seats).contains_key(&terminal)
        }

        pub(crate) fn ends(&self, terminal: TerminalId) {
            let group = lock(&self.seats)[&terminal].group;
            killpg(Pid::from_raw(group), Signal::SIGKILL).unwrap();
        }
    }

    impl Holds for Desk {
        fn hold<'a>(
            &'a self,
            argv: &'a [String],
            env: &'a [(String, String)],
        ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
            Box::pin(async move {
                let id = TerminalId::random();
                if self.refuses.load(Ordering::SeqCst) {
                    return Err(TerminalError::Refused {
                        id,
                        reason: "no room".into(),
                    });
                }
                lock(&self.envs).push(env.to_vec());
                let mut child = tokio::process::Command::new(&argv[0])
                    .args(&argv[1..])
                    .env("SSH_CONNECTION", "the daemon's own")
                    .envs(env.iter().cloned())
                    .stdin(Stdio::piped())
                    .process_group(0)
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let seat = Seat {
                    keyboard: child.stdin.take(),
                    group: i32::try_from(child.id().unwrap()).unwrap(),
                    child: Some(child),
                };
                lock(&self.seats).insert(id, seat);
                Ok(id)
            })
        }
    }

    impl Watched for Desk {
        fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
            Box::pin(async move {
                let mut child = lock(&self.seats)
                    .get_mut(&terminal)
                    .and_then(|seat| seat.child.take())
                    .ok_or(TerminalError::Unknown(terminal))?;
                let output: Output = stream::once(async move {
                    let _ = child.wait().await;
                    Ok(Bytes::new())
                })
                .boxed();
                Ok(output)
            })
        }

        fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
            Box::pin(async move {
                if let Some(seat) = lock(&self.seats).remove(&terminal) {
                    let _ = killpg(Pid::from_raw(seat.group), Signal::SIGKILL);
                }
                Ok(())
            })
        }
    }

    struct NoOrders;

    impl Orders for NoOrders {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            panic!("an Antigravity sign-in asked for an order: {edit:?}")
        }
    }

    pub(crate) struct Rig {
        pub(crate) data: tempfile::TempDir,
        pub(crate) me: MachineId,
        pub(crate) store: Arc<Mutex<Store>>,
        pub(crate) desk: Arc<Desk>,
        pub(crate) agy: StandIn,
        pub(crate) sign_ins: SignIns,
    }

    impl Rig {
        pub(crate) fn new() -> Self {
            Self::timed(Timing {
                status: Duration::from_millis(50),
                ..Timing::DAEMON
            })
        }

        fn timed(timing: Timing) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Store::open(data.path().join("foundry.db")).unwrap();
            let store = Arc::new(Mutex::new(store));
            let desk = Arc::new(Desk::default());
            let agy = StandIn::new(data.path());
            let sign_ins = SignIns::build(
                me,
                &data.path().join("home"),
                vec!["a-claude-nobody-runs-here".to_owned()],
                store.clone(),
                desk.clone(),
                Arc::new(NoOrders),
                timing,
            )
            .with_installers(Installers::stand_in(&data.path().join("install.sh")))
            .with_agy(agy.command());
            Self {
                data,
                me,
                store,
                desk,
                agy,
                sign_ins,
            }
        }

        fn running(&self, agy: &str) -> SignIns {
            SignIns::build(
                self.me,
                &self.data.path().join("home"),
                vec!["a-claude-nobody-runs-here".to_owned()],
                self.store.clone(),
                self.desk.clone(),
                Arc::new(NoOrders),
                Timing::DAEMON,
            )
            .with_installers(Installers::stand_in(&self.data.path().join("install.sh")))
            .with_agy(vec![agy.to_owned()])
        }

        fn installs(&self, script: &str) {
            std::fs::write(
                self.data.path().join("install.sh"),
                format!("here='{}'\n{script}\n", self.agy.0.display()),
            )
            .unwrap();
        }

        async fn started(&self) -> (AccountId, TerminalId) {
            let started = self.sign_ins.start_antigravity().await.unwrap();
            self.agy.is_up().await;
            started
        }

        pub(crate) async fn outcome(&self, id: AccountId) -> Outcome {
            until("the sign-in has an outcome", || {
                self.sign_ins.outcome(id) != Some(Outcome::Pending)
            })
            .await;
            self.sign_ins.outcome(id).expect("the sign-in is known")
        }

        pub(crate) fn assert_nothing_kept(&self) {
            assert_eq!(lock(&self.store).accounts().unwrap(), []);
            let folders = std::fs::read_dir(self.data.path().join("home").join("accounts"));
            assert_eq!(folders.map(Iterator::count).unwrap_or_default(), 0);
        }

        fn signalled(&self) -> bool {
            self.sign_ins.agy_changed().swap(false, Ordering::SeqCst)
        }
    }

    fn failed(reason: &str) -> Outcome {
        Outcome::Failed {
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn the_daemon_reads_the_status_every_ten_seconds() {
        assert_eq!(Timing::DAEMON.status, Duration::from_secs(10));
    }

    #[tokio::test]
    async fn it_runs_agy_alone_in_an_empty_folder_its_settings_trust() {
        let rig = Rig::new();

        let (_, terminal) = rig.started().await;

        let cwd = rig.agy.wrote("cwd").trim_end().to_owned();
        let accounts = rig.data.path().canonicalize().unwrap();
        assert!(Path::new(&cwd).starts_with(accounts.join("home").join("accounts")));
        assert_eq!(rig.agy.wrote("listing"), "");
        let args = rig.agy.wrote("args");
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args.len(), 3, "{args:?}");
        assert_eq!(args[..2], ["--no-server", "--settings"]);
        assert!(!Path::new(args[2]).starts_with(&cwd), "{args:?}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&rig.agy.wrote("settings")).unwrap(),
            serde_json::json!({ "trustedWorkspaces": [cwd] })
        );
        rig.desk.ends(terminal);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn on_linux_it_always_runs_as_over_ssh() {
        let rig = Rig::new();

        let (_, terminal) = rig.started().await;

        assert_eq!(
            *lock(&rig.desk.envs),
            [[("SSH_CONNECTION".to_owned(), "1".to_owned())]]
        );
        assert_eq!(rig.agy.wrote("ssh"), "1\n");
        rig.desk.ends(terminal);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn on_macos_it_never_runs_as_over_ssh() {
        let rig = Rig::new();

        let (_, terminal) = rig.started().await;

        assert_eq!(rig.agy.wrote("ssh"), "none\n");
        rig.desk.ends(terminal);
    }

    mod a_machine_without_agy {
        use super::*;

        const FAILED: &str = "Antigravity could not be installed on this machine, so nothing changed. Its terminal says why.";

        #[tokio::test]
        async fn installs_it_and_then_signs_in() {
            let rig = Rig::new();
            rig.agy.is_removed();
            rig.installs("mv \"$here/away\" \"$here/agy\"");

            let (id, terminal) = rig.started().await;

            assert_eq!(rig.agy.wrote("args").lines().next(), Some("--no-server"));
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
            rig.agy.signs_in();
            rig.desk.types_exit(terminal).await;
            assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn says_that_the_install_failed_once_enter_is_pressed() {
            let rig = Rig::new();
            rig.agy.is_removed();
            for (script, sign_ins) in [
                ("exit 3", rig.sign_ins.clone()),
                ("exit 0", rig.running("an-agy-nobody-installed")),
            ] {
                rig.installs(script);

                let (id, terminal) = sign_ins.start_antigravity().await.unwrap();

                tokio::time::sleep(Duration::from_millis(300)).await;
                assert_eq!(sign_ins.outcome(id), Some(Outcome::Pending));
                rig.desk.types_exit(terminal).await;
                until("the sign-in has an outcome", || {
                    sign_ins.outcome(id) != Some(Outcome::Pending)
                })
                .await;
                assert_eq!(sign_ins.outcome(id), Some(failed(FAILED)));
                assert_eq!(rig.agy.wrote("args"), "");
                rig.assert_nothing_kept();
            }
        }

        #[tokio::test]
        async fn a_cancel_during_or_after_the_install_leaves_nothing() {
            for script in ["sleep 600", "exit 3"] {
                let rig = Rig::new();
                rig.agy.is_removed();
                rig.installs(&format!("touch \"$here/installing\"\n{script}"));
                let (id, terminal) = rig.sign_ins.start_antigravity().await.unwrap();
                until("the installer runs", || {
                    rig.agy.0.join("installing").exists()
                })
                .await;
                tokio::time::sleep(Duration::from_millis(200)).await;

                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

                assert!(!rig.desk.holds_open(terminal));
                assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
                rig.assert_nothing_kept();
            }
        }
    }

    #[tokio::test]
    async fn an_install_cut_off_by_the_daemons_death_leaves_only_what_the_sweep_removes() {
        let rig = Rig::new();
        rig.agy.is_removed();
        rig.installs("touch \"$here/installing\"\nsleep 600");
        let (_, terminal) = rig.sign_ins.start_antigravity().await.unwrap();
        until("the installer runs", || {
            rig.agy.0.join("installing").exists()
        })
        .await;
        let accounts = rig.data.path().join("home").join("accounts");
        assert_eq!(std::fs::read_dir(&accounts).unwrap().count(), 2);

        sweep(&accounts, &rig.store);

        rig.assert_nothing_kept();
        rig.desk.ends(terminal);
    }

    #[tokio::test]
    async fn an_install_not_finished_in_time_is_ended_with_its_own_reason() {
        for (script, reason) in [
            ("sleep 600", ANTIGRAVITY_TOO_LATE),
            (
                "exit 3",
                "Antigravity could not be installed on this machine, so nothing changed. Its terminal says why.",
            ),
        ] {
            let rig = Rig::timed(Timing {
                deadline: Duration::from_secs(2),
                ..Timing::DAEMON
            });
            rig.agy.is_removed();
            rig.installs(script);

            let (id, terminal) = rig.sign_ins.start_antigravity().await.unwrap();

            assert_eq!(rig.outcome(id).await, failed(reason), "{script}");
            assert!(!rig.desk.holds_open(terminal), "{script}");
            rig.assert_nothing_kept();
        }
    }

    #[tokio::test]
    async fn an_agy_on_the_daemons_path_is_not_called_missing() {
        let rig = Rig::new();

        let (_, terminal) = rig.running("true").start_antigravity().await.unwrap();

        assert!(rig.desk.holds_open(terminal));
    }

    #[tokio::test]
    async fn it_is_pending_while_the_terminal_is_open_and_signed_in_when_it_has_ended() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;
        rig.agy.is_asked_again().await;
        assert!(!rig.signalled(), "signed out is no news");

        rig.agy.signs_in();
        rig.agy.is_asked_again().await;

        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        assert!(rig.signalled(), "the machine's entry is read again at once");
        rig.agy.is_asked_again().await;
        assert!(!rig.signalled(), "it is said once");

        rig.desk.types_exit(terminal).await;

        assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
        assert!(rig.signalled(), "and read again when the sign-in ends");
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_terminal_that_ends_signed_out_says_that_nothing_changed() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;

        rig.desk.types_exit(terminal).await;

        assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
        assert!(ANTIGRAVITY_NOT_SIGNED_IN.contains("nothing changed"));
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_sign_in_that_is_undone_before_the_terminal_ends_is_signed_out() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;
        rig.agy.signs_in();
        rig.agy.is_asked_again().await;
        rig.agy.signs_out();

        rig.desk.types_exit(terminal).await;

        assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_cancel_ends_the_terminal_and_says_that_nothing_changed() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;
        assert!(rig.desk.holds_open(terminal));

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert!(!rig.desk.holds_open(terminal));
        assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_cancelled_sign_in_that_had_signed_in_is_signed_in() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;
        rig.agy.signs_in();

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert!(!rig.desk.holds_open(terminal));
        assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::MachineSignedIn));
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_status_that_cannot_be_read_keeps_a_signed_in_that_was() {
        let rig = Rig::new();
        rig.agy.signs_in();
        let (id, terminal) = rig.started().await;
        rig.agy.is_asked_again().await;
        rig.agy.status_exits(7);

        rig.desk.types_exit(terminal).await;

        assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
    }

    #[tokio::test]
    async fn a_status_that_cannot_be_read_after_a_signed_out_one_is_not_called_signed_out() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;
        rig.agy.is_asked_again().await;
        rig.agy.status_exits(7);

        rig.desk.types_exit(terminal).await;

        assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_CHECKED));
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_status_never_read_is_not_known_however_the_terminal_ends() {
        for in_time in [true, false] {
            let rig = Rig::timed(Timing {
                deadline: Duration::from_secs(if in_time { 600 } else { 2 }),
                ..Timing::DAEMON
            });
            rig.agy.status_exits(7);
            let (id, terminal) = rig.started().await;
            if in_time {
                rig.desk.types_exit(terminal).await;
            }

            assert_eq!(
                rig.outcome(id).await,
                failed(ANTIGRAVITY_NOT_CHECKED),
                "in time: {in_time}"
            );
            assert!(!rig.desk.holds_open(terminal), "it is closed");
            rig.assert_nothing_kept();
        }
        assert!(ANTIGRAVITY_NOT_CHECKED.contains("may or may not be signed in"));
        assert!(ANTIGRAVITY_NOT_CHECKED.contains("Nothing changed in Foundry"));
    }

    #[tokio::test]
    async fn a_sign_in_not_finished_in_time_is_ended_and_checked() {
        for (signs_in, wanted) in [
            (false, failed(ANTIGRAVITY_TOO_LATE)),
            (true, Outcome::MachineSignedIn),
        ] {
            let rig = Rig::timed(Timing {
                deadline: Duration::from_secs(2),
                ..Timing::DAEMON
            });
            if signs_in {
                rig.agy.signs_in();
            }
            let (id, terminal) = rig.started().await;

            assert_eq!(rig.outcome(id).await, wanted);
            assert!(!rig.desk.holds_open(terminal), "it is closed");
            rig.assert_nothing_kept();
        }
    }

    #[tokio::test]
    async fn a_terminal_that_cannot_open_leaves_no_folder() {
        let rig = Rig::new();
        rig.desk.refuses.store(true, Ordering::SeqCst);

        let started = rig.sign_ins.start_antigravity().await;

        assert!(
            matches!(started, Err(SignInError::Terminal(_))),
            "{started:?}"
        );
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn an_outcome_is_forgotten_after_it_was_kept() {
        let rig = Rig::timed(Timing {
            kept: Duration::from_secs(1),
            ..Timing::DAEMON
        });
        let (id, terminal) = rig.started().await;
        rig.desk.types_exit(terminal).await;
        rig.outcome(id).await;

        until("it is forgotten", || rig.sign_ins.outcome(id).is_none()).await;
    }

    #[tokio::test]
    async fn a_folder_left_by_a_daemon_that_died_carries_the_mark_the_sweep_reads() {
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;

        let dir = rig.data.path().join("home").join("accounts");
        assert!(dir.join(id.to_string()).join(SIGNING_IN).exists());
        rig.desk.ends(terminal);
    }

    #[tokio::test]
    async fn no_email_address_is_logged() {
        let logged = Logged::everywhere();
        let rig = Rig::new();
        let (id, terminal) = rig.started().await;
        rig.agy.signs_in();
        rig.agy.is_asked_again().await;
        rig.desk.types_exit(terminal).await;

        let outcome = rig.outcome(id).await;

        assert_eq!(
            serde_json::to_value(outcome).unwrap(),
            serde_json::json!({ "state": "machine_signed_in" })
        );
        assert!(!logged.text().contains(EMAIL));
    }
}

#[cfg(test)]
pub(crate) mod codex_sign_in {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use bytes::Bytes;
    use foundry_proto::factory::{AccountKind, AtLimit};
    use foundry_proto::ids::SessionId;
    use futures::stream;
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;

    use super::*;
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(20);

    const SECRET: &str = "a-token-only-codex-may-read";

    const SAID: &str = "a-status-text-nobody-keeps";

    const STUCK: &str = "a-reason-only-the-log-gives";

    pub(crate) const REFUSAL: &str = "vps runs an older Foundry, which cannot run Codex. Update it, or remove it from the fleet, then try again.";

    pub(crate) struct Opened {
        pub(crate) argv: Vec<String>,
        env: Vec<(String, String)>,
        home: PathBuf,
        config: Option<String>,
        marked: bool,
        mode: u32,
    }

    #[derive(Default)]
    pub(crate) struct Plain {
        pub(crate) opened: Mutex<Vec<Opened>>,
        running: Mutex<HashMap<TerminalId, tokio::process::Child>>,
        groups: Mutex<HashMap<TerminalId, i32>>,
        refuses: AtomicBool,
        stuck: AtomicBool,
    }

    impl Plain {
        fn shut(&self, terminal: TerminalId) {
            let group = lock(&self.groups)[&terminal];
            killpg(Pid::from_raw(group), Signal::SIGKILL).unwrap();
        }

        pub(crate) fn sticks(&self, stuck: bool) {
            self.stuck.store(stuck, Ordering::SeqCst);
        }

        pub(crate) fn holds_open(&self, terminal: TerminalId) -> bool {
            lock(&self.groups).contains_key(&terminal)
        }
    }

    impl Holds for Plain {
        fn hold<'a>(
            &'a self,
            argv: &'a [String],
            env: &'a [(String, String)],
        ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
            Box::pin(async move {
                let id = TerminalId::random();
                if self.refuses.load(Ordering::SeqCst) {
                    return Err(TerminalError::Refused {
                        id,
                        reason: "no room".into(),
                    });
                }
                let home = env
                    .iter()
                    .find(|(name, _)| name == "CODEX_HOME")
                    .map(|(_, value)| PathBuf::from(value))
                    .expect("a Codex terminal has a CODEX_HOME");
                lock(&self.opened).push(Opened {
                    argv: argv.to_vec(),
                    env: env.to_vec(),
                    config: std::fs::read_to_string(home.join("config.toml")).ok(),
                    marked: home.join(SIGNING_IN).exists(),
                    mode: std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
                    home,
                });
                let child = tokio::process::Command::new(&argv[0])
                    .args(&argv[1..])
                    .envs(env.iter().cloned())
                    .stdin(std::process::Stdio::null())
                    .process_group(0)
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let group = i32::try_from(child.id().unwrap()).unwrap();
                lock(&self.groups).insert(id, group);
                lock(&self.running).insert(id, child);
                Ok(id)
            })
        }
    }

    impl Watched for Plain {
        fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
            Box::pin(async move {
                let mut child = lock(&self.running)
                    .remove(&terminal)
                    .ok_or(TerminalError::Unknown(terminal))?;
                let output: Output = stream::once(async move {
                    let _ = child.wait().await;
                    Ok(Bytes::new())
                })
                .boxed();
                Ok(output)
            })
        }

        fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
            Box::pin(async move {
                if self.stuck.load(Ordering::SeqCst) {
                    return Err(TerminalError::Refused {
                        id: terminal,
                        reason: STUCK.into(),
                    });
                }
                if let Some(group) = lock(&self.groups).remove(&terminal) {
                    let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
                }
                Ok(())
            })
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Answer {
        Takes,
        Refuses,
        Older,
        Passes,
        Hangs,
        HoldsReAdds,
        LosesReAdds,
    }

    pub(crate) struct Fleet {
        store: Arc<Mutex<Store>>,
        answer: Mutex<Answer>,
        asked: Mutex<Vec<Edit>>,
        opened_when_asked: Mutex<Vec<usize>>,
        plain: Arc<Plain>,
    }

    impl Fleet {
        fn takes(&self, edit: &Edit) {
            let mut store = lock(&self.store);
            let mut held = store.settings().unwrap();
            held.seq += 1;
            match edit.clone() {
                Edit::AppendAccount { provider, identity } => {
                    let order = &mut held.accounts.providers.entry(provider).or_default().order;
                    if !order.contains(&identity) {
                        order.push(identity);
                    }
                }
                Edit::RemoveAccount {
                    provider,
                    identity,
                    removed,
                    ..
                } => {
                    let entry = held.accounts.providers.entry(provider).or_default();
                    if removed {
                        entry.removed.insert(identity);
                    } else {
                        entry.removed.remove(&identity);
                        entry.disabled.remove(&identity);
                    }
                }
                other => panic!("a sign-in sent {other:?}"),
            }
            store.apply_settings(held).unwrap();
        }
    }

    impl Orders for Fleet {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            Box::pin(async move {
                lock(&self.asked).push(edit.clone());
                let opened = lock(&self.plain.opened).len();
                lock(&self.opened_when_asked).push(opened);
                let answer = *lock(&self.answer);
                let re_adds = matches!(edit, Edit::RemoveAccount { removed: false, .. });
                match answer {
                    Answer::HoldsReAdds if re_adds => {
                        while *lock(&self.answer) == Answer::HoldsReAdds {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        self.takes(&edit);
                        Ok(())
                    }
                    Answer::LosesReAdds if re_adds => {
                        self.takes(&edit);
                        Err(NotOrdered::Passing("the answer was lost".into()))
                    }
                    Answer::Takes | Answer::HoldsReAdds | Answer::LosesReAdds => {
                        self.takes(&edit);
                        Ok(())
                    }
                    Answer::Refuses => Err(NotOrdered::Refused(REFUSAL.into())),
                    Answer::Older => Err(NotOrdered::Older("the hub is older".into())),
                    Answer::Passes => Err(NotOrdered::Passing("not linked".into())),
                    Answer::Hangs => std::future::pending().await,
                }
            })
        }
    }

    pub(crate) struct Rig {
        data: tempfile::TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        pub(crate) plain: Arc<Plain>,
        fleet: Arc<Fleet>,
        pub(crate) sign_ins: SignIns,
    }

    fn quick() -> Timing {
        Timing {
            deadline: Duration::from_secs(60),
            kept: Duration::from_secs(3600),
            again: Duration::from_millis(50),
            settle: Duration::from_secs(60),
            recheck: Duration::from_millis(100),
            status: Duration::from_secs(10),
        }
    }

    fn work() -> IdentityKey {
        IdentityKey::new("chatgpt", "Work")
    }

    impl Rig {
        pub(crate) fn new() -> Self {
            Self::timed(quick())
        }

        fn timed(timing: Timing) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let bin = data.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let codex = bin.join("codex");
            std::fs::write(
                &codex,
                format!(
                    "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     printf '%s|%s\\n' \"$*\" \"$CODEX_HOME\" >> \"$here/ran\"\n\
                     case \"$*\" in\n\
                     'login status')\n\
                       while [ -f \"$here/checking\" ]; do sleep 0.02; done\n\
                       echo '{SAID}'\n\
                       if [ -f \"$here/exit\" ]; then exit \"$(cat \"$here/exit\")\"; fi\n\
                       [ -f \"$CODEX_HOME/auth.json\" ] && exit 0\n\
                       exit 1 ;;\n\
                     'login'|'login --device-auth')\n\
                       while [ ! -f \"$here/go\" ]; do sleep 0.02; done\n\
                       if [ -f \"$here/finishes\" ]; then\n\
                         rm -f \"$CODEX_HOME/auth.json\"\n\
                         printf '{SECRET}' > \"$CODEX_HOME/auth.json\"\n\
                         chmod 000 \"$CODEX_HOME/auth.json\"\n\
                       fi\n\
                       while [ -f \"$here/lingers\" ]; do sleep 0.02; done\n\
                       exit 0 ;;\n\
                     esac\n\
                     exit 9\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
            let plain = Arc::new(Plain::default());
            let fleet = Arc::new(Fleet {
                store: store.clone(),
                answer: Mutex::new(Answer::Takes),
                asked: Mutex::new(Vec::new()),
                opened_when_asked: Mutex::new(Vec::new()),
                plain: plain.clone(),
            });
            let sign_ins = SignIns::build(
                me,
                &data.path().join("home"),
                vec!["a-claude-nobody-runs-here".to_owned()],
                store.clone(),
                plain.clone(),
                fleet.clone(),
                timing,
            )
            .with_installers(Installers::stand_in(&bin.join("install.sh")))
            .with_codex(vec![codex.display().to_string()]);
            Self {
                data,
                me,
                store,
                plain,
                fleet,
                sign_ins,
            }
        }

        fn bin(&self, name: &str) -> PathBuf {
            self.data.path().join("bin").join(name)
        }

        fn accounts(&self) -> PathBuf {
            self.data.path().join("home").join("accounts")
        }

        fn folders(&self) -> Vec<PathBuf> {
            std::fs::read_dir(self.accounts())
                .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
                .unwrap_or_default()
        }

        pub(crate) fn answers(&self, answer: Answer) {
            *lock(&self.fleet.answer) = answer;
        }

        pub(crate) fn finishes(&self) {
            std::fs::write(self.bin("finishes"), "").unwrap();
            self.go();
        }

        pub(crate) fn go(&self) {
            std::fs::write(self.bin("go"), "").unwrap();
        }

        pub(crate) fn uninstalls_codex(&self) {
            std::fs::rename(self.bin("codex"), self.bin("away")).unwrap();
        }

        pub(crate) fn installs(&self, script: &str) {
            let bin = self.data.path().join("bin");
            std::fs::write(
                self.bin("install.sh"),
                format!("bin='{}'\n{script}\n", bin.display()),
            )
            .unwrap();
        }

        pub(crate) fn opens_no_terminal(&self) {
            self.plain.refuses.store(true, Ordering::SeqCst);
        }

        fn running(&self, codex: &str) -> SignIns {
            SignIns::build(
                self.me,
                &self.data.path().join("home"),
                vec!["a-claude-nobody-runs-here".to_owned()],
                self.store.clone(),
                self.plain.clone(),
                self.fleet.clone(),
                quick(),
            )
            .with_installers(Installers::stand_in(&self.bin("install.sh")))
            .with_codex(vec![codex.to_owned()])
        }

        fn exits(&self, code: i32) {
            std::fs::write(self.bin("exit"), code.to_string()).unwrap();
        }

        fn ran(&self) -> Vec<(String, PathBuf)> {
            std::fs::read_to_string(self.bin("ran"))
                .unwrap_or_default()
                .lines()
                .map(|line| {
                    let (argv, home) = line.split_once('|').unwrap();
                    (argv.to_owned(), PathBuf::from(home))
                })
                .collect()
        }

        pub(crate) async fn outcome(&self, id: AccountId) -> Outcome {
            tokio::time::timeout(WAIT, async {
                loop {
                    match self.sign_ins.outcome(id) {
                        Some(Outcome::Pending) => {}
                        Some(outcome) => return outcome,
                        None => panic!("the sign-in is not known"),
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the sign-in ends within the wait")
        }

        async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
            tokio::time::timeout(WAIT, async {
                while !done(self) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{what} within the wait"));
        }

        async fn signed(&self) -> (AccountId, Outcome) {
            let (id, _) = self.sign_ins.start_codex("Work", false).await.unwrap();
            (id, self.outcome(id).await)
        }

        pub(crate) fn records(&self) -> Vec<AccountRecord> {
            lock(&self.store).accounts().unwrap()
        }

        fn version(&self) -> Option<u64> {
            lock(&self.store).highest_factory_version(self.me).unwrap()
        }

        fn codex_settings(&self) -> foundry_proto::settings::ProviderAccounts {
            lock(&self.store)
                .settings()
                .unwrap()
                .accounts
                .providers
                .get(&Provider::Codex)
                .cloned()
                .unwrap_or_default()
        }

        fn write(&self, record: &AccountRecord) {
            lock(&self.store)
                .write_own_factory(self.me, FactoryBody::Account(record.clone()))
                .unwrap();
        }

        fn has(&self, status: AccountStatus, signed_in: bool) -> AccountRecord {
            let id = AccountId::random();
            let directory = self.accounts().join(id.to_string());
            private_folder(&directory).unwrap();
            std::fs::write(directory.join("config.toml"), "kept = true\n").unwrap();
            std::fs::create_dir(directory.join("sessions")).unwrap();
            std::fs::write(directory.join("sessions").join("one.jsonl"), "a talk").unwrap();
            if signed_in {
                std::fs::write(directory.join("auth.json"), SECRET).unwrap();
            }
            let record = AccountRecord {
                kind: AccountKind::Subscription,
                id,
                owner: self.me,
                provider: Provider::Codex,
                identity: work(),
                email: "Work".into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status,
                at_limit: (status == AccountStatus::AtLimit).then(|| AtLimit {
                    session: SessionId::random(),
                    name: "a session".into(),
                }),
                removed: false,
            };
            self.write(&record);
            record
        }

        fn had(&self, status: AccountStatus) -> AccountRecord {
            let record = AccountRecord {
                removed: true,
                ..self.has(status, true)
            };
            self.write(&record);
            self.fleet.takes(&Edit::RemoveAccount {
                provider: Provider::Codex,
                identity: work(),
                removed: true,
                re_add: None,
            });
            record
        }

        async fn re_adds(&self) {
            tokio::time::timeout(WAIT, async {
                while !lock(&self.fleet.asked)
                    .iter()
                    .any(|edit| matches!(edit, Edit::RemoveAccount { removed: false, .. }))
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the re-add is asked for within the wait");
        }
    }

    mod not_installed {
        use super::*;

        const FAILED: &str = "Codex could not be installed on this machine, so no account was added. Its terminal says why.";

        const FAILED_AGAIN: &str = "Codex could not be installed on this machine, so nothing changed. Its terminal says why.";

        #[tokio::test]
        async fn it_is_installed_without_the_accounts_folder_and_then_signed_in_to() {
            for (device_auth, login) in [(false, "login"), (true, "login --device-auth")] {
                let rig = Rig::new();
                rig.uninstalls_codex();
                rig.installs("env > \"$bin/installer-env\"\nmv \"$bin/away\" \"$bin/codex\"");
                rig.finishes();

                let (id, _) = rig.sign_ins.start_codex("Work", device_auth).await.unwrap();

                assert_eq!(rig.outcome(id).await, signed_in());
                let folder = rig.accounts().join(id.to_string());
                assert_eq!(rig.ran()[0], (login.to_owned(), folder.clone()));
                assert_eq!(rig.folders(), std::slice::from_ref(&folder));
                assert_eq!(rig.records().len(), 1);
                let opened = &lock(&rig.plain.opened)[0];
                let home = ("CODEX_HOME".to_owned(), folder.display().to_string());
                assert!(opened.env.contains(&home), "{:?}", opened.env);
                let env = std::fs::read_to_string(rig.bin("installer-env")).unwrap();
                let set = |name: &str| {
                    env.lines()
                        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                };
                assert_eq!(set("CODEX_HOME"), None);
                assert_eq!(set("CLAUDE_CONFIG_DIR"), None);
                assert_eq!(set("CODEX_NON_INTERACTIVE"), Some("1"));
            }
        }

        #[tokio::test]
        async fn a_first_sign_in_says_the_install_failed_and_leaves_no_folder_and_no_record() {
            for script in ["exit 5", "true"] {
                let rig = Rig::new();
                rig.uninstalls_codex();
                rig.installs(script);

                let (_, outcome) = rig.signed().await;

                assert_eq!(outcome, failed(FAILED));
                assert!(rig.folders().is_empty());
                assert!(rig.records().is_empty());
                assert!(rig.ran().is_empty());
                assert_eq!(rig.codex_settings().order, [work()]);
            }
        }

        #[tokio::test]
        async fn an_account_already_on_the_machine_is_untouched() {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, true);
            let folder = PathBuf::from(&record.directory);
            let (before, version) = (contents(&folder), rig.version());
            rig.uninstalls_codex();

            let (_, outcome) = rig.signed().await;

            assert_eq!(outcome, failed(FAILED_AGAIN));
            assert_eq!(contents(&folder), before);
            assert_eq!(rig.folders(), [folder]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }

        #[tokio::test]
        async fn an_account_already_on_the_machine_is_untouched_by_a_cancel_during_the_install() {
            for signed_in_before in [false, true] {
                let rig = Rig::new();
                let record = rig.has(AccountStatus::SignedOut, signed_in_before);
                let folder = PathBuf::from(&record.directory);
                let (before, version) = (contents(&folder), rig.version());
                rig.uninstalls_codex();
                rig.installs("touch \"$bin/installing\"\nexec sleep 600");
                let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
                rig.until("the installer runs", |rig| rig.bin("installing").exists())
                    .await;

                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

                assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
                assert_eq!(contents(&folder), before);
                assert_eq!(rig.folders(), [folder]);
                assert_eq!(rig.records(), [record]);
                assert_eq!(rig.version(), version);
            }
        }

        #[tokio::test]
        async fn an_account_removed_from_the_machine_stays_removed() {
            let rig = Rig::new();
            let record = rig.had(AccountStatus::Ready);
            let folders = rig.folders();
            rig.uninstalls_codex();

            let (_, outcome) = rig.signed().await;

            assert_eq!(outcome, failed(FAILED));
            assert_eq!(rig.folders(), folders);
            assert_eq!(rig.records(), [record]);
            assert!(rig.codex_settings().removed.contains(&work()));
        }

        #[tokio::test]
        async fn a_terminal_that_does_not_open_leaves_no_folder() {
            let rig = Rig::new();
            rig.uninstalls_codex();
            rig.opens_no_terminal();

            let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

            assert!(matches!(error, SignInError::Terminal(_)), "{error}");
            assert!(rig.folders().is_empty());
        }

        #[tokio::test]
        async fn a_bare_name_is_looked_up_on_the_daemons_path() {
            let rig = Rig::new();

            rig.running("a-codex-nobody-installed")
                .start_codex("Work", false)
                .await
                .unwrap();

            let argv = lock(&rig.plain.opened)[0].argv.clone();
            assert_eq!(argv[..2], ["sh", "-c"]);
            assert_eq!(
                argv[argv.len() - 2..],
                ["a-codex-nobody-installed", "login"]
            );

            rig.running("true")
                .start_codex("Work", false)
                .await
                .unwrap();

            assert_eq!(lock(&rig.plain.opened)[1].argv, ["true", "login"]);
        }

        #[tokio::test]
        async fn a_program_that_is_there_but_does_not_start_is_not_called_missing() {
            let rig = Rig::new();
            rig.opens_no_terminal();
            std::fs::set_permissions(rig.bin("codex"), std::fs::Permissions::from_mode(0o644))
                .unwrap();

            let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

            assert!(matches!(error, SignInError::Terminal(_)), "{error}");
        }

        #[test]
        fn a_program_is_looked_for_in_every_folder_of_the_search_path() {
            let root = tempfile::tempdir().unwrap();
            let [empty, folder, dangling, holds] =
                ["empty", "folder", "dangling", "holds"].map(|name| root.path().join(name));
            for dir in [&empty, &folder, &dangling, &holds] {
                std::fs::create_dir(dir).unwrap();
            }
            std::fs::create_dir(folder.join("codex")).unwrap();
            std::os::unix::fs::symlink(root.path().join("gone"), dangling.join("codex")).unwrap();
            std::fs::write(holds.join("codex"), "").unwrap();
            let lacks = |dirs: &[&Path]| {
                let search = std::env::join_paths(dirs).unwrap();
                lacks_program(&["codex".to_owned()], Some(&search))
            };

            assert!(lacks(&[&empty, &folder, &dangling]));
            assert!(!lacks(&[&empty, &folder, &dangling, &holds]));
            assert!(!lacks_program(&["codex".to_owned()], None));
            assert!(!lacks_program(&[], Some(holds.as_os_str())));
        }

        #[test]
        fn a_program_in_a_folder_the_daemon_may_not_read_is_not_called_missing() {
            let root = tempfile::tempdir().unwrap();
            let shut = root.path().join("shut");
            std::fs::create_dir(&shut).unwrap();
            std::fs::write(shut.join("codex"), "").unwrap();
            let mode = |bits| {
                std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(bits)).unwrap();
            };

            mode(0o000);
            let lacks = lacks_program(&["codex".to_owned()], Some(shut.as_os_str()));
            mode(0o700);

            assert!(!lacks);
        }
    }

    fn contents(dir: &Path) -> Vec<(String, u64)> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().unwrap().is_dir() {
                found.extend(
                    contents(&entry.path())
                        .into_iter()
                        .map(|(inner, size)| (format!("{name}/{inner}"), size)),
                );
            } else {
                found.push((name, entry.metadata().unwrap().len()));
            }
        }
        found.sort();
        found
    }

    fn signed_in() -> Outcome {
        Outcome::SignedIn {
            email: "Work".into(),
            plan: Plan::default(),
        }
    }

    fn failed(reason: &str) -> Outcome {
        Outcome::Failed {
            reason: reason.into(),
        }
    }

    mod cancelled_codex_sign_in {
        use super::*;

        impl Rig {
            fn holds_the_check(&self) {
                std::fs::write(self.bin("checking"), "").unwrap();
            }

            fn lets_the_check_go(&self) {
                std::fs::remove_file(self.bin("checking")).unwrap();
            }

            async fn stands(&self, id: AccountId, was: AccountRecord) {
                assert_eq!(self.outcome(id).await, signed_in());
                let [now] = <[_; 1]>::try_from(self.records()).unwrap();
                assert_eq!(now.status, AccountStatus::Ready);
                assert_eq!((now.id, now.directory), (was.id, was.directory));
            }

            fn checks(&self) -> usize {
                let ran = self.ran();
                ran.iter()
                    .filter(|(argv, _)| argv == "login status")
                    .count()
            }
        }

        #[tokio::test]
        async fn a_cancelled_first_sign_in_leaves_no_folder_and_no_record() {
            let rig = Rig::new();
            let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert!(!rig.plain.holds_open(terminal));
            assert_eq!(rig.outcome(id).await, failed(CODEX_NOT_SIGNED_IN));
            assert_eq!(rig.checks(), 0);
            assert!(rig.folders().is_empty());
            assert!(rig.records().is_empty());
        }

        #[tokio::test]
        async fn a_first_sign_in_cancelled_while_its_login_is_checked_leaves_nothing() {
            let rig = Rig::new();
            rig.holds_the_check();
            rig.finishes();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.until("the login is checked", |rig| rig.checks() == 1)
                .await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            rig.lets_the_check_go();

            assert_eq!(rig.outcome(id).await, failed(CODEX_NOT_SIGNED_IN));
            assert!(rig.folders().is_empty());
            assert!(rig.records().is_empty());
        }

        #[tokio::test]
        async fn a_cancelled_sign_in_again_keeps_the_account_its_folder_and_its_status() {
            for status in [AccountStatus::SignedOut, AccountStatus::Ready] {
                let rig = Rig::new();
                let record = rig.has(status, true);
                let folder = PathBuf::from(&record.directory);
                let (before, version) = (contents(&folder), rig.version());
                let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();

                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

                assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
                assert_eq!(rig.records(), [record]);
                assert_eq!(rig.version(), version);
                assert_eq!(contents(&folder), before);
            }
        }

        #[tokio::test]
        async fn a_sign_in_again_cancelled_while_its_new_login_is_checked_stands() {
            for signed_in_before in [false, true] {
                let rig = Rig::new();
                let record = rig.has(AccountStatus::SignedOut, signed_in_before);
                rig.holds_the_check();
                rig.finishes();
                let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
                rig.until("the login is checked", |rig| rig.checks() == 1)
                    .await;

                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
                rig.lets_the_check_go();

                rig.stands(id, record).await;
            }
        }

        #[tokio::test]
        async fn a_sign_in_again_cancelled_once_codex_wrote_its_new_login_stands() {
            for signed_in_before in [false, true] {
                let rig = Rig::new();
                let record = rig.has(AccountStatus::SignedOut, signed_in_before);
                let folder = PathBuf::from(&record.directory);
                let before = codex_auth::login_file(&folder);
                assert_eq!(before.is_some(), signed_in_before);
                std::fs::write(rig.bin("lingers"), "").unwrap();
                rig.finishes();
                let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
                rig.until("the new login is written", |_| {
                    let now = codex_auth::login_file(&folder);
                    now.is_some() && now != before
                })
                .await;
                assert!(rig.plain.holds_open(terminal));

                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);

                assert!(!rig.plain.holds_open(terminal));
                rig.stands(id, record).await;
            }
        }

        #[tokio::test]
        async fn a_cancel_whose_terminal_stays_open_says_so_and_the_next_one_ends_it() {
            let rig = Rig::new();
            let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.plain.sticks(true);

            for _ in 0..2 {
                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::StillOpen);
                assert!(rig.plain.holds_open(terminal));
                assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
            }
            rig.plain.sticks(false);

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert!(!rig.plain.holds_open(terminal));
            assert_eq!(rig.outcome(id).await, failed(CODEX_NOT_SIGNED_IN));
            assert!(rig.folders().is_empty());
        }

        #[tokio::test]
        async fn a_terminal_that_stays_open_after_the_new_login_is_told_before_the_login_is() {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, false);
            let folder = PathBuf::from(&record.directory);
            std::fs::write(rig.bin("lingers"), "").unwrap();
            rig.finishes();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.until("the new login is written", |_| {
                codex_auth::login_file(&folder).is_some()
            })
            .await;
            rig.plain.sticks(true);

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::StillOpen);
            rig.plain.sticks(false);

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
            rig.stands(id, record).await;
        }

        #[tokio::test]
        async fn a_sign_in_again_cancelled_with_no_login_in_its_folder_is_ended() {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::Ready, true);
            let folder = PathBuf::from(&record.directory);
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            std::fs::remove_file(folder.join("auth.json")).unwrap();
            assert_eq!(codex_auth::login_file(&folder), None);

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
            assert!(folder.is_dir());
            assert_eq!(rig.records(), [record]);
        }

        #[tokio::test]
        async fn a_cancel_with_no_login_file_holds_when_the_check_passes() {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, false);
            let folder = PathBuf::from(&record.directory);
            rig.exits(0);
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
            assert_eq!(rig.checks(), 1);
            assert_eq!(codex_auth::login_file(&folder), None);
            assert_eq!(rig.records(), [record]);
        }

        #[tokio::test]
        async fn a_new_login_that_fails_its_check_is_never_told_as_nothing_changed() {
            for (exit, reason) in [(1, NEW_LOGIN_REFUSED), (2, NEW_LOGIN_UNCHECKED)] {
                for signed_in_before in [false, true] {
                    for cancels in [false, true] {
                        let rig = Rig::new();
                        let record = rig.has(AccountStatus::SignedOut, signed_in_before);
                        rig.exits(exit);
                        rig.holds_the_check();
                        rig.finishes();
                        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
                        rig.until("the login is checked", |rig| rig.checks() == 1)
                            .await;

                        if cancels {
                            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
                        }
                        rig.lets_the_check_go();

                        assert_eq!(
                            rig.outcome(id).await,
                            failed(reason),
                            "{exit} {signed_in_before} {cancels}"
                        );
                        assert_eq!(rig.records(), [record]);
                    }
                }
            }
        }

        #[tokio::test]
        async fn a_check_that_fails_with_no_new_login_says_nothing_changed() {
            for (exit, reason) in [(1, NOTHING_CHANGED), (2, UNCHECKED_AND_UNCHANGED)] {
                let rig = Rig::new();
                let record = rig.has(AccountStatus::SignedOut, false);
                rig.exits(exit);
                rig.go();

                assert_eq!(rig.signed().await.1, failed(reason), "{exit}");
                assert_eq!(rig.records(), [record]);
            }
        }

        #[tokio::test]
        async fn a_terminal_another_close_ended_first_counts_as_closed() {
            struct Gone;

            impl Watched for Gone {
                fn attach(&self, id: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
                    Box::pin(async move { Err(TerminalError::Unknown(id)) })
                }

                fn close(&self, id: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
                    Box::pin(async move { Err(TerminalError::Unknown(id)) })
                }
            }

            assert_eq!(close(&Gone, TerminalId::random()).await, Cancelled::Ended);
        }

        #[tokio::test]
        async fn a_cancel_once_the_account_is_being_added_is_too_late() {
            let rig = Rig::new();
            rig.had(AccountStatus::Ready);
            rig.answers(Answer::HoldsReAdds);
            rig.finishes();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.re_adds().await;
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
            rig.answers(Answer::Takes);

            assert_eq!(rig.outcome(id).await, signed_in());
            let records = rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(!records[0].removed);
        }
    }

    const NOT_FINISHED: &str = "The sign-in ended before Codex was signed in, so no account was added. Start it again and finish the sign-in in its terminal.";

    const NOTHING_CHANGED: &str =
        "The sign-in ended before Codex was signed in, so nothing changed.";

    const UNCHECKED_AND_UNCHANGED: &str = "The sign-in could not be checked, so nothing changed. Start it again; if it fails again, this machine's daemon log says why.";

    const NEW_LOGIN_REFUSED: &str = "Codex wrote a new login for this account, but reports that it is not signed in. Start the sign-in again and finish it in its terminal.";

    const NEW_LOGIN_UNCHECKED: &str = "Codex wrote a new login for this account, but the login could not be checked, so the account's status did not change. Start the sign-in again; if it fails again, this machine's daemon log says why.";

    #[tokio::test]
    async fn a_first_sign_in_keeps_a_private_folder_a_record_and_a_place_in_the_order() {
        let logged = Logged::everywhere();
        let rig = Rig::new();
        rig.finishes();

        let (id, outcome) = rig.signed().await;

        assert_eq!(outcome, signed_in());
        let folder = rig.accounts().join(id.to_string());
        {
            let opened = lock(&rig.plain.opened);
            assert_eq!(opened.len(), 1);
            assert_eq!(
                opened[0].argv,
                [rig.bin("codex").display().to_string(), "login".to_owned()]
            );
            assert_eq!(
                opened[0].env,
                [("CODEX_HOME".to_owned(), folder.display().to_string())]
            );
            assert_eq!(opened[0].home, folder);
            assert_eq!(opened[0].mode, 0o700);
            assert!(opened[0].marked);
            assert_eq!(
                opened[0].config.as_deref(),
                Some("cli_auth_credentials_store = \"file\"\nforced_login_method = \"chatgpt\"\n")
            );
        }
        let records = rig.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, id);
        assert_eq!(records[0].provider, Provider::Codex);
        assert_eq!(records[0].kind, AccountKind::Subscription);
        assert_eq!(records[0].identity.to_string(), "chatgpt/Work");
        assert_eq!(records[0].email, "Work");
        assert_eq!(records[0].directory, folder.display().to_string());
        assert_eq!(records[0].status, AccountStatus::Ready);
        assert!(!records[0].default_login);
        assert_eq!(rig.codex_settings().order, [work()]);
        assert!(!folder.join(SIGNING_IN).exists());
        assert!(!folder.join(ADDING).exists());
        assert_eq!(
            serde_json::to_value(&outcome).unwrap(),
            serde_json::json!({ "state": "signed_in", "email": "Work", "plan": {} })
        );
        let kept = serde_json::to_string(&records).unwrap();
        for text in [logged.text(), kept] {
            assert!(!text.contains(SECRET));
            assert!(!text.contains(SAID));
        }
    }

    #[tokio::test]
    async fn device_auth_is_passed_only_when_it_is_asked_for() {
        let rig = Rig::new();
        rig.go();

        let (id, _) = rig.sign_ins.start_codex("Work", true).await.unwrap();
        rig.outcome(id).await;

        assert_eq!(
            lock(&rig.plain.opened)[0].argv[1..],
            ["login", "--device-auth"]
        );
    }

    #[tokio::test]
    async fn the_append_is_answered_before_a_first_sign_in_opens_its_terminal() {
        let rig = Rig::new();
        rig.go();

        rig.signed().await;

        let appended = Edit::AppendAccount {
            provider: Provider::Codex,
            identity: work(),
        };
        assert_eq!(*lock(&rig.fleet.asked), [appended]);
        assert_eq!(*lock(&rig.fleet.opened_when_asked), [0]);
    }

    #[tokio::test]
    async fn a_refused_append_opens_nothing_makes_nothing_and_says_the_refusal() {
        for (answer, said) in [
            (Answer::Refuses, REFUSAL),
            (Answer::Older, "the hub is older"),
        ] {
            let rig = Rig::new();
            rig.answers(answer);

            let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

            assert_eq!(error.to_string(), said);
            assert!(matches!(error, SignInError::Order(_)));
            assert!(lock(&rig.plain.opened).is_empty());
            assert!(rig.folders().is_empty());
            assert!(rig.records().is_empty());
            assert!(rig.ran().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_append_unanswered_for_ten_seconds_opens_nothing_and_makes_nothing() {
        for answer in [Answer::Hangs, Answer::Passes] {
            let rig = Rig::new();
            rig.answers(answer);
            let began = tokio::time::Instant::now();

            let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

            assert_eq!(
                error.to_string(),
                "Foundry could not reach the rest of the fleet. Try again."
            );
            assert!(matches!(error, SignInError::Unreached));
            let waited = began.elapsed();
            assert!(waited >= Duration::from_secs(10), "{waited:?}");
            assert!(waited < Duration::from_secs(11), "{waited:?}");
            assert!(lock(&rig.plain.opened).is_empty());
            assert!(rig.folders().is_empty());
            assert!(rig.records().is_empty());
        }
    }

    #[tokio::test]
    async fn a_first_sign_in_that_is_not_finished_leaves_no_folder_and_no_record() {
        let rig = Rig::new();
        rig.go();

        assert_eq!(rig.signed().await.1, failed(NOT_FINISHED));
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());

        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.plain.shut(terminal);

        assert_eq!(rig.outcome(id).await, failed(NOT_FINISHED));
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());

        let rig = Rig::timed(Timing {
            deadline: Duration::from_millis(100),
            ..quick()
        });

        assert_eq!(rig.signed().await.1, failed(TOO_LATE));
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());
    }

    #[tokio::test]
    async fn a_first_sign_in_that_cannot_be_checked_leaves_no_folder_and_no_record() {
        let rig = Rig::new();
        rig.exits(2);
        rig.finishes();

        assert_eq!(rig.signed().await.1, failed(NOT_CHECKED));
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());
    }

    #[tokio::test]
    async fn a_terminal_that_does_not_open_leaves_a_new_folder_nowhere_and_an_account_untouched() {
        let rig = Rig::new();
        rig.plain.refuses.store(true, Ordering::SeqCst);

        let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

        assert!(matches!(error, SignInError::Terminal(_)));
        assert!(rig.folders().is_empty());

        let record = rig.has(AccountStatus::SignedOut, false);
        let before = contents(Path::new(&record.directory));

        rig.sign_ins.start_codex("Work", false).await.unwrap_err();

        assert_eq!(contents(Path::new(&record.directory)), before);
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn signing_in_again_makes_a_signed_out_account_ready_in_its_own_folder() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, false);
        rig.answers(Answer::Refuses);
        rig.finishes();

        let (_, outcome) = rig.signed().await;

        assert_eq!(outcome, signed_in());
        let ready = AccountRecord {
            status: AccountStatus::Ready,
            ..record.clone()
        };
        assert_eq!(rig.records(), [ready]);
        let folder = PathBuf::from(&record.directory);
        assert_eq!(rig.folders(), std::slice::from_ref(&folder));
        assert_eq!(
            contents(&folder),
            [
                ("auth.json".to_owned(), SECRET.len() as u64),
                ("config.toml".to_owned(), 12),
                ("sessions/one.jsonl".to_owned(), 6),
            ]
        );
        let opened = lock(&rig.plain.opened);
        assert_eq!(opened[0].home, folder);
        assert!(!opened[0].marked);
        assert!(lock(&rig.fleet.asked).is_empty());
    }

    #[tokio::test]
    async fn signing_in_again_without_finishing_changes_nothing() {
        for status in [
            AccountStatus::SignedOut,
            AccountStatus::Ready,
            AccountStatus::Failed,
            AccountStatus::AtLimit,
        ] {
            for (ends, signed_in) in [
                ("cancelled", false),
                ("cancelled", true),
                ("closed", false),
                ("closed", true),
                ("late", false),
                ("late", true),
            ] {
                let rig = Rig::timed(Timing {
                    deadline: if ends == "late" {
                        Duration::from_millis(100)
                    } else {
                        Duration::from_secs(60)
                    },
                    ..quick()
                });
                let record = rig.has(status, signed_in);
                let before = contents(Path::new(&record.directory));
                let version = rig.version();
                if ends == "cancelled" {
                    rig.go();
                }
                let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
                if ends == "closed" {
                    rig.plain.shut(terminal);
                }

                let wanted = if ends == "late" {
                    TOO_LATE
                } else {
                    NOTHING_CHANGED
                };
                assert_eq!(
                    rig.outcome(id).await,
                    failed(wanted),
                    "{status:?} {ends} {signed_in}"
                );
                assert_eq!(rig.records(), std::slice::from_ref(&record), "{ends}");
                assert_eq!(rig.version(), version, "{status:?} {ends}");
                assert_eq!(contents(Path::new(&record.directory)), before, "{ends}");
                assert!(!lock(&rig.plain.opened)[0].marked, "{ends}");
            }
        }
    }

    #[tokio::test]
    async fn signing_in_again_that_cannot_be_checked_says_so_and_changes_nothing() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, false);
        rig.exits(2);
        rig.finishes();

        assert_eq!(rig.signed().await.1, failed(AGAIN_NOT_CHECKED));
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn signing_in_again_takes_no_account_off_failed_or_at_limit() {
        for status in [AccountStatus::Failed, AccountStatus::AtLimit] {
            for held in [false, true] {
                let rig = Rig::new();
                let record = rig.has(status, held);
                rig.finishes();

                assert_eq!(rig.signed().await.1, signed_in(), "{status:?} {held}");
                assert_eq!(rig.records(), [record]);
            }
        }
    }

    #[tokio::test]
    async fn an_account_removed_while_it_is_signed_in_again_stays_removed() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, false);
        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        let removed = AccountRecord {
            removed: true,
            ..record
        };
        rig.write(&removed);
        let version = rig.version();
        rig.finishes();

        assert_eq!(rig.outcome(id).await, failed(NOT_KEPT));
        assert_eq!(rig.records(), [removed]);
        assert_eq!(rig.version(), version);
    }

    #[tokio::test]
    async fn signing_in_again_makes_what_is_missing_of_the_folder_before_the_terminal() {
        for gone in ["the folder", "config.toml"] {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, false);
            let folder = PathBuf::from(&record.directory);
            if gone == "the folder" {
                std::fs::remove_dir_all(&folder).unwrap();
            } else {
                std::fs::remove_file(folder.join(gone)).unwrap();
            }
            rig.finishes();

            assert_eq!(rig.signed().await.1, signed_in(), "{gone}");

            let opened = lock(&rig.plain.opened);
            assert_eq!(opened[0].home, folder, "{gone}");
            assert_eq!(opened[0].mode, 0o700, "{gone}");
            assert!(!opened[0].marked, "{gone}");
            assert_eq!(
                opened[0].config.as_deref(),
                Some("cli_auth_credentials_store = \"file\"\nforced_login_method = \"chatgpt\"\n"),
                "{gone}"
            );
            assert_eq!(rig.records()[0].status, AccountStatus::Ready, "{gone}");
        }
    }

    #[tokio::test]
    async fn two_first_sign_ins_with_one_label_keep_one_account_and_neither_is_a_duplicate() {
        let rig = Rig::new();
        let (one, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        let (two, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        for id in [one, two] {
            let folder = rig.accounts().join(id.to_string());
            std::fs::write(folder.join("config.toml"), id.to_string()).unwrap();
        }
        rig.finishes();

        assert_eq!(rig.outcome(one).await, signed_in());
        assert_eq!(rig.outcome(two).await, signed_in());
        let records = rig.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, AccountStatus::Ready);
        let folder = PathBuf::from(&records[0].directory);
        assert_eq!(rig.folders(), std::slice::from_ref(&folder));
        assert!(folder.join("auth.json").exists());
        assert!(!folder.join(SIGNING_IN).exists());
        assert_eq!(
            std::fs::read_to_string(folder.join("config.toml")).unwrap(),
            records[0].id.to_string()
        );
    }

    #[tokio::test]
    async fn two_sign_ins_of_a_removed_label_bring_back_one_account_and_neither_is_a_duplicate() {
        let rig = Rig::new();
        let record = rig.had(AccountStatus::Ready);
        let (one, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        let (two, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.answers(Answer::HoldsReAdds);
        rig.finishes();
        rig.re_adds().await;
        tokio::time::sleep(Duration::from_millis(500)).await;

        for id in [one, two] {
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        }
        rig.answers(Answer::Takes);

        assert_eq!(rig.outcome(one).await, signed_in());
        assert_eq!(rig.outcome(two).await, signed_in());
        let back = AccountRecord {
            removed: false,
            ..record.clone()
        };
        assert_eq!(rig.records(), [back]);
        assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
        assert!(rig.codex_settings().removed.is_empty());
    }

    #[tokio::test]
    async fn another_label_signs_in_while_a_removed_one_waits_on_the_fleet() {
        let rig = Rig::new();
        rig.had(AccountStatus::Ready);
        rig.answers(Answer::HoldsReAdds);
        rig.finishes();
        let (work, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.re_adds().await;

        let (home, _) = rig.sign_ins.start_codex("Home", false).await.unwrap();

        assert_eq!(
            rig.outcome(home).await,
            Outcome::SignedIn {
                email: "Home".into(),
                plan: Plan::default(),
            }
        );
        assert_eq!(rig.sign_ins.outcome(work), Some(Outcome::Pending));
        rig.answers(Answer::Takes);
        assert_eq!(rig.outcome(work).await, signed_in());
        assert_eq!(rig.records().iter().filter(|r| !r.removed).count(), 2);
    }

    #[tokio::test]
    async fn a_label_whose_re_add_goes_unanswered_goes_back_to_codexs_removed_accounts() {
        let rig = Rig::timed(Timing {
            settle: Duration::from_millis(500),
            ..quick()
        });
        let record = rig.had(AccountStatus::Ready);
        rig.answers(Answer::LosesReAdds);
        rig.finishes();

        assert_eq!(rig.signed().await.1, failed(NOT_KEPT));

        assert_eq!(rig.records(), std::slice::from_ref(&record));
        assert_eq!(rig.codex_settings().removed, BTreeSet::from([work()]));
        let settings = lock(&rig.store).settings().unwrap();
        assert!(!settings.accounts.providers.contains_key(&Provider::Claude));
        let folder = PathBuf::from(&record.directory);
        assert!(folder.join("sessions").join("one.jsonl").exists());
        for marker in [SIGNING_IN, ADDING, REMOVING] {
            assert!(!folder.join(marker).exists(), "{marker}");
        }
    }

    #[tokio::test]
    async fn a_removed_label_comes_back_with_its_folder_its_conversations_and_its_status() {
        for (held, wanted) in [
            (AccountStatus::Ready, AccountStatus::Ready),
            (AccountStatus::SignedOut, AccountStatus::Ready),
            (AccountStatus::Failed, AccountStatus::Failed),
            (AccountStatus::AtLimit, AccountStatus::AtLimit),
        ] {
            let rig = Rig::new();
            let record = rig.had(held);
            rig.finishes();

            assert_eq!(rig.signed().await.1, signed_in());

            let back = AccountRecord {
                removed: false,
                status: wanted,
                ..record.clone()
            };
            assert_eq!(rig.records(), [back]);
            assert!(rig.codex_settings().removed.is_empty());
            assert_eq!(rig.codex_settings().order, [work()]);
            let folder = PathBuf::from(&record.directory);
            assert_eq!(rig.folders(), std::slice::from_ref(&folder));
            assert!(folder.join("sessions").join("one.jsonl").exists());
            assert_eq!(
                std::fs::read_to_string(folder.join("config.toml")).unwrap(),
                "kept = true\n"
            );
            for marker in [SIGNING_IN, ADDING, REMOVING] {
                assert!(!folder.join(marker).exists(), "{marker}");
            }
        }
    }

    #[tokio::test]
    async fn a_removed_label_whose_folder_lost_its_config_comes_back_with_a_fresh_one() {
        for whole_folder in [false, true] {
            let rig = Rig::new();
            let record = rig.had(AccountStatus::Ready);
            let folder = PathBuf::from(&record.directory);
            if whole_folder {
                std::fs::remove_dir_all(&folder).unwrap();
            } else {
                std::fs::remove_file(folder.join("config.toml")).unwrap();
                std::fs::remove_file(folder.join("auth.json")).unwrap();
            }
            rig.finishes();

            assert_eq!(rig.signed().await.1, signed_in());

            assert_eq!(rig.folders(), std::slice::from_ref(&folder));
            assert_eq!(
                std::fs::read_to_string(folder.join("config.toml")).unwrap(),
                codex_auth::CONFIG
            );
            assert!(folder.join("auth.json").exists());
            assert_eq!(
                folder.join("sessions").join("one.jsonl").exists(),
                !whole_folder
            );
        }
    }

    #[tokio::test]
    async fn a_removed_label_that_is_not_signed_in_stays_removed_with_its_folder() {
        let rig = Rig::new();
        let record = AccountRecord {
            removed: true,
            ..rig.has(AccountStatus::Ready, true)
        };
        rig.write(&record);
        let before = contents(Path::new(&record.directory));
        rig.go();

        assert_eq!(rig.signed().await.1, failed(NOT_FINISHED));
        assert_eq!(rig.records(), std::slice::from_ref(&record));
        assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
        assert_eq!(contents(Path::new(&record.directory)), before);
    }

    #[tokio::test]
    async fn a_claude_account_with_the_labels_identity_is_not_the_codex_account() {
        let rig = Rig::new();
        let claude = AccountRecord {
            provider: Provider::Claude,
            ..rig.has(AccountStatus::Ready, false)
        };
        rig.write(&claude);
        rig.finishes();

        let (id, outcome) = rig.signed().await;

        assert_eq!(outcome, signed_in());
        let records = rig.records();
        assert_eq!(records.len(), 2);
        assert!(records.contains(&claude));
        assert!(records.iter().any(|record| record.id == id));
    }

    #[tokio::test]
    async fn no_codex_runs_without_a_home_under_foundrys_accounts() {
        let rig = Rig::new();
        rig.finishes();
        rig.signed().await;
        rig.signed().await;

        let ran = rig.ran();

        assert_eq!(ran.len(), 4);
        for (argv, home) in ran {
            assert!(home.starts_with(rig.accounts()), "{argv}: {home:?}");
        }
    }

    #[tokio::test]
    async fn the_order_keeper_sends_what_a_codex_folder_owes_past_an_older_coordinator() {
        struct OlderOnce {
            fleet: Arc<Fleet>,
            tries: AtomicUsize,
        }
        impl Orders for OlderOnce {
            fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
                if self.tries.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                    return Box::pin(async { Err(NotOrdered::Older("older".into())) });
                }
                self.fleet.edit(edit)
            }
        }

        let mut rig = Rig::new();
        let first = rig.has(AccountStatus::Ready, true);
        let second = AccountRecord {
            identity: IdentityKey::new("chatgpt", "Home"),
            ..rig.has(AccountStatus::Ready, true)
        };
        rig.write(&second);
        for (record, marker) in [(&first, ADDING), (&second, ADDING)] {
            std::fs::write(Path::new(&record.directory).join(marker), "").unwrap();
        }
        let orders = Arc::new(OlderOnce {
            fleet: rig.fleet.clone(),
            tries: AtomicUsize::new(0),
        });
        rig.sign_ins = SignIns::build(
            rig.me,
            &rig.data.path().join("home"),
            Vec::new(),
            rig.store.clone(),
            rig.plain.clone(),
            orders,
            quick(),
        );

        rig.sign_ins.inner.reconcile().await;

        assert_eq!(rig.codex_settings().order.len(), 1);

        for record in [&first, &second] {
            let removed = AccountRecord {
                removed: true,
                ..record.clone()
            };
            rig.write(&removed);
            std::fs::write(Path::new(&record.directory).join(REMOVING), "").unwrap();
        }

        rig.sign_ins.inner.re_remove().await;

        assert_eq!(rig.codex_settings().removed.len(), 1);
    }

    #[test]
    fn a_codex_subscription_of_this_machine_is_live_for_codex_alone() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::Ready, false);
        let live = |record: &AccountRecord| live_of(rig.me, Provider::Codex)(record);
        assert!(live(&record));
        assert!(live_any(rig.me)(&record));
        assert!(live_any(rig.me)(&AccountRecord {
            provider: Provider::Claude,
            ..record.clone()
        }));
        assert!(!live_any(rig.me)(&AccountRecord {
            removed: true,
            ..record.clone()
        }));
        assert!(!live_here(rig.me)(&record));
        assert!(!live_of(rig.me, Provider::Claude)(&record));
        assert!(!live(&AccountRecord {
            kind: AccountKind::ApiKey,
            ..record.clone()
        }));
        assert!(!live(&AccountRecord {
            removed: true,
            ..record.clone()
        }));
        assert!(!live(&AccountRecord {
            owner: MachineId::random(),
            ..record
        }));
    }
}

#[cfg(test)]
pub(crate) mod grok_sign_in {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use bytes::Bytes;
    use foundry_proto::factory::AccountKind;
    use futures::stream;
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;

    use super::*;
    use crate::sessions::grok;

    const WAIT: Duration = Duration::from_secs(20);

    pub(crate) const SECRET: &str = "a-token-only-grok-may-read";

    pub(crate) struct Opened {
        pub(crate) argv: Vec<String>,
        env: Set,
        pub(crate) home: PathBuf,
        marked: bool,
        hooks: bool,
        mode: u32,
    }

    #[derive(Default)]
    pub(crate) struct Screens {
        pub(crate) opened: Mutex<Vec<Opened>>,
        running: Mutex<HashMap<TerminalId, tokio::process::Child>>,
        groups: Mutex<HashMap<TerminalId, i32>>,
        codes: Arc<Mutex<HashMap<TerminalId, i32>>>,
        refuses: AtomicBool,
        loses_codes: AtomicBool,
    }

    impl Holds for Screens {
        fn hold<'a>(
            &'a self,
            argv: &'a [String],
            env: &'a [(String, String)],
        ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
            Box::pin(async move {
                let id = TerminalId::random();
                if self.refuses.load(Ordering::SeqCst) {
                    return Err(TerminalError::Refused {
                        id,
                        reason: "no room".into(),
                    });
                }
                let home = env
                    .iter()
                    .find(|(name, _)| name == "GROK_HOME")
                    .map(|(_, value)| PathBuf::from(value))
                    .expect("a Grok terminal has a GROK_HOME");
                lock(&self.opened).push(Opened {
                    argv: argv.to_vec(),
                    env: env.to_vec(),
                    marked: home.join(SIGNING_IN).exists(),
                    hooks: ["foundry.json", "foundry.sh"]
                        .iter()
                        .all(|name| home.join("hooks").join(name).is_file()),
                    mode: std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
                    home,
                });
                let child = tokio::process::Command::new(&argv[0])
                    .args(&argv[1..])
                    .envs(env.iter().cloned())
                    .stdin(std::process::Stdio::null())
                    .process_group(0)
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let group = i32::try_from(child.id().unwrap()).unwrap();
                lock(&self.groups).insert(id, group);
                lock(&self.running).insert(id, child);
                Ok(id)
            })
        }
    }

    impl Watched for Screens {
        fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
            Box::pin(async move {
                let mut child = lock(&self.running)
                    .remove(&terminal)
                    .ok_or(TerminalError::Unknown(terminal))?;
                let codes = self.codes.clone();
                let output: Output = stream::once(async move {
                    if let Some(code) = child.wait().await.ok().and_then(|exit| exit.code()) {
                        lock(&codes).insert(terminal, code);
                    }
                    Ok(Bytes::new())
                })
                .boxed();
                Ok(output)
            })
        }

        fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
            Box::pin(async move {
                if let Some(group) = lock(&self.groups).remove(&terminal) {
                    let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
                }
                Ok(())
            })
        }

        fn exit_code(&self, terminal: TerminalId) -> Option<i32> {
            if self.loses_codes.load(Ordering::SeqCst) {
                return None;
            }
            lock(&self.codes).get(&terminal).copied()
        }
    }

    #[derive(Default)]
    struct NoOrder {
        asked: AtomicUsize,
    }

    impl Orders for NoOrder {
        fn edit(&self, _edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }

    type Case = (&'static str, fn(&Rig));

    pub(crate) struct Rig {
        data: tempfile::TempDir,
        pub(crate) me: MachineId,
        pub(crate) store: Arc<Mutex<Store>>,
        pub(crate) screens: Arc<Screens>,
        orders: Arc<NoOrder>,
        pub(crate) sign_ins: SignIns,
    }

    fn quick() -> Timing {
        Timing {
            deadline: Duration::from_secs(60),
            kept: Duration::from_secs(3600),
            again: Duration::from_millis(50),
            settle: Duration::from_secs(60),
            recheck: Duration::from_millis(100),
            status: Duration::from_secs(10),
        }
    }

    fn grok_home() -> GrokHome {
        GrokHome {
            env: grok::env,
            wrapped: grok::wrapped,
            write_hooks: |home| grok::write_hooks(home).map_err(io::Error::other),
        }
    }

    fn no_hooks() -> GrokHome {
        GrokHome {
            write_hooks: |_| Err(io::ErrorKind::StorageFull.into()),
            ..grok_home()
        }
    }

    impl Rig {
        pub(crate) fn new() -> Self {
            Self::with(quick(), grok_home())
        }

        fn with(timing: Timing, home: GrokHome) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let bin = data.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let grok = bin.join("grok");
            std::fs::write(
                &grok,
                "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     case \"$*\" in\n\
                     'login --oauth'|'login --device-auth') ;;\n\
                     *) exit 9 ;;\n\
                     esac\n\
                     env > \"$here/login-env\"\n\
                     while [ ! -f \"$here/go\" ]; do sleep 0.02; done\n\
                     if [ -f \"$here/writes\" ]; then\n\
                       rm -f \"$GROK_HOME/auth.json\"\n\
                       cp \"$here/writes\" \"$GROK_HOME/auth.json\"\n\
                       chmod 000 \"$GROK_HOME/auth.json\"\n\
                     fi\n\
                     while [ -f \"$here/lingers\" ]; do sleep 0.02; done\n\
                     if [ -f \"$here/exit\" ]; then exit \"$(cat \"$here/exit\")\"; fi\n\
                     exit 0\n",
            )
            .unwrap();
            std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).unwrap();
            let (screens, orders) = (Arc::new(Screens::default()), Arc::new(NoOrder::default()));
            let sign_ins = SignIns::build(
                me,
                &data.path().join("home"),
                vec!["a-claude-nobody-runs-here".to_owned()],
                store.clone(),
                screens.clone(),
                orders.clone(),
                timing,
            )
            .with_grok(vec![grok.display().to_string()], home)
            .with_installers(Installers::stand_in(&data.path().join("install.sh")));
            Self {
                data,
                me,
                store,
                screens,
                orders,
                sign_ins,
            }
        }

        fn bin(&self, name: &str) -> PathBuf {
            self.data.path().join("bin").join(name)
        }

        fn accounts(&self) -> PathBuf {
            self.data.path().join("home").join("accounts")
        }

        pub(crate) fn folders(&self) -> Vec<PathBuf> {
            std::fs::read_dir(self.accounts())
                .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
                .unwrap_or_default()
        }

        pub(crate) fn has_no_grok(&self) {
            std::fs::rename(self.bin("grok"), self.bin("away")).unwrap();
        }

        pub(crate) fn installs(&self, script: &str) {
            let bin = self.data.path().join("bin");
            std::fs::write(
                self.data.path().join("install.sh"),
                format!("bin='{}'\n{script}\n", bin.display()),
            )
            .unwrap();
        }

        pub(crate) fn installs_grok(&self) {
            self.installs("env > \"$bin/installer-env\"\nmv \"$bin/away\" \"$bin/grok\"");
        }

        pub(crate) fn finishes(&self) {
            self.writes(SECRET);
            self.go();
        }

        fn writes(&self, content: &str) {
            std::fs::write(self.bin("writes"), content).unwrap();
        }

        pub(crate) fn go(&self) {
            std::fs::write(self.bin("go"), "").unwrap();
        }

        #[cfg_attr(macos_check, allow(dead_code))]
        pub(crate) fn waits(&self) {
            std::fs::remove_file(self.bin("go")).unwrap();
        }

        fn replaces(&self, folder: &Path, content: Option<&str>) {
            let sign_in = folder.join("auth.json");
            if sign_in.exists() {
                std::fs::remove_file(&sign_in).unwrap();
            }
            if let Some(content) = content {
                std::fs::write(&sign_in, content).unwrap();
            }
        }

        fn lingers(&self) {
            std::fs::write(self.bin("lingers"), "").unwrap();
        }

        fn exits(&self, code: i32) {
            std::fs::write(self.bin("exit"), code.to_string()).unwrap();
        }

        pub(crate) async fn outcome(&self, id: AccountId) -> Outcome {
            tokio::time::timeout(WAIT, async {
                loop {
                    match self.sign_ins.outcome(id) {
                        Some(Outcome::Pending) => {}
                        Some(outcome) => return outcome,
                        None => panic!("the sign-in is not known"),
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the sign-in ends within the wait")
        }

        async fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
            tokio::time::timeout(WAIT, async {
                while !holds(self) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{what} within the wait"));
        }

        async fn signs(&self) -> (AccountId, Outcome) {
            let (id, _) = self.sign_ins.start_grok("Work", false).await.unwrap();
            (id, self.outcome(id).await)
        }

        pub(crate) fn records(&self) -> Vec<AccountRecord> {
            lock(&self.store).accounts().unwrap()
        }

        pub(crate) fn version(&self) -> Option<u64> {
            lock(&self.store).highest_factory_version(self.me).unwrap()
        }

        fn write(&self, record: &AccountRecord) {
            lock(&self.store)
                .write_own_factory(self.me, FactoryBody::Account(record.clone()))
                .unwrap();
        }

        pub(crate) fn has(&self, provider: Provider, status: AccountStatus) -> AccountRecord {
            let id = AccountId::random();
            let directory = self.accounts().join(id.to_string());
            private_folder(&directory).unwrap();
            std::fs::create_dir(directory.join("sessions")).unwrap();
            std::fs::write(directory.join("sessions").join("one.json"), "a talk").unwrap();
            let sign_in = directory.join("auth.json");
            std::fs::write(&sign_in, "an-old-token-only-grok-may-read").unwrap();
            std::fs::set_permissions(&sign_in, std::fs::Permissions::from_mode(0o000)).unwrap();
            let record = AccountRecord {
                kind: AccountKind::Subscription,
                id,
                owner: self.me,
                provider,
                identity: IdentityKey::new("grok", &id.to_string()),
                email: "Work".into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status,
                at_limit: None,
                removed: false,
            };
            self.write(&record);
            record
        }

        fn is_in_no_order(&self) {
            assert_eq!(self.orders.asked.load(Ordering::SeqCst), 0);
            let settings = lock(&self.store).settings().unwrap();
            assert!(!settings.accounts.providers.contains_key(&Provider::Grok));
        }

        fn never_began(&self) {
            assert!(self.folders().is_empty());
            assert!(self.records().is_empty());
            assert_eq!(self.version(), None);
        }
    }

    fn signed_in() -> Outcome {
        Outcome::SignedIn {
            email: "Work".into(),
            plan: Plan::default(),
        }
    }

    fn details(folder: &Path) -> Option<SignInFile> {
        grok_auth::sign_in_file(folder).unwrap()
    }

    mod a_machine_without_grok {
        use super::*;

        const FAILED: &str = "Grok could not be installed on this machine, so no account was added. Its terminal says why.";

        const FAILED_AGAIN: &str = "Grok could not be installed on this machine, so nothing changed. Its terminal says why.";

        const WAITS_AFTER_FAILING: &str =
            "rm -rf \"$(dirname \"$0\")\"\ntouch \"$bin/installing\"\nexec sleep 600";

        fn failed(reason: &str) -> Outcome {
            Outcome::Failed {
                reason: reason.into(),
            }
        }

        fn read_env(file: &Path) -> HashMap<String, String> {
            std::fs::read_to_string(file)
                .unwrap()
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect()
        }

        fn hurried() -> Rig {
            Rig::with(
                Timing {
                    deadline: Duration::from_millis(700),
                    ..quick()
                },
                grok_home(),
            )
        }

        async fn installing(rig: &Rig) {
            rig.until("the installer runs", |rig| rig.bin("installing").exists())
                .await;
        }

        #[tokio::test]
        async fn installs_it_and_then_signs_in_by_browser_or_device_code() {
            for (device_auth, way) in [(false, "--oauth"), (true, "--device-auth")] {
                let rig = Rig::new();
                rig.has_no_grok();
                rig.installs_grok();
                rig.finishes();

                let (id, _) = rig.sign_ins.start_grok("Work", device_auth).await.unwrap();

                assert_eq!(rig.outcome(id).await, signed_in());
                let folder = rig.accounts().join(id.to_string());
                assert_eq!(rig.folders(), [folder]);
                assert_eq!(rig.records().len(), 1);
                let argv = lock(&rig.screens.opened)[0].argv.clone();
                let grok = rig.bin("grok").display().to_string();
                assert!(
                    argv.ends_with(&[grok, "login".into(), way.into()]),
                    "{argv:?}"
                );
                let script = format!("file://{}", rig.data.path().join("install.sh").display());
                let said = ["Grok".to_owned(), script, "bash".to_owned()];
                assert!(argv.windows(3).any(|words| words == said), "{argv:?}");
            }
        }

        #[tokio::test]
        async fn the_installer_gets_no_name_the_sign_in_sets_and_grok_login_gets_each() {
            let rig = Rig::new();
            rig.has_no_grok();
            rig.installs_grok();
            rig.finishes();

            let (id, outcome) = rig.signs().await;

            assert_eq!(outcome, signed_in());
            let installer = read_env(&rig.bin("installer-env"));
            let login = read_env(&rig.bin("login-env"));
            let set = grok::env(&rig.accounts().join(id.to_string()));
            assert!(set.iter().any(|(name, _)| name == "GROK_HOME"), "{set:?}");
            for (name, value) in &set {
                assert_eq!(installer.get(name), None, "{name}");
                assert_eq!(login.get(name), Some(value), "{name}");
            }
            let local_bin = format!("{}/.local/bin", std::env::var("HOME").unwrap());
            assert_eq!(installer.get("GROK_BIN_DIR"), Some(&local_bin));
            assert_eq!(login.get("GROK_BIN_DIR"), None);
        }

        #[tokio::test]
        async fn nothing_the_daemon_keeps_from_grok_reaches_the_installer() {
            let rig = Rig::new();
            rig.has_no_grok();
            rig.installs_grok();
            rig.finishes();

            rig.signs().await;

            let argv = lock(&rig.screens.opened)[0].argv.clone();
            let shell = argv.iter().position(|word| word == "sh").unwrap();
            assert_eq!(argv[0], "/usr/bin/env");
            assert!(
                argv[..shell]
                    .windows(2)
                    .any(|pair| pair == ["-u", "OPENAI_API_KEY"]),
                "{argv:?}"
            );
        }

        #[tokio::test]
        async fn a_failed_install_leaves_no_folder_and_no_record() {
            for script in [Some("exit 5"), Some("true"), None] {
                let rig = Rig::new();
                rig.has_no_grok();
                if let Some(script) = script {
                    rig.installs(script);
                }

                let (_, outcome) = rig.signs().await;

                assert_eq!(outcome, failed(FAILED), "{script:?}");
                rig.never_began();
                assert!(!rig.bin("login-env").exists());
            }
        }

        #[tokio::test]
        async fn a_failed_install_leaves_an_account_already_there_untouched() {
            let rig = Rig::new();
            let record = rig.has(Provider::Grok, AccountStatus::SignedOut);
            let folder = PathBuf::from(&record.directory);
            let (before, version) = (details(&folder), rig.version());
            rig.has_no_grok();
            rig.installs("exit 5");

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(FAILED_AGAIN));
            assert_eq!(details(&folder), before);
            assert!(folder.join("sessions").join("one.json").exists());
            assert_eq!(rig.folders(), [folder]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }

        #[tokio::test]
        async fn a_cancel_during_or_after_the_install_leaves_nothing() {
            for script in [
                "touch \"$bin/installing\"\nexec sleep 600",
                WAITS_AFTER_FAILING,
            ] {
                let rig = Rig::new();
                rig.has_no_grok();
                rig.installs(script);
                let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
                installing(&rig).await;

                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

                assert_eq!(rig.outcome(id).await, failed(GROK_NOT_SIGNED_IN));
                rig.never_began();
            }
        }

        #[tokio::test]
        async fn a_cancel_during_the_install_leaves_an_account_already_there_untouched() {
            let rig = Rig::new();
            let record = rig.has(Provider::Grok, AccountStatus::SignedOut);
            let folder = PathBuf::from(&record.directory);
            let (before, version) = (details(&folder), rig.version());
            rig.has_no_grok();
            rig.installs("touch \"$bin/installing\"\nexec sleep 600");
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
            installing(&rig).await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(GROK_AGAIN_NOT_SIGNED_IN));
            assert_eq!(details(&folder), before);
            assert_eq!(rig.folders(), [folder]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }

        #[tokio::test]
        async fn an_install_still_running_at_the_limit_is_a_sign_in_that_took_too_long() {
            let rig = hurried();
            rig.has_no_grok();
            rig.installs("exec sleep 600");

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(TOO_LATE));
            rig.never_began();
        }

        #[tokio::test]
        async fn a_failed_install_left_open_until_the_limit_still_says_it_failed() {
            let rig = hurried();
            rig.has_no_grok();
            rig.installs(WAITS_AFTER_FAILING);

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(FAILED));
            rig.never_began();
        }

        #[tokio::test]
        async fn a_terminal_that_does_not_open_leaves_no_folder() {
            let rig = Rig::new();
            rig.has_no_grok();
            rig.screens.refuses.store(true, Ordering::SeqCst);

            let error = rig.sign_ins.start_grok("Work", false).await.unwrap_err();

            assert!(matches!(error, SignInError::Terminal(_)), "{error}");
            rig.never_began();
        }
    }

    #[tokio::test]
    async fn a_new_label_opens_grok_login_in_a_new_folder_of_its_own() {
        for (device_auth, way) in [(false, "--oauth"), (true, "--device-auth")] {
            let rig = Rig::new();

            let (id, _) = rig.sign_ins.start_grok("Work", device_auth).await.unwrap();

            let folder = rig.accounts().join(id.to_string());
            assert_eq!(rig.folders(), std::slice::from_ref(&folder));
            let opened = lock(&rig.screens.opened);
            assert_eq!(opened.len(), 1);
            let terminal = &opened[0];
            assert_eq!(terminal.home, folder);
            assert_eq!(terminal.env, grok::env(&folder));
            assert_eq!(terminal.argv[0], "/usr/bin/env");
            assert!(
                terminal
                    .argv
                    .windows(2)
                    .any(|pair| pair == ["-u", "OPENAI_API_KEY"])
            );
            let run = [rig.bin("grok").display().to_string()];
            assert!(
                terminal
                    .argv
                    .ends_with(&[&run[..], &["login".into(), way.into()]].concat())
            );
            assert!(terminal.marked);
            assert!(terminal.hooks);
            assert_eq!(terminal.mode, 0o700);
            assert!(rig.records().is_empty());
        }
    }

    #[tokio::test]
    async fn a_ready_sign_in_writes_its_record_and_joins_no_order() {
        let rig = Rig::new();
        rig.finishes();

        let (id, outcome) = rig.signs().await;

        assert_eq!(outcome, signed_in());
        let folder = rig.accounts().join(id.to_string());
        assert_eq!(
            rig.records(),
            [AccountRecord {
                kind: AccountKind::Subscription,
                id,
                owner: rig.me,
                provider: Provider::Grok,
                identity: IdentityKey::new("grok", &id.to_string()),
                email: "Work".into(),
                plan: Plan::default(),
                directory: folder.display().to_string(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            }]
        );
        assert!(details(&folder).is_some());
        rig.until("the marker is cleared", |_| {
            !folder.join(SIGNING_IN).exists()
        })
        .await;
        rig.is_in_no_order();
        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
    }

    #[tokio::test]
    async fn a_new_sign_in_that_is_not_ready_leaves_no_folder_and_no_record() {
        let cases: [Case; 5] = [
            ("another code than 0 with a new file", |rig| {
                rig.writes(SECRET);
                rig.exits(3);
            }),
            ("no file", |_| {}),
            ("an empty file", |rig| rig.writes("")),
            ("a file of 2 bytes", |rig| rig.writes("{}")),
            ("a code nobody could read", |rig| {
                rig.writes(SECRET);
                rig.screens.loses_codes.store(true, Ordering::SeqCst);
            }),
        ];
        for (case, set) in cases {
            let rig = Rig::new();
            set(&rig);
            rig.go();

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(GROK_NOT_SIGNED_IN), "{case}");
            rig.never_began();
        }
    }

    #[tokio::test]
    async fn a_cancelled_new_sign_in_leaves_no_folder_and_no_record() {
        let rig = Rig::new();
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(GROK_NOT_SIGNED_IN));
        rig.never_began();
    }

    #[tokio::test]
    async fn a_new_sign_in_cancelled_before_grok_ended_is_not_kept() {
        let rig = Rig::new();
        rig.lingers();
        rig.finishes();
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        let folder = rig.accounts().join(id.to_string());
        rig.until("the new file is there", |_| details(&folder).is_some())
            .await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(GROK_NOT_SIGNED_IN));
        rig.never_began();
    }

    #[tokio::test]
    async fn a_new_sign_in_past_its_deadline_is_ended() {
        let timing = Timing {
            deadline: Duration::from_millis(200),
            ..quick()
        };
        for content in [None, Some(SECRET)] {
            let rig = Rig::with(timing, grok_home());
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
            rig.replaces(&rig.accounts().join(id.to_string()), content);

            assert_eq!(rig.outcome(id).await, failed(TOO_LATE), "{content:?}");
            rig.never_began();
        }
    }

    #[tokio::test]
    async fn a_label_the_machine_has_signs_in_again_in_the_same_folder() {
        for status in [
            AccountStatus::Ready,
            AccountStatus::Failed,
            AccountStatus::SignedOut,
        ] {
            let rig = Rig::new();
            let record = rig.has(Provider::Grok, status);
            let folder = PathBuf::from(&record.directory);
            rig.finishes();

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, signed_in());
            assert_eq!(rig.folders(), std::slice::from_ref(&folder));
            assert_eq!(
                rig.records(),
                [AccountRecord {
                    status: AccountStatus::Ready,
                    ..record
                }]
            );
            let opened = lock(&rig.screens.opened);
            assert_eq!(opened[0].home, folder);
            assert!(opened[0].hooks);
            assert!(!opened[0].marked);
            assert_eq!(
                std::fs::read_to_string(folder.join("sessions").join("one.json")).unwrap(),
                "a talk"
            );
            rig.is_in_no_order();
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_that_is_not_ready_changes_nothing() {
        let cases = [
            ("the login that was there", SECRET, None),
            ("2 bytes before and 2 bytes after", "{}", Some("{}")),
            ("an empty file before and 2 bytes after", "", Some("{}")),
        ];
        for (case, before, after) in cases {
            let rig = Rig::new();
            let record = rig.has(Provider::Grok, AccountStatus::Failed);
            rig.replaces(Path::new(&record.directory), Some(before));
            let version = rig.version();
            if let Some(after) = after {
                rig.writes(after);
            }
            rig.go();

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(GROK_AGAIN_NOT_SIGNED_IN), "{case}");
            assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_that_lost_the_old_login_says_it_is_gone() {
        for left in [None, Some(""), Some("{}")] {
            for code in [0, 130] {
                let rig = Rig::new();
                let record = rig.has(Provider::Grok, AccountStatus::Ready);
                let version = rig.version();
                rig.exits(code);
                let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
                rig.replaces(Path::new(&record.directory), left);
                rig.go();

                assert_eq!(
                    rig.outcome(id).await,
                    failed(GROK_AGAIN_LOGIN_GONE),
                    "{left:?} with code {code}"
                );
                assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
                assert_eq!(rig.records(), [record]);
                assert_eq!(rig.version(), version);
            }
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_cancelled_after_the_old_login_was_lost_says_it_is_gone() {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Ready);
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        rig.replaces(Path::new(&record.directory), Some("{}"));

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(GROK_AGAIN_LOGIN_GONE));
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn a_cancelled_sign_in_again_changes_nothing() {
        for removed in [false, true] {
            let rig = Rig::new();
            let record = AccountRecord {
                removed,
                ..rig.has(Provider::Grok, AccountStatus::Failed)
            };
            rig.write(&record);
            let folder = PathBuf::from(&record.directory);
            let (version, before) = (rig.version(), details(&folder));
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(GROK_AGAIN_NOT_SIGNED_IN));
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
            assert_eq!(details(&folder), before);
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_that_wrote_a_login_grok_did_not_confirm_says_so() {
        let cases: [Case; 2] = [
            ("another code than 0", |rig| rig.exits(1)),
            ("a code nobody could read", |rig| {
                rig.screens.loses_codes.store(true, Ordering::SeqCst);
            }),
        ];
        for (case, set) in cases {
            let rig = Rig::new();
            let record = rig.has(Provider::Grok, AccountStatus::Ready);
            let version = rig.version();
            set(&rig);
            rig.finishes();

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(GROK_AGAIN_NOT_CONFIRMED), "{case}");
            assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }
    }

    async fn cancelled_after_the_new_file(code: Option<i32>) -> (Rig, AccountRecord, Outcome) {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Failed);
        let folder = PathBuf::from(&record.directory);
        let before = details(&folder);
        rig.lingers();
        rig.finishes();
        let (id, terminal) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        rig.until("the new file is there", |_| {
            let now = details(&folder);
            grok_auth::signed_in(before, now, Some(0))
        })
        .await;
        let answer = if let Some(code) = code {
            lock(&rig.screens.codes).insert(terminal, code);
            Cancelled::TooLate
        } else {
            Cancelled::Ended
        };

        assert_eq!(rig.sign_ins.cancel(id).await, answer);

        let outcome = rig.outcome(id).await;
        (rig, record, outcome)
    }

    #[tokio::test]
    async fn a_sign_in_again_grok_had_finished_is_too_late_to_cancel() {
        let (rig, record, outcome) = cancelled_after_the_new_file(Some(0)).await;

        assert_eq!(outcome, signed_in());
        assert_eq!(
            rig.records(),
            [AccountRecord {
                status: AccountStatus::Ready,
                ..record
            }]
        );
    }

    #[tokio::test]
    async fn a_sign_in_again_cancelled_before_grok_ended_says_there_is_a_new_login() {
        let (rig, record, outcome) = cancelled_after_the_new_file(None).await;

        assert_eq!(outcome, failed(GROK_AGAIN_NOT_CONFIRMED));
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn a_label_a_removed_and_a_live_account_have_signs_in_the_live_one() {
        for live_at in [0, 1] {
            let rig = Rig::new();
            for _ in 0..2 {
                rig.has(Provider::Grok, AccountStatus::SignedOut);
            }
            let listed = rig.records();
            let live = listed[live_at].clone();
            let removed = AccountRecord {
                removed: true,
                ..listed[1 - live_at].clone()
            };
            rig.write(&removed);
            assert_eq!(rig.records()[live_at], live);
            rig.finishes();

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, signed_in());
            assert_eq!(
                lock(&rig.screens.opened)[0].home,
                PathBuf::from(&live.directory)
            );
            let records = rig.records();
            assert_eq!(records.len(), 2);
            assert!(records.contains(&removed));
            assert!(records.contains(&AccountRecord {
                status: AccountStatus::Ready,
                ..live
            }));
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_past_its_deadline_keeps_the_account_and_its_folder() {
        let timing = Timing {
            deadline: Duration::from_millis(200),
            ..quick()
        };
        let rig = Rig::with(timing, grok_home());
        let record = rig.has(Provider::Grok, AccountStatus::Failed);
        let folder = PathBuf::from(&record.directory);

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(TOO_LATE));
        assert_eq!(rig.records(), [record]);
        assert!(folder.join("sessions").join("one.json").is_file());
    }

    #[tokio::test]
    async fn a_sign_in_again_past_its_deadline_says_what_became_of_the_login() {
        let timing = Timing {
            deadline: Duration::from_millis(200),
            ..quick()
        };
        for (left, reason) in [
            (Some(SECRET), GROK_AGAIN_NOT_CONFIRMED),
            (Some("{}"), GROK_AGAIN_LOGIN_GONE),
            (None, GROK_AGAIN_LOGIN_GONE),
        ] {
            let rig = Rig::with(timing, grok_home());
            let record = rig.has(Provider::Grok, AccountStatus::Ready);
            let version = rig.version();
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
            rig.replaces(Path::new(&record.directory), left);

            assert_eq!(rig.outcome(id).await, failed(reason), "{left:?}");
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }
    }

    #[tokio::test]
    async fn a_sign_in_whose_folder_cannot_be_looked_at_says_it_was_not_checked() {
        for (again, reason) in [(false, NOT_CHECKED), (true, GROK_AGAIN_NOT_CHECKED)] {
            let rig = Rig::new();
            if again {
                rig.has(Provider::Grok, AccountStatus::Failed);
            }
            let records = rig.records();
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
            let folder = rig.folders().remove(0);
            std::fs::remove_dir_all(&folder).unwrap();
            std::fs::write(&folder, "not a folder").unwrap();
            rig.go();

            assert_eq!(rig.outcome(id).await, failed(reason));
            assert_eq!(rig.records(), records);
        }
    }

    #[tokio::test]
    async fn a_removed_label_comes_back_with_its_old_folder() {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Ready);
        assert_eq!(
            rig.sign_ins.remove_grok(record.id).await.unwrap(),
            GrokRemoval::Removed
        );
        rig.finishes();

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, signed_in());
        assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn an_account_removed_while_it_signs_in_again_stays_removed() {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Failed);
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        rig.sign_ins.remove_grok(record.id).await.unwrap();
        rig.finishes();

        assert_eq!(rig.outcome(id).await, failed(NOT_KEPT));
        assert_eq!(
            rig.records(),
            [AccountRecord {
                removed: true,
                ..record
            }]
        );
    }

    #[tokio::test]
    async fn two_new_sign_ins_with_one_label_keep_one_account() {
        let rig = Rig::new();
        let (first, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        let (second, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        assert_eq!(rig.folders().len(), 2);
        rig.finishes();

        let outcomes = [rig.outcome(first).await, rig.outcome(second).await];

        let twice = Outcome::Duplicate {
            email: "Work".into(),
        };
        assert!(outcomes.contains(&signed_in()));
        assert!(outcomes.contains(&twice));
        assert_eq!(rig.records().len(), 1);
        assert_eq!(rig.folders(), [PathBuf::from(&rig.records()[0].directory)]);
    }

    #[tokio::test]
    async fn a_label_another_machine_or_another_agent_has_is_a_new_account() {
        let rig = Rig::new();
        let codex = rig.has(Provider::Codex, AccountStatus::Ready);
        let other = MachineId::random();
        let there = AccountRecord {
            id: AccountId::random(),
            owner: other,
            identity: IdentityKey::new("grok", "there"),
            provider: Provider::Grok,
            ..codex.clone()
        };
        lock(&rig.store)
            .write_own_factory(other, FactoryBody::Account(there.clone()))
            .unwrap();
        rig.finishes();

        let (id, outcome) = rig.signs().await;

        assert_eq!(outcome, signed_in());
        let records = rig.records();
        assert_eq!(records.len(), 3);
        assert!(records.contains(&codex) && records.contains(&there));
        let made = records.iter().find(|record| record.id == id).unwrap();
        assert_eq!(made.identity, IdentityKey::new("grok", &id.to_string()));
        assert_eq!(made.owner, rig.me);
    }

    #[tokio::test]
    async fn a_sign_in_that_cannot_start_says_why_and_leaves_nothing_new() {
        let unset = Rig::new();
        let none = SignIns::build(
            unset.me,
            &unset.data.path().join("home"),
            vec!["a-claude-nobody-runs-here".to_owned()],
            unset.store.clone(),
            unset.screens.clone(),
            unset.orders.clone(),
            quick(),
        );
        assert!(matches!(
            none.start_grok("Work", false).await,
            Err(SignInError::GrokUnset)
        ));
        unset.never_began();

        let hookless = Rig::with(quick(), no_hooks());
        assert!(matches!(
            hookless.sign_ins.start_grok("Work", false).await,
            Err(SignInError::Folder(io::ErrorKind::StorageFull))
        ));
        hookless.never_began();

        let full = Rig::new();
        full.screens.refuses.store(true, Ordering::SeqCst);
        assert!(matches!(
            full.sign_ins.start_grok("Work", false).await,
            Err(SignInError::Terminal(_))
        ));
        full.never_began();
    }

    #[tokio::test]
    async fn a_sign_in_again_that_cannot_start_keeps_the_account_and_its_folder() {
        for (home, refuses) in [(no_hooks(), false), (grok_home(), true)] {
            let rig = Rig::with(quick(), home);
            rig.screens.refuses.store(refuses, Ordering::SeqCst);
            let record = rig.has(Provider::Grok, AccountStatus::Ready);
            let folder = PathBuf::from(&record.directory);
            let before = details(&folder);

            assert!(rig.sign_ins.start_grok("Work", false).await.is_err());

            assert_eq!(rig.records(), [record]);
            assert_eq!(details(&folder), before);
            assert!(folder.join("sessions").join("one.json").is_file());
        }
    }

    #[tokio::test]
    async fn remove_marks_a_grok_record_removed_and_keeps_its_folder() {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Ready);
        let folder = PathBuf::from(&record.directory);
        let before = details(&folder);

        for _ in 0..2 {
            assert_eq!(
                rig.sign_ins.remove_grok(record.id).await.unwrap(),
                GrokRemoval::Removed
            );
            assert_eq!(rig.version(), Some(2));
        }

        assert_eq!(
            rig.records(),
            [AccountRecord {
                removed: true,
                ..record
            }]
        );
        assert_eq!(details(&folder), before);
        assert!(folder.join("sessions").join("one.json").is_file());
        rig.is_in_no_order();
    }

    #[tokio::test]
    async fn remove_refuses_an_account_that_is_not_groks_or_not_here() {
        let rig = Rig::new();
        let kept: Vec<_> = [Provider::Claude, Provider::Codex]
            .map(|provider| rig.has(provider, AccountStatus::Ready))
            .into();
        let other = MachineId::random();
        let there = AccountRecord {
            id: AccountId::random(),
            owner: other,
            provider: Provider::Grok,
            ..kept[0].clone()
        };
        lock(&rig.store)
            .write_own_factory(other, FactoryBody::Account(there.clone()))
            .unwrap();

        for record in &kept {
            assert_eq!(
                rig.sign_ins.remove_grok(record.id).await.unwrap(),
                GrokRemoval::NotGrok
            );
        }
        for account in [there.id, AccountId::random()] {
            assert_eq!(
                rig.sign_ins.remove_grok(account).await.unwrap(),
                GrokRemoval::Unknown
            );
        }

        assert!(rig.records().iter().all(|record| !record.removed));
    }
}

#[cfg(test)]
mod antigravity {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_machine_that_signed_in_is_told_with_its_state_and_nothing_else() {
        assert_eq!(
            serde_json::to_value(Outcome::MachineSignedIn).unwrap(),
            json!({ "state": "machine_signed_in" })
        );
    }

    #[test]
    fn the_outcomes_an_older_page_reads_are_written_as_before() {
        for (outcome, written) in [
            (Outcome::Pending, json!({ "state": "pending" })),
            (
                Outcome::Failed {
                    reason: "why".into(),
                },
                json!({ "state": "failed", "reason": "why" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(outcome).unwrap(), written);
        }
    }
}
