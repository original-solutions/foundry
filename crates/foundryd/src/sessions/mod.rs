//! Launches Claude Code in a terminal, receives its hooks and keeps each session's state.
//!
//! [`Sessions::start`] writes a settings file that registers hooks posting to this daemon's
//! loopback port with a per-session token, marks the worktree trusted for Claude Code, and
//! starts `claude --settings <file>` in a terminal with the gateway's variables, if any. A first
//! prompt is typed into the terminal once Claude Code has started the session and takes input,
//! so it is in no process's arguments, which every user on the machine can read. From then on
//! the session's state comes from three sources, combined by [`state::next_state`]: the hooks
//! ([`Sessions::router`]), the terminal's output, and the child's exit. A session that is
//! working with no hook and no output for [`STUCK_AFTER`] is stuck.
//!
//! A session's record is written whenever its state changes, under the session's own lock, so
//! one session's writes never cross. No log line holds a key. The
//! `{id}.given` file, `0600`, holds what the start was given, so a daemon that adopts the session
//! goes on hiding it after the store has changed.
//!
//! A daemon that starts again takes up the sessions the one before it left running
//! ([`Sessions::adopt`]): the terminal holders outlive the daemon, so their sessions go on, and
//! their hooks still post to the same port with the same token.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::routing::{get, post};
use bytes::Bytes;
use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
use foundry_proto::factory::{ANTIGRAVITY_ACCOUNTS_OPEN, IdentityKey, Provider};
use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{
    AnyRecord, Origin, Record, Session, SessionAccount, Terminal, Workspace,
};
use foundry_proto::settings::OnLimit;
use foundry_proto::settings::Schedule;
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::EpochMs;
use futures::StreamExt as _;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use foundry_proto::factory::KeysMode;

use crate::capacity::Place;
use crate::capacity::terminal::{self, Turn};
use crate::gateway::{Gateway, gateway_key, stored_gateway, url_now};
use crate::lock::lock;
use crate::sandbox::SandboxCheck;
use crate::secrets::{GATEWAY, Secrets};
use crate::session_keys::{IssuedKey, Refusal, SessionKeys};
#[cfg(test)]
use crate::store::Op;
use crate::store::{SharedStore, Store, StoreError};
use crate::terminals::{TerminalError, Terminals};
use antigravity_shell::AccountShell;
use factory::{FactoryArgs, FactoryLaunch};
use state::{Event, Hook, next_state};

pub mod account_choice;
pub mod antigravity;
pub mod antigravity_events;
mod antigravity_shell;
pub mod brief;
pub mod claude;
pub mod codex;
pub(crate) mod expiry;
pub mod factory;
pub mod grok;
pub mod grok_events;
mod hooks;
mod limit;
pub(crate) mod links;
pub mod message;
mod opened;
mod project_login;
pub mod result_line;
mod reviews;
pub mod state;
#[cfg(test)]
mod tests;
pub mod told;
mod transcripts;
pub mod turns;
mod unsettle;
mod walk;
mod whole_suite;

pub(crate) use reviews::{Judged, Running};
pub use unsettle::{FactoryResumed, Forgot, Resume, Unsettled};
pub(crate) use walk::Walk;

pub(crate) const ANTIGRAVITY_ACCOUNTS_SHUT: &str =
    "Antigravity accounts are not open in this Foundry yet.";

/// A working session with no output and no hook for this long is stuck.
pub const STUCK_AFTER: Duration = Duration::from_secs(10 * 60);

/// How long to wait before trying again after a failure: the output follower attaching again,
/// the exit being read, the exit, a stall or a hook being recorded. Each wait is twice the one
/// before, up to [`RETRY_AT_MOST`].
const RETRY_AFTER: Duration = Duration::from_millis(100);
/// The longest wait between two tries.
const RETRY_AT_MOST: Duration = Duration::from_secs(10);

/// The waits of one retry loop: [`RETRY_AFTER`], then each twice the one before, up to
/// [`RETRY_AT_MOST`]. It also tells the loop which failure is its first, so each loop warns
/// once.
struct Backoff {
    wait: Duration,
    failed: bool,
}

impl Backoff {
    fn new() -> Self {
        Self {
            wait: RETRY_AFTER,
            failed: false,
        }
    }

    /// Notes a failure, and says whether it is the loop's first.
    fn first_failure(&mut self) -> bool {
        !std::mem::replace(&mut self.failed, true)
    }

    /// The wait before the next try. The one after is twice as long, up to [`RETRY_AT_MOST`].
    fn next_wait(&mut self) -> Duration {
        let wait = self.wait;
        self.wait = (wait * 2).min(RETRY_AT_MOST);
        wait
    }

    /// Starts again as a new loop: the waits from [`RETRY_AFTER`], and the next failure is a
    /// first.
    fn reset(&mut self) {
        *self = Self::new();
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Terminal(#[from] TerminalError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("sessions: {what}: {source}")]
    Io {
        /// A path and the step that failed.
        what: String,
        source: io::Error,
    },
    #[error("sessions: Claude Code's state file {} cannot be used: {reason}", path.display())]
    ClaudeState { path: PathBuf, reason: String },
    #[error(transparent)]
    NoToken(#[from] crate::git_auth::NoToken),
    #[error("sessions: git_auth gave a factory start no askpass or token")]
    NoAskpass,
    #[error(
        "sessions: a message with a body must name its file: its line has no {}",
        factory::BODY_PATH
    )]
    BodyWithoutPath,
    #[error(
        "sessions: a message body was not written: the secret store cannot be read, so its secrets cannot be hidden"
    )]
    SecretsUnreadable,
    /// The start was refused before it began; the text says why, in plain words that hold no
    /// secret.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Sandbox(String),
    #[error("{said}")]
    Account { reason: &'static str, said: String },
    #[error("sessions: the workspace's factory sessions were ended while this one was starting")]
    Ended,
    #[error(
        "sessions: the prompt's command line is unusable: the command name or the data folder's path is too long, or the path holds a line break"
    )]
    PromptLine,
    #[error(transparent)]
    GitSetup(#[from] factory::GitRefused),
    #[error("sessions: a step run apart from its caller did not finish: {0}")]
    Interrupted(#[from] tokio::task::JoinError),
    #[error("the session is kept, because its transcript was not deleted: {0}")]
    TranscriptKept(String),
    #[error("a scheduled session never starts with factory options")]
    ScheduledFactory,
}

fn refuse_scheduled_factory(
    origin: Option<Origin>,
    factory: Option<&FactoryLaunch>,
) -> Result<(), SessionError> {
    match (origin, factory) {
        (Some(Origin::Scheduled { .. }), Some(_)) => Err(SessionError::ScheduledFactory),
        _ => Ok(()),
    }
}

fn refuse_scheduled_codex(origin: Option<Origin>, provider: Provider) -> Result<(), SessionError> {
    match (origin, provider) {
        (Some(_), Provider::Codex) => Err(SessionError::Refused(
            "A Codex session cannot start from a schedule.".into(),
        )),
        _ => Ok(()),
    }
}

fn ran(body: &mut Session, model: Option<&str>) {
    if let Some(model) = model {
        body.ran_model = Some(model.to_owned());
    }
}

fn transcript_after(body: &Session, conversation: &str, named: Option<&str>) -> Option<String> {
    let keeps = matches!(body.provider, Provider::Codex | Provider::Grok)
        && body.conversation.as_deref() == Some(conversation);
    named
        .map(str::to_owned)
        .or_else(|| body.transcript.clone().filter(|_| keeps))
}

fn trail_state(state: SessionState) -> Option<TrailState> {
    match state {
        SessionState::Working => Some(TrailState::Working),
        SessionState::Idle => Some(TrailState::Idle),
        SessionState::WaitingForYou => Some(TrailState::WaitingForYou),
        SessionState::Stuck => Some(TrailState::Stuck),
        SessionState::Failed => Some(TrailState::Failed),
        SessionState::Starting | SessionState::Finished | SessionState::Unreachable => None,
    }
}

/// A first prompt's text: trimmed, and none when blank.
fn first_prompt(text: &str) -> Option<String> {
    Some(text.trim())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

fn at_or_now(since: Option<u64>) -> EpochMs {
    EpochMs(since.unwrap_or_else(crate::wall::system_ms))
}

fn now() -> EpochMs {
    EpochMs(crate::wall::system_ms())
}

impl crate::workspaces::tidy::Running for Sessions {
    fn factory_sessions(&self) -> Vec<SessionId> {
        self.all_factory_sessions()
    }

    fn at_rest(&self, session: SessionId) -> bool {
        Sessions::at_rest(self, session)
    }

    fn expire_settled(&self) -> futures::future::BoxFuture<'_, ()> {
        Box::pin(async move {
            Sessions::expire_settled(self).await;
        })
    }
}

/// How sessions start Claude Code.
#[derive(Clone, Debug)]
pub struct Config {
    /// The command that starts Claude Code, e.g. `["claude"]`. The settings and the model are
    /// added to it.
    pub claude: Vec<String>,
    pub codex: Vec<String>,
    pub agy: Vec<String>,
    pub grok: Vec<String>,
    pub foundryd: PathBuf,
    /// Claude Code's state file, where a worktree is marked trusted.
    pub claude_json: PathBuf,
    /// The loopback port [`Sessions::router`] is served on.
    pub hook_port: u16,
    /// `FOUNDRY_GATEWAY_URL`, when set; unset, the stored `gateway-url` secret is used.
    pub gateway_url: Option<String>,
    pub sandbox: Option<SandboxCheck>,
}

/// This machine's sessions.
pub struct Sessions {
    inner: Arc<Inner>,
}

struct Inner {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    antigravity_accounts_open: AtomicBool,
    /// Where settings files live, `<data dir>/sessions`.
    dir: PathBuf,
    /// The data dir: where the askpass script lives.
    data: PathBuf,
    /// Where a factory start reads its token from. Set once, by [`Sessions::with_secrets`].
    secrets: OnceLock<Arc<dyn Secrets>>,
    lessons: OnceLock<crate::lessons::Sender>,
    #[cfg(test)]
    probe: Arc<turns::HarvestProbe>,
    #[cfg(test)]
    harvest_wait: OnceLock<Duration>,
    /// Tests: the home folder the factory start's check of the owner's git setup reads, in
    /// place of the real one.
    #[cfg(test)]
    git_home: OnceLock<PathBuf>,
    #[cfg(test)]
    inherited: OnceLock<Vec<(String, String)>>,
    folders: OnceLock<FolderOf>,
    tailscale: OnceLock<PathBuf>,
    wall: OnceLock<Arc<dyn crate::wall::WallClock>>,
    clock: OnceLock<Arc<dyn crate::clock::Clock>>,
    limit: limit::LimitState,
    session_keys: OnceLock<(KeysMode, Arc<SessionKeys>)>,
    /// The factory sessions and the ends asked for, under one lock so a start and an end are
    /// ordered: whichever takes it first wins.
    factory: Mutex<factory::FactoryState>,
    identities: factory::Identities,
    config: Config,
    login: Arc<account_choice::Login>,
    /// Held while a worktree is marked trusted, so two starts never overwrite each other.
    trust: Mutex<()>,
    walking: Arc<tokio::sync::Mutex<()>>,
    walk: Walk,
    live: Mutex<HashMap<SessionId, Arc<Live>>>,
    unsettle: unsettle::Turns,
    reviews: reviews::Reviews,
    #[cfg(test)]
    launch_gate: tokio::sync::Mutex<()>,
    #[cfg(test)]
    stop_before_record: AtomicBool,
    #[cfg(test)]
    fail_marker: AtomicBool,
    #[cfg(test)]
    fail_listing: AtomicBool,
}

/// A session this daemon started, or took up from the daemon before it.
struct Live {
    id: SessionId,
    provider: foundry_proto::factory::Provider,
    /// What the session's hooks present as a bearer token.
    token: String,
    /// What the session was given and the store may since have let go of. Read back from the given
    /// file when a daemon takes the session up. Never logged.
    given: Vec<String>,
    account_dir: Option<PathBuf>,
    on_a_plan: bool,
    /// The body of the session's newest record. Held across each write of the record, so one
    /// session's writes never cross.
    body: tokio::sync::Mutex<Session>,
    /// When a hook or output last arrived, for the stuck timer.
    activity: watch::Sender<Instant>,
    /// When `SessionStart` first came, for typing the first prompt.
    started: watch::Sender<Option<Instant>>,
    /// Whether a send waits while the session has taken no prompt: for the first prompt, or, taken
    /// up starting or idle, for its input box. The follower clears it when done or giving up.
    first_pending: Arc<AtomicBool>,
    first_typed: AtomicBool,
    ended_on_purpose: AtomicBool,
    ending_on_purpose: AtomicU32,
    cut_off: AtomicBool,
    /// What the session is for and doing, from its hooks' payloads.
    brief: Mutex<brief::Brief>,
    tasks: Mutex<Vec<AbortHandle>>,
    harvesting: Arc<turns::Harvesting>,
    also_hide: Vec<String>,
    hook_applied: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    begun: Option<Duration>,
    journal: Option<hooks::Following>,
    grok: Mutex<grok_events::GrokEvents>,
    seat_events: Mutex<antigravity_events::SeatEvents>,
}

impl Sessions {
    #[cfg(test)]
    pub(crate) fn codex(&self) -> &[String] {
        &self.inner.config.codex
    }

    #[cfg(test)]
    pub(crate) fn agy(&self) -> &[String] {
        &self.inner.config.agy
    }

    #[cfg(test)]
    pub(crate) fn grok(&self) -> &[String] {
        &self.inner.config.grok
    }

    /// The sessions of machine `me`, whose settings files live under `data_dir`, started in
    /// `terminals` as `config` says.
    pub fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        data_dir: &Path,
        config: Config,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                me,
                store,
                terminals,
                dir: data_dir.join("sessions"),
                data: data_dir.to_path_buf(),
                secrets: OnceLock::new(),
                lessons: OnceLock::new(),
                #[cfg(test)]
                probe: Arc::default(),
                #[cfg(test)]
                harvest_wait: OnceLock::new(),
                #[cfg(test)]
                git_home: OnceLock::new(),
                #[cfg(test)]
                inherited: OnceLock::new(),
                folders: OnceLock::new(),
                tailscale: OnceLock::new(),
                wall: OnceLock::new(),
                clock: OnceLock::new(),
                limit: limit::LimitState::default(),
                factory: Mutex::default(),
                identities: factory::Identities::default(),
                login: Arc::new(account_choice::Login::new(
                    config.claude.clone(),
                    config.gateway_url.clone(),
                )),
                config,
                session_keys: OnceLock::new(),
                antigravity_accounts_open: AtomicBool::new(ANTIGRAVITY_ACCOUNTS_OPEN),
                trust: Mutex::new(()),
                walking: Arc::default(),
                walk: Walk::default(),
                live: Mutex::default(),
                unsettle: Mutex::default(),
                reviews: reviews::Reviews::default(),
                #[cfg(test)]
                launch_gate: tokio::sync::Mutex::new(()),
                #[cfg(test)]
                stop_before_record: AtomicBool::new(false),
                #[cfg(test)]
                fail_marker: AtomicBool::new(false),
                #[cfg(test)]
                fail_listing: AtomicBool::new(false),
            }),
        }
    }

    /// Gives these sessions the secret store a factory start reads its token from.
    /// Only the first store given is kept. With none, a factory start is refused as having no
    /// token.
    pub fn with_secrets(self, secrets: Arc<dyn Secrets>) -> Self {
        self.inner.login.set_secrets(secrets.clone());
        let _ = self.inner.secrets.set(secrets);
        self
    }

    pub fn with_session_keys(self, mode: KeysMode, keys: Arc<SessionKeys>) -> Self {
        let _ = self.inner.session_keys.set((mode, keys));
        self
    }

    pub(crate) fn round_keys(&self) -> Option<RoundKeys> {
        self.inner.round_keys()
    }

    pub fn login(&self) -> Arc<account_choice::Login> {
        self.inner.login.clone()
    }

    pub(crate) fn link_check(&self) -> links::LinkCheck {
        self.inner.link_check()
    }

    pub(crate) fn build_sources(&self) -> factory::ReadBuildSources {
        let inner = self.inner.clone();
        Arc::new(move || {
            let inner = inner.clone();
            Box::pin(async move {
                let read = async {
                    let shared = inner.on_store(|store| store.settings_shared()).await?;
                    inner.build_sources(&shared).await
                };
                read.await.map_err(|error: SessionError| error.to_string())
            })
        })
    }

    pub fn with_lessons(self, sender: crate::lessons::Sender) -> Self {
        let _ = self.inner.lessons.set(sender);
        self
    }

    pub fn with_tailscale(self, cli: PathBuf) -> Self {
        let _ = self.inner.tailscale.set(cli);
        self
    }

    pub fn with_folders(self, folder_of: FolderOf) -> Self {
        let _ = self.inner.folders.set(folder_of);
        self
    }

    #[cfg(test)]
    pub(crate) fn sandbox(&self) -> Option<&SandboxCheck> {
        self.inner.config.sandbox.as_ref()
    }

    #[cfg(test)]
    pub fn with_wall(self, wall: Arc<dyn crate::wall::WallClock>) -> Self {
        let _ = self.inner.wall.set(wall);
        self
    }

    #[cfg(test)]
    pub fn with_clock(self, clock: Arc<dyn crate::clock::Clock>) -> Self {
        let _ = self.inner.clock.set(clock);
        self
    }

    pub fn open_antigravity_accounts(&self) {
        self.inner
            .antigravity_accounts_open
            .store(true, Ordering::Relaxed);
    }

    pub(crate) fn antigravity_accounts_open(&self) -> bool {
        self.inner.antigravity_accounts_open.load(Ordering::Relaxed)
    }

    /// Tests: a factory start reads the git setup and factory-build skill of `home`.
    #[cfg(test)]
    pub fn with_git_home(self, home: PathBuf) -> Self {
        let _ = self.inner.git_home.set(home);
        self
    }

    #[cfg(test)]
    pub(crate) fn set_inherited(&self, vars: &[(&str, &str)]) {
        let vars = vars
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let _ = self.inner.inherited.set(vars);
    }

    /// Starts Claude Code with `model` in a new terminal in `worktree`, the worktree of
    /// `workspace`: the workspaces module owns where that is, so the caller passes it. The
    /// start finishes even when the caller stops waiting. A start that fails leaves no
    /// terminal, no settings file and no record.
    pub async fn start(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
    ) -> Result<SessionId, SessionError> {
        self.start_with(workspace, worktree, model, None).await
    }

    pub async fn start_chosen(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        choice: &StartChoice,
    ) -> Result<SessionId, SessionError> {
        let inner = self.inner.clone();
        let (worktree, model) = (worktree.to_path_buf(), model.to_string());
        let prompt = prompt.and_then(first_prompt);
        let choice = choice.clone();
        tokio::spawn(async move {
            inner
                .start_kind(
                    workspace,
                    &worktree,
                    &model,
                    prompt.as_deref(),
                    Kind::Plain(&choice),
                )
                .await
        })
        .await?
    }

    /// [`Sessions::start`], with `prompt` as Claude Code's first prompt, never on a command line.
    /// It is typed as a paste and Enter once `SessionStart` has come and the output shows Claude
    /// Code takes input ([`claude::TAKES_INPUT`]); a long one that starts with a slash command is
    /// typed as [`claude::first_typed`]'s line, beside its private body file. A blank one is none.
    pub async fn start_with(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
    ) -> Result<SessionId, SessionError> {
        self.start_chosen(workspace, worktree, model, prompt, &PLAIN)
            .await
    }

    pub async fn start_resumed(
        &self,
        worktree: &Path,
        resume: &Resume,
    ) -> Result<TerminalId, SessionError> {
        let inner = self.inner.clone();
        let (worktree, resume) = (worktree.to_path_buf(), resume.clone());
        tokio::spawn(async move {
            let model = resume.model.clone();
            let seat = factory::resumed_seat(&inner, &worktree, &resume).await?;
            let kind = seat.as_ref().map_or(Kind::Resume(&resume), |launch| {
                Kind::GateResume(launch, &resume)
            });
            inner
                .start_kind_with_terminal(resume.workspace, &worktree, &model, None, kind)
                .await
                .map(|(_, terminal)| terminal)
        })
        .await?
    }

    /// Takes up this machine's sessions that a daemon before this one started and that have
    /// not failed: call it once, after the terminals are reattached and before the hooks are
    /// served. A finished session whose files are still there is among them, since its child
    /// can still exit badly and its files go only with the child. A session whose terminal is gone or has exited is ended,
    /// its record written as the exit makes it and its files removed; an end the store refuses
    /// is written later, in a task of the session's own. Any other is followed again as
    /// [`Sessions::start`] follows a new one, its curl config is written again with this
    /// daemon's hook URL, and its hooks are taken with the token in that config. A session
    /// whose curl config holds no token is still followed to its end, but its hooks stay
    /// refused. A busy store is read again until it answers; any other failure to read it is
    /// logged and nothing is taken up, so the daemon still starts.
    pub async fn adopt(&self) {
        self.inner.adopt().await;
        self.end_review_seats().await;
    }

    /// `POST /hooks/{session}`, the endpoint a session's hooks post to.
    ///
    /// It must be served with `into_make_service_with_connect_info::<SocketAddr>()`: it
    /// refuses a caller that is not on loopback, and without the connect info every call is
    /// refused, as the extractor fails.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/hooks/{session}", post(hooks::received))
            .route("/hooks/{session}/key", get(hooks::key))
            .with_state(self.inner.clone())
    }

    pub fn at_rest(&self, id: SessionId) -> bool {
        at_rest_file(&self.inner.dir, id).exists()
    }

    /// What each of this daemon's sessions is for and doing, from its hooks since it started.
    pub fn briefs(&self) -> HashMap<SessionId, brief::Brief> {
        lock(&self.inner.live)
            .values()
            .map(|live| (live.id, lock(&live.brief).summary()))
            .collect()
    }

    /// Every step session `id` took since this daemon started, oldest first, or `None` when it
    /// is not one of this daemon's sessions.
    pub fn trail(&self, id: SessionId) -> Option<Vec<brief::Mark>> {
        let live = lock(&self.inner.live).get(&id).cloned()?;
        let trail = lock(&live.brief).trail.iter().cloned().collect();
        Some(trail)
    }

    pub async fn close_terminal(&self, terminal: TerminalId) -> Result<(), TerminalError> {
        let record = SharedStore::from(self.inner.store.clone())
            .run(move |store| store.session_on(terminal))
            .await?;
        let own = record
            .map(|record| record.body.id)
            .filter(|id| !lock(&self.inner.factory).marks.contains_key(id))
            .and_then(|id| self.inner.live(id));
        let Some(live) = own else {
            return self.inner.terminals.close(terminal).await;
        };
        let inner = self.inner.clone();
        tokio::spawn(async move { inner.close_on_purpose(&live, terminal).await }).await?
    }

    /// Names session `id` `name`, shown in place of its first prompt, in a new version of its
    /// record. The name is cut to one line as a brief's prompt is, with the gateway key, every
    /// live session's token, token-shaped words and the password of any URL hidden; one that
    /// leaves nothing clears the name. Gives `false`, and writes nothing, when the session is
    /// not this machine's or its record is deleted.
    pub async fn rename(&self, id: SessionId, name: &str) -> Result<bool, SessionError> {
        let inner = &self.inner;
        let memory = inner.memory_secrets().await;
        let secrets: Vec<&str> = memory.iter().map(String::as_str).collect();
        let name = Some(brief::shown(name, &secrets)).filter(|name| !name.is_empty());
        // A live session's record is written only under its lock, so a rename never crosses a
        // change of state. One that ended or failed to start meanwhile is read from the store.
        if let Some(live) = inner.live(id) {
            let mut body = live.body.lock().await;
            if inner.is_live(&live) {
                let changed = Session {
                    name,
                    ..body.clone()
                };
                inner.write(changed.clone()).await?;
                *body = changed;
                return Ok(true);
            }
        }
        let me = inner.me;
        inner
            .on_store(move |store| {
                let Some(record) = store.session(id)? else {
                    return Ok(false);
                };
                if record.owner != me || record.deleted {
                    return Ok(false);
                }
                let body = Session {
                    name,
                    ..record.body
                };
                store.write_own(|version| {
                    AnyRecord::Session(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body,
                    })
                })?;
                Ok(true)
            })
            .await
    }
}

impl Drop for Sessions {
    /// Stops this daemon's follower, timer and sweeper tasks. The terminals keep running.
    fn drop(&mut self) {
        if let Some(sweeper) = lock(&self.inner.factory).sweeper.take() {
            sweeper.abort();
        }
        if let Some(limits) = lock(&self.inner.limit.task).take() {
            limits.abort();
        }
        for live in lock(&self.inner.live).values() {
            for task in lock(&live.tasks).drain(..) {
                task.abort();
            }
        }
    }
}

impl Inner {
    async fn start(
        self: Arc<Self>,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        factory: Option<&FactoryLaunch>,
    ) -> Result<SessionId, SessionError> {
        let kind = factory.map_or(Kind::Plain(&PLAIN), Kind::Factory);
        self.start_kind(workspace, worktree, model, prompt, kind)
            .await
    }

    async fn start_kind(
        self: Arc<Self>,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        kind: Kind<'_>,
    ) -> Result<SessionId, SessionError> {
        self.start_kind_with_terminal(workspace, worktree, model, prompt, kind)
            .await
            .map(|(id, _)| id)
    }

    async fn start_kind_with_terminal(
        self: Arc<Self>,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        kind: Kind<'_>,
    ) -> Result<(SessionId, TerminalId), SessionError> {
        let parts = kind.parts();
        let Parts {
            factory,
            gate,
            resume,
            choice,
        } = parts;
        refuse_scheduled_factory(choice.origin, factory)?;
        let provider = resume.map_or_else(
            || factory.map_or(choice.provider, |f| f.provider),
            |resume| resume.provider,
        );
        refuse_scheduled_codex(choice.origin, provider)?;
        let id = factory.map_or_else(SessionId::random, |f| f.id);
        let Prepared {
            token,
            given: given_values,
            bound,
            prompt,
            agent,
        } = match provider {
            Provider::Claude => {
                self.prepare_claude(id, workspace, worktree, prompt, parts)
                    .await?
            }
            Provider::Codex
                if factory.is_none_or(|f| {
                    matches!(
                        f.args,
                        factory::FactoryArgs::Council | factory::FactoryArgs::Local
                    )
                }) =>
            {
                self.prepare_codex(id, workspace, worktree, model, prompt, parts)
                    .await?
            }
            Provider::Antigravity if factory.is_none() => {
                self.prepare_antigravity(id, worktree, model, prompt, parts)
                    .await?
            }
            Provider::Antigravity
                if factory.is_some_and(|f| f.args == factory::FactoryArgs::Council) =>
            {
                self.prepare_antigravity_seat(id, workspace, worktree, model, prompt, parts)
                    .await?
            }
            Provider::Grok if factory.is_none_or(|f| f.args == factory::FactoryArgs::Council) => {
                self.prepare_grok(id, workspace, worktree, model, prompt, parts)
                    .await?
            }
            Provider::Grok => {
                return Err(SessionError::Refused(
                    "This build cannot run Grok yet.".into(),
                ));
            }
            Provider::Codex | Provider::Antigravity | Provider::Unknown => {
                return Err(SessionError::Refused(
                    "this build cannot start or resume a session on this agent here.".into(),
                ));
            }
        };

        let (activity, _) = watch::channel(Instant::now());
        let live = Arc::new(Live {
            id,
            provider: agent.provider(),
            token,
            given: given_values.clone(),
            account_dir: bound.as_ref().map(|bound| PathBuf::from(&bound.directory)),
            on_a_plan: bound.as_ref().is_some_and(|bound| !bound.identity.is_key()),
            body: tokio::sync::Mutex::new(Session {
                provider: agent.provider(),
                id,
                workspace,
                terminal: TerminalId(uuid::Uuid::nil()),
                model: model.to_string(),
                ran_model: None,
                state: SessionState::Starting,
                name: resume.and_then(|resume| resume.name.clone()),
                since: Some(crate::wall::system_ms()),
                folder: match resume {
                    Some(resume) => resume.folder.clone(),
                    None => factory
                        .is_none_or(|f| {
                            let gate = f.gate.is_some() && f.provider == Provider::Claude;
                            f.run.is_some() || f.review.is_some() || gate
                        })
                        .then(|| worktree.to_string_lossy().into_owned()),
                },
                conversation: resume.map(|resume| resume.conversation.clone()),
                transcript: resume.and_then(|resume| resume.transcript.clone()),
                resumed_from: resume.map(|resume| resume.from),
                account: bound,
                run: factory.and_then(|f| f.run.clone()),
                origin: choice.origin,
                director_thread: factory.is_some_and(|f| f.mark.project().is_none()),
                cut_off: false,
                review: factory.and_then(|f| f.review.clone()),
                gate: factory.and_then(|f| f.gate.clone()),
            }),
            activity,
            started: watch::Sender::new(None),
            first_pending: Arc::new(AtomicBool::new(prompt.is_some())),
            first_typed: AtomicBool::new(false),
            ended_on_purpose: AtomicBool::new(false),
            ending_on_purpose: AtomicU32::new(0),
            cut_off: AtomicBool::new(false),
            brief: Mutex::default(),
            tasks: Mutex::default(),
            harvesting: Arc::default(),
            also_hide: Vec::new(),
            hook_applied: Mutex::default(),
            begun: Some(self.clock_now()),
            journal: agent.journal(),
            grok: Mutex::default(),
            seat_events: Mutex::default(),
        });
        // Locked before the session can be found, and kept until its record is written: a hook
        // the child posts before `Terminals::start` returns waits here, and is applied on top
        // of `Starting`.
        let mut body = live.body.lock().await;
        lock(&self.live).insert(id, live.clone());
        // Found by `end_factory` from here on, which then waits on `body`: unless it ran since
        // this start began, which then does not go on. Under one lock, so one of them is first.
        if let Some(factory) = factory {
            let ended = {
                let mut state = lock(&self.factory);
                let ended = state.ended.get(&workspace).copied().unwrap_or(0) != factory.generation;
                if !ended {
                    state.marks.insert(id, factory.mark);
                    if gate {
                        state.gate.insert(id);
                    }
                    if factory.args.reads_checked() {
                        state
                            .seats
                            .insert(id, factory::Seat::new(worktree.to_path_buf()));
                    }
                    state.workspaces.insert(id, workspace);
                    // A new session has no record yet, so its counts are zeros.
                    state.counts.insert(id, turns::Tally::default());
                }
                ended
            };
            if ended {
                lock(&self.live).remove(&id);
                let left = body.clone();
                drop(body);
                self.discard(id).await;
                self.remove_agent_files(left).await;
                return Err(SessionError::Ended);
            }
            self.ensure_sweeper();
        }

        let started = self.launch(workspace, worktree, model, &agent, parts).await;
        let (terminal, floor) = match started {
            Ok(started) => started,
            Err(error) => {
                self.abandon(id, body, None).await;
                return Err(error);
            }
        };
        body.terminal = terminal;
        if let Some(resume) = resume
            && let Err(error) = self.write_resumed_marker(resume.from, body.clone()).await
        {
            self.abandon(id, body, Some(terminal)).await;
            return Err(error);
        }
        #[cfg(test)]
        if resume.is_some() && self.stop_before_record.load(Ordering::SeqCst) {
            lock(&self.live).remove(&id);
            drop(body);
            return Err(SessionError::Ended);
        }
        let started = Self::schedule_event(
            body.origin,
            at_or_now(body.since),
            TrailEvent::Started {
                session: id,
                limit_minutes: choice
                    .limit_minutes
                    .unwrap_or(Schedule::DEFAULT_LIMIT_MINUTES),
                on_limit: choice.on_limit.unwrap_or(OnLimit::Stop),
            },
        );
        if let Err(error) = self.write_with_trail(body.clone(), started).await {
            self.abandon(id, body, Some(terminal)).await;
            return Err(error);
        }
        drop(body);

        let first = FirstPrompt::new(prompt.as_deref()).tied_to(live.first_pending.clone());
        self.run(&live, terminal, floor, first);
        tracing::info!(session = %id, workspace = %workspace, model, "session started");
        Ok((id, terminal))
    }

    async fn prepare_claude(
        self: &Arc<Self>,
        id: SessionId,
        workspace: WorkspaceId,
        worktree: &Path,
        prompt: Option<&str>,
        parts: Parts<'_>,
    ) -> Result<Prepared, SessionError> {
        let Parts {
            factory,
            gate,
            resume,
            choice,
            ..
        } = parts;
        let scheduled = choice.origin.is_some();
        let named = factory.and_then(|launch| launch.account.as_ref());
        let gateway = if past_the_gateway(named, resume) {
            None
        } else {
            self.issue_now(id).await?
        };
        let chosen = async {
            Ok::<_, SessionError>(match (&gateway, resume) {
                (Some(_), _) => (None, None),
                (
                    None,
                    Some(Resume {
                        account: Some(bound),
                        ..
                    }),
                ) => (Some(bound.clone()), self.login.resume(bound).await?),
                (None, Some(_)) => {
                    self.login.check().await?;
                    (None, None)
                }
                (None, None) => self
                    .login
                    .choose(named.or(choice.account.as_ref()), choice.try_again)
                    .await?
                    .map_or((None, None), |chosen| {
                        let account = SessionAccount {
                            past_gateway: named.is_some(),
                            ..chosen.account
                        };
                        (Some(account), chosen.config_dir)
                    }),
            })
        }
        .await;
        let (bound, account) = match chosen {
            Ok(chosen) => chosen,
            Err(error) => {
                self.end_keys(id).await;
                return Err(error);
            }
        };
        let provider_key = match &bound {
            Some(bound) => self.login.key_of(bound).await,
            None => Ok(None),
        };
        let provider_key = match provider_key {
            Ok(key) => key,
            Err(error) => {
                self.end_keys(id).await;
                return Err(error);
            }
        };
        let (prompt, prompt_body) = match prompt {
            Some(text) if factory.is_none() => match self.typed_first(id, text).await {
                Ok((line, body)) => (Some(line), body),
                Err(error) => {
                    self.end_keys(id).await;
                    return Err(error);
                }
            },
            text => (text.map(str::to_owned), None),
        };
        let read = self
            .on_store(move |store| Ok((store.settings_shared()?, store.workspace(workspace)?)))
            .await;
        let (shared, kept) = match read {
            Ok(read) => read,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        let login = kept
            .filter(|_| factory.is_none() && !scheduled)
            .and_then(|kept| crate::workspaces::manual_login(&shared, kept.body.project))
            .map(str::to_owned);
        let git = match login {
            Some(login) => self.login_env(login, worktree).await,
            None => Ok(Vec::new()),
        };
        let git = match git {
            Ok(git) => git,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        let accounts = match factory {
            Some(_) => self.login.config_dirs().await,
            None => Ok(Vec::new()),
        };
        let accounts = match accounts {
            Ok(accounts) => accounts,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        let names = match factory {
            Some(f) if f.args == factory::FactoryArgs::Local => {
                self.fleet_names(&shared.machines).await
            }
            _ => Vec::new(),
        };
        let token = new_token();
        let (settings, curl, given) = self.files(id);
        let url = self.hook_url(id);
        let gh_token = factory
            .into_iter()
            .flat_map(|f| f.env.iter())
            .chain(&git)
            .find(|(name, _)| name == crate::git_auth::GH_TOKEN_VAR)
            .map(|(_, value)| value.clone());
        let key = gateway.as_ref().and_then(Credential::static_key);
        let helper = gateway
            .as_ref()
            .and_then(Credential::helper)
            .map(|base_url| (self.keycurl(id), base_url.to_owned()));
        let inherited = match (&helper, &provider_key) {
            (Some(_), _) => Vec::new(),
            (None, Some(key)) => vec![(claude::KEY_VAR, key.clone())],
            (None, None) => {
                claude::inherited_credentials(gateway.is_some(), |name| self.inherited(name))
            }
        };
        let given_json = claude::given_json(key.as_deref(), gh_token.as_deref(), &inherited);
        let given_values: Vec<String> = key
            .into_iter()
            .chain(gh_token)
            .chain(inherited.into_iter().map(|(_, value)| value))
            .collect();
        let written = {
            let (settings, curl, token) = (settings.clone(), curl.clone(), token.clone());
            let given = given.clone();
            let key_url = format!("{url}/key");
            let data = self.data.clone();
            let skills_folder = crate::skills::folder(&self.data, id);
            let sees_hub = claude::sees_hub(factory.map(|f| f.args));
            let checked = factory.map(|f| f.args).filter(|args| args.reads_checked());
            let sandboxed = factory.is_some_and(|f| f.args == factory::FactoryArgs::Local);
            let suite_elsewhere = factory.is_some_and(|f| f.suite_elsewhere);
            let clone = factory
                .and_then(|f| f.mark.project())
                .map(|project| crate::workspaces::clone_path(&self.data, project));
            let refusals = factory::seat_refusals(&factory::folder(&self.dir, id));
            let listed = factory.and_then(|f| f.hub.clone());
            let hub_home = self.hub_home();
            let worktree = worktree.to_path_buf();
            let marked = factory.map(|f| {
                (
                    factory::folder(&self.dir, id),
                    f.mark,
                    f.first_body.clone(),
                    f.comment,
                    self.hider().also(token.clone()),
                )
            });
            blocking(move || {
                claude::write_curl_config(&curl, &url, &token)?;
                let credentials = match &marked {
                    Some(_) => {
                        let home = crate::skills::hub::service_home(hub_home.clone());
                        let home = claude::known_home(home)?;
                        claude::credential_paths(&home, &accounts)
                    }
                    None => Vec::new(),
                };
                let seen = if sees_hub {
                    let listed = listed.or_else(|| crate::skills::hub::find(hub_home));
                    claude::hub_seen(&data, listed)?
                } else {
                    None
                };
                let bounds = match (&clone, &marked) {
                    (Some(clone), Some((folder, ..))) => Some(claude::Bounds {
                        worktree: &worktree,
                        folder,
                        data: &data,
                        clone,
                        credentials: &credentials,
                        seen: seen.as_ref(),
                        machines: &shared.machines,
                        names: &names,
                    }),
                    _ => None,
                };
                let sandbox = match &bounds {
                    Some(bounds) if sandboxed => Some(claude::sandbox(bounds)?),
                    _ => None,
                };
                let mut json = if checked == Some(factory::FactoryArgs::Thread) {
                    claude::thread_settings_json(&curl, &refusals)
                } else if checked.is_some() {
                    claude::council_settings_json(&curl, &refusals)
                } else if marked.is_some() {
                    claude::factory_settings_json(&curl, sandbox.as_ref())
                } else if scheduled {
                    claude::scheduled_settings_json(&curl)
                } else {
                    claude::person_settings_json(&curl)
                };
                if shared.detailed_sessions {
                    claude::show_details(&mut json);
                }
                for path in &credentials {
                    claude::deny_read(&mut json, path, &worktree, seen.as_ref());
                }
                if marked.is_some() {
                    claude::deny_foundry(&mut json, &data);
                }
                if let Some((path, _)) = &prompt_body {
                    claude::allow_read(&mut json, path);
                }
                if let Some((keycurl, base_url)) = &helper {
                    claude::write_key_curl(keycurl, &key_url, &token)?;
                    claude::key_helper(&mut json, keycurl, base_url);
                }
                let mut lessons_prompt = None;
                if let Some(seen) = &seen {
                    claude::hub_permissions(&mut json, seen, &worktree);
                    let (resolved, prompt) = prepare_lessons(&skills_folder, seen, &shared)?;
                    claude::allow_lessons(&mut json, &resolved);
                    lessons_prompt = Some(prompt);
                }
                if let Some(bounds) = bounds.as_ref().filter(|_| checked.is_none()) {
                    let reach = claude::Reach {
                        suite_elsewhere,
                        ..claude::reach(bounds, sandbox.as_ref())
                    };
                    claude::write_reach(bounds.folder, &reach)?;
                }
                claude::write_settings(&settings, &json)?;
                claude::write_new_private(&given, given_json.to_string().as_bytes())?;
                if let Some((path, body)) = &prompt_body {
                    claude::write_new_private(path, body.as_bytes())?;
                }
                let stage = seen.map(|seen| seen.stage);
                match marked {
                    Some((folder, mark, body, comment, hider)) => {
                        let body_path = factory::write_files(
                            &folder,
                            mark,
                            workspace,
                            body.as_deref(),
                            &hider,
                            gate,
                        )?;
                        if let Some(comment) = comment {
                            factory::write_asking_comment(&folder, comment)?;
                        }
                        if checked.is_some() {
                            factory::write_seat(&folder, &worktree)?;
                        }
                        Ok((body_path, stage, lessons_prompt))
                    }
                    None => Ok((None, stage, lessons_prompt)),
                }
            })
            .await
        };
        let (body_path, hub_stage, lessons_prompt) = match written.and_then(|r| r) {
            Ok(paths) => paths,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        if let Some(secrets) = self.secrets.get() {
            secrets.hold(&id.to_string(), given_values.clone());
        }
        // The line names the body's file, which is only known now.
        let prompt = match (prompt, body_path) {
            (Some(line), Some(path)) => Some(factory::with_body_path(&line, &path)),
            (line, _) => line,
        };
        let trusted = {
            let json = account.as_ref().map_or_else(
                || self.config.claude_json.clone(),
                |dir| dir.join(".claude.json"),
            );
            let stage = hub_stage
                .clone()
                .filter(|_| claude::hub_flag(factory.map(|f| f.args), account.is_some()));
            let (me, worktree) = (self.clone(), worktree.to_path_buf());
            blocking(move || {
                claude::mark_trusted_locked(&me.trust, &json, &worktree)?;
                if let Some(stage) = &stage {
                    claude::mark_trusted_locked(&me.trust, &json, stage)?;
                }
                Ok(())
            })
            .await
        };
        if let Err(error) = trusted.and_then(|r| r) {
            self.discard(id).await;
            return Err(error);
        }
        let stage =
            hub_stage.filter(|_| claude::hub_flag(factory.map(|f| f.args), account.is_some()));
        Ok(Prepared {
            token,
            given: given_values,
            bound,
            prompt,
            agent: Agent::Claude(claude::Launch {
                settings,
                skips_permissions: factory.is_none(),
                gateway,
                account,
                provider_key,
                lessons: lessons_prompt,
                stage,
                conversation: resume.map(|resume| resume.conversation.clone()),
                effort: choice.effort.clone(),
                git,
            }),
        })
    }

    async fn prepare_codex(
        &self,
        id: SessionId,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        parts: Parts<'_>,
    ) -> Result<Prepared, SessionError> {
        let choice = parts.choice;
        let account = match parts.resume.map(|resume| &resume.account) {
            Some(Some(bound)) => self.login.resume_codex(bound).await?,
            Some(None) => {
                return Err(SessionError::Refused(
                    "this Codex session has no account on record, so it cannot be resumed.".into(),
                ));
            }
            None => {
                let named = match parts.factory {
                    Some(launch) => launch.account.as_ref(),
                    None => choice.account.as_ref(),
                };
                self.login.choose_codex(named, choice.try_again).await?
            }
        };
        let shared = self.on_store(|store| store.settings_shared()).await?;
        let build = parts
            .factory
            .filter(|factory| factory.args == factory::FactoryArgs::Local);
        let sources = match build {
            Some(_) => self.build_sources(&shared).await?,
            None => factory::BuildSources::default(),
        };
        let home = PathBuf::from(&account.account.directory);
        let profile = codex::profile_path(&home, id);
        let token = new_token();
        let (_, curl, given) = self.files(id);
        let key = account.key.clone();
        let gh_token = build
            .into_iter()
            .flat_map(|factory| factory.env.iter())
            .find(|(name, _)| name == crate::git_auth::GH_TOKEN_VAR)
            .map(|(_, value)| value.clone());
        let given_values: Vec<String> = key
            .iter()
            .map(|key| key.value.clone())
            .chain(gh_token.clone())
            .collect();
        let written = {
            let (url, token) = (self.hook_url(id), token.clone());
            let (dir, data) = (self.dir.clone(), self.data.clone());
            let skills_folder = crate::skills::folder(&self.data, id);
            let hub_home = self.hub_home();
            let (worktree, prompt) = (worktree.to_path_buf(), prompt.map(str::to_owned));
            let effort = parts
                .factory
                .map(|factory| factory.effort.clone())
                .or_else(|| choice.effort.clone());
            let own = parts
                .factory
                .map(|factory| self.seat_files(id, workspace, factory, &token));
            let command = self.config.codex.clone();
            let (seat, build) = match (own, build) {
                (Some(own), Some(factory)) => (
                    None,
                    Some(factory::BuildFiles {
                        builder: factory.builder.clone(),
                        own,
                        data: data.clone(),
                        given: given.clone(),
                        comment: factory.comment,
                        listed: factory.hub.clone(),
                        sources,
                        suite_elsewhere: factory.suite_elsewhere,
                        skills_folder: skills_folder.clone(),
                        command: command.clone(),
                    }),
                ),
                (own, _) => (own, None),
            };
            let before = parts
                .resume
                .map(|resume| codex::profile_path(&home, resume.from));
            blocking(move || {
                let resolved = resolved_worktree(&worktree)?;
                let worktree = resolved.to_str().ok_or_else(|| {
                    SessionError::Refused(
                        "the worktree's path is not text, so a Codex profile cannot name it."
                            .into(),
                    )
                })?;
                let build = build.map(|build| build.write(&resolved)).transpose()?;
                let (messages, first) = match (&build, seat) {
                    (Some(build), _) => {
                        let messages = build.own.messages.clone();
                        (Some(messages), build.first(prompt, worktree)?)
                    }
                    (None, Some(seat)) => {
                        let start = seat.prepare(&resolved, prompt, codex::first_line)?;
                        (Some(start.messages), start.first)
                    }
                    (None, None) => {
                        let first = prompt.map(|prompt| {
                            let path = prompt_file(&claude::private_dir(&dir)?, id);
                            codex::first_line(&prompt, &path)
                        });
                        (None, first.transpose()?)
                    }
                };
                claude::write_curl_config(&curl, &url, &token)?;
                let inherited: Vec<(&str, String)> = key
                    .iter()
                    .map(|key| (codex::KEY_VAR, key.value.clone()))
                    .collect();
                let given_json = claude::given_json(None, gh_token.as_deref(), &inherited);
                claude::write_new_private(&given, given_json.to_string().as_bytes())?;
                let lessons;
                let program;
                let bounds = match (&build, &messages) {
                    (Some(build), _) => build.listed.bounds(named_in_profile(
                        "a Codex build",
                        Some(&build.own.messages),
                    )?),
                    (None, Some(messages)) => {
                        program =
                            codex::program_folder(&command, std::env::var_os("PATH").as_deref());
                        codex::Bounds::Seat {
                            messages: named_in_profile("a Codex seat", Some(messages))?,
                            program: named_in_profile("a Codex seat", program.as_deref())?,
                        }
                    }
                    (None, None) => {
                        let seen = claude::hub_seen(&data, crate::skills::hub::find(hub_home))?;
                        lessons = match &seen {
                            Some(seen) => Some(prepare_lessons(&skills_folder, seen, &shared)?.1),
                            None => None,
                        };
                        codex::Bounds::Person {
                            lessons: lessons.as_deref(),
                        }
                    }
                };
                let effort = effort.or_else(|| codex::effort_of(&before?));
                codex::Profile {
                    worktree,
                    curl_config: &curl,
                    effort: effort.as_deref(),
                    bounds,
                    key: key.as_ref(),
                }
                .write(&profile)?;
                Ok((first, messages))
            })
            .await
        };
        let (first, start_in) = match written.and_then(|r| r) {
            Ok(written) => written,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        if let Some(secrets) = self.secrets.get() {
            secrets.hold(&id.to_string(), given_values.clone());
        }
        Ok(Prepared {
            token,
            given: given_values,
            bound: Some(account.account.clone()),
            prompt: None,
            agent: Agent::Codex(codex::Launch {
                id,
                model: model.to_owned(),
                conversation: parts.resume.map(|resume| resume.conversation.clone()),
                first,
                account,
                start_in,
                build: build.is_some(),
            }),
        })
    }

    async fn typed_first(
        &self,
        id: SessionId,
        prompt: &str,
    ) -> Result<(String, Option<(PathBuf, String)>), SessionError> {
        let (dir, prompt) = (self.dir.clone(), prompt.to_owned());
        blocking(move || {
            let path = prompt_file(&claude::private_dir(&dir)?, id);
            Ok(match claude::first_typed(&prompt, &path)? {
                claude::FirstTyped::AsIs => (prompt, None),
                claude::FirstTyped::ThroughFile { line, body } => (line, Some((path, body))),
            })
        })
        .await?
    }

    async fn installed_antigravity(&self, machine: &str) -> Result<Option<String>, SessionError> {
        let agy = self.config.agy.clone();
        let missing = blocking(move || {
            crate::process::lacks_program(&agy, std::env::var_os("PATH").as_deref())
        })
        .await?;
        if missing {
            return Err(SessionError::Refused(format!(
                "Antigravity is not installed on {machine}."
            )));
        }
        let version = crate::antigravity::agy_version(&self.config.agy).await;
        if let Some(version) = version
            .as_ref()
            .filter(|v| !crate::antigravity::new_enough(v))
        {
            return Err(SessionError::Refused(format!(
                "Antigravity CLI on {machine} is {version}. Foundry needs {} or later. \
                 Run `agy update` there.",
                crate::antigravity::OLDEST_VERSION
            )));
        }
        Ok(version)
    }

    async fn antigravity_account(
        &self,
        parts: &Parts<'_>,
        machine: &str,
    ) -> Result<Option<SessionAccount>, SessionError> {
        let on = match parts.resume {
            Some(resume) => resume.account.as_ref().map(|account| &account.identity),
            None => parts.choice.account.as_ref(),
        };
        let Some(on) = on else {
            return Ok(None);
        };
        if !self.antigravity_accounts_open.load(Ordering::Relaxed) {
            return Err(SessionError::Refused(ANTIGRAVITY_ACCOUNTS_SHUT.to_owned()));
        }
        self.installed_antigravity(machine).await?;
        match parts.resume.and_then(|resume| resume.account.as_ref()) {
            Some(account) => {
                self.login.resume_antigravity(account).await?;
                Ok(Some(account.clone()))
            }
            None => self.login.choose_antigravity(on).await.map(Some),
        }
    }

    fn antigravity_shell(
        &self,
        account: &SessionAccount,
        machine: &str,
    ) -> Result<AccountShell, SessionError> {
        let user_home = self
            .hub_home()
            .and_then(|home| home.into_string().ok())
            .ok_or_else(|| {
                SessionError::Refused(format!("Foundry on {machine} has no home folder."))
            })?;
        let inherited = |name: &str| self.inherited(name);
        Ok(AccountShell::new(
            &self.data,
            &account.directory,
            &user_home,
            inherited,
        ))
    }

    async fn ready_antigravity(
        &self,
        machine: &str,
    ) -> Result<(crate::antigravity::AgyEnv, Option<String>), SessionError> {
        let version = self.installed_antigravity(machine).await?;
        let env = crate::antigravity::agy_env(&self.config.agy).await;
        if env.signed_in == Some(false) {
            return Err(SessionError::Refused(format!(
                "Antigravity is not signed in on {machine}."
            )));
        }
        Ok((env, version))
    }

    async fn antigravity_seat_env(&self) -> Result<crate::antigravity::AgyEnv, SessionError> {
        let shared = self.on_store(|store| store.settings_shared()).await?;
        let machine = shared.machine_name(self.me);
        let (env, version) = self.ready_antigravity(&machine).await?;
        if version.is_none() {
            return Err(SessionError::Refused(
                "Antigravity's version could not be read.".into(),
            ));
        }
        if env.signed_in != Some(true) {
            return Err(SessionError::Refused(format!(
                "Foundry could not check that Antigravity is signed in on {machine}."
            )));
        }
        Ok(env)
    }

    async fn prepare_antigravity(
        &self,
        id: SessionId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        parts: Parts<'_>,
    ) -> Result<Prepared, SessionError> {
        let shared = self.on_store(|store| store.settings_shared()).await?;
        let machine = shared.machine_name(self.me);
        let bound = self.antigravity_account(&parts, &machine).await?;
        let (ssh, account) = match &bound {
            Some(account) => (false, Some(self.antigravity_shell(account, &machine)?)),
            None => (self.ready_antigravity(&machine).await?.0.ssh, None),
        };
        let resumed = parts.resume.is_some();
        let token = new_token();
        let (_, curl, given) = self.files(id);
        let written = {
            let (url, token) = (self.hook_url(id), token.clone());
            let (dir, data) = (self.dir.clone(), self.data.clone());
            let skills_folder = crate::skills::folder(&self.data, id);
            let hub_home = self.hub_home();
            let foundryd = self.config.foundryd.clone();
            let (worktree, prompt) = (worktree.to_path_buf(), prompt.map(str::to_owned));
            let shell = account.clone();
            blocking(move || {
                shell.iter().try_for_each(AccountShell::write)?;
                claude::private_dir(&dir)?;
                claude::write_curl_config(&curl, &url, &token)?;
                let given_json = claude::given_json(None, None, &[]);
                claude::write_new_private(&given, given_json.to_string().as_bytes())?;
                let seen = if resumed {
                    None
                } else {
                    claude::hub_seen(&data, crate::skills::hub::find(hub_home))?
                };
                let lessons = match &seen {
                    Some(seen) => Some(prepare_lessons(&skills_folder, seen, &shared)?.1),
                    None => None,
                };
                antigravity::Parts {
                    worktree: &worktree,
                    foundryd: &foundryd,
                    curl_config: &curl,
                    prompt: prompt.as_deref(),
                    lessons: lessons.as_deref(),
                }
                .write(&data, id)
            })
            .await
        };
        let antigravity::Written { folder, first } = match written.and_then(|r| r) {
            Ok(written) => written,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        Ok(Prepared {
            token,
            given: Vec::new(),
            bound,
            prompt: None,
            agent: Agent::Antigravity(antigravity::Launch {
                folder,
                model: Some(model.to_owned()),
                conversation: parts.resume.map(|resume| resume.conversation.clone()),
                first,
                ssh,
                account,
            }),
        })
    }

    fn seat_files(
        &self,
        id: SessionId,
        workspace: WorkspaceId,
        factory: &FactoryLaunch,
        token: &str,
    ) -> factory::SeatFiles {
        factory::SeatFiles {
            folder: factory::folder(&self.dir, id),
            mark: factory.mark,
            workspace,
            body: factory.first_body.clone(),
            hider: self.hider().also(token.to_owned()),
        }
    }

    async fn prepare_antigravity_seat(
        &self,
        id: SessionId,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        parts: Parts<'_>,
    ) -> Result<Prepared, SessionError> {
        let Some(factory) = parts.factory else {
            return Err(SessionError::Refused(
                "only a council starts an Antigravity seat.".into(),
            ));
        };
        let env = self.antigravity_seat_env().await?;
        let token = new_token();
        let (_, curl, given) = self.files(id);
        let seat = self.seat_files(id, workspace, factory, &token);
        let written = {
            let (url, token) = (self.hook_url(id), token.clone());
            let (dir, data) = (self.dir.clone(), self.data.clone());
            let (worktree, model) = (worktree.to_path_buf(), model.to_owned());
            let foundryd = self.config.foundryd.clone();
            let prompt = prompt.map(str::to_owned);
            blocking(move || {
                claude::private_dir(&dir)?;
                antigravity::mark_seat(&data, id)?;
                let worktree = resolved_worktree(&worktree)?;
                let factory::SeatStart { messages, first } =
                    seat.prepare(&worktree, prompt, codex::first_line)?;
                let folder = messages.parent().unwrap_or(&seat.folder).to_path_buf();
                claude::write_curl_config(&curl, &url, &token)?;
                let given_json = claude::given_json(None, None, &[]);
                claude::write_new_private(&given, given_json.to_string().as_bytes())?;
                antigravity::SeatParts {
                    folder: &folder,
                    messages: &messages,
                    worktree: &worktree,
                    foundryd: &foundryd,
                    curl_config: &curl,
                    refusals: &factory::seat_refusals(&folder),
                }
                .write()?;
                Ok(antigravity::Seat {
                    folder,
                    messages,
                    worktree,
                    model,
                    first,
                    ssh: env.ssh,
                })
            })
            .await
        };
        let launch = match written.and_then(|r| r) {
            Ok(launch) => launch,
            Err(error) => {
                self.discard(id).await;
                return Err(error);
            }
        };
        Ok(Prepared {
            token,
            given: Vec::new(),
            bound: None,
            prompt: None,
            agent: Agent::AntigravitySeat(launch),
        })
    }

    async fn ready_grok(&self, id: SessionId, machine: &str) -> Result<(), SessionError> {
        let command = self.config.grok.clone();
        let missing = blocking(move || {
            crate::process::lacks_program(&command, std::env::var_os("PATH").as_deref())
        })
        .await?;
        if missing {
            return Err(SessionError::Refused(format!(
                "Grok is not installed on {machine}."
            )));
        }
        let version = self.grok_version(id).await?;
        match version.and_then(|version| crate::grok_auth::too_old(&version, machine)) {
            Some(why) => Err(SessionError::Refused(why)),
            None => Ok(()),
        }
    }

    async fn grok_version(&self, id: SessionId) -> Result<Option<String>, SessionError> {
        let data = self.data.clone();
        let command = self.config.grok.clone();
        let what = format!("{}: read the version of grok", data.display());
        tokio::spawn(async move { grok::version_for_start(command, &data, id).await })
            .await?
            .map_err(|source| SessionError::Io { what, source })
    }

    async fn prepare_grok(
        &self,
        id: SessionId,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        prompt: Option<&str>,
        parts: Parts<'_>,
    ) -> Result<Prepared, SessionError> {
        let choice = parts.choice;
        let shared = self.on_store(|store| store.settings_shared()).await?;
        let account = match parts.resume.map(|resume| &resume.account) {
            Some(Some(bound)) => {
                self.login.resume_grok(bound).await?;
                bound.clone()
            }
            Some(None) => {
                return Err(SessionError::Refused(
                    "this Grok session has no account on record, so it cannot be resumed.".into(),
                ));
            }
            None if parts.factory.is_some() => {
                let named = parts.factory.and_then(|launch| launch.account.as_ref());
                self.login.choose_grok_for_a_seat(named).await?
            }
            None => {
                self.ready_grok(id, &shared.machine_name(self.me)).await?;
                self.login
                    .choose_grok(choice.account.as_ref(), choice.try_again)
                    .await?
            }
        };
        let home = PathBuf::from(&account.directory);
        let token = new_token();
        let (_, curl, given) = self.files(id);
        let seat = parts.factory.map(|factory| factory::GrokSeat {
            files: self.seat_files(id, workspace, factory, &token),
            id,
            resumed: parts.resume.map(|resume| resume.from),
            dir: self.dir.clone(),
            home: home.clone(),
            worktree: worktree.to_path_buf(),
            effort: factory.effort.clone(),
            hook_url: self.hook_url(id),
            token: token.clone(),
        });
        let seat_home = parts.factory.map(|_| home.clone());
        let written = {
            let (url, token) = (self.hook_url(id), token.clone());
            let (dir, data) = (self.dir.clone(), self.data.clone());
            let skills_folder = crate::skills::folder(&self.data, id);
            let hub_home = self.hub_home();
            let prompt = prompt.map(str::to_owned);
            blocking(move || {
                let dir = claude::private_dir(&dir)?;
                claude::write_curl_config(&curl, &url, &token)?;
                let given_json = claude::given_json(None, None, &[]);
                claude::write_new_private(&given, given_json.to_string().as_bytes())?;
                if let Some(seat) = seat {
                    let place = seat.write(prompt)?;
                    return Ok((None, place.first, place.env, Some(place.messages)));
                }
                grok::write_hooks(&home)?;
                let seen = claude::hub_seen(&data, crate::skills::hub::find(hub_home))?;
                let lessons = match &seen {
                    Some(seen) => Some(prepare_lessons(&skills_folder, seen, &shared)?.1),
                    None => None,
                };
                let first = prompt
                    .map(|prompt| grok::first_message(&prompt, &prompt_file(&dir, id)))
                    .transpose()?;
                let mut set = grok::env(&home);
                set.push((
                    grok::HOOK_CONFIG.to_owned(),
                    curl.to_string_lossy().into_owned(),
                ));
                let lessons = lessons.filter(|lessons| !lessons.is_empty());
                Ok((lessons, first, set, None))
            })
            .await
        };
        let (lessons, first, set, seat) = match written.and_then(|r| r) {
            Ok(written) => written,
            Err(error) => {
                self.discard(id).await;
                if let Some(home) = seat_home {
                    let _ = blocking(move || grok::remove_kept(&home, id)).await;
                }
                return Err(error);
            }
        };
        Ok(Prepared {
            token,
            given: Vec::new(),
            bound: Some(account),
            prompt: None,
            agent: Agent::Grok(
                grok::Launch {
                    model: Some(model.to_owned()).filter(|model| !model.trim().is_empty()),
                    effort: parts
                        .factory
                        .map(|factory| factory.effort.clone())
                        .or_else(|| choice.effort.clone()),
                    lessons,
                    conversation: parts.resume.map(|resume| resume.conversation.clone()),
                    first,
                    seat,
                },
                set,
            ),
        })
    }

    /// Starts following the live session's `terminal` from above `cursor`, and its stuck
    /// timer.
    fn run(
        self: &Arc<Self>,
        live: &Arc<Live>,
        terminal: TerminalId,
        cursor: u64,
        first: FirstPrompt,
    ) {
        let tasks = [
            tokio::spawn(follow(self.clone(), live.clone(), terminal, cursor, first))
                .abort_handle(),
            tokio::spawn(watch_for_stuck(self.clone(), live.clone())).abort_handle(),
        ];
        let reading = live.journal.is_some().then(|| {
            tokio::spawn(hooks::read_each_minute(self.clone(), live.clone())).abort_handle()
        });
        lock(&live.tasks).extend(tasks.into_iter().chain(reading));
    }

    /// [`Sessions::adopt`]. A busy store is read again, each wait longer, until it answers: a
    /// session left out would be refused and counted for the daemon's whole run. Any other
    /// failure would fail the same way every time, and the daemon must still start.
    async fn adopt(self: &Arc<Self>) {
        self.stage_hub().await;
        // Before the store is read, so a store that fails still leaves the marks known.
        if self.adopt_marks().await {
            self.ensure_sweeper();
        }
        self.recover_resumed().await;
        let mut backoff = Backoff::new();
        let (open, cursor) = loop {
            match self.open_sessions().await {
                Ok(found) => break found,
                Err(SessionError::Store(error)) if is_busy(&error) => {
                    if backoff.first_failure() {
                        tracing::warn!(%error, "the sessions from before this daemon started were not read; trying again");
                    }
                    tokio::time::sleep(backoff.next_wait()).await;
                }
                Err(error) => {
                    tracing::error!(%error, "the sessions from before this daemon started cannot be read, so none is taken up");
                    // The tallies do not depend on it.
                    self.load_behind(None).await;
                    self.ensure_limits();
                    return;
                }
            }
        };
        for (session, exit) in open {
            self.take_up_or_end(session, exit, cursor).await;
        }
        // A tally a daemon before this one left ahead of its record is written by the sweeper.
        self.load_behind(None).await;
        self.ensure_limits();
    }

    async fn take_up_or_end(
        self: &Arc<Self>,
        session: Session,
        exit: Option<Option<i32>>,
        cursor: u64,
    ) {
        match exit {
            Some(code) => self.end(session, code).await,
            None => self.take_up(session, cursor).await,
        }
    }

    async fn write_resumed_marker(
        &self,
        from: SessionId,
        body: Session,
    ) -> Result<(), SessionError> {
        let (dir, id) = (self.dir.clone(), from);
        #[cfg(test)]
        let fail = self.fail_marker.load(Ordering::SeqCst);
        blocking(move || {
            let json = serde_json::to_vec(&body).map_err(|error| SessionError::Io {
                what: format!("{id}: write the resume marker"),
                source: io::Error::other(error),
            })?;
            let marker = resumed_file(&dir, id);
            let temp = resumed_temp_file(&dir, id);
            let _ = std::fs::remove_file(&temp);
            claude::write_new_private(&temp, &json)?;
            #[cfg(test)]
            if fail {
                return Err(SessionError::Io {
                    what: format!("{}: write the resume marker", marker.display()),
                    source: io::Error::other("refused"),
                });
            }
            std::fs::rename(&temp, &marker).map_err(|source| {
                let _ = std::fs::remove_file(&temp);
                SessionError::Io {
                    what: format!("{}: write the resume marker", marker.display()),
                    source,
                }
            })
        })
        .await?
    }

    fn under_way(&self) -> HashSet<SessionId> {
        let mut busy: HashSet<SessionId> = lock(&self.live).keys().copied().collect();
        busy.extend(lock(&self.unsettle).keys().copied());
        busy
    }

    async fn recover_resumed(&self) {
        let dir = self.dir.clone();
        let busy = self.under_way();
        let Ok(Ok((found, _))) = blocking(move || leftover_markers(&dir, &busy, true)).await else {
            return;
        };
        for (path, from, body) in found {
            let id = body.id;
            let mut backoff = Backoff::new();
            loop {
                match self.record_resumed(from, body.clone()).await {
                    Ok(handed_over) => {
                        if handed_over {
                            let _ = blocking(move || std::fs::remove_file(path)).await;
                        }
                        break;
                    }
                    Err(SessionError::Store(error)) if is_busy(&error) => {
                        if backoff.first_failure() {
                            tracing::warn!(session = %id, %error, "the resumed session's record was not written; trying again");
                        }
                        tokio::time::sleep(backoff.next_wait()).await;
                    }
                    Err(error) => {
                        tracing::warn!(session = %id, %error, "the resumed session's record was not written, so its marker and files are kept");
                        break;
                    }
                }
            }
        }
    }

    async fn record_resumed(&self, from: SessionId, body: Session) -> Result<bool, SessionError> {
        let me = self.me;
        self.on_store(move |store| {
            record_marker(store, me, body)?;
            Ok(!store
                .session(from)?
                .is_some_and(|record| record.owner == me && !record.deleted))
        })
        .await
    }

    async fn remove_resume_marker(&self, from: SessionId) {
        let paths = [
            resumed_file(&self.dir, from),
            resumed_temp_file(&self.dir, from),
        ];
        let _ = blocking(move || {
            for path in paths {
                let _ = std::fs::remove_file(path);
            }
        })
        .await;
    }

    /// This machine's sessions that are not deleted and, when finished or failed, still
    /// have a file, each with its terminal's exit code when the terminal is gone or has
    /// exited, and this machine's newest version. One store call reads them all, so an exit
    /// recorded after it is above that version, and a follower reading from there does not
    /// miss it. Only session rows are read, and a terminal only for a session kept, so the
    /// work grows with the sessions still open rather than with every session ever run. A
    /// session whose terminal row cannot be read is left as it is, with a warning.
    async fn open_sessions(&self) -> Result<OpenSessions, SessionError> {
        let (me, dir, data) = (self.me, self.dir.clone(), self.data.clone());
        // A start under way has its given file before its record.
        let starting: Vec<SessionId> = lock(&self.live).keys().copied().collect();
        let (swept, held) = (dir.clone(), data.clone());
        #[cfg(test)]
        let refuse_listing = self.fail_listing.load(Ordering::SeqCst);
        let (open, known) = self.on_store(move |store| {
            let cursor = store.versions()?.get(&me).copied().unwrap_or(0);
            let mut open = Vec::new();
            let (mut sessions, unreadable) = store.sessions_and_unreadable_of(me)?;
            sessions.retain(|record| !record.deleted);
            let listed = leftover_markers(&dir, &HashSet::new(), false);
            #[cfg(test)]
            let listed = if refuse_listing {
                Err(io::Error::other("the listing was refused"))
            } else {
                listed
            };
            let known: Option<HashSet<SessionId>> = match listed {
                Ok((found, 0)) => Some(
                    sessions
                        .iter()
                        .map(|record| record.body.id)
                        .chain(starting.iter().copied())
                        .chain(found.into_iter().map(|(_, _, body)| body.id))
                        .collect(),
                ),
                Ok(_) => {
                    tracing::warn!(dir = %dir.display(), "a resume marker cannot be read, so no orphaned files are removed");
                    None
                }
                Err(error) => {
                    tracing::warn!(dir = %dir.display(), %error, "the resume markers cannot be listed, so no orphaned files are removed");
                    None
                }
            };
            if let Some(known) = &known {
                remove_orphan_given(&dir, known.iter().copied());
                let mut recorded = known.clone();
                recorded.extend(unreadable);
                codex::sweep(&data.join("accounts"), &recorded);
                grok::sweep_seats(&data.join("accounts"), &recorded);
                antigravity::sweep(&data, &recorded);
            }
            for record in sessions {
                let done = match record.body.state {
                    // Its exit was applied once its files are gone: `event` removes them then.
                    // A daemon that stopped between a failure's record and that removal left
                    // them, and its given file holds a key: the exit is applied again.
                    SessionState::Failed | SessionState::Finished => {
                        every_file(&dir, record.body.id)
                            .iter()
                            .all(|path| !path.exists())
                            && !crate::skills::folder(&data, record.body.id).exists()
                            && !(never_prompted(&record.body)
                                && antigravity::folder(&data, record.body.id).exists()
                                && !antigravity::is_a_seats(&data, record.body.id))
                    }
                    _ => false,
                };
                if done {
                    continue;
                }
                let terminal = match store.terminal(record.body.terminal) {
                    Ok(terminal) => terminal,
                    Err(error) if is_busy(&error) => return Err(error),
                    Err(error) => {
                        tracing::warn!(session = %record.body.id, %error, "the session's terminal cannot be read, so the session is not taken up");
                        continue;
                    }
                };
                open.push((record.body, terminal_exit(terminal)));
            }
            Ok(((open, cursor), known))
        })
        .await?;
        if let Some(known) = known {
            let _ = blocking(move || remove_orphan_skills(&held, &swept, &known)).await;
        }
        Ok(open)
    }

    async fn exited(
        &self,
        live: &Arc<Live>,
        code: Option<i32>,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        self.read_journal(live).await?;
        self.event_at(live, Event::Exited(code), at).await
    }

    /// Ends `session`, whose terminal is gone or exited with `code`, as its follower would:
    /// [`Inner::event`] writes the record and removes its files. A write the store does not
    /// take is tried again in a task of the session's own until it holds.
    async fn end(self: &Arc<Self>, session: Session, code: Option<i32>) {
        let (settings, curl, given) = self.files(session.id);
        let (real, given, helper) = blocking(move || {
            (
                claude::curl_token(&curl),
                claude::read_given(&given).unwrap_or_default(),
                claude::helper_base_url(&settings),
            )
        })
        .await
        .unwrap_or_default();
        self.track(session.id, helper);
        let at = if session.state.is_ended() {
            at_or_now(session.since)
        } else {
            now()
        };
        // The child is gone, so no hook can come: nobody holds this token.
        let live = self.adopted(
            session,
            new_token(),
            given,
            false,
            real.into_iter().collect(),
        );
        if self.exited(&live, code, at).await.is_err() {
            let task = tokio::spawn({
                let (inner, live) = (self.clone(), live.clone());
                async move { record_exit(&inner, &live, code, at).await }
            });
            lock(&live.tasks).push(task.abort_handle());
        }
    }

    /// Follows `session`, which a daemon before this one started and whose terminal still
    /// runs, from above `cursor`, and takes its hooks with the token in its curl config. The
    /// config is written again with this daemon's hook URL, as [`Inner::start`] writes a new
    /// one, so the hooks reach this daemon on whatever port it took.
    async fn take_up(self: &Arc<Self>, session: Session, cursor: u64) {
        let (id, terminal) = (session.id, session.terminal);
        let (settings, curl, given) = self.files(id);
        let url = self.hook_url(id);
        let keycurl = self.keycurl(id);
        let own = factory::hook_config(&factory::folder(&self.dir, id));
        let (helper, token) = blocking(move || {
            let helper = claude::helper_base_url(&settings);
            let Some(token) = claude::curl_token(&curl) else {
                return (helper, None);
            };
            if helper.is_some()
                && let Err(error) = claude::rewrite_key_curl(&keycurl, &format!("{url}/key"), &token)
            {
                tracing::warn!(session = %id, %error, "the session's key curl config was not written again, so its key helper may not reach this daemon");
            }
            let written = claude::rewrite_curl_config(&curl, &url, &token).and_then(|()| {
                if own.is_file() {
                    claude::rewrite_curl_config(&own, &url, &token)
                } else {
                    Ok(())
                }
            });
            (helper, Some((written, token)))
        })
        .await
        .unwrap_or_default();
        let on_gateway = helper.is_none() && session.provider.is_claude();
        self.track(id, helper);
        if self.issued_mode() && on_gateway {
            self.count_static(id, given.clone()).await;
        }
        // What the session was given, so it stays hidden though the store has since changed.
        let secrets = self.secrets.get().cloned().filter(|_| on_gateway);
        let given = blocking(move || given_or_write(&id, &given, secrets.as_deref()))
            .await
            .unwrap_or_default();
        if let Some(secrets) = self.secrets.get() {
            secrets.hold(&id.to_string(), given.clone());
        }
        // No hook can present a token nobody has, so its hooks stay refused.
        let token = match token {
            Some((written, token)) => {
                if let Err(error) = written {
                    tracing::warn!(session = %id, %error, "the session's curl config was not written again, so its hooks may not reach this daemon");
                }
                token
            }
            None => {
                tracing::warn!(session = %id, "the session's curl config holds no token, so its hooks are refused; it is followed to its end");
                new_token()
            }
        };
        let hold = session.provider.is_claude()
            && matches!(session.state, SessionState::Starting | SessionState::Idle);
        let live = self.adopted(session, token, given, hold, Vec::new());
        let first = if hold {
            FirstPrompt::awaiting_input().tied_to(live.first_pending.clone())
        } else {
            FirstPrompt::new(None)
        };
        self.read_journal_or_warn(&live).await;
        self.run(&live, terminal, cursor, first);
        tracing::info!(session = %id, "session taken up from the daemon before");
    }

    /// Makes `session`, from a daemon before this one, live again with `token`.
    fn adopted(
        &self,
        session: Session,
        token: String,
        given: Vec<String>,
        hold: bool,
        also_hide: Vec<String>,
    ) -> Arc<Live> {
        let id = session.id;
        let started = (session.state != SessionState::Starting).then(Instant::now);
        let seat = lock(&self.factory).marks.contains_key(&id);
        let journal = (session.provider == Provider::Antigravity
            && !seat
            && !antigravity::is_a_seats(&self.data, id))
        .then(|| hooks::Following::adopted(&antigravity::folder(&self.data, id)));
        let live = Arc::new(Live {
            id,
            provider: session.provider,
            token,
            given,
            account_dir: session
                .account
                .as_ref()
                .map(|bound| PathBuf::from(&bound.directory)),
            on_a_plan: session
                .account
                .as_ref()
                .is_some_and(|bound| !bound.identity.is_key()),
            body: tokio::sync::Mutex::new(session),
            activity: watch::Sender::new(Instant::now()),
            started: watch::Sender::new(started),
            first_pending: Arc::new(AtomicBool::new(hold)),
            first_typed: AtomicBool::new(false),
            ended_on_purpose: AtomicBool::new(false),
            ending_on_purpose: AtomicU32::new(0),
            cut_off: AtomicBool::new(false),
            brief: Mutex::default(),
            tasks: Mutex::default(),
            harvesting: Arc::default(),
            also_hide,
            hook_applied: Mutex::default(),
            begun: None,
            journal,
            grok: Mutex::default(),
            seat_events: Mutex::default(),
        });
        lock(&self.live).insert(id, live.clone());
        live
    }

    async fn mark_at_rest(&self, live: &Arc<Live>, at_rest: bool) -> Result<(), SessionError> {
        let _body = live.body.lock().await;
        if !self.is_live(live) {
            return Ok(());
        }
        let file = at_rest_file(&self.dir, live.id);
        blocking(move || {
            if at_rest {
                return std::fs::write(&file, "");
            }
            crate::removal::gone(std::fs::remove_file(&file))
        })
        .await?
        .map_err(|source| SessionError::Io {
            what: "the mark of a session at rest".into(),
            source,
        })
    }

    /// The URL session `id`'s hooks post to.
    fn hook_url(&self, id: SessionId) -> String {
        format!("http://127.0.0.1:{}/hooks/{id}", self.config.hook_port)
    }

    /// The settings file, curl config and given file of session `id`.
    fn files(&self, id: SessionId) -> (PathBuf, PathBuf, PathBuf) {
        files(&self.dir, id)
    }

    async fn count_static(&self, id: SessionId, given: PathBuf) {
        let Some((_, keys)) = self.session_keys() else {
            return;
        };
        let counted = blocking(move || {
            let on_static = claude::given_the_static_key(&given).unwrap_or_else(|| {
                tracing::warn!(session = %id, "the session's given file cannot be read and it has no key helper, so it is counted as on the static gateway key");
                true
            });
            if on_static {
                keys.static_key_began(&id.to_string());
            }
        })
        .await;
        if let Err(error) = counted {
            tracing::warn!(session = %id, %error, "the session's static key was not counted");
        }
    }

    fn keycurl(&self, id: SessionId) -> PathBuf {
        keycurl_file(&self.dir, id)
    }

    async fn end_keys(&self, id: SessionId) {
        end_keys(self.session_keys().map(|(_, keys)| keys), id).await;
    }

    fn track(&self, id: SessionId, gateway: Option<String>) {
        if let (Some((_, keys)), Some(gateway)) = (self.session_keys(), gateway) {
            keys.track(&gateway, &id.to_string());
        }
    }

    fn inherited(&self, name: &str) -> Option<String> {
        #[cfg(test)]
        if let Some(vars) = self.inherited.get() {
            return vars
                .iter()
                .find(|(var, _)| var == name)
                .map(|(_, value)| value.clone());
        }
        std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
    }

    fn session_keys(&self) -> Option<(KeysMode, Arc<SessionKeys>)> {
        self.session_keys
            .get()
            .map(|(mode, keys)| (*mode, keys.clone()))
    }

    fn issued_mode(&self) -> bool {
        self.session_keys()
            .is_some_and(|(mode, _)| mode != KeysMode::Static)
    }

    async fn stored_now(&self) -> Result<Option<Gateway>, SessionError> {
        let install = self.config.gateway_url.clone();
        let secrets = self.secrets.get().cloned();
        blocking(move || stored_gateway(install, secrets.as_deref()))
            .await?
            .map_err(|missing| {
                tracing::warn!("{}", missing.log);
                SessionError::Refused(missing.said)
            })
    }

    async fn issue_now(&self, id: SessionId) -> Result<Option<Credential>, SessionError> {
        let Some(keys) = self.round_keys() else {
            return Ok(self.stored_now().await?.map(Credential::Static));
        };
        let granted = blocking(move || keys.credential(&id.to_string(), None))
            .await?
            .map_err(SessionError::Refused)?;
        Ok(granted.map(|granted| match granted {
            Granted::Issued { base_url, .. } => Credential::Issued { base_url },
            Granted::Static(gateway) => Credential::Static(gateway),
        }))
    }

    fn round_keys(&self) -> Option<RoundKeys> {
        let (mode, keys) = self.session_keys()?;
        (mode != KeysMode::Static).then(|| RoundKeys {
            keys,
            install: self.config.gateway_url.clone(),
            secrets: self.secrets.get().cloned(),
        })
    }

    /// Starts the terminal, and gives it with the highest version this machine has written
    /// before it, from which the terminal's later records are read.
    async fn launch(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        model: &str,
        agent: &Agent,
        parts: Parts<'_>,
    ) -> Result<(TerminalId, u64), SessionError> {
        let factory = parts.factory;
        #[cfg(test)]
        drop(self.launch_gate.lock().await);
        let me = self.me;
        let floor = self
            .on_store(move |store| Ok(store.versions()?.get(&me).copied().unwrap_or(0)))
            .await?;
        let (folder, argv, env) = match agent {
            Agent::Claude(launch) => {
                let (argv, mut env) = launch.command(&self.config.claude, model, factory);
                if factory.is_none() {
                    let foundryd = self.config.foundryd.to_string_lossy().into_owned();
                    env.push((FOUNDRY_BIN.to_owned(), foundryd));
                }
                (worktree, argv, env)
            }
            Agent::Codex(launch) => {
                let profile = launch.profile();
                tokio::fs::metadata(&profile)
                    .await
                    .map_err(|source| SessionError::Io {
                        what: format!("{}: find the session's Codex profile", profile.display()),
                        source,
                    })?;
                let mut env = launch.env();
                env.extend(factory.iter().flat_map(|factory| factory.env.clone()));
                (
                    launch.folder(worktree),
                    launch.argv(&self.config.codex),
                    env,
                )
            }
            Agent::Antigravity(launch) => (worktree, launch.argv(&self.config.agy), Vec::new()),
            Agent::AntigravitySeat(launch) => (
                launch.messages.as_path(),
                launch.argv(&self.config.agy),
                factory
                    .iter()
                    .flat_map(|factory| factory.env.clone())
                    .collect(),
            ),
            Agent::Grok(launch, set) => {
                let mut env = set.clone();
                env.extend(factory.iter().flat_map(|factory| factory.env.clone()));
                (
                    launch.folder(worktree),
                    grok::wrapped(launch.argv(&self.config.grok), set),
                    env,
                )
            }
        };
        let env = self
            .in_the_queue(workspace, folder, agent.provider(), parts, env)
            .await;
        let terminal = self.terminals.start(workspace, folder, &argv, &env).await?;
        Ok((terminal, floor))
    }

    async fn in_the_queue(
        &self,
        workspace: WorkspaceId,
        folder: &Path,
        provider: Provider,
        parts: Parts<'_>,
        env: Vec<(String, String)>,
    ) -> Vec<(String, String)> {
        let factory = parts.factory;
        let place = if parts.gate {
            Place::Gate
        } else if factory.is_some() || parts.choice.origin.is_some() {
            Place::Other
        } else {
            Place::Person
        };
        let run =
            factory.and_then(|factory| factory.run.clone().or_else(|| factory.checks.clone()));
        let project = factory.and_then(|factory| factory.mark.project());
        let turn = self
            .on_store(move |store| Ok(Turn::read(store, place, workspace, run.as_ref())))
            .await;
        terminal::Terminal {
            home: self.data.clone(),
            folder: folder.to_path_buf(),
            turn: Turn::or_now(place, turn).of_project(project),
            env,
            may_wrap: provider != Provider::Codex
                && factory.is_none_or(|factory| factory.args == FactoryArgs::Local),
            inherited: terminal::inherited(|name| self.inherited(name)),
        }
        .environment()
        .await
    }

    fn hub_home(&self) -> Option<std::ffi::OsString> {
        self.git_home()
            .map(Into::into)
            .or_else(|| std::env::var_os("HOME"))
    }

    fn link_check(&self) -> links::LinkCheck {
        links::LinkCheck::new(
            self.hub_home(),
            self.data.clone(),
            self.login.clone(),
            self.walking.clone(),
        )
    }

    async fn stage_hub(&self) {
        let (data, home) = (self.data.clone(), self.hub_home());
        let staged =
            blocking(move || claude::hub_seen(&data, crate::skills::hub::find(home))).await;
        if let Err(error) = staged.and_then(|staged| staged) {
            tracing::warn!(%error, "the skills hub was not staged at start");
        }
    }

    fn live(&self, id: SessionId) -> Option<Arc<Live>> {
        lock(&self.live).get(&id).cloned()
    }

    fn is_live(&self, live: &Arc<Live>) -> bool {
        self.live(live.id).is_some_and(|l| Arc::ptr_eq(&l, live))
    }

    /// Applies `event` to the session and gives its state after. The record is written when
    /// the state changed. An event for a session whose start failed does nothing.
    async fn event(&self, live: &Arc<Live>, event: Event) -> Result<SessionState, SessionError> {
        self.event_at(live, event, now()).await
    }

    async fn event_at(
        &self,
        live: &Arc<Live>,
        event: Event,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        let mut body = live.body.lock().await;
        self.event_locked(live, &mut body, event, at).await
    }

    async fn hooked(
        &self,
        live: &Arc<Live>,
        hook: Hook,
        ran_model: Option<&str>,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        let mut body = live.body.lock().await;
        self.hooked_locked(live, &mut body, hook, ran_model, at)
            .await
    }

    async fn hooked_locked(
        &self,
        live: &Arc<Live>,
        body: &mut Session,
        hook: Hook,
        ran_model: Option<&str>,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        if !self.is_live(live) {
            return Ok(body.state);
        }
        let kept = body.ran_model.clone();
        ran(body, ran_model);
        let unwritten = body.ran_model != kept;
        let answer = self
            .apply(live, body, Event::Hook(hook), unwritten, at)
            .await;
        if answer.is_err() {
            body.ran_model = kept;
        }
        answer
    }

    async fn prompted(
        &self,
        live: &Arc<Live>,
        conversation: &str,
        transcript: Option<&str>,
        ran_model: Option<&str>,
        notice: bool,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        let event = Event::Hook(Hook::UserPromptSubmit);
        let mut body = live.body.lock().await;
        if !self.is_live(live) {
            return Ok(body.state);
        }
        let kept = body.clone();
        let first = !self
            .slot_holds(body.origin, |event| {
                matches!(event, TrailEvent::FirstPrompt { .. })
            })
            .await?;
        self.take_prompt(&mut body, conversation, transcript).await;
        ran(&mut body, ran_model);
        let unwritten = *body != kept;
        let answer = self.apply(live, &mut body, event, unwritten, at).await;
        if answer.is_err() {
            *body = kept;
            return answer;
        }
        if notice {
            return answer;
        }
        let event = if first {
            TrailEvent::FirstPrompt {
                transcript: body.transcript.clone(),
            }
        } else {
            TrailEvent::Prompted
        };
        self.trail(body.origin, at, event).await?;
        answer
    }

    async fn slot_holds(
        &self,
        origin: Option<Origin>,
        found: fn(&TrailEvent) -> bool,
    ) -> Result<bool, SessionError> {
        Ok(self.slot_count(origin, found).await? > 0)
    }

    async fn slot_count(
        &self,
        origin: Option<Origin>,
        found: fn(&TrailEvent) -> bool,
    ) -> Result<usize, SessionError> {
        let Some(Origin::Scheduled { schedule, slot }) = origin else {
            return Ok(0);
        };
        let held = self
            .on_store(move |store| store.readable_slot_events(schedule, slot))
            .await?;
        Ok(held.iter().filter(|held| found(&held.body.event)).count())
    }

    fn schedule_event(
        origin: Option<Origin>,
        at: EpochMs,
        event: TrailEvent,
    ) -> Option<ScheduleEvent> {
        let Some(Origin::Scheduled { schedule, slot }) = origin else {
            return None;
        };
        Some(ScheduleEvent {
            schedule,
            slot,
            at,
            event,
        })
    }

    async fn trail(
        &self,
        origin: Option<Origin>,
        at: EpochMs,
        event: TrailEvent,
    ) -> Result<(), SessionError> {
        let Some(event) = Self::schedule_event(origin, at, event) else {
            return Ok(());
        };
        let me = self.me;
        self.on_store(move |store| store.write_trail(me, event))
            .await
    }

    async fn note(&self, origin: Option<Origin>, at: EpochMs, event: TrailEvent) -> bool {
        let Some(event) = Self::schedule_event(origin, at, event) else {
            return false;
        };
        let me = self.me;
        self.on_store(move |store| Ok(store.note_trail(me, event)))
            .await
            .unwrap_or(false)
    }

    async fn ended(
        &self,
        origin: Option<Origin>,
        at: EpochMs,
        code: Option<i32>,
    ) -> Result<(), SessionError> {
        if self
            .slot_holds(origin, |event| matches!(event, TrailEvent::Ended { .. }))
            .await?
        {
            return Ok(());
        }
        self.trail(origin, at, TrailEvent::Ended { code }).await
    }

    fn waiting_for(live: &Live) -> Option<String> {
        lock(&live.brief)
            .trail
            .iter()
            .rev()
            .take_while(|mark| mark.kind != brief::StepKind::Prompt)
            .find(|mark| mark.kind == brief::StepKind::Tool)
            .and_then(|mark| mark.tool.clone())
    }

    async fn take_prompt(&self, body: &mut Session, conversation: &str, transcript: Option<&str>) {
        body.transcript = transcript_after(body, conversation, transcript);
        body.conversation = Some(conversation.to_owned());
        if body.folder.is_none() {
            body.folder = self.workspace_folder(body.workspace).await;
        }
    }

    async fn workspace_folder(&self, workspace: WorkspaceId) -> Option<String> {
        let folder_of = *self.folders.get()?;
        let data = std::path::absolute(&self.data).unwrap_or_else(|_| self.data.clone());
        let record = self
            .on_store(move |store| store.workspace(workspace))
            .await
            .ok()??;
        let folder = tokio::task::spawn_blocking(move || folder_of(&data, &record.body))
            .await
            .ok()?;
        Some(folder.to_string_lossy().into_owned())
    }

    /// [`Inner::event`] for a caller that holds the session's lock, with `body` behind it.
    async fn event_locked(
        &self,
        live: &Arc<Live>,
        body: &mut Session,
        event: Event,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        self.apply(live, body, event, false, at).await
    }

    async fn apply(
        &self,
        live: &Arc<Live>,
        body: &mut Session,
        event: Event,
        unwritten: bool,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        if !self.is_live(live) {
            return Ok(body.state);
        }
        if matches!(event, Event::Hook(Hook::SessionStart)) {
            live.started
                .send_if_modified(|at| at.replace(at.unwrap_or_else(Instant::now)).is_none());
        }
        if matches!(
            event,
            Event::Hook(_)
                | Event::Output
                | Event::Journal {
                    new_lines: true,
                    ..
                }
        ) {
            live.activity.send_replace(Instant::now());
        }
        let event = match event {
            Event::Exited(_)
                if live.ending_on_purpose.load(Ordering::SeqCst) > 0
                    || live.ended_on_purpose.load(Ordering::SeqCst) =>
            {
                Event::Exited(Some(0))
            }
            event => event,
        };
        let next = next_state(body.state, event);
        if next != body.state || unwritten {
            let changed = Session {
                state: next,
                since: if next == body.state {
                    body.since
                } else {
                    Some(at.0)
                },
                cut_off: body.cut_off || (next.is_ended() && live.cut_off.load(Ordering::SeqCst)),
                ..body.clone()
            };
            let moved = next != body.state;
            let asks = moved && next == SessionState::WaitingForYou;
            if moved && body.state == SessionState::Idle {
                self.terminals.roused(body.terminal).await;
            }
            if asks {
                self.terminals.asking(body.terminal).await;
            } else if moved && body.state == SessionState::WaitingForYou {
                self.terminals.answered(body.terminal).await;
            }
            if let Err(error) = self.write(changed.clone()).await {
                if asks {
                    self.terminals.answered(body.terminal).await;
                }
                return Err(error);
            }
            *body = changed;
            if moved && next == SessionState::Idle {
                self.terminals.settled(body.terminal).await;
            }
            if moved && let Some(to) = trail_state(next) {
                let waiting_for = (next == SessionState::WaitingForYou)
                    .then(|| Self::waiting_for(live))
                    .flatten();
                self.note(body.origin, at, TrailEvent::State { to, waiting_for })
                    .await;
            }
        }
        if next.is_ended()
            && let Event::Exited(code) = event
        {
            self.ended(body.origin, at, code).await?;
        }
        if matches!(
            event,
            Event::Hook(Hook::Stop | Hook::StopAwaitingBackground)
        ) && let Some(job) = self.harvest(live.id, body.workspace, self.hider())
        {
            live.harvesting.turn_ended(job);
        }
        if next.is_ended() {
            // Wakes the stuck timer, which ends.
            live.activity.send_replace(Instant::now());
            if matches!(event, Event::Exited(_)) {
                self.limit_ended(body).await;
                let hider = self.hider_of(live);
                // The child is gone: nothing more can come from it, so a late hook is refused
                // like one for an unknown session.
                lock(&self.live).remove(&live.id);
                let job = self.harvest(live.id, body.workspace, hider);
                let (harvesting, wait, id) =
                    (live.harvesting.clone(), self.harvest_wait(), live.id);
                let (data, dir, secrets, keys) = (
                    self.data.clone(),
                    self.dir.clone(),
                    self.secrets.get().cloned(),
                    self.session_keys().map(|(_, keys)| keys),
                );
                let journal_read = live
                    .journal
                    .as_ref()
                    .is_some_and(|journal| !journal.is_unreadable());
                let never_prompted = journal_read && never_prompted(body);
                tokio::spawn(async move {
                    end_keys(keys, id).await;
                    harvesting.ended(wait, id).await;
                    if let Some(job) = job
                        && tokio::time::timeout(wait, job.run_logged("session-end"))
                            .await
                            .is_err()
                    {
                        tracing::warn!(session = %id, "lessons: the session-end harvest outlasted {wait:?}, so it is abandoned");
                    }
                    end_skills(&data, id).await;
                    if never_prompted {
                        let _ = blocking(move || antigravity::remove_folder(&data, id)).await;
                    }
                    remove_files(&dir, secrets.as_deref(), id).await;
                });
            }
        }
        Ok(next)
    }

    /// Writes `body` as this machine's newest record of its session, on the blocking pool so a
    /// busy store never stalls an async worker.
    async fn write(&self, body: Session) -> Result<(), SessionError> {
        self.write_with_trail(body, None).await
    }

    async fn write_with_trail(
        &self,
        body: Session,
        trail: Option<ScheduleEvent>,
    ) -> Result<(), SessionError> {
        let me = self.me;
        self.on_store(move |store| {
            store.write_own_with_trail(
                |version| {
                    AnyRecord::Session(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body,
                    })
                },
                trail,
            )?;
            Ok(())
        })
        .await
    }

    async fn on_store<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, SessionError> {
        Ok(SharedStore::from(self.store.clone()).run(work).await?)
    }

    async fn abandon(
        &self,
        id: SessionId,
        body: tokio::sync::MutexGuard<'_, Session>,
        terminal: Option<TerminalId>,
    ) {
        lock(&self.live).remove(&id);
        lock(&self.factory).forget(id);
        let left = body.clone();
        drop(body);
        if let Some(terminal) = terminal {
            let _ = self.terminals.close(terminal).await;
        }
        if let Some(from) = left.resumed_from {
            self.remove_resume_marker(from).await;
        }
        self.discard(id).await;
        self.remove_agent_files(left).await;
    }

    async fn build_sources(
        &self,
        shared: &foundry_proto::settings::SharedSettings,
    ) -> Result<factory::BuildSources, SessionError> {
        Ok(factory::BuildSources {
            user_home: crate::skills::hub::service_home(self.hub_home()),
            accounts: self.login.config_dirs().await?,
            names: self.fleet_names(&shared.machines).await,
            shared: shared.clone(),
            walk: self.walk.clone(),
        })
    }

    async fn fleet_names(&self, machines: &[foundry_proto::settings::Machine]) -> Vec<String> {
        let Some(cli) = self.tailscale.get().filter(|_| !machines.is_empty()) else {
            return Vec::new();
        };
        let addresses: Vec<&str> = machines.iter().map(|m| m.address.as_str()).collect();
        match crate::tailscale::fleet_names(cli, &addresses).await {
            Ok(names) => names,
            Err(error) => {
                tracing::warn!(%error, "Tailscale did not name the fleet's machines, so the sandbox denies the machine list's names alone");
                Vec::new()
            }
        }
    }

    async fn discard(&self, id: SessionId) {
        self.end_keys(id).await;
        self.end_skills(id).await;
        self.remove_files(id).await;
        let folder = factory::folder(&self.dir, id);
        let data = self.data.clone();
        let _ = blocking(move || {
            let _ = factory::remove_folder(&folder);
            antigravity::remove_folder(&data, id);
        })
        .await;
    }

    async fn remove_agent_files(&self, session: Session) {
        let data = self.data.clone();
        let _ = blocking(move || {
            codex::remove_profile(&session);
            grok::remove_seat(&session);
            antigravity::remove_folder(&data, session.id);
        })
        .await;
    }

    fn harvest(
        &self,
        session: SessionId,
        workspace: WorkspaceId,
        hider: turns::Hider,
    ) -> Option<Arc<turns::Harvest>> {
        Some(Arc::new(turns::Harvest {
            session,
            workspace,
            folder: crate::skills::folder(&self.data, session),
            store: self.store.clone(),
            hider,
            lessons: self.lessons.get()?.clone(),
            #[cfg(test)]
            probe: self.probe.clone(),
        }))
    }

    fn harvest_wait(&self) -> Duration {
        #[cfg(test)]
        if let Some(wait) = self.harvest_wait.get() {
            return *wait;
        }
        turns::HARVEST_WAIT
    }

    async fn end_skills(&self, id: SessionId) {
        end_skills(&self.data, id).await;
    }

    /// Removes a session's settings file, curl config, given file and body file, and lets go of
    /// what it was given. Missing is fine, and nothing else can be done about a failure.
    async fn remove_files(&self, id: SessionId) {
        remove_files(&self.dir, self.secrets.get().map(Arc::as_ref), id).await;
    }

    /// The exit of `terminal`, once its record says it exited or was deleted: the code, when
    /// known. Reads only what is above `cursor`, and moves it.
    async fn exit_of(
        &self,
        terminal: TerminalId,
        cursor: &mut u64,
    ) -> Result<Option<Option<i32>>, SessionError> {
        let (me, from) = (self.me, *cursor);
        let (newest, exit) = self
            .on_store(move |store| {
                let mut newest = from;
                let mut exit = None;
                for record in store.since(me, from)? {
                    newest = newest.max(record.version());
                    if let AnyRecord::Terminal(r) = record
                        && r.body.id == terminal
                        && has_ended(&r)
                    {
                        exit = Some(r.body.exit_code);
                    }
                }
                Ok((newest, exit))
            })
            .await?;
        *cursor = newest;
        Ok(exit)
    }
}

fn never_prompted(session: &Session) -> bool {
    session.provider == Provider::Antigravity && session.conversation.is_none()
}

async fn end_skills(data: &Path, id: SessionId) {
    let data = data.to_path_buf();
    let _ = blocking(move || crate::skills::end(&data, id)).await;
}

pub(crate) enum Credential {
    Issued { base_url: String },
    Static(Gateway),
}

pub(crate) const HELPER_TTL_VAR: &str = "CLAUDE_CODE_API_KEY_HELPER_TTL_MS";

pub(crate) const HELPER_TTL_MS: &str = "300000";

impl Credential {
    pub(crate) fn env(&self) -> Vec<(String, String)> {
        match self {
            Self::Issued { base_url } => claude::issued_env(base_url),
            Self::Static(gateway) => gateway.env().to_vec(),
        }
    }

    pub(crate) fn helper(&self) -> Option<&str> {
        match self {
            Self::Issued { base_url } => Some(base_url),
            Self::Static(_) => None,
        }
    }

    fn static_key(&self) -> Option<String> {
        match self {
            Self::Issued { .. } => None,
            Self::Static(gateway) => Some(gateway.key.clone()),
        }
    }
}

pub(crate) struct RoundKeys {
    pub(crate) keys: Arc<SessionKeys>,
    pub(crate) install: Option<String>,
    pub(crate) secrets: Option<Arc<dyn Secrets>>,
}

pub(crate) enum Granted {
    Issued { base_url: String, key: IssuedKey },
    Static(Gateway),
}

impl RoundKeys {
    pub(crate) fn credential(
        self,
        id: &str,
        min_ttl: Option<u64>,
    ) -> Result<Option<Granted>, String> {
        let Self {
            keys,
            install,
            secrets,
        } = self;
        let url = url_now(install.clone(), secrets.as_deref()).map_err(|error| {
            tracing::warn!(session = %id, %error, "the gateway URL cannot be read, so no session or review round starts");
            refusal_sentence(&Refusal::Failed { status: None }).to_owned()
        })?;
        let Some((base_url, _)) = url else {
            return Ok(None);
        };
        let refused = match keys.start(&base_url, id, min_ttl) {
            Ok(key) => return Ok(Some(Granted::Issued { base_url, key })),
            Err(refused) => refused,
        };
        tracing::warn!(session = %id, %refused, "the gateway did not issue a session key");
        off_the_runtime({
            let (keys, id, refused) = (keys.clone(), id.to_owned(), refused.clone());
            move || keys.start_failed(&id, &refused)
        });
        let gateway = refused_choice(&refused.why, keys.static_key_allowed(&refused.why), || {
            stored_gateway(install, secrets.as_deref())
                .map_err(|missing| {
                    tracing::warn!("{}", missing.log);
                    missing.said
                })?
                .ok_or_else(|| refusal_sentence(&refused.why).to_owned())
        })?;
        keys.static_key_began(id);
        Ok(Some(Granted::Static(gateway)))
    }
}

pub(crate) fn off_the_runtime(done: impl FnOnce() + Send + 'static) {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn_blocking(done)),
        Err(_) => done(),
    }
}

pub(crate) fn kept_from(provider: Provider) -> Vec<String> {
    let names = match provider {
        Provider::Claude => [claude::KEY_VAR]
            .into_iter()
            .chain(claude::KEY_RIVALS)
            .chain(claude::AGENTS)
            .collect(),
        Provider::Codex => codex::kept_from_a_build(),
        Provider::Antigravity => antigravity::kept_from_a_seat(),
        Provider::Grok => return grok::kept(true).into_iter().collect(),
        Provider::Unknown => Vec::new(),
    };
    names.into_iter().map(str::to_owned).collect()
}

pub(crate) fn refusal_sentence(why: &Refusal) -> &'static str {
    match why {
        Refusal::NotEnrolled => {
            "sessions cannot start: this machine is not enrolled with the gateway (run `foundryd keys show` and enroll it)"
        }
        Refusal::Revoked => "sessions cannot start: the gateway has revoked this machine",
        Refusal::StaleRequest => {
            "sessions cannot start: this machine's clock is more than 2 minutes off the gateway's"
        }
        _ => "sessions cannot start: the gateway did not issue a session key; see the daemon log",
    }
}

pub(crate) fn refused_choice<T>(
    why: &Refusal,
    allowed: bool,
    static_key: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if !allowed {
        return Err(refusal_sentence(why).to_owned());
    }
    static_key()
}

async fn end_keys(keys: Option<Arc<SessionKeys>>, id: SessionId) {
    let Some(keys) = keys else {
        return;
    };
    let session = id.to_string();
    let ended = blocking(move || {
        keys.end(&session);
        keys.static_key_ended(&session);
    })
    .await;
    if let Err(error) = ended {
        tracing::warn!(session = %id, %error, "the session's key was not ended");
    }
}

fn past_the_gateway(named: Option<&IdentityKey>, resume: Option<&Resume>) -> bool {
    named.is_some()
        || resume
            .and_then(|resume| resume.account.as_ref())
            .is_some_and(|account| account.past_gateway)
}

async fn remove_files(dir: &Path, secrets: Option<&dyn Secrets>, id: SessionId) {
    if let Some(secrets) = secrets {
        secrets.release(&id.to_string());
    }
    let paths = every_file(dir, id);
    let _ = blocking(move || {
        for path in paths {
            let _ = std::fs::remove_file(path);
        }
    })
    .await;
}

pub type FolderOf = fn(&Path, &Workspace) -> PathBuf;

/// This machine's sessions to adopt, each with its terminal's exit code when the terminal is
/// gone, and this machine's newest version.
type OpenSessions = (Vec<(Session, Option<Option<i32>>)>, u64);

/// Follows the session's terminal: each chunk of output is an [`Event::Output`], and the end of
/// the child is an [`Event::Exited`]. The first prompt is typed on the way, once it is ready.
async fn follow(
    inner: Arc<Inner>,
    live: Arc<Live>,
    terminal: TerminalId,
    mut cursor: u64,
    mut first: FirstPrompt,
) {
    let mut started = live.started.subscribe();
    let mut backoff = Backoff::new();
    loop {
        match inner.terminals.attach(terminal).await {
            // What the terminal already held is not new output, but it may show the sign.
            Ok((snapshot, mut output)) => {
                backoff.reset();
                first.attached(&snapshot.bytes);
                loop {
                    let at = *started.borrow_and_update();
                    if let Some(awaited) = first.ready(at, Instant::now()) {
                        if let Awaited::Prompt(keys) = awaited
                            && type_first(&inner, terminal, keys).await
                        {
                            live.first_typed.store(true, Ordering::Release);
                        }
                        first.done();
                    }
                    let grace = first.grace_ends(at);
                    let next = tokio::select! {
                        next = output.next() => next,
                        // `SessionStart` came, or the grace ran out: the prompt may be ready
                        // with no more output.
                        Ok(()) = started.changed(), if first.waiting() => continue,
                        () = tokio::time::sleep_until(grace.unwrap_or_else(Instant::now)),
                            if grace.is_some() => continue,
                    };
                    match next {
                        Some(Ok(bytes)) => {
                            first.read(&bytes, started.borrow().is_some());
                            if !bytes.is_empty() {
                                report(&inner, &live, Event::Output).await;
                            }
                        }
                        // The child exited.
                        None => {
                            first.give_up(terminal);
                            return exited(&inner, &live, terminal, &mut cursor).await;
                        }
                        Some(Err(error)) => {
                            retry(&mut backoff, terminal, error).await;
                            break;
                        }
                    }
                }
            }
            Err(error) => {
                if matches!(error, TerminalError::Gone(_) | TerminalError::Unknown(_)) {
                    first.give_up(terminal);
                    return exited(&inner, &live, terminal, &mut cursor).await;
                }
                retry(&mut backoff, terminal, error).await;
            }
        }
    }
}

/// A session's first prompt until it is typed, or, in a session taken up, its wait for the input
/// box. Claude Code takes a prompt once the session has started, which `SessionStart` says, and its
/// input box takes keys, which turning bracketed paste on says ([`claude::TAKES_INPUT`]). A screen
/// before the session starts, such as the trust prompt, turns bracketed paste on too, and the
/// paste's Enter would answer it, so the prompt is typed on a sign that comes after `SessionStart`.
/// A sign seen only before it, which is also what a hook that reaches the daemon after the box's
/// sign looks like, counts [`claude::EARLIER_SIGN_GRACE`] after `SessionStart`, by when the box is
/// drawn. So does a sign in what the terminal already held when the follower attached: nothing says
/// when that was written.
///
/// This decides and does no I/O: [`follow`] hands it the output and the time, and types an
/// [`Awaited::Prompt`] that [`FirstPrompt::ready`] gives. The prompt is held here only, so a daemon
/// that restarts before it is typed loses it.
struct FirstPrompt {
    /// What waits for the box, until it is given.
    awaited: Option<Awaited>,
    /// Where the output has shown the sign, as far as the daemon has read.
    sign: Sign,
    /// The end of the output read since the follower attached, for a sign cut between reads.
    tail: Vec<u8>,
    /// The session's "first prompt still waits" flag, cleared once the box takes keys, when the
    /// wait is given up and when this is dropped, so no way out of the follower leaves it set.
    pending: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartChoice {
    pub provider: Provider,
    pub account: Option<IdentityKey>,
    pub try_again: bool,
    pub effort: Option<String>,
    pub origin: Option<Origin>,
    pub limit_minutes: Option<u32>,
    pub on_limit: Option<OnLimit>,
}

static PLAIN: StartChoice = StartChoice {
    provider: Provider::Claude,
    account: None,
    try_again: false,
    effort: None,
    origin: None,
    limit_minutes: None,
    on_limit: None,
};

#[derive(Clone, Copy)]
enum Kind<'a> {
    Plain(&'a StartChoice),
    Factory(&'a FactoryLaunch),
    Gate(&'a FactoryLaunch),
    Resume(&'a Resume),
    FactoryResume(&'a FactoryLaunch, &'a Resume),
    GateResume(&'a FactoryLaunch, &'a Resume),
}

#[derive(Clone, Copy)]
struct Parts<'a> {
    factory: Option<&'a FactoryLaunch>,
    gate: bool,
    resume: Option<&'a Resume>,
    choice: &'a StartChoice,
}

impl<'a> Kind<'a> {
    fn parts(self) -> Parts<'a> {
        let plain = Parts {
            factory: None,
            gate: false,
            resume: None,
            choice: &PLAIN,
        };
        match self {
            Kind::Plain(choice) => Parts { choice, ..plain },
            Kind::Factory(launch) => Parts {
                factory: Some(launch),
                ..plain
            },
            Kind::Gate(launch) => Parts {
                factory: Some(launch),
                gate: true,
                ..plain
            },
            Kind::Resume(resume) => Parts {
                resume: Some(resume),
                ..plain
            },
            Kind::FactoryResume(launch, resume) => Parts {
                factory: Some(launch),
                resume: Some(resume),
                ..plain
            },
            Kind::GateResume(launch, resume) => Parts {
                factory: Some(launch),
                gate: true,
                resume: Some(resume),
                ..plain
            },
        }
    }
}

struct Prepared {
    token: String,
    given: Vec<String>,
    bound: Option<SessionAccount>,
    prompt: Option<String>,
    agent: Agent,
}

enum Agent {
    Claude(claude::Launch),
    Codex(codex::Launch),
    Antigravity(antigravity::Launch),
    AntigravitySeat(antigravity::Seat),
    Grok(grok::Launch, Vec<(String, String)>),
}

impl Agent {
    fn provider(&self) -> Provider {
        match self {
            Agent::Claude(_) => Provider::Claude,
            Agent::Codex(_) => Provider::Codex,
            Agent::Antigravity(_) | Agent::AntigravitySeat(_) => Provider::Antigravity,
            Agent::Grok(..) => Provider::Grok,
        }
    }

    fn journal(&self) -> Option<hooks::Following> {
        match self {
            Agent::Antigravity(launch) => Some(hooks::Following::new(&launch.folder)),
            Agent::Claude(_) | Agent::Codex(_) | Agent::AntigravitySeat(_) | Agent::Grok(..) => {
                None
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Awaited {
    Prompt(Bytes),
    InputBox,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sign {
    None,
    BeforeStart,
    AfterStart,
}

impl FirstPrompt {
    fn new(prompt: Option<&str>) -> Self {
        Self {
            awaited: prompt.map(|p| Awaited::Prompt(Bytes::from(claude::typed_prompt(p)))),
            sign: Sign::None,
            tail: Vec::new(),
            pending: None,
        }
    }

    fn awaiting_input() -> Self {
        Self {
            awaited: Some(Awaited::InputBox),
            sign: Sign::None,
            tail: Vec::new(),
            pending: None,
        }
    }

    /// Ties this prompt to `pending`, the flag a message to the session waits on.
    fn tied_to(mut self, pending: Arc<AtomicBool>) -> Self {
        self.pending = Some(pending);
        self
    }

    /// The box took keys, with the prompt's keys typed if it had any: nothing waits any more.
    fn done(&self) {
        self.clear_pending();
    }

    fn clear_pending(&self) {
        if let Some(pending) = &self.pending {
            pending.store(false, Ordering::Release);
        }
    }

    fn waiting(&self) -> bool {
        self.awaited.is_some()
    }

    /// The follower attached, and the terminal already held `snapshot`. A sign in it counts as
    /// one from before `SessionStart`, whenever the follower attaches: after the holder cut it
    /// off, the snapshot still holds an earlier screen's sign.
    fn attached(&mut self, snapshot: &[u8]) {
        self.tail.clear();
        self.read(snapshot, false);
    }

    /// Notes `output` as it arrives, when `started` says whether `SessionStart` has come.
    fn read(&mut self, output: &[u8], started: bool) {
        if !self.waiting() || self.sign == Sign::AfterStart {
            return;
        }
        if claude::turns_paste_on(&mut self.tail, output) {
            self.sign = if started {
                Sign::AfterStart
            } else {
                Sign::BeforeStart
            };
        }
    }

    /// What waits, at `now`, when the session started at `started` and takes input. It is given
    /// once.
    fn ready(&mut self, started: Option<Instant>, now: Instant) -> Option<Awaited> {
        let started = started?;
        let ready = match self.sign {
            Sign::None => false,
            Sign::AfterStart => true,
            Sign::BeforeStart => now >= started + claude::EARLIER_SIGN_GRACE,
        };
        if ready { self.awaited.take() } else { None }
    }

    /// When a sign from before `SessionStart` starts to count, while the prompt waits on that
    /// alone.
    fn grace_ends(&self, started: Option<Instant>) -> Option<Instant> {
        (self.waiting() && self.sign == Sign::BeforeStart)
            .then_some(started? + claude::EARLIER_SIGN_GRACE)
    }

    /// The child is gone: says so when its first prompt was never typed.
    fn give_up(&self, terminal: TerminalId) {
        self.clear_pending();
        if matches!(self.awaited, Some(Awaited::Prompt(_))) {
            tracing::warn!(
                terminal = %terminal,
                "the first prompt was not typed: Claude Code ended before it took input"
            );
        }
    }
}

impl Drop for FirstPrompt {
    /// The follower ended, however it did, an abort included.
    fn drop(&mut self) {
        self.clear_pending();
    }
}

/// Types the first prompt's keys. They are sent once: a prompt the holder does not take is
/// lost, and the session goes on without it.
async fn type_first(inner: &Inner, terminal: TerminalId, keys: Bytes) -> bool {
    match inner.terminals.prompt(terminal, keys).await {
        Ok(()) => true,
        Err(
            error @ (TerminalError::Gone(_)
            | TerminalError::Unknown(_)
            | TerminalError::NotConnected { .. }),
        ) => {
            tracing::warn!(terminal = %terminal, %error, "the first prompt was not typed");
            false
        }
        Err(error) => {
            tracing::warn!(terminal = %terminal, %error, "the first prompt may have been typed");
            true
        }
    }
}

/// Waits before attaching again to a terminal that dropped the follower.
async fn retry(backoff: &mut Backoff, terminal: TerminalId, error: TerminalError) {
    match error {
        // The holder cut this client off. Attaching again is the answer.
        TerminalError::Detached(_) => backoff.reset(),
        other => {
            if backoff.first_failure() {
                tracing::warn!(terminal = %terminal, error = %other, "session output not followed; trying again");
            }
        }
    }
    tokio::time::sleep(backoff.next_wait()).await;
}

/// Waits for the terminal's exit to be recorded, then reports it.
async fn exited(inner: &Inner, live: &Arc<Live>, terminal: TerminalId, cursor: &mut u64) {
    // Until the exit is recorded, the store is asked again every `RETRY_AFTER`. A read that
    // fails waits longer each time.
    let (mut backoff, at) = (Backoff::new(), now());
    let code = loop {
        let wait = match inner.exit_of(terminal, cursor).await {
            Ok(Some(code)) => break code,
            Ok(None) => RETRY_AFTER,
            Err(error) => {
                if backoff.first_failure() {
                    tracing::warn!(terminal = %terminal, %error, "terminal exit not read; trying again");
                }
                backoff.next_wait()
            }
        };
        tokio::time::sleep(wait).await;
    };
    record_exit(inner, live, code, at).await;
}

/// Reports the child's exit with `code`. The end is not given up on: a session left running
/// after its child is gone is wrong for good. It stops once the session is no longer live.
async fn record_exit(inner: &Inner, live: &Arc<Live>, code: Option<i32>, at: EpochMs) {
    let mut backoff = Backoff::new();
    while let Err(error) = inner.exited(live, code, at).await {
        if !inner.is_live(live) {
            return;
        }
        if backoff.first_failure() {
            tracing::warn!(session = %live.id, %error, "session exit not recorded; trying again");
        }
        tokio::time::sleep(backoff.next_wait()).await;
    }
}

/// Applies `event`, logging a store error: nothing else can be done with it here.
async fn report(inner: &Inner, live: &Arc<Live>, event: Event) {
    if let Err(error) = inner.event(live, event).await {
        tracing::warn!(session = %live.id, %error, "session state not recorded");
    }
}

/// Turns a working session that is silent for [`STUCK_AFTER`] into a stuck one. Runs on the
/// tokio clock, so a paused clock fakes it, and ends once the session is final.
async fn watch_for_stuck(inner: Arc<Inner>, live: Arc<Live>) {
    let mut activity = live.activity.subscribe();
    loop {
        if live.body.lock().await.state.is_ended() {
            return;
        }
        let last = *activity.borrow_and_update();
        tokio::select! {
            () = tokio::time::sleep_until(last + STUCK_AFTER) => {
                // Does nothing unless the session is working. A write that fails is tried
                // again until it holds or something arrives, which moves the count on.
                let (mut moved, mut backoff, at) = (false, Backoff::new(), now());
                while let Err(error) = inner.event_at(&live, Event::Stalled, at).await {
                    if backoff.first_failure() {
                        tracing::warn!(session = %live.id, %error, "session stall not recorded; trying again");
                    }
                    tokio::select! {
                        () = tokio::time::sleep(backoff.next_wait()) => {}
                        _ = activity.changed() => {
                            moved = true;
                            break;
                        }
                    }
                }
                if moved {
                    continue;
                }
                if activity.changed().await.is_err() {
                    return;
                }
            }
            changed = activity.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

/// Tests: takes one from `count` when it is above zero, and says whether it did.
#[cfg(test)]
fn take_one(count: &std::sync::atomic::AtomicUsize) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    count
        .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
        .is_ok()
}

/// A new session's token: two random UUIDs, as hex.
fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Whether `terminal`'s child is gone: its record says it exited, or was deleted.
fn has_ended(terminal: &Record<Terminal>) -> bool {
    terminal.deleted || terminal.body.state == TerminalState::Exited
}

fn terminal_exit(terminal: Option<Record<Terminal>>) -> Option<Option<i32>> {
    match terminal {
        Some(t) if !has_ended(&t) => None,
        terminal => Some(terminal.and_then(|t| t.body.exit_code)),
    }
}

/// The settings file, curl config and given file of session `id`, in the sessions folder `dir`.
fn files(dir: &Path, id: SessionId) -> (PathBuf, PathBuf, PathBuf) {
    (
        dir.join(format!("{id}.json")),
        dir.join(format!("{id}.curl")),
        dir.join(format!("{id}{GIVEN}")),
    )
}

const FOUNDRY_BIN: &str = "FOUNDRY_BIN";

const GIVEN: &str = ".given";

const PROMPT: &str = ".prompt.md";

const AT_REST: &str = ".at-rest";

const RESUMED: &str = ".resumed";

const TEMP: &str = ".tmp";

fn every_file(dir: &Path, id: SessionId) -> [PathBuf; 6] {
    let (settings, curl, given) = files(dir, id);
    [
        settings,
        curl,
        given,
        prompt_file(dir, id),
        at_rest_file(dir, id),
        keycurl_file(dir, id),
    ]
}

fn keycurl_file(dir: &Path, id: SessionId) -> PathBuf {
    dir.join(format!("{id}{KEYCURL}"))
}

const KEYCURL: &str = ".keycurl";

fn resumed_file(dir: &Path, id: SessionId) -> PathBuf {
    dir.join(format!("{id}{RESUMED}"))
}

fn resumed_temp_file(dir: &Path, id: SessionId) -> PathBuf {
    dir.join(format!("{id}{RESUMED}{TEMP}"))
}

fn resume_marker_files(dir: &Path) -> io::Result<Vec<(PathBuf, SessionId, bool)>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let (name, partial) = match name.strip_suffix(TEMP) {
            Some(name) => (name, true),
            None => (name, false),
        };
        let Some(id) = name
            .strip_suffix(RESUMED)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
        else {
            continue;
        };
        found.push((path, SessionId(id), partial));
    }
    Ok(found)
}

fn record_marker(store: &mut Store, me: MachineId, body: Session) -> Result<(), StoreError> {
    if store.session(body.id)?.is_none() {
        store.write_own(|version| {
            AnyRecord::Session(Record {
                owner: me,
                version,
                deleted: false,
                body,
            })
        })?;
    }
    Ok(())
}

fn read_resume_marker(path: &Path, from: SessionId) -> io::Result<Option<Session>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(serde_json::from_slice::<Session>(&bytes)
        .ok()
        .filter(|body| body.resumed_from == Some(from)))
}

type Leftovers = (Vec<(PathBuf, SessionId, Session)>, usize);

fn leftover_markers(dir: &Path, busy: &HashSet<SessionId>, tidy: bool) -> io::Result<Leftovers> {
    let (mut found, mut unread) = (Vec::new(), 0);
    for (path, from, partial) in resume_marker_files(dir)? {
        if busy.contains(&from) || (partial && !tidy) {
            continue;
        }
        if partial {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        match read_resume_marker(&path, from) {
            Ok(Some(body)) if busy.contains(&body.id) => {}
            Ok(Some(body)) => found.push((path, from, body)),
            Ok(None) if tidy => {
                tracing::warn!(session = %from, "the resume marker does not hold a session resumed from this one, so it is removed");
                let _ = std::fs::remove_file(&path);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(session = %from, %error, "the resume marker cannot be read, so it is kept");
                unread += 1;
            }
        }
    }
    Ok((found, unread))
}

fn at_rest_file(dir: &Path, id: SessionId) -> PathBuf {
    dir.join(format!("{id}{AT_REST}"))
}

fn prepare_lessons(
    folder: &Path,
    seen: &crate::skills::hub::Seen,
    shared: &foundry_proto::settings::SharedSettings,
) -> Result<(PathBuf, String), SessionError> {
    crate::lessons::prepare_hub(folder, &seen.skills, shared).map_err(|source| {
        SessionError::Io {
            what: format!("{}: prepare the lessons files", folder.display()),
            source,
        }
    })?;
    let resolved = std::fs::canonicalize(folder).unwrap_or(folder.to_path_buf());
    let prompt = crate::lessons::lessons_prompt(&resolved);
    Ok((resolved, prompt))
}

fn named_in_profile<'a>(who: &str, path: Option<&'a Path>) -> Result<&'a str, SessionError> {
    path.and_then(Path::to_str).ok_or_else(|| {
        SessionError::Refused(format!(
            "a folder {who} reads is not found or its path is not text, so its profile cannot name it."
        ))
    })
}

fn resolved_worktree(worktree: &Path) -> Result<PathBuf, SessionError> {
    std::fs::canonicalize(worktree).map_err(|source| SessionError::Io {
        what: format!("{}: resolve the worktree", worktree.display()),
        source,
    })
}

fn prompt_file(dir: &Path, id: SessionId) -> PathBuf {
    dir.join(format!("{id}{PROMPT}"))
}

/// The values a taken-up session `id` was given, from its given file at `path`. A file that cannot
/// be read is warned of, naming the session and never a value.
fn given_or_write(id: &SessionId, path: &Path, secrets: Option<&dyn Secrets>) -> Vec<String> {
    match claude::read_given(path) {
        Ok(values) => values,
        Err(claude::GivenError::Unreadable(why)) => {
            tracing::warn!(session = %id, "the session's given file {why}, so what it was given is not held");
            Vec::new()
        }
        Err(claude::GivenError::Missing) => {
            let Some(key) = secrets
                .and_then(|secrets| secrets.get(GATEWAY).ok())
                .and_then(gateway_key)
            else {
                return Vec::new();
            };
            let json = claude::given_json(Some(&key), None, &[]);
            if let Err(error) = claude::write_new_private(path, json.to_string().as_bytes()) {
                tracing::warn!(session = %id, %error, "the session's given file was not written, so the key it started with may show once replaced");
            }
            vec![key]
        }
    }
}

/// Removes each `*.given` and `*.prompt.md` file in `dir` whose session id is not one of `known`.
/// A start writes them before its first record, so a daemon that stopped between the two left
/// files that no record names and nothing else would remove.
fn remove_orphan_given(dir: &Path, known: impl Iterator<Item = SessionId>) {
    let known: std::collections::HashSet<String> = known.map(|id| id.to_string()).collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| {
                [GIVEN, PROMPT]
                    .iter()
                    .find_map(|suffix| name.strip_suffix(suffix))
            })
        else {
            continue;
        };
        if !known.contains(id) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn remove_orphan_skills(data: &Path, dir: &Path, known: &HashSet<SessionId>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| uuid::Uuid::parse_str(name).ok())
            .map(SessionId)
        else {
            continue;
        };
        if known.contains(&id) || files(dir, id).0.exists() {
            continue;
        }
        if crate::skills::folder(data, id).exists() {
            crate::skills::end(data, id);
        }
    }
}

/// Whether `error` is the store being busy, which passes, rather than one that comes back on
/// every read.
fn is_busy(error: &StoreError) -> bool {
    matches!(
        error,
        StoreError::Sqlite(rusqlite::Error::SqliteFailure(e, _))
            if matches!(e.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// Runs `work` on the blocking pool, so file and store work never stalls an async worker.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, SessionError> {
    Ok(tokio::task::spawn_blocking(work).await?)
}

#[cfg(test)]
mod names_an_update_drops {
    use std::collections::BTreeSet;

    use super::*;

    fn dropped_by(argv: &[String]) -> BTreeSet<String> {
        assert_eq!(argv[0], "/usr/bin/env");
        argv[1..]
            .chunks(2)
            .take_while(|pair| pair[0] == "-u")
            .map(|pair| pair[1].clone())
            .collect()
    }

    fn dropped_by_an_update(provider: Provider) -> BTreeSet<String> {
        kept_from(provider).into_iter().collect()
    }

    fn cli() -> Vec<String> {
        vec!["cli".into()]
    }

    #[test]
    fn are_the_names_a_claude_session_drops_and_the_key_it_is_given() {
        let launch = claude::Launch {
            settings: "/session/settings.json".into(),
            skips_permissions: false,
            gateway: None,
            account: None,
            provider_key: Some("a-key".into()),
            lessons: None,
            stage: None,
            conversation: None,
            effort: None,
            git: Vec::new(),
        };
        let build = FactoryLaunch {
            checks: None,
            builder: String::new(),
            provider: Provider::Claude,
            id: SessionId::random(),
            mark: factory::Mark {
                owner: factory::MarkOwner::Director,
                kind: None,
            },
            effort: "high".into(),
            env: Vec::new(),
            generation: 0,
            first_body: None,
            comment: None,
            args: factory::FactoryArgs::Local,
            hub: None,
            run: None,
            suite_elsewhere: false,
            account: None,
            review: None,
            gate: None,
        };
        let (argv, env) = launch.command(&cli(), "opus", Some(&build));
        let mut names = dropped_by(&argv);
        names.extend(env.into_iter().map(|(name, _)| name));
        assert_eq!(names, dropped_by_an_update(Provider::Claude));
    }

    #[test]
    fn are_the_names_a_codex_build_drops_and_hold_every_one_a_session_does() {
        let update = dropped_by_an_update(Provider::Codex);
        let mut launch = codex::Launch {
            id: SessionId::random(),
            model: "gpt".into(),
            conversation: None,
            first: None,
            account: codex::Account {
                account: SessionAccount {
                    identity: foundry_proto::factory::IdentityKey::new("org", "a@example.com"),
                    directory: "/accounts/a".into(),
                    past_gateway: false,
                },
                key: None,
            },
            start_in: None,
            build: true,
        };
        assert_eq!(dropped_by(&launch.argv(&cli())), update);
        launch.build = false;
        assert!(dropped_by(&launch.argv(&cli())).is_subset(&update));
    }

    #[test]
    fn are_the_names_an_antigravity_seat_drops_and_hold_every_one_a_session_does() {
        let update = dropped_by_an_update(Provider::Antigravity);
        let seat = antigravity::Seat {
            folder: "/session".into(),
            messages: "/session/messages".into(),
            worktree: "/worktree".into(),
            model: "gemini".into(),
            first: None,
            ssh: false,
        };
        assert_eq!(dropped_by(&seat.argv(&cli())), update);
        let session = antigravity::Launch {
            folder: "/session".into(),
            model: None,
            conversation: None,
            first: None,
            ssh: false,
            account: None,
        };
        assert!(dropped_by(&session.argv(&cli())).is_subset(&update));
    }

    #[test]
    fn are_the_names_a_grok_seat_drops_and_hold_every_one_a_session_does() {
        let mut update = dropped_by_an_update(Provider::Grok);
        assert!(dropped_by(&grok::wrapped(cli(), &[])).is_subset(&update));
        let set = [(grok::SEAT.to_owned(), "seat".to_owned())];
        update.remove(grok::SEAT);
        assert_eq!(dropped_by(&grok::wrapped(cli(), &set)), update);
    }
}

#[cfg(test)]
mod prompt_transcript {
    use super::*;

    fn held(provider: Provider) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(),
            "workspace": uuid::Uuid::nil(),
            "terminal": uuid::Uuid::nil(),
            "model": "gpt-5.5-codex",
            "state": "idle",
            "provider": provider,
            "conversation": "conv-a",
            "transcript": "/codex/conv-a.jsonl",
        }))
        .unwrap()
    }

    #[test]
    fn a_null_path_keeps_the_one_there_only_in_the_same_codex_conversation() {
        let codex = held(Provider::Codex);
        assert_eq!(
            transcript_after(&codex, "conv-a", None).as_deref(),
            Some("/codex/conv-a.jsonl")
        );
        assert_eq!(transcript_after(&codex, "conv-b", None), None);
        let claude = held(Provider::Claude);
        assert_eq!(transcript_after(&claude, "conv-a", None), None);
    }

    #[test]
    fn a_named_path_is_taken_in_any_conversation() {
        for provider in [Provider::Codex, Provider::Claude] {
            for conversation in ["conv-a", "conv-b"] {
                let path = transcript_after(&held(provider), conversation, Some("/new.jsonl"));
                assert_eq!(path.as_deref(), Some("/new.jsonl"));
            }
        }
    }
}

/// [`Sessions::adopt`] against a store that is busy for a while. The sessions are ones whose
/// terminal has exited, so no holder is needed.
#[cfg(test)]
mod adopt_tests {

    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// Sessions of a new machine whose store holds one `Working` session, with its settings
    /// file and curl config, whose terminal exited with code 0.
    fn with_a_session_whose_terminal_exited() -> (tempfile::TempDir, Sessions, SessionId) {
        with_a_session(Some((false, TerminalState::Exited, Some(0))))
    }

    /// [`with_a_session_whose_terminal_exited`], with the session's terminal record deleted or
    /// not, in a state and with an exit code, or with no terminal record at all.
    fn with_a_session(
        terminal_record: Option<(bool, TerminalState, Option<i32>)>,
    ) -> (tempfile::TempDir, Sessions, SessionId) {
        with_a_session_record(terminal_record, WORKING)
    }

    /// The session's own record: its state, whether it is deleted, whether a peer owns it
    /// rather than this machine, and the name it was given.
    #[derive(Clone, Copy)]
    struct Seed {
        state: SessionState,
        deleted: bool,
        peer: bool,
        name: Option<&'static str>,
    }

    const WORKING: Seed = Seed {
        state: SessionState::Working,
        deleted: false,
        peer: false,
        name: None,
    };

    /// [`with_a_session`], with the session's record seeded as `seed` says.
    fn with_a_session_record(
        terminal_record: Option<(bool, TerminalState, Option<i32>)>,
        seed: Seed,
    ) -> (tempfile::TempDir, Sessions, SessionId) {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let owner = if seed.peer { MachineId::random() } else { me };
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let (workspace, terminal, id) = (
            WorkspaceId::random(),
            TerminalId::random(),
            SessionId::random(),
        );
        let mut records = Vec::new();
        if let Some((deleted, state, exit_code)) = terminal_record {
            records.push(AnyRecord::Terminal(Record {
                owner: me,
                version: store.own_next_version().unwrap(),
                deleted,
                body: Terminal {
                    id: terminal,
                    workspace,
                    state,
                    exit_code,
                },
            }));
        }
        records.push(AnyRecord::Session(Record {
            owner,
            version: store.own_next_version().unwrap(),
            deleted: seed.deleted,
            body: Session {
                id,
                workspace,
                terminal,
                model: "test-model".into(),
                state: seed.state,
                name: seed.name.map(str::to_owned),
                ..Session::fixture()
            },
        }));
        for record in &records {
            store.apply(record, record.owner()).unwrap();
        }
        let store = Arc::new(Mutex::new(store));
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            data.path(),
            data.path().join("no-holder"),
        ));
        let config = Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["claude".into()],
            claude_json: data.path().join(".claude.json"),
            hook_port: 9,
            gateway_url: None,
            sandbox: None,
        };
        let sessions = Sessions::new(me, store, terminals, data.path(), config);
        let (settings, curl, _) = sessions.inner.files(id);
        claude::write_curl_config(&curl, "http://127.0.0.1:9/hooks/x", "t0ken").unwrap();
        claude::write_settings(&settings, &claude::settings_json(&curl)).unwrap();
        (data, sessions, id)
    }

    fn state(sessions: &Sessions, id: SessionId) -> Option<SessionState> {
        record(sessions, id).map(|r| r.body.state)
    }

    /// Session `id`'s record, from whichever machine owns it.
    fn record(sessions: &Sessions, id: SessionId) -> Option<Record<Session>> {
        let store = lock(&sessions.inner.store);
        let owners = store.versions().unwrap().into_keys();
        owners
            .flat_map(|owner| store.since(owner, 0).unwrap())
            .find_map(|record| match record {
                AnyRecord::Session(r) if r.body.id == id => Some(r),
                _ => None,
            })
    }

    fn files_gone(sessions: &Sessions, id: SessionId) -> bool {
        every_file(&sessions.inner.dir, id)
            .iter()
            .all(|path| !path.exists())
    }

    async fn eventually(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_session_whose_terminal_is_gone_is_ended_with_the_state_its_exit_gives() {
        use TerminalState::{Exited, Running};
        let cases = [
            (Some((false, Exited, Some(0))), SessionState::Finished),
            (Some((false, Exited, Some(3))), SessionState::Failed),
            (Some((false, Exited, None)), SessionState::Failed),
            (Some((true, Running, None)), SessionState::Failed),
            (Some((true, Exited, Some(0))), SessionState::Finished),
            (None, SessionState::Failed),
        ];
        for (terminal, wanted) in cases {
            let (_data, sessions, id) = with_a_session(terminal);

            sessions.adopt().await;

            assert_eq!(state(&sessions, id), Some(wanted), "{terminal:?}");
            eventually("the files to go", || files_gone(&sessions, id)).await;
        }
    }

    #[tokio::test]
    async fn a_deleted_session_is_left_alone() {
        let exited = Some((false, TerminalState::Exited, Some(0)));
        let deleted = Seed {
            deleted: true,
            ..WORKING
        };
        let (_data, sessions, id) = with_a_session_record(exited, deleted);

        sessions.adopt().await;

        assert_eq!(state(&sessions, id), Some(SessionState::Working));
        let (settings, curl, _) = sessions.inner.files(id);
        assert!(settings.exists() && curl.exists());
        assert!(!lock(&sessions.inner.live).contains_key(&id));
    }

    #[tokio::test]
    async fn a_gone_session_whose_end_cannot_be_written_is_ended_once_the_store_answers() {
        let (_data, sessions, id) = with_a_session_whose_terminal_exited();
        lock(&sessions.inner.store).fail(Op::Apply("session"), 3);

        sessions.adopt().await;

        let end = Instant::now() + Duration::from_secs(20);
        while state(&sessions, id) != Some(SessionState::Finished) || !files_gone(&sessions, id) {
            assert!(Instant::now() < end, "the session was not ended");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(lock(&sessions.inner.store).failing(Op::Apply("session")), 0);
    }

    #[tokio::test]
    async fn a_store_that_cannot_be_read_at_first_is_read_again_before_adopt_returns() {
        let (_data, sessions, id) = with_a_session_whose_terminal_exited();
        lock(&sessions.inner.store).fail(Op::SessionsOf, 2);

        sessions.adopt().await;

        assert_eq!(state(&sessions, id), Some(SessionState::Finished));
        eventually("the files to go", || files_gone(&sessions, id)).await;
        assert_eq!(lock(&sessions.inner.store).failing(Op::SessionsOf), 0);
    }

    #[tokio::test]
    async fn a_finished_session_whose_terminal_is_gone_is_ended_with_the_state_its_exit_gives() {
        let finished = Seed {
            state: SessionState::Finished,
            ..WORKING
        };
        for (code, wanted) in [
            (Some(3), SessionState::Failed),
            (Some(0), SessionState::Finished),
        ] {
            let exited = Some((false, TerminalState::Exited, code));
            let (_data, sessions, id) = with_a_session_record(exited, finished);

            sessions.adopt().await;

            assert_eq!(state(&sessions, id), Some(wanted), "{code:?}");
            eventually("the files to go", || files_gone(&sessions, id)).await;
            assert!(!lock(&sessions.inner.live).contains_key(&id), "{code:?}");
        }
    }

    #[tokio::test]
    async fn a_failed_session_whose_files_are_gone_is_left_alone() {
        let exited = Some((false, TerminalState::Exited, Some(0)));
        let failed = Seed {
            state: SessionState::Failed,
            ..WORKING
        };
        let (_data, sessions, id) = with_a_session_record(exited, failed);
        let (settings, curl, _) = sessions.inner.files(id);
        std::fs::remove_file(settings).unwrap();
        std::fs::remove_file(curl).unwrap();
        let before = record(&sessions, id).unwrap();

        sessions.adopt().await;

        assert_eq!(record(&sessions, id), Some(before));
        assert!(!lock(&sessions.inner.live).contains_key(&id));
    }

    #[tokio::test]
    async fn a_failed_session_that_left_its_files_is_ended_again_and_they_are_removed() {
        let exited = Some((false, TerminalState::Exited, Some(0)));
        let failed = Seed {
            state: SessionState::Failed,
            ..WORKING
        };
        let (_data, sessions, id) = with_a_session_record(exited, failed);
        let (_, _, given) = sessions.inner.files(id);
        claude::write_new_private(&given, b"{}").unwrap();
        let before = record(&sessions, id).unwrap();

        sessions.adopt().await;

        assert_eq!(
            record(&sessions, id),
            Some(before),
            "still failed, as it was"
        );
        eventually("the files to go", || files_gone(&sessions, id)).await;
        assert!(!lock(&sessions.inner.live).contains_key(&id));
    }

    #[tokio::test]
    async fn a_given_file_no_session_record_names_is_removed_and_a_named_one_is_kept() {
        let running = Some((false, TerminalState::Running, None));
        let (_data, sessions, id) = with_a_session_record(running, WORKING);
        let (_, _, named) = sessions.inner.files(id);
        claude::write_new_private(&named, b"{}").unwrap();
        let (_, _, orphan) = sessions.inner.files(SessionId::random());
        claude::write_new_private(&orphan, b"{}").unwrap();

        sessions.adopt().await;

        assert!(!orphan.exists(), "an orphan is left");
        assert!(named.exists(), "a session's own is removed");
    }

    #[tokio::test]
    async fn another_machines_session_is_left_alone() {
        let peer = Seed {
            peer: true,
            ..WORKING
        };
        let (_data, sessions, id) = with_a_session_record(None, peer);
        let before = record(&sessions, id).unwrap();

        sessions.adopt().await;

        assert_eq!(record(&sessions, id), Some(before));
        let (settings, curl, _) = sessions.inner.files(id);
        assert!(settings.exists() && curl.exists());
        assert!(!lock(&sessions.inner.live).contains_key(&id));
    }

    #[tokio::test]
    async fn a_renamed_session_keeps_its_name_through_adoption_and_its_next_state_change() {
        let named = Seed {
            name: Some("login redirect"),
            ..WORKING
        };
        let name = |sessions: &Sessions, id| record(sessions, id).unwrap().body.name;

        // Exited while the daemon was down: adoption writes the end.
        let exited = Some((false, TerminalState::Exited, Some(0)));
        let (_data, sessions, id) = with_a_session_record(exited, named);
        sessions.adopt().await;
        assert_eq!(state(&sessions, id), Some(SessionState::Finished));
        assert_eq!(name(&sessions, id).as_deref(), Some("login redirect"));

        // Still running: taken up, and the record its next state change writes keeps the name.
        let running = Some((false, TerminalState::Running, None));
        let (_data, sessions, id) = with_a_session_record(running, named);
        sessions.adopt().await;
        let live = lock(&sessions.inner.live)[&id].clone();
        let before = record(&sessions, id).unwrap().version;
        sessions
            .inner
            .event(&live, Event::Exited(Some(0)))
            .await
            .unwrap();
        let after = record(&sessions, id).unwrap();
        assert!(after.version > before, "no new record was written");
        assert_eq!(after.body.name.as_deref(), Some("login redirect"));
    }

    #[tokio::test]
    async fn a_change_of_state_is_stamped_with_when_it_began_and_nothing_else_moves_the_stamp() {
        let wall = || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            u64::try_from(since.as_millis()).unwrap()
        };
        let running = Some((false, TerminalState::Running, None));
        let (_data, sessions, id) = with_a_session(running);
        sessions.adopt().await;
        let live = lock(&sessions.inner.live)[&id].clone();

        sessions.inner.event(&live, Event::Output).await.unwrap();
        assert_eq!(record(&sessions, id).unwrap().body.since, None);

        let before = wall();
        sessions
            .inner
            .event(&live, Event::Exited(Some(0)))
            .await
            .unwrap();
        let after = wall();
        let ended = record(&sessions, id).unwrap().body;
        assert_eq!(ended.state, SessionState::Finished);
        let since = ended.since.expect("the new state is stamped");
        assert!(
            (before..=after).contains(&since),
            "{since} is not in {before}..={after}"
        );

        assert!(sessions.rename(id, "login redirect").await.unwrap());
        assert_eq!(record(&sessions, id).unwrap().body.since, Some(since));
    }

    #[tokio::test]
    async fn a_running_sessions_curl_config_is_written_again_with_this_daemons_hook_url() {
        let running = Some((false, TerminalState::Running, None));
        let (_data, sessions, id) = with_a_session(running);

        sessions.adopt().await;

        assert!(lock(&sessions.inner.live).contains_key(&id));
        let (_, curl, _) = sessions.inner.files(id);
        assert_eq!(claude::curl_token(&curl).as_deref(), Some("t0ken"));
        let config = std::fs::read_to_string(&curl).unwrap();
        let url = format!("url = \"http://127.0.0.1:9/hooks/{id}\"\n");
        assert!(config.contains(&url), "{config}");
    }

    #[tokio::test]
    async fn a_store_that_fails_other_than_busy_is_not_read_again_and_nothing_is_taken_up() {
        let (data, sessions, id) = with_a_session_whose_terminal_exited();
        rusqlite::Connection::open(data.path().join("foundry.db"))
            .unwrap()
            .execute_batch("DROP TABLE records")
            .unwrap();

        tokio::time::timeout(Duration::from_secs(10), sessions.adopt())
            .await
            .expect("adopt kept reading a store that cannot answer");

        assert!(!lock(&sessions.inner.live).contains_key(&id));
        assert!(lock(&sessions.inner.limit.task).is_some());
    }

    #[tokio::test]
    async fn a_finished_session_whose_child_still_runs_is_followed_and_fails_when_it_exits_badly() {
        let running = Some((false, TerminalState::Running, None));
        let finished = Seed {
            state: SessionState::Finished,
            ..WORKING
        };
        let (_data, sessions, id) = with_a_session_record(running, finished);

        sessions.adopt().await;

        assert!(lock(&sessions.inner.live).contains_key(&id));
        let session = record(&sessions, id).unwrap().body;
        {
            let mut store = lock(&sessions.inner.store);
            let exit = AnyRecord::Terminal(Record {
                owner: sessions.inner.me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Terminal {
                    id: session.terminal,
                    workspace: session.workspace,
                    state: TerminalState::Exited,
                    exit_code: Some(1),
                },
            });
            store.apply(&exit, sessions.inner.me).unwrap();
        }
        let end = Instant::now() + Duration::from_secs(20);
        while state(&sessions, id) != Some(SessionState::Failed) || !files_gone(&sessions, id) {
            assert!(Instant::now() < end, "the session did not fail");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn a_finished_session_whose_files_are_gone_is_not_read_again() {
        let running = Some((false, TerminalState::Running, None));
        let finished = Seed {
            state: SessionState::Finished,
            ..WORKING
        };
        let (_data, sessions, id) = with_a_session_record(running, finished);
        let (settings, curl, _) = sessions.inner.files(id);
        std::fs::remove_file(settings).unwrap();
        std::fs::remove_file(curl).unwrap();

        sessions.adopt().await;

        assert!(!lock(&sessions.inner.live).contains_key(&id));
    }

    #[tokio::test]
    async fn a_session_whose_terminal_row_cannot_be_read_is_left_alone_and_the_rest_adopted() {
        let (data, sessions, ended) = with_a_session_whose_terminal_exited();
        let me = sessions.inner.me;
        let unreadable = SessionId::random();
        let terminal = TerminalId::random();
        {
            let mut store = lock(&sessions.inner.store);
            let session = AnyRecord::Session(Record {
                owner: me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Session {
                    id: unreadable,
                    workspace: WorkspaceId::random(),
                    terminal,
                    model: "test-model".into(),
                    state: SessionState::Working,
                    ..Session::fixture()
                },
            });
            store.apply(&session, me).unwrap();
        }
        let db = rusqlite::Connection::open(data.path().join("foundry.db")).unwrap();
        db.execute(
            "INSERT INTO records (kind, id, owner, version, record) \
             VALUES ('terminal', ?1, ?2, 1000, '{\"from\":\"a newer build\"}')",
            rusqlite::params![terminal.to_string(), me.to_string()],
        )
        .unwrap();

        sessions.adopt().await;

        // The states are read with every record, which the unreadable row would stop.
        db.execute("DELETE FROM records WHERE version = 1000", [])
            .unwrap();
        assert_eq!(state(&sessions, ended), Some(SessionState::Finished));
        assert_eq!(state(&sessions, unreadable), Some(SessionState::Working));
        assert!(!lock(&sessions.inner.live).contains_key(&unreadable));
    }

    mod long_prompts {
        use super::*;

        fn body_file(sessions: &Sessions, id: SessionId) -> PathBuf {
            prompt_file(&sessions.inner.dir, id)
        }

        #[tokio::test]
        async fn a_finished_session_with_only_its_body_file_left_has_it_removed() {
            let exited = Some((false, TerminalState::Exited, Some(0)));
            let finished = Seed {
                state: SessionState::Finished,
                ..WORKING
            };
            let (_data, sessions, id) = with_a_session_record(exited, finished);
            let (settings, curl, _) = sessions.inner.files(id);
            std::fs::remove_file(settings).unwrap();
            std::fs::remove_file(curl).unwrap();
            let body = body_file(&sessions, id);
            claude::write_new_private(&body, b"/x long").unwrap();

            sessions.adopt().await;

            eventually("the body file to go", || !body.exists()).await;
            assert_eq!(state(&sessions, id), Some(SessionState::Finished));
        }

        #[tokio::test]
        async fn a_running_session_keeps_its_body_file() {
            let running = Some((false, TerminalState::Running, None));
            let (_data, sessions, id) = with_a_session_record(running, WORKING);
            let body = body_file(&sessions, id);
            claude::write_new_private(&body, b"/x long").unwrap();

            sessions.adopt().await;

            assert!(lock(&sessions.inner.live).contains_key(&id));
            assert!(body.exists(), "a running session's body file is removed");
        }

        #[tokio::test]
        async fn a_body_file_no_session_record_names_is_removed_and_a_named_one_is_kept() {
            let running = Some((false, TerminalState::Running, None));
            let (_data, sessions, id) = with_a_session_record(running, WORKING);
            let named = body_file(&sessions, id);
            claude::write_new_private(&named, b"/x long").unwrap();
            let orphan = body_file(&sessions, SessionId::random());
            claude::write_new_private(&orphan, b"/x long").unwrap();
            let other = sessions.inner.dir.join("notes.prompt.txt");
            claude::write_new_private(&other, b"kept").unwrap();

            sessions.adopt().await;

            assert!(!orphan.exists(), "an orphan is left");
            assert!(named.exists(), "a session's own is removed");
            assert!(other.exists(), "a file of another kind is removed");
        }
    }

    mod field_lessons_at_restart {
        use super::*;
        use crate::lessons::Queue;
        use crate::lessons::fixture::Recorder;
        use crate::secrets::MemorySecrets;

        #[tokio::test]
        async fn a_restart_that_finds_the_terminal_gone_harvests_with_the_real_token_and_given_values_hidden()
         {
            let (_data, sessions, id) = with_a_session_whose_terminal_exited();
            let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::default());
            assert!(sessions.inner.secrets.set(secrets).is_ok());
            let queue = Queue::new();
            assert!(sessions.inner.lessons.set(queue.sender()).is_ok());
            let recorder = Arc::new(Recorder::default());
            tokio::spawn(queue.run(recorder.clone()));
            let (_, _, given) = sessions.inner.files(id);
            claude::write_new_private(
                &given,
                claude::given_json(Some("gw-given-key-1"), Some("gh-given-token-2"), &[])
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
            let folder = crate::skills::folder(&sessions.inner.data, id);
            let file = crate::lessons::lessons_file(&folder, "triage");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::create_dir_all(folder.join(crate::lessons::DELIVERED)).unwrap();
            let copy = "# triage field lessons\n";
            std::fs::write(crate::lessons::delivered_copy(&folder, "triage"), copy).unwrap();
            std::fs::write(
                &file,
                format!("{copy}- t0ken, gw-given-key-1 and gh-given-token-2 were in the run\n"),
            )
            .unwrap();

            sessions.adopt().await;

            eventually("a lesson to be sent", || !recorder.texts().is_empty()).await;
            let texts = recorder.texts();
            assert_eq!(texts, ["- ***, *** and *** were in the run"]);
            eventually("the folder to go", || !folder.exists()).await;
        }
    }

    mod skill_folders {
        use super::*;

        fn make_folder(sessions: &Sessions, id: SessionId) -> PathBuf {
            let folder = crate::skills::folder(&sessions.inner.data, id);
            std::fs::create_dir_all(folder.join("foundry/skills/weekly-deps")).unwrap();
            std::fs::write(folder.join("foundry/skills/weekly-deps/SKILL.md"), "x").unwrap();
            folder
        }

        #[tokio::test]
        async fn a_session_whose_terminal_is_gone_at_restart_has_its_skills_folder_removed() {
            let (_data, sessions, id) = with_a_session_whose_terminal_exited();
            let folder = make_folder(&sessions, id);

            sessions.adopt().await;

            assert_eq!(state(&sessions, id), Some(SessionState::Finished));
            eventually("the skills folder and its empty parent to go", || {
                !folder.exists() && !folder.parent().unwrap().exists()
            })
            .await;
        }

        #[tokio::test]
        async fn a_finished_session_whose_skills_folder_is_left_is_ended_again_and_it_is_removed() {
            let exited = Some((false, TerminalState::Exited, Some(0)));
            let finished = Seed {
                state: SessionState::Finished,
                ..WORKING
            };
            let (_data, sessions, id) = with_a_session_record(exited, finished);
            let (settings, curl, _) = sessions.inner.files(id);
            std::fs::remove_file(settings).unwrap();
            std::fs::remove_file(curl).unwrap();
            let folder = make_folder(&sessions, id);
            let before = record(&sessions, id).unwrap();

            sessions.adopt().await;

            eventually("the skills folder to go", || !folder.exists()).await;
            assert_eq!(record(&sessions, id), Some(before));
            assert!(!lock(&sessions.inner.live).contains_key(&id));
        }

        #[tokio::test]
        async fn a_session_taken_up_keeps_its_skills_folder() {
            let running = Some((false, TerminalState::Running, None));
            let (_data, sessions, id) = with_a_session_record(running, WORKING);
            let folder = make_folder(&sessions, id);

            sessions.adopt().await;

            assert!(lock(&sessions.inner.live).contains_key(&id));
            assert!(folder.join("foundry/skills/weekly-deps/SKILL.md").is_file());
        }

        #[tokio::test]
        async fn a_failed_start_whose_skills_folder_cannot_be_removed_says_so() {
            use std::os::unix::fs::PermissionsExt as _;
            let logs = crate::test_log::Logged::everywhere();
            let (_data, sessions, _) = with_a_session_whose_terminal_exited();
            let id = SessionId::random();
            let folder = make_folder(&sessions, id);
            let held = folder.join("foundry/skills/weekly-deps");
            std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o500)).unwrap();

            sessions.inner.discard(id).await;

            std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o700)).unwrap();
            let shown = folder.display().to_string();
            let warnings = logs.warnings();
            assert!(
                warnings
                    .iter()
                    .any(|line| line.contains("cannot remove") && line.contains(&shown)),
                "{warnings:?}"
            );
        }

        #[tokio::test]
        async fn at_startup_a_skills_folder_with_no_record_and_no_settings_file_is_removed() {
            let running = Some((false, TerminalState::Running, None));
            let (_data, sessions, id) = with_a_session_record(running, WORKING);
            let (settings, _, _) = sessions.inner.files(id);
            std::fs::remove_file(settings).unwrap();
            let named = make_folder(&sessions, id);
            let orphan_id = SessionId::random();
            let orphan = make_folder(&sessions, orphan_id);
            let starting_id = SessionId::random();
            let starting = make_folder(&sessions, starting_id);
            let (starting_settings, _, _) = sessions.inner.files(starting_id);
            claude::write_new_private(&starting_settings, b"{}").unwrap();
            let other = sessions.inner.dir.join("not-a-session").join("skills");
            std::fs::create_dir_all(&other).unwrap();

            sessions.adopt().await;

            assert!(!orphan.exists(), "an orphan is left");
            assert!(
                !orphan.parent().unwrap().exists(),
                "its empty parent is left"
            );
            assert!(named.exists(), "a session's own is removed");
            assert!(starting.exists(), "a starting session's is removed");
            assert!(other.exists(), "a folder of another kind is removed");
        }
    }
}
