use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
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
use futures::future::BoxFuture;
use serde::Serialize;

use crate::antigravity::{
    AccountSignIns, account_env, account_sign_ins, account_signed_in, agy_env, in_folder,
};
use crate::claude_auth::{self, LoggedOut};
use crate::cli_install::{INSTALLERS, Installer, Installers};
use crate::codex_auth::{self, LoginFile};
use crate::grok_auth::{self, SignInFile};
use crate::lock::lock;
use crate::private_folder;
use crate::process::lacks_program;
use crate::secrets::{PROVIDER_KEY_PREFIX, PROVIDER_URL_PREFIX, Secrets, SecretsError};
use crate::sign_in_terminal::{
    Cancelled, DEADLINE, Holds, KEPT, Reached, Reaches, SAY_FIRST, SignInsHeld, TOO_LATE, Watch,
    close, follow, remove_folder, watch,
};
use crate::store::{Store, StoreError};
use crate::sync::on_store;
use crate::terminals::{TerminalError, Terminals};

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

pub const ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN: &str = "The sign-in ended before Antigravity was signed in, so no account was added. Start it again and finish the sign-in in its terminal.";

pub const ANTIGRAVITY_TOO_LATE: &str = "The sign-in was not finished within 15 minutes, so it was ended and nothing changed. Start it again.";

pub const ANTIGRAVITY_NOT_CHECKED: &str = "Antigravity's sign-in could not be checked, so this machine may or may not be signed in. Nothing changed in Foundry. Start it again; if it fails again, this machine's daemon log says why.";

pub const ANTIGRAVITY_AGAIN_NOT_CONFIRMED: &str = "Antigravity changed this account's stored login, but the sign-in ended before the login was confirmed, so the account's status did not change. Start the sign-in again and finish it in its terminal.";

pub const ANTIGRAVITY_AGAIN_LOGIN_GONE: &str = "The account's old Antigravity login is gone, and Antigravity wrote no new one. Start the sign-in again and finish it in its terminal.";

pub const ANTIGRAVITY_AGAIN_NOT_CHECKED: &str = "The sign-in could not be checked, so the account's status did not change. Start it again; if it fails again, this machine's daemon log says why.";

pub const ANTIGRAVITY_AGAIN_UNCHANGED: &str = "Antigravity still has the login this account had before, so nothing changed. To use another login, sign out in Antigravity's terminal and sign in again there.";

const SIGNING_IN: &str = ".signing-in";

const ADDING: &str = ".adding";

const REMOVING: &str = ".removing";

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
        deadline: DEADLINE,
        kept: KEPT,
        again: Duration::from_secs(1),
        settle: Duration::from_secs(2 * 60),
        recheck: Duration::from_secs(60),
        status: Duration::from_secs(10),
    };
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    SignedIn { email: String, plan: Plan },
    MachineSignedIn,
    Duplicate { email: String },
    Failed { reason: String },
}

impl Reaches for Outcome {
    fn reached(&self) -> Reached {
        match self {
            Self::Pending => Reached::Pending,
            Self::MachineSignedIn | Self::Failed { .. } => Reached::Over,
            Self::SignedIn { .. } | Self::Duplicate { .. } => Reached::Kept,
        }
    }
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
pub enum AccountRemoval {
    Removed,
    Unknown,
    OtherProvider,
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
    held: SignInsHeld<AccountId, Outcome, Option<Standing>>,
    finishing: tokio::sync::Mutex<()>,
    codex_finishing: Mutex<HashMap<IdentityKey, Arc<tokio::sync::Mutex<()>>>>,
    re_adding: Mutex<BTreeSet<IdentityKey>>,
    re_removing: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
enum Standing {
    Codex(StandingLogin),
    Grok(GrokLogin),
    Antigravity(AgyLogin),
}

impl Standing {
    async fn signed_in(&self, code: Option<i32>) -> bool {
        match self {
            Self::Codex(login) => login.now().await == LoginNow::New,
            Self::Grok(login) => login
                .now()
                .await
                .is_ok_and(|now| grok_auth::signed_in(login.before, now, code)),
            Self::Antigravity(login) => login.signed_in(code).await,
        }
    }
}

#[derive(Clone)]
struct AgyLogin {
    dir: PathBuf,
    before: AccountSignIns,
}

impl AgyLogin {
    async fn now(&self) -> io::Result<AccountSignIns> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || account_sign_ins(&dir))
            .await
            .map_err(io::Error::other)?
    }

    async fn signed_in(&self, code: Option<i32>) -> bool {
        code == Some(0)
            && self
                .now()
                .await
                .is_ok_and(|now| now.new_since(&self.before))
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
        remove_folder(self.scratch).await;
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
                held: SignInsHeld::default(),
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
                remove_folder(dir).await;
                return Err(error);
            }
        };
        self.inner.held.opened(id, terminal, Outcome::Pending, None);
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let outcome = inner.follow_antigravity(id, terminal, install).await;
            remove_folder(dir).await;
            inner.held.settled(id, outcome, inner.timing.kept).await;
        });
        Ok((id, terminal))
    }

    pub async fn start_antigravity_account(
        &self,
        label: &str,
    ) -> Result<(AccountId, TerminalId), SignInError> {
        let inner = &self.inner;
        let id = AccountId::random();
        let again = inner.labelled(Provider::Antigravity, label).await?;
        let first = again.is_none();
        let dir = match &again {
            Some(record) => PathBuf::from(&record.directory),
            None => inner.dir.join(id.to_string()),
        };
        let scratch = inner.dir.join(AccountId::random().to_string());
        let (home, made) = (dir.clone(), scratch.clone());
        let ((workspace, settings), before) = tokio::task::spawn_blocking(move || {
            let files = antigravity_folder(&made)?;
            let before = account_folder(&home, first)
                .and_then(|()| account_sign_ins(&home))
                .inspect_err(|_| {
                    let _ = std::fs::remove_dir_all(&made);
                })?;
            Ok::<_, io::Error>((files, before))
        })
        .await
        .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
        .map_err(|error| SignInError::Folder(error.kind()))?;
        let agy = inner.agy();
        let mut argv = in_folder(workspace);
        argv.extend(account_env(&dir.display().to_string()).argv());
        argv.extend(agy.iter().cloned());
        argv.extend(["--no-server".to_owned(), "--settings".to_owned(), settings]);
        let installer = &inner.installers().antigravity;
        let (terminal, install) = match self.hold(installer, agy, argv, &[], unwrapped).await {
            Ok(held) => held,
            Err(error) => {
                remove_folder(scratch).await;
                if first {
                    remove_folder(dir).await;
                }
                return Err(error);
            }
        };
        let again = again.map(|record| {
            let dir = dir.clone();
            (record, AgyLogin { dir, before })
        });
        let standing = again
            .as_ref()
            .map(|(_, login)| Standing::Antigravity(login.clone()));
        inner.held.opened(id, terminal, Outcome::Pending, standing);
        let (inner, label) = (inner.clone(), label.to_owned());
        tokio::spawn(async move {
            let login = again.as_ref().map(|(_, login)| login);
            let ended = inner
                .agy_account_ends(id, terminal, &dir, login, install)
                .await;
            remove_folder(scratch).await;
            let outcome = match again {
                Some((record, login)) => {
                    inner
                        .follow_agy_account_again(id, ended, record, &login)
                        .await
                }
                None => inner.follow_new_agy_account(id, ended, dir, label).await,
            };
            inner.held.settled(id, outcome, inner.timing.kept).await;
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
        let again = inner.labelled(Provider::Grok, label).await?;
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
                    remove_folder(dir).await;
                }
                return Err(error);
            }
        };
        let login = GrokLogin { dir, before };
        let standing = again.is_some().then(|| Standing::Grok(login.clone()));
        inner.held.opened(id, terminal, Outcome::Pending, standing);
        let (inner, label) = (inner.clone(), label.to_owned());
        tokio::spawn(async move {
            let ended = inner.grok_ends(id, terminal, &login, install).await;
            let outcome = match again {
                Some(record) => inner.follow_grok_again(id, ended, record).await,
                None => inner.follow_new_grok(id, ended, login.dir, label).await,
            };
            inner.held.settled(id, outcome, inner.timing.kept).await;
        });
        Ok((id, terminal))
    }

    pub async fn remove_account(&self, account: AccountId) -> Result<AccountRemoval, StoreError> {
        let me = self.inner.me;
        on_store(&self.inner.store, move |store| {
            let held = store
                .accounts()?
                .into_iter()
                .find(|record| record.id == account && record.owner == me);
            let Some(record) = held else {
                return Ok(AccountRemoval::Unknown);
            };
            if !matches!(record.provider, Provider::Grok | Provider::Antigravity) {
                return Ok(AccountRemoval::OtherProvider);
            }
            if !record.removed {
                let removed = AccountRecord {
                    removed: true,
                    ..record
                };
                store.write_own_factory(me, FactoryBody::Account(removed))?;
            }
            Ok(AccountRemoval::Removed)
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
                remove_folder(scratch).await;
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
                    remove_folder(dir).await;
                }
                return Err(error);
            }
        };
        self.inner
            .held
            .opened(id, terminal, Outcome::Pending, standing);
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let terminals: &dyn Holds = inner.terminals.as_ref();
            let watched = watch(terminals, terminal, inner.timing.deadline).await;
            let installed = match install {
                Some(install) => install.result(inner.cli(&signing).1).await,
                None => Installed::Yes,
            };
            let outcome = match watched {
                Watch::Ended if made_here && inner.held.cancelled(id) => {
                    remove_folder(dir).await;
                    signing.not_signed_in()
                }
                _ if let Installed::Failed(name) = installed => {
                    if made_here {
                        remove_folder(dir).await;
                    }
                    signing.not_installed(name)
                }
                Watch::Ended if installed == Installed::CutShort => {
                    if made_here {
                        remove_folder(dir).await;
                    }
                    signing.not_signed_in()
                }
                Watch::Ended => inner.finish(id, dir, signing).await,
                Watch::Late => {
                    if made_here {
                        remove_folder(dir).await;
                    }
                    Outcome::Failed {
                        reason: TOO_LATE.to_owned(),
                    }
                }
            };
            inner.held.settled(id, outcome, inner.timing.kept).await;
        });
        Ok((id, terminal))
    }

    pub async fn cancel(&self, id: AccountId) -> Cancelled {
        let terminals: &dyn Holds = self.inner.terminals.as_ref();
        let open = match self.inner.held.cancel(id, terminals) {
            Ok(open) => open,
            Err(answer) => return answer,
        };
        let closed = close(terminals, open.terminal).await;
        match open.standing {
            Some(login) if closed == Cancelled::Ended && login.signed_in(open.code).await => {
                Cancelled::TooLate
            }
            _ => closed,
        }
    }

    pub fn outcome(&self, id: AccountId) -> Option<Outcome> {
        self.inner.held.outcome(id)
    }

    pub async fn keep_order(self) {
        loop {
            self.inner.reconcile().await;
            tokio::time::sleep(self.inner.timing.recheck).await;
        }
    }
}

impl Inner {
    fn codex(&self) -> &[String] {
        self.codex.get_or_init(|| vec!["codex".to_owned()])
    }

    fn installers(&self) -> &Installers {
        self.installers.get_or_init(|| INSTALLERS)
    }

    fn agy(&self) -> &[String] {
        self.agy.get_or_init(|| vec!["agy".to_owned()])
    }

    async fn labelled(
        &self,
        provider: Provider,
        label: &str,
    ) -> Result<Option<AccountRecord>, StoreError> {
        let (me, label) = (self.me, label.to_owned());
        on_store(&self.store, move |store| {
            let mut held: Vec<_> = store
                .accounts()?
                .into_iter()
                .filter(|record| is_labelled(me, provider, &label, record))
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
        let code = self.held.last_code(id, terminals);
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
            Ok(()) if self.held.begins_keeping(id) => None,
            Err(GrokEnd::NotInstalled(name)) if !self.held.cancelled(id) => {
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
            remove_folder(dir).await;
            return failed(&reason);
        }
        self.keep_labelled(id, dir, Provider::Grok, label).await
    }

    async fn keep_labelled(
        &self,
        id: AccountId,
        dir: PathBuf,
        provider: Provider,
        label: String,
    ) -> Outcome {
        let sign_in = SignIn {
            identity: IdentityKey::new(provider.as_str(), &id.to_string()),
            email: label.clone(),
            plan: Plan::default(),
        };
        let record = self.fresh(id, &dir, provider, &sign_in);
        let me = self.me;
        let kept = on_store(&self.store, move |store| {
            let twice = store
                .accounts()?
                .iter()
                .any(|held| !held.removed && is_labelled(me, provider, &record.email, held));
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
                remove_folder(dir).await;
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
        self.held.begins_keeping(id);
        self.ready_again(id, started, true).await
    }

    async fn ready_again(&self, id: AccountId, started: AccountRecord, new_login: bool) -> Outcome {
        let (me, account, was_removed) = (self.me, started.id, started.removed);
        let kept = on_store(&self.store, move |store| {
            let held = store.accounts()?.into_iter().find(|record| {
                record.id == account && record.owner == me && (was_removed || !record.removed)
            });
            let Some(record) = held else {
                return Ok(Again::Gone);
            };
            let stopped = matches!(
                record.status,
                AccountStatus::Failed | AccountStatus::AtLimit
            );
            if stopped && !new_login && !record.removed {
                return Ok(Again::Stopped);
            }
            let ready = AccountRecord {
                status: AccountStatus::Ready,
                removed: false,
                ..record
            };
            store.write_own_factory(me, FactoryBody::Account(ready))?;
            Ok::<_, StoreError>(Again::Ready)
        })
        .await;
        match kept {
            Ok(Again::Ready) => Outcome::SignedIn {
                email: started.email,
                plan: started.plan,
            },
            Ok(Again::Stopped) => failed(ANTIGRAVITY_AGAIN_UNCHANGED),
            Ok(Again::Gone) => {
                tracing::warn!(sign_in = %id, "the account was removed while it signed in again");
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

    async fn agy_account_ends(
        &self,
        id: AccountId,
        terminal: TerminalId,
        dir: &Path,
        login: Option<&AgyLogin>,
        install: Option<Install>,
    ) -> Result<(), AgyEnd> {
        let terminals: &dyn Holds = self.terminals.as_ref();
        let late = tokio::time::timeout(self.timing.deadline, follow(terminals, terminal))
            .await
            .is_err();
        let code = self.held.last_code(id, terminals);
        close(terminals, terminal).await;
        let installed = match install {
            Some(install) => install.result(self.agy()).await,
            None => Installed::Yes,
        };
        let stands = match login {
            Some(login) => login.signed_in(code).await,
            None => false,
        };
        match installed {
            _ if !late && !stands && self.held.cancelled(id) => Err(AgyEnd::NotSignedIn),
            Installed::Failed(name) => Err(AgyEnd::NotInstalled(name)),
            _ if late => Err(AgyEnd::Late),
            Installed::CutShort => Err(AgyEnd::NotSignedIn),
            Installed::Yes => {
                match account_signed_in(self.agy(), &dir.display().to_string()).await {
                    Some(true) if self.held.begins_keeping(id) || stands => Ok(()),
                    Some(_) => Err(AgyEnd::NotSignedIn),
                    None => Err(AgyEnd::NotChecked),
                }
            }
        }
    }

    async fn follow_new_agy_account(
        &self,
        id: AccountId,
        ended: Result<(), AgyEnd>,
        dir: PathBuf,
        label: String,
    ) -> Outcome {
        let Err(end) = ended else {
            return self
                .keep_labelled(id, dir, Provider::Antigravity, label)
                .await;
        };
        remove_folder(dir).await;
        failed(&match end {
            AgyEnd::NotInstalled(name) => could_not_be_installed(name, "no account was added"),
            AgyEnd::NotSignedIn => ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN.to_owned(),
            AgyEnd::Late => TOO_LATE.to_owned(),
            AgyEnd::NotChecked => NOT_CHECKED.to_owned(),
        })
    }

    async fn follow_agy_account_again(
        &self,
        id: AccountId,
        ended: Result<(), AgyEnd>,
        started: AccountRecord,
        login: &AgyLogin,
    ) -> Outcome {
        if let Err(AgyEnd::NotInstalled(name)) = ended {
            return failed(&could_not_be_installed(name, "nothing changed"));
        }
        let now = login.now().await.inspect_err(|error| {
            tracing::warn!(sign_in = %id, %error, "the Antigravity account's sign-in files could not be looked at");
        });
        let new = now.as_ref().is_ok_and(|now| now.new_since(&login.before));
        let Err(end) = ended else {
            return self.ready_again(id, started, new).await;
        };
        failed(match (now, end) {
            (Err(_), _) => ANTIGRAVITY_AGAIN_NOT_CHECKED,
            _ if new => ANTIGRAVITY_AGAIN_NOT_CONFIRMED,
            (Ok(now), _) if now.lost_since(&login.before) => ANTIGRAVITY_AGAIN_LOGIN_GONE,
            (_, AgyEnd::Late) => ANTIGRAVITY_TOO_LATE,
            (_, AgyEnd::NotChecked) => AGAIN_UNCHANGED_NOT_CHECKED,
            _ => ANTIGRAVITY_NOT_SIGNED_IN,
        })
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
                && !self.held.cancelled(id) =>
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
            remove_folder(dir).await;
            return Outcome::Failed {
                reason: match logged_out {
                    LoggedOut::NotLoggedIn => CODEX_NOT_SIGNED_IN,
                    LoggedOut::Unchecked => NOT_CHECKED,
                }
                .to_owned(),
            };
        }
        if !self.held.begins_keeping(id) {
            remove_folder(dir).await;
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
            Ok(()) if self.held.begins_keeping(id) || is_new => {
                self.signed_in_again(id, record).await
            }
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
            remove_folder(dir).await;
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
                remove_folder(dir).await;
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
                remove_folder(dir).await;
                Outcome::Failed {
                    reason: NOT_CHECKED.to_owned(),
                }
            }
            Ok(Ok(sign_in)) if self.held.begins_keeping(id) => {
                self.signed_in(id, dir, Provider::Claude, sign_in).await
            }
            Ok(Ok(_)) => {
                remove_folder(dir).await;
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
                remove_folder(dir).await;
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
            remove_folder(dir).await;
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
            remove_folder(dir).await;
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
                    remove_folder(dir).await;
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
        remove_folder(dir).await;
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

enum Again {
    Ready,
    Stopped,
    Gone,
}

enum AgyEnd {
    NotInstalled(&'static str),
    NotSignedIn,
    Late,
    NotChecked,
}

fn is_labelled(me: MachineId, provider: Provider, label: &str, record: &AccountRecord) -> bool {
    record.owner == me && record.provider == provider && record.email == label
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
    private_folder::make_own(dir)?;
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
        private_folder::make_own(dir)?;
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

fn account_folder(dir: &Path, first: bool) -> io::Result<()> {
    if first {
        marked_folder(dir)
    } else if dir.is_dir() {
        Ok(())
    } else {
        private_folder::make_own(dir)
    }
}

fn grok_folder(
    dir: &Path,
    first: bool,
    write_hooks: fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    account_folder(dir, first)?;
    write_hooks(dir).inspect_err(|_| {
        if first {
            let _ = std::fs::remove_dir_all(dir);
        }
    })
}

#[cfg(test)]
mod tests;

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
#[path = "accounts/tests/antigravity_sign_in.rs"]
pub(crate) mod antigravity_sign_in;

#[cfg(test)]
#[path = "accounts/tests/codex_sign_in.rs"]
pub(crate) mod codex_sign_in;

#[cfg(test)]
#[path = "accounts/tests/grok_sign_in.rs"]
pub(crate) mod grok_sign_in;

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
