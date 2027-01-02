//! Fleet tests of the factory.
//!
//! The factory harness: three daemons, each with its whole API, its terminals, workspaces and
//! sessions, and the factory's service, as `foundryd` runs them. Daemon 0 is the acting
//! coordinator and holds the lease; the others build and gate. What the daemons share is
//! what a fleet shares: GitHub, which here is one [`FakeTracker`] for the test, and the
//! project's repo, which is a local bare repo that is each project's `origin` and its lease
//! remote. Every age the factory measures is read on one [`FakeClock`] that the harness moves
//! on, ten times as fast as the wall clock. Each session runs the fake agent, scripted per run
//! by the test ([`Harness::script`]).
//!
//! The project's repo is `https://github.com/acme/widgets.git`, as a factory project's must
//! be. git reaches it in the bare repo through a `git` put first on `PATH` that rewrites
//! `https://github.com/` to the folder of bare repos, for every git call: the daemons' own,
//! with or without a token, and those of a session or a gate terminal. A `gh` there fails, so
//! nothing reaches GitHub. `PATH` must be set before any thread starts, so each test runs in
//! a child process of the test binary that is given its `PATH`, its `HOME` and a credential
//! helper set for the machine ([`isolated`]).

mod build;
mod codex;
mod director_council;
mod director_message;
mod director_responses;
mod failover;
mod github;
mod project_builder;
mod ruling;
mod ruling_council;
mod vims_relay;
mod workers;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use axum::response::IntoResponse;
use foundry_proto::factory::{
    AccountRecord, AccountStatus, ActingAs, FactoryBody, FactoryRecord, FactorySettings,
    FactoryStatus, HostKind, HostOptions, HostRunBody, HostSettings, IdentityKey, MachineHeld,
    Plan, PoolMode, ProjectFactory, ProjectHost, Provider, RunEvent, RunId, VimsOptions,
    VimsSettings, VimsWorkspace,
};
use foundry_proto::ids::{AccountId, MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Session, Workspace};
use foundry_proto::settings::{Limits, Project};
use foundry_proto::state::SessionState;
use foundry_proto::units::Bytes;
use foundryd::api::{self, Api};
use foundryd::clock::{Clock, FakeClock};
use foundryd::coordinator::Coordinator;
use foundryd::factory::github::{Commenting, DirectorPoster, DirectorPosting, Hiding, Poster};
use foundryd::factory::lease::Lease;
use foundryd::factory::ledger::Hide;
use foundryd::factory::messages::Message;
use foundryd::factory::status::Freshness;
use foundryd::factory::vims::admission::Asker;
use foundryd::factory::vims::relay::Relay;
use foundryd::factory::vims::{Call, FakeVims, Vims, VimsError};
use foundryd::factory::worker::{CreateWorkspace, Target, Worker, WorkerError};
use foundryd::factory::{Answering, Factory, Host, Leasing, Watched};
use foundryd::gateway::Reader;
use foundryd::git_auth::GitAuth;
use foundryd::secrets::{Edit, GATEWAY_MANAGEMENT, Secrets, SecretsError};
use foundryd::sessions::factory::{FactoryStart, SendRefused};
use foundryd::sessions::turns::TurnText;
use foundryd::sessions::{self, Sessions};
use foundryd::store::Applied;
use foundryd::terminals::Terminals;
use foundryd::workspaces::Workspaces;
use tempfile::TempDir;
use tokio::task::JoinHandle;

pub use github::FakeTracker;

use crate::test_holders::{built, close_holders};
use crate::{Daemon, Fleet, lock, ran_in_child, run_child, sample, until};

/// The project's repo on GitHub.
pub const REPO: &str = "acme/widgets";
/// The login the factory acts as.
pub const LOGIN: &str = "widget-bot";
/// Its token, held by the machines that act as it.
pub const TOKEN: &str = "ghp_FleetFactoryToken0123456789abcdefWXYZ";
/// The instructor who approves issues.
pub const INSTRUCTOR: &str = "tom";
/// What the credential helper set for the machine answers as a password.
pub const HELPER_SECRET: &str = "MachineHelperPassword0123456789qrstuv";

/// How long a test waits for a step of the factory, on the wall clock.
pub const WAIT: Duration = Duration::from_secs(120);

/// How many child processes run at once. Each runs three daemons, and the factory's limits are
/// on a clock ten times as fast as the wall clock, so a child slowed by the others sees its
/// steps take ten times as long on the factory's clock.
const AT_ONCE: usize = 6;

/// One of the [`AT_ONCE`] places a child process runs in, held until it is dropped.
struct Place;

static PLACES: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

impl Place {
    /// Waits for a free place and takes it.
    fn take() -> Place {
        let (taken, freed) = &PLACES;
        let mut taken = lock(taken);
        while *taken >= AT_ONCE {
            taken = freed.wait(taken).unwrap_or_else(PoisonError::into_inner);
        }
        *taken += 1;
        Place
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let (taken, freed) = &PLACES;
        *lock(taken) -= 1;
        freed.notify_one();
    }
}

/// The folder of bare repos `https://github.com/` stands for, in a child process.
const ORIGINS: &str = "FOUNDRY_FLEET_FACTORY_ORIGINS";

/// The default branch's `.dw/config.yml`, with `gate` as its gate commands, `provision` as its
/// provision commands and `gate_retries` retries.
pub fn config(provision: &[&str], gate: &[&str], gate_retries: u32) -> String {
    let list = |commands: &[&str]| {
        let quoted: Vec<String> = commands
            .iter()
            .map(|c| serde_json::Value::from(*c).to_string())
            .collect();
        format!("[{}]", quoted.join(", "))
    };
    format!(
        "factory:\n  instructors: [{INSTRUCTOR}]\n  base: main\n  provision: {}\n  gate: {}\n  autonomy: pr\n  limits: {{ minutes: 180, gate_retries: {gate_retries}, checks_minutes: 30, interruption_resumes: 2 }}\n",
        list(provision),
        list(gate)
    )
}

/// Runs the test `name` of this module path: in this process when it is the child started for
/// it, else in a child process of this test binary whose `PATH`, `HOME` and git config are the
/// harness's, which must pass ([`run_child`]). `name` is the test function's name.
pub fn isolated<F, Fut>(module: &str, name: &str, test: F)
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ()>,
{
    if ran_in_child(
        module,
        name,
        tokio::runtime::Builder::new_multi_thread(),
        test,
    ) {
        return;
    }
    let dir = tempfile::Builder::new()
        .prefix("ff")
        .tempdir_in("/tmp")
        .unwrap();
    let bin = dir.path().join("bin");
    let home = dir.path().join("home");
    let origins = dir.path().join("origins");
    for folder in [&bin, &home, &origins] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let real = which("git").expect("git on PATH");
    write_program(&bin.join("git"), &git_program(&real, &origins));
    write_program(
        &bin.join("gh"),
        "#!/bin/sh\necho 'gh does not reach GitHub in the fleet tests' >&2\nexit 1\n",
    );
    let gitconfig = home.join(".gitconfig");
    std::fs::write(
        &gitconfig,
        format!(
            "[credential]\n\thelper = \"!f() {{ echo username=machine; echo password={HELPER_SECRET}; }}; f\"\n"
        ),
    )
    .unwrap();
    let _place = Place::take();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    run_child(module, name, &home, &gitconfig, |child| {
        child.env(ORIGINS, &origins).env("PATH", path);
    });
}

/// `name` on `PATH`.
fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn write_program(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The `git` of the fleet tests: the real one at `real`, with `https://github.com/` rewritten
/// to `origins` and the local transport allowed where only https was. `git config` runs as
/// it is, so the rewrite is in no config a factory start reads.
fn git_program(real: &Path, origins: &Path) -> String {
    format!(
        r#"#!/bin/sh
real='{real}'
skip=0
sub=
for a do
  if [ $skip = 1 ]; then skip=0; continue; fi
  case $a in
    -C|-c|--git-dir|--work-tree|--namespace|--config-env) skip=1 ;;
    -*) ;;
    *) sub=$a; break ;;
  esac
done
if [ "$sub" = config ]; then exec "$real" "$@"; fi
if [ -n "${{GIT_ALLOW_PROTOCOL+set}}" ]; then
  GIT_ALLOW_PROTOCOL="$GIT_ALLOW_PROTOCOL:file"
  export GIT_ALLOW_PROTOCOL
fi
exec "$real" -c 'url.{origins}/.insteadOf=https://github.com/' "$@"
"#,
        real = real.display(),
        origins = origins.display(),
    )
}

/// Runs git in `dir` with an identity of its own, and answers its output.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=Fleet Test",
            "-c",
            "user.email=fleet@foundry.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The `claude` a session runs: it takes the next script the test gave for the run's issue,
/// which it reads from the branch `fac/<N>-...`, and runs it with the helpers below. With no
/// script left the agent waits. The helpers:
///
/// - `agent '<steps>'` runs the fake agent with those steps, on the session's settings;
/// - `commit <file> <text> <message>` writes the file and commits it.
///
/// `$ISSUE` is the issue's number and `$MARKS` a folder the test reads.
const SHIM: &str = r#"agent_bin=$1; scripts=$2; marks=$3; shift 3
if [ "$1" = auth ]; then exec "$agent_bin" "$@"; fi
settings=; model=
while [ $# -gt 0 ]; do
  case $1 in
    --settings) settings=$2; shift 2 ;;
    --model) model=$2; shift 2 ;;
    *) shift ;;
  esac
done
agent() {
  steps=$(mktemp "$scripts/steps.XXXXXX")
  printf '%s\n' "$1" > "$steps"
  "$agent_bin" --script "$steps" --settings "$settings" --model "$model"
}
"#;

const SHIM_RUNS: &str = r#"export GIT_AUTHOR_NAME=agent GIT_AUTHOR_EMAIL=agent@foundry.invalid
export GIT_COMMITTER_NAME=agent GIT_COMMITTER_EMAIL=agent@foundry.invalid
MARKS=$marks
commit() {
  printf '%s\n' "$2" > "$1" && git add -- "$1" && git commit -q -m "$3"
}
branch=$(git rev-parse --abbrev-ref HEAD)
ISSUE=${branch#fac/}; ISSUE=${ISSUE%%-*}
k=1
while [ -e "$scripts/$ISSUE/$k.sh" ]; do
  if mkdir "$scripts/$ISSUE/$k.taken" 2>/dev/null; then
    . "$scripts/$ISSUE/$k.sh"
    exit 0
  fi
  k=$((k+1))
done
agent '- hook: {event: SessionStart}
- wait_input'
"#;

fn shim(agent: &str) -> String {
    format!("{agent}{SHIM_RUNS}")
}

/// A secret store in memory.
#[derive(Default)]
pub struct Held {
    secrets: Mutex<BTreeMap<String, String>>,
    gateway: Mutex<Option<String>>,
}

impl Held {
    /// A store holding the project login's token, when `token`.
    fn new(token: bool) -> Arc<Self> {
        let held = Held::default();
        held.set("gateway", "unused").unwrap();
        if token {
            held.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        }
        Arc::new(held)
    }

    fn with_gateway(&self, url: &str) {
        self.set(GATEWAY_MANAGEMENT, GATEWAY_KEY).unwrap();
        *lock(&self.gateway) = Some(url.to_owned());
    }

    fn gateway(&self) -> Option<String> {
        lock(&self.gateway).clone()
    }
}

impl Secrets for Held {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        Ok(lock(&self.secrets).get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        lock(&self.secrets).insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        let mut held = lock(&self.secrets);
        if let Some(value) = edit(held.get(name).cloned()) {
            held.insert(name.to_owned(), value);
        }
        Ok(())
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Ok(lock(&self.secrets).keys().cloned().collect())
    }

    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        Ok(lock(&self.secrets).clone())
    }
}

/// A message the factory gave a session: the first of a start, or one sent.
#[derive(Clone, Debug)]
pub struct Sent {
    pub line: String,
    pub body: Option<String>,
}

impl Sent {
    /// The line and the body, as one text.
    pub fn text(&self) -> String {
        format!("{}\n{}", self.line, self.body.as_deref().unwrap_or(""))
    }
}

/// The real worker, with every message it is given kept for the test.
struct Recording {
    inner: foundryd::factory::fleet::FleetWorker,
    sent: Arc<Mutex<Vec<Sent>>>,
    reviews: Option<Arc<ruling_council::Canned>>,
}

impl Recording {
    /// Keeps `message` once the worker took it: a send the worker refused reached no one.
    fn keep(&self, message: &Message) {
        lock(&self.sent).push(Sent {
            line: message.line.clone(),
            body: message.body.clone(),
        });
    }
}

impl Worker for Recording {
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        self.inner.create(target, request)
    }

    fn start_session(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let kept = first.clone();
        let started = self.inner.start_session(workspace, start, first);
        if started.is_ok() {
            self.keep(&kept);
        }
        started
    }

    fn start_gate_session(
        &self,
        w: WorkspaceId,
        s: foundryd::sessions::factory::GateStart,
        f: Message,
    ) -> Result<SessionId, WorkerError> {
        self.inner.start_gate_session(w, s, f)
    }

    fn factory_file(
        &self,
        w: WorkspaceId,
        f: foundryd::factory::worker::FactoryFile,
        c: &str,
    ) -> Result<foundryd::factory::worker::FileRead, WorkerError> {
        if let Some(read) = self.reviews.as_ref().and_then(|canned| canned.file(f, c)) {
            return Ok(read);
        }
        self.inner.factory_file(w, f, c)
    }

    fn start_review(
        &self,
        w: WorkspaceId,
        s: foundryd::factory::worker::ReviewStart,
    ) -> Result<(), WorkerError> {
        if let Some(canned) = &self.reviews {
            canned.review(&s);
            return Ok(());
        }
        self.inner.start_review(w, s)
    }

    fn review_state(
        &self,
        w: WorkspaceId,
        c: &str,
    ) -> Result<foundryd::factory::worker::ReviewRead, WorkerError> {
        if self.reviews.is_some() {
            return Ok(foundryd::factory::worker::ReviewState::Done.into());
        }
        self.inner.review_state(w, c)
    }

    fn start_arbiter(
        &self,
        w: WorkspaceId,
        s: foundryd::factory::worker::RulingStart,
    ) -> Result<(), WorkerError> {
        if self.reviews.is_some() {
            return Ok(());
        }
        self.inner.start_arbiter(w, s)
    }

    fn arbiter_state(
        &self,
        w: WorkspaceId,
        c: &str,
    ) -> Result<foundryd::factory::worker::RulingRead, WorkerError> {
        if self.reviews.is_some() {
            return Ok(ruling_council::unsure(c));
        }
        self.inner.arbiter_state(w, c)
    }

    fn stop_arbiter(
        &self,
        w: WorkspaceId,
    ) -> Result<foundryd::factory::worker::RulingStop, WorkerError> {
        if self.reviews.is_some() {
            return Ok(foundryd::factory::worker::RulingStop::Finished);
        }
        self.inner.stop_arbiter(w)
    }

    fn start_director(
        &self,
        w: WorkspaceId,
        s: foundryd::factory::worker::DirectorStart,
    ) -> Result<(), WorkerError> {
        self.inner.start_director(w, s)
    }

    fn director_state(
        &self,
        w: WorkspaceId,
        r: &str,
        c: &str,
    ) -> Result<foundryd::factory::worker::DirectorRead, WorkerError> {
        self.inner.director_state(w, r, c)
    }

    fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        let kept = message.clone();
        let sent = self.inner.send(session, message, only_if_prompts);
        if sent.is_ok() {
            self.keep(&kept);
        }
        sent
    }

    fn resume_session(
        &self,
        session: SessionId,
        start: FactoryStart,
        first: Message,
        comment: Option<u64>,
    ) -> Result<foundryd::factory::worker::Resumed, foundryd::factory::worker::ResumeRefused> {
        self.inner.resume_session(session, start, first, comment)
    }

    fn already_resumed(
        &self,
        session: SessionId,
        run: &RunId,
    ) -> Result<Option<foundryd::factory::worker::Resumed>, foundryd::factory::worker::ResumeRefused>
    {
        self.inner.already_resumed(session, run)
    }

    fn turn(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        self.inner.turn(session, n)
    }

    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError> {
        self.inner.tail(terminal)
    }

    fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.inner.end_sessions(workspace)
    }

    fn archive(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.inner.archive(workspace)
    }

    fn advance(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.inner.advance(workspace)
    }

    fn rest(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.inner.rest(workspace)
    }

    fn wake(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.inner.wake(workspace)
    }

    fn keep(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.inner.keep(workspace)
    }
}

/// What the factory's service needs of one daemon of the harness: the daemon's own pieces,
/// with the fake GitHub in place of `gh`.
struct FleetHost {
    me: MachineId,
    coordinator: Arc<Coordinator>,
    api: Api,
    secrets: Arc<Held>,
    github: Arc<FakeTracker>,
    clock: Arc<dyn Clock>,
    data: PathBuf,
    runtime: tokio::runtime::Handle,
    sent: Arc<Mutex<Vec<Sent>>>,
    /// Vims, for a project that is on it; none otherwise.
    vims: Option<Arc<dyn Vims>>,
    reviews: Option<Arc<ruling_council::Canned>>,
}

impl FleetHost {
    fn token(&self, login: &str) -> Option<String> {
        foundryd::secrets::github_token(&*self.secrets, login)
            .ok()
            .flatten()
    }
}

impl Host for FleetHost {
    fn acting(&self) -> Answering<'_, Option<bool>> {
        Box::pin(async move {
            self.coordinator
                .acting()
                .await
                .ok()
                .map(|acting| acting == self.me)
        })
    }

    fn tracker(&self, watched: &Watched) -> Option<(Arc<dyn Commenting>, ActingAs)> {
        self.token(&watched.login)?;
        let github = self.github.of(&watched.repo);
        let director = github.clone();
        let posting = DirectorPosting::new(
            || Ok(()),
            move || Ok(director.clone() as Arc<dyn DirectorPoster>),
        );
        let ruling = github.clone();
        let mut tracker = Hiding::new(github, self.hide()).with_director_poster(posting);
        if self.reviews.is_some() {
            let poster = || {
                Ok(Poster {
                    login: LOGIN.into(),
                    token: TOKEN.into(),
                })
            };
            tracker = tracker
                .with_poster(Arc::new(poster))
                .with_arbiter_poster(Arc::new(poster))
                .with_ruling_poster(Arc::new(move |_| ruling.clone() as Arc<dyn DirectorPoster>));
        }
        Some((
            Arc::new(tracker),
            ActingAs::Login {
                login: watched.login.clone(),
            },
        ))
    }

    fn acting_login(&self, logins: &[String]) -> Result<Option<String>, String> {
        Ok(logins
            .iter()
            .find(|login| self.token(login).is_some())
            .cloned())
    }

    fn token_mark(&self, login: &str) -> Result<Option<u64>, String> {
        use std::hash::{Hash as _, Hasher as _};
        Ok(self.token(login).map(|token| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            token.hash(&mut hasher);
            hasher.finish()
        }))
    }

    fn app_to_install(&self, _: &Watched) -> Option<String> {
        None
    }

    fn app_lacks_actions(&self, _: &Watched) -> bool {
        false
    }

    fn lease(&self, watched: &Watched) -> Arc<dyn Leasing> {
        let auth = GitAuth::for_login(&*self.secrets, &watched.login, &self.data).ok();
        Arc::new(Lease::new(
            watched.project,
            watched.remote_url(),
            auth,
            self.clock.clone(),
            self.me,
            self.data.join("leases").join(watched.project.to_string()),
        ))
    }

    fn worker(&self) -> Arc<dyn Worker> {
        Arc::new(Recording {
            inner: foundryd::factory::fleet::FleetWorker::new(
                foundryd::api::factory::reach(&self.api),
                self.runtime.clone(),
            ),
            sent: self.sent.clone(),
            reviews: self.reviews.clone(),
        })
    }

    fn vims(&self) -> Option<Arc<dyn Vims>> {
        self.vims.clone()
    }

    fn asker(&self) -> Option<Asker> {
        Some(foundryd::api::factory::room_asker(
            self.api.peers.clone(),
            self.coordinator.clone(),
            self.runtime.clone(),
        ))
    }

    fn grant_room(&self, now: Duration) {
        foundryd::factory::grant_room(
            &self.api.store,
            &*self.coordinator,
            self.vims.as_deref(),
            now,
        );
    }

    fn drop_room(&self) {
        self.coordinator.drop_room();
    }

    fn online(&self) -> BTreeSet<MachineId> {
        self.api.peers.online()
    }

    fn bot(&self, _: &str) -> Option<String> {
        None
    }
    fn hide(&self) -> Hide {
        let secrets = self.secrets.clone();
        Arc::new(move |text: &str| foundryd::secrets::hide_known(text, &*secrets))
    }
}

/// One daemon's API, sessions and factory service, beside its store and peers in the fleet.
pub struct Machine {
    data: TempDir,
    servers: Vec<JoinHandle<()>>,
    _home: TempDir,
    api: Api,
}

impl Drop for Machine {
    fn drop(&mut self) {
        for server in &self.servers {
            server.abort();
        }
        close_holders(&self.data, "terminals");
    }
}

/// What a test can change of the harness it starts.
pub struct Options {
    /// The machines that hold the project login's token and the skill, so may build and gate.
    /// The coordinator, machine 0, holds the token and not the skill, so builds nothing.
    pub builders: Vec<usize>,
    /// Runs that hold a slot at once.
    pub max_runs: u32,
    /// The default branch's `.dw/config.yml`, with `{marks}` standing for [`Harness::marks`].
    pub config: String,
    pub vims: Option<Arc<FakeVims>>,
    /// Values the coordinator's secret store holds besides the project login's token, which
    /// the factory must hide wherever it writes or sends text.
    pub known_secrets: Vec<String>,
    pub gateway: Option<Arc<Gateway>>,
    pub persona: Option<Persona>,
    pub codex: bool,
    pub reviews: Option<Arc<ruling_council::Canned>>,
}

#[derive(Clone, Copy, Debug)]
pub enum Persona {
    Pa,
    Pb,
}

impl Persona {
    fn email(self) -> &'static str {
        match self {
            Persona::Pa => "pa@example.com",
            Persona::Pb => "pb@example.com",
        }
    }

    fn org_id(self) -> &'static str {
        match self {
            Persona::Pa => "6f1c2a3e-6b1d-4c39-9d0e-0a5f3c7b2d11",
            Persona::Pb => "9b4e7d20-3a8f-4f6c-b2e1-5c0d9a7e4f22",
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Persona::Pa => "pa",
            Persona::Pb => "pb",
        }
    }

    pub fn identity(self) -> IdentityKey {
        IdentityKey::new(self.org_id(), self.email())
    }

    fn status(self) -> serde_json::Value {
        match self {
            Persona::Pa => serde_json::json!({
                "loggedIn": true,
                "authMethod": "claude.ai",
                "email": self.email(),
                "orgId": self.org_id(),
                "subscriptionType": "max",
            }),
            Persona::Pb => serde_json::json!({
                "loggedIn": true,
                "authMethod": "console",
                "email": self.email(),
                "orgId": self.org_id(),
            }),
        }
    }

    fn sign_in(self, me: MachineId, store: &Mutex<foundryd::store::Store>, home: &Path) {
        let directory = home.join("accounts").join(self.folder());
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("fake-auth-status.json"),
            self.status().to_string(),
        )
        .unwrap();
        lock(store)
            .write_own_factory(
                me,
                FactoryBody::Account(AccountRecord {
                    kind: foundry_proto::factory::AccountKind::Subscription,
                    id: AccountId::random(),
                    owner: me,
                    provider: Provider::Claude,
                    identity: self.identity(),
                    email: self.email().into(),
                    plan: Plan::default(),
                    directory: directory.display().to_string(),
                    default_login: false,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed: false,
                }),
            )
            .unwrap();
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            builders: vec![1, 2],
            max_runs: 3,
            config: config(&[], &["test -f feature.txt"], 2),
            vims: None,
            known_secrets: Vec::new(),
            gateway: None,
            persona: None,
            codex: false,
            reviews: None,
        }
    }
}

const GATEWAY_KEY: &str = "fleet-gateway-management-key-0123456789";

pub struct Gateway {
    pub url: String,
    cooling: Arc<AtomicBool>,
    server: JoinHandle<()>,
}

impl Gateway {
    pub async fn start(cooling: bool) -> Arc<Gateway> {
        let flag = Arc::new(AtomicBool::new(cooling));
        let answering = flag.clone();
        let app = axum::Router::new().route(
            "/v0/management/auth-files",
            axum::routing::get(move |headers: axum::http::HeaderMap| {
                let cooling = answering.clone();
                async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                    if auth != Some(&format!("Bearer {GATEWAY_KEY}")) {
                        return axum::http::StatusCode::UNAUTHORIZED.into_response();
                    }
                    let cooldowns = if cooling.load(Ordering::SeqCst) {
                        serde_json::json!([{
                            "scope": "credential",
                            "reason": "quota",
                            "retry_at": "2026-11-20T13:00:00Z",
                            "remaining_seconds": 600
                        }])
                    } else {
                        serde_json::json!([])
                    };
                    axum::Json(serde_json::json!({
                        "files": [{ "name": "claude-a.json", "disabled": false, "cooldowns": cooldowns }]
                    }))
                    .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Arc::new(Gateway {
            url,
            cooling: flag,
            server,
        })
    }

    pub fn cooling_down(&self, cooling: bool) {
        self.cooling.store(cooling, Ordering::SeqCst);
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// The project's host setting when it is on Vims: template `widgets`, as the project's login.
fn vims_host() -> ProjectHost {
    ProjectHost {
        on: true,
        paused: false,
        login: LOGIN.into(),
        options: HostOptions::Vims(VimsOptions {
            template: "widgets".into(),
            gate_template: String::new(),
        }),
    }
}

fn vims_login(settings: &foundry_proto::settings::SharedSettings) -> Option<&str> {
    match settings.host.get(&HostKind::Vims) {
        Some(HostSettings::Vims(vims)) => Some(vims.login.as_str()),
        None => None,
    }
}

/// A `Vims` that passes every call to the fake and keeps, for each call that carries a key, the
/// workspace the coordinator's `host_run` record held at that moment, which is the proof that
/// a call is sent after the record of it is written.
pub struct Watching {
    inner: Arc<FakeVims>,
    store: Arc<Mutex<foundryd::store::Store>>,
    seen: Mutex<Vec<(Call, Option<VimsWorkspace>)>>,
    asked: Mutex<Vec<FactoryStatus>>,
}

impl Watching {
    /// The calls that carried a key, in order, with the record each found.
    pub fn changing(&self) -> Vec<(Call, Option<VimsWorkspace>)> {
        lock(&self.seen).clone()
    }

    /// Every call made, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.inner.calls()
    }

    pub fn statuses_at_sign_in(&self) -> Vec<FactoryStatus> {
        lock(&self.asked).clone()
    }
}

impl Vims for Watching {
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        if call.command() == "github" {
            let held = holding_statuses(&lock(&self.store));
            lock(&self.asked).extend(held);
        }
        if call.key().is_some() {
            let held = lock(&self.store).host_runs(REPO).unwrap_or_default();
            let entry = held.into_iter().find_map(|h| {
                let HostRunBody::Vims(vims) = h.body;
                vims.workspaces.into_iter().next()
            });
            lock(&self.seen).push((call.clone(), entry));
        }
        self.inner.call(call)
    }
}

pub fn holding_statuses(store: &foundryd::store::Store) -> Vec<FactoryStatus> {
    let Ok(settings) = store.settings() else {
        return Vec::new();
    };
    settings
        .project_host
        .keys()
        .flat_map(|project| store.statuses(*project).unwrap_or_default())
        .map(|(_, status)| status)
        .filter(|status| status.holds)
        .collect()
}

/// The factory harness: see the module's words.
pub struct Harness {
    pub fleet: Fleet,
    /// What each daemon runs beside its store and peers, kept for the harness's life.
    machines: Vec<Machine>,
    pub github: Arc<FakeTracker>,
    pub clock: Arc<FakeClock>,
    /// What Vims was asked, when the project is on it.
    pub vims: Option<Arc<Watching>>,
    /// The bare repo that is the project's `origin`.
    pub origin: PathBuf,
    /// A clone of `origin` the test commits from, as a person would.
    pub work: PathBuf,
    /// A folder a session's script or a gate command writes into for the test to read.
    pub marks: PathBuf,
    scripts: PathBuf,
    /// Every message the factory gave a session, on any machine, in order.
    sent: Arc<Mutex<Vec<Sent>>>,
    ticker: JoinHandle<()>,
    _dir: TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.ticker.abort();
    }
}

impl Harness {
    /// Starts the harness with `options`, in a child process [`isolated`] started.
    pub async fn start(options: Options) -> Harness {
        let origins = PathBuf::from(std::env::var_os(ORIGINS).expect("run through `isolated`"));
        let dir = tempfile::Builder::new()
            .prefix("fh")
            .tempdir_in("/tmp")
            .unwrap();
        let (scripts, marks, work) = (
            dir.path().join("scripts"),
            dir.path().join("marks"),
            dir.path().join("work"),
        );
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(&marks).unwrap();
        let (owner, name) = REPO.split_once('/').unwrap();
        std::fs::create_dir_all(origins.join(owner)).unwrap();
        let origin = origins.join(owner).join(format!("{name}.git"));
        git(
            &origins.join(owner),
            &["init", "-q", "--bare", &format!("{name}.git")],
        );
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                &format!("https://github.com/{REPO}.git"),
                "work",
            ],
        );
        std::fs::write(work.join("README"), "widgets\n").unwrap();
        std::fs::create_dir_all(work.join(".dw")).unwrap();
        let config = options
            .config
            .replace("{marks}", &marks.display().to_string());
        std::fs::write(work.join(".dw/config.yml"), config).unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "first"]);
        git(&work, &["push", "-q", "origin", "HEAD:main"]);

        let github = Arc::new(FakeTracker::new(REPO, LOGIN, origin.clone()));
        let clock = Arc::new(FakeClock::new());
        let sent: Arc<Mutex<Vec<Sent>>> = Arc::default();
        let fleet = Fleet::start_coordinated(3);
        let project = ProjectId::random();
        // The coordinators edit the settings too as they start, so the project and the
        // factory settings are laid over the newest copy any daemon holds, again until every
        // daemon holds them.
        let factory = FactorySettings {
            poll_seconds: 10,
            feedback_seconds: 10,
            max_runs: options.max_runs,
            max_gates: 2,
            model: "test-model".into(),
            effort: "high".into(),
            ..FactorySettings::default()
        };
        let on = ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            paused: false,
            ..Default::default()
        };
        let limits = Limits {
            max_sessions: 4,
            max_load_per_core: 100.0,
            min_free_disk: Bytes(0),
        };
        let ids: Vec<MachineId> = fleet.daemons.iter().map(|d| d.id).collect();
        let on_vims = options.vims.is_some();
        let holds = |settings: &foundry_proto::settings::SharedSettings| {
            settings.projects.iter().any(|p| p.id == project)
                && settings.project_factory.get(&project) == Some(&on)
                && (!on_vims
                    || (settings.project_host.get(&project) == Some(&vims_host())
                        && vims_login(settings) == Some(LOGIN)))
                && settings.factory.as_ref() == Some(&factory)
                && ids
                    .iter()
                    .all(|id| settings.limits.get(id) == Some(&limits))
        };
        until(WAIT, "every daemon holds the project", || {
            let held: Vec<_> = fleet.daemons.iter().map(Daemon::settings).collect();
            if held.iter().all(holds) {
                return true;
            }
            let mut settings = held.into_iter().max_by_key(|s| s.seq).unwrap();
            settings.seq += 1;
            if !settings.projects.iter().any(|p| p.id == project) {
                settings.projects.push(Project {
                    id: project,
                    name: "widgets".into(),
                    repo: format!("https://github.com/{REPO}.git"),
                    login: None,
                });
            }
            if on_vims {
                settings.project_host.insert(project, vims_host());
                let mut vims = match settings.host.get(&HostKind::Vims) {
                    Some(HostSettings::Vims(vims)) => vims.clone(),
                    None => VimsSettings::default(),
                };
                vims.login = LOGIN.into();
                settings
                    .host
                    .insert(HostKind::Vims, HostSettings::Vims(vims));
            }
            settings.project_factory.insert(project, on.clone());
            settings.factory = Some(factory.clone());
            for id in &ids {
                settings.limits.insert(*id, limits.clone());
            }
            for daemon in &fleet.daemons {
                lock(&daemon.store)
                    .apply_settings(settings.clone())
                    .unwrap();
            }
            false
        })
        .await;
        let watching = options.vims.clone().map(|fake| {
            Arc::new(Watching {
                inner: fake,
                store: fleet.daemons[0].store.clone(),
                seen: Mutex::default(),
                asked: Mutex::default(),
            })
        });
        let mut machines = Vec::new();
        for (i, daemon) in fleet.daemons.iter().enumerate() {
            let builds = options.builders.contains(&i);
            let held = Held::new(i == 0 || builds);
            if let Some(gateway) = &options.gateway {
                held.with_gateway(&gateway.url);
            }
            if i == 0 {
                for (n, value) in options.known_secrets.iter().enumerate() {
                    held.set(&format!("github:known-{n}"), value).unwrap();
                }
            }
            let machine = Machine::launch(
                daemon,
                held,
                &scripts,
                &marks,
                github.clone(),
                clock.clone(),
                sent.clone(),
                None,
                watching.clone().map(|w| w as Arc<dyn Vims>),
                options.persona.filter(|_| builds),
                options.codex && builds,
                options.reviews.clone(),
            )
            .await;
            write_held_with(
                daemon,
                i == 0 || builds,
                builds && !on_vims,
                options.codex && builds,
            );
            daemon.write(sample(0));
            machines.push(machine);
        }
        until(WAIT, "every daemon hears every other", || {
            fleet.daemons.iter().all(|d| {
                ids.iter()
                    .all(|id| *id == d.id || d.peers.online().contains(id))
            })
        })
        .await;
        let ticking = clock.clone();
        let ticker = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                ticking.advance(Duration::from_millis(500));
            }
        });
        Harness {
            fleet,
            machines,
            github,
            clock,
            vims: watching,
            origin,
            work,
            marks,
            scripts,
            sent,
            ticker,
            _dir: dir,
        }
    }

    /// The next session of issue `issue` runs `script`, a shell script with the helpers
    /// [`SHIM`] names.
    pub fn script(&self, issue: u64, script: &str) {
        self.script_at(&issue.to_string(), script);
    }

    fn script_at(&self, key: &str, script: &str) {
        let dir = self.scripts.join(key);
        std::fs::create_dir_all(&dir).unwrap();
        let k = (1..)
            .find(|k| !dir.join(format!("{k}.sh")).exists())
            .unwrap();
        // Whole or not there: a session may look for it at any time.
        let partial = dir.join(format!("{k}.partial"));
        std::fs::write(&partial, script).unwrap();
        std::fs::rename(partial, dir.join(format!("{k}.sh"))).unwrap();
    }

    /// Opens issue `number` and has the instructor label it `factory:ready`.
    pub fn ready(&self, number: u64, title: &str) {
        self.github.issue(number, title, "Make the widgets better.");
        self.github.label(number, "factory:ready", INSTRUCTOR);
    }

    /// The factory labels issue `number` has.
    pub fn state(&self, number: u64) -> BTreeSet<String> {
        github::factory_labels(&self.github.labels(number))
    }

    /// Waits until issue `number` has only `label` of the factory's labels.
    pub async fn reaches(&self, number: u64, label: &str) {
        eprintln!("fleet: waiting for #{number} to reach {label}");
        let want = BTreeSet::from([label.to_owned()]);
        let mut said = BTreeSet::new();
        let start = tokio::time::Instant::now();
        loop {
            let now = self.state(number);
            if now == want {
                return;
            }
            if now != said {
                eprintln!("fleet: #{number} is {now:?}");
                said = now;
            }
            assert!(
                start.elapsed() <= WAIT,
                "issue #{number} reaches {label}: not done within {WAIT:?}; it is {said:?}, with the comments {:#?}",
                self.github.comments_on(number)
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The factory's clock now.
    pub fn clock_now(&self) -> Duration {
        self.clock.now()
    }

    /// Makes `edit` to the settings, laid over the newest settings any daemon holds, again
    /// until every daemon holds settings that `edit` leaves as they are.
    pub async fn edit_settings(&self, edit: impl Fn(&mut foundry_proto::settings::SharedSettings)) {
        let holds = |settings: &foundry_proto::settings::SharedSettings| {
            let mut edited = settings.clone();
            edit(&mut edited);
            edited == *settings
        };
        until(WAIT, "every daemon holds the edited settings", || {
            let held: Vec<_> = self.fleet.daemons.iter().map(Daemon::settings).collect();
            if held.iter().all(holds) {
                return true;
            }
            let mut settings = held.into_iter().max_by_key(|s| s.seq).unwrap();
            settings.seq += 1;
            edit(&mut settings);
            for daemon in &self.fleet.daemons {
                lock(&daemon.store)
                    .apply_settings(settings.clone())
                    .unwrap();
            }
            false
        })
        .await;
    }

    /// Why a status the daemons hold says ready issue `issue` waits, if one does.
    pub fn waiting(&self, issue: u64) -> Option<String> {
        self.fleet.daemons.iter().find_map(|daemon| {
            let store = lock(&daemon.store);
            let settings = store.settings().ok()?;
            settings.project_host.keys().find_map(|project| {
                store
                    .statuses(*project)
                    .unwrap_or_default()
                    .into_iter()
                    .find_map(|(_, status)| {
                        status
                            .ready
                            .into_iter()
                            .find(|waiting| waiting.issue == issue)
                            .map(|waiting| waiting.reason)
                    })
            })
        })
    }

    pub fn waiting_in_fleet(&self, issue: u64) -> Option<String> {
        self.fleet.daemons.iter().find_map(|daemon| {
            let store = lock(&daemon.store);
            let settings = store.settings().ok()?;
            settings.project_factory.keys().find_map(|project| {
                store
                    .statuses(*project)
                    .unwrap_or_default()
                    .into_iter()
                    .find_map(|(_, status)| {
                        status
                            .ready
                            .into_iter()
                            .find(|waiting| waiting.issue == issue)
                            .map(|waiting| waiting.reason)
                    })
            })
        })
    }

    /// Every message the factory gave a session so far.
    pub fn sent(&self) -> Vec<Sent> {
        lock(&self.sent).clone()
    }

    /// The events of attempt `attempt` of issue `issue`, in order, as the coordinator holds them.
    pub fn events(&self, issue: u64, attempt: u32) -> Vec<RunEvent> {
        let run = RunId::new(REPO, issue, attempt).unwrap();
        lock(&self.fleet.daemons[0].store).run_events(&run).unwrap()
    }

    /// Every workspace record named `name` that any daemon holds, archived ones too.
    pub fn workspaces_named(&self, name: &str) -> Vec<Record<Workspace>> {
        let mut found: BTreeMap<WorkspaceId, Record<Workspace>> = BTreeMap::new();
        for daemon in &self.fleet.daemons {
            for record in all(daemon) {
                if let AnyRecord::Workspace(w) = record
                    && w.body.name == name
                {
                    let newer = found
                        .get(&w.body.id)
                        .is_none_or(|held| held.version < w.version);
                    if newer {
                        found.insert(w.body.id, w);
                    }
                }
            }
        }
        found.into_values().collect()
    }

    /// Every session record of `workspace` that any daemon holds, the newest of each.
    pub fn sessions_in(&self, workspace: WorkspaceId) -> Vec<Record<Session>> {
        let mut found: BTreeMap<SessionId, Record<Session>> = BTreeMap::new();
        for daemon in &self.fleet.daemons {
            for record in all(daemon) {
                if let AnyRecord::Session(s) = record
                    && s.body.workspace == workspace
                {
                    let newer = found
                        .get(&s.body.id)
                        .is_none_or(|held| held.version < s.version);
                    if newer {
                        found.insert(s.body.id, s);
                    }
                }
            }
        }
        found.into_values().collect()
    }

    /// The machine that owns the workspace named `name`, the first one made.
    pub fn owner_of(&self, name: &str) -> Option<MachineId> {
        self.workspaces_named(name).first().map(|w| w.owner)
    }

    /// Waits until a workspace named `name` is made, and answers it.
    pub async fn made(&self, name: &str) -> Record<Workspace> {
        eprintln!("fleet: waiting for {name} to be made");
        until(WAIT, &format!("a workspace named {name} is made"), || {
            !self.workspaces_named(name).is_empty()
        })
        .await;
        self.workspaces_named(name).remove(0)
    }

    /// Commits `file` with `text` on branch `branch` of `origin`, as a person would, and
    /// answers the commit's id.
    pub fn push_to(&self, branch: &str, file: &str, text: &str) -> String {
        eprintln!("fleet: pushing {file} to {branch}");
        git(&self.work, &["fetch", "-q", "origin"]);
        git(
            &self.work,
            &["checkout", "-q", "-B", branch, &format!("origin/{branch}")],
        );
        std::fs::write(self.work.join(file), text).unwrap();
        git(&self.work, &["add", "--", file]);
        git(&self.work, &["commit", "-q", "-m", &format!("edit {file}")]);
        git(
            &self.work,
            &["push", "-q", "origin", &format!("HEAD:{branch}")],
        );
        git(&self.work, &["rev-parse", "HEAD"])
    }

    /// Asserts that the fake GitHub was asked nothing it does not know.
    pub fn no_unknown_calls(&self) {
        assert_eq!(self.github.unknown(), Vec::<String>::new());
    }
}

/// Whether `session` is live: not ended, failed or deleted.
pub fn live(session: &Record<Session>) -> bool {
    !session.deleted
        && !matches!(
            session.body.state,
            SessionState::Finished | SessionState::Failed
        )
}

impl Harness {
    pub fn worker(&self, i: usize) -> foundryd::factory::fleet::FleetWorker {
        foundryd::factory::fleet::FleetWorker::new(
            foundryd::api::factory::reach(&self.machines[i].api),
            tokio::runtime::Handle::current(),
        )
    }
}

/// Every record `daemon` holds, from every owner.
fn all(daemon: &Daemon) -> Vec<AnyRecord> {
    let store = lock(&daemon.store);
    let owners: Vec<MachineId> = store.versions().unwrap().into_keys().collect();
    owners
        .into_iter()
        .flat_map(|owner| store.since(owner, 0).unwrap())
        .collect()
}

/// Writes `daemon`'s [`MachineHeld`]: the project's login when it holds its `token`, and the
/// skill when it `builds`.
fn write_held(daemon: &Daemon, token: bool, builds: bool) {
    write_held_with(daemon, token, builds, false);
}

fn write_held_with(daemon: &Daemon, token: bool, builds: bool, codex: bool) {
    let mut store = lock(&daemon.store);
    let version = store.own_next_factory_version().unwrap();
    let record = FactoryRecord {
        owner: daemon.id,
        version,
        body: FactoryBody::Held(MachineHeld {
            logins: if token {
                vec![LOGIN.into()]
            } else {
                Vec::new()
            },
            skill: builds,
            sandbox: Some(true),
            agents: codex.then(codex::held).into_iter().collect(),
            ..Default::default()
        }),
    };
    assert_eq!(
        store.apply_factory(&record, daemon.id).unwrap(),
        Applied::Stored
    );
}

impl Machine {
    /// The API, sessions and factory service of `daemon`, holding `secrets`, beside the cut-off,
    /// as `foundryd` runs them. `earlier` is the data folder and home a daemon before it used,
    /// for a restart: its terminals are reattached, its workspaces swept and its sessions
    /// adopted before anything is served, in `foundryd`'s order.
    #[allow(clippy::too_many_arguments)]
    async fn start(
        daemon: &Daemon,
        secrets: Arc<Held>,
        scripts: &Path,
        marks: &Path,
        github: Arc<FakeTracker>,
        clock: Arc<FakeClock>,
        sent: Arc<Mutex<Vec<Sent>>>,
        earlier: Option<(TempDir, TempDir)>,
        vims: Option<Arc<dyn Vims>>,
    ) -> Machine {
        Self::launch(
            daemon, secrets, scripts, marks, github, clock, sent, earlier, vims, None, false, None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch(
        daemon: &Daemon,
        secrets: Arc<Held>,
        scripts: &Path,
        marks: &Path,
        github: Arc<FakeTracker>,
        clock: Arc<FakeClock>,
        sent: Arc<Mutex<Vec<Sent>>>,
        earlier: Option<(TempDir, TempDir)>,
        vims: Option<Arc<dyn Vims>>,
        persona: Option<Persona>,
        codex: bool,
        reviews: Option<Arc<ruling_council::Canned>>,
    ) -> Machine {
        let (me, store, peers) = (daemon.id, daemon.store.clone(), daemon.peers.clone());
        let restarted = earlier.is_some();
        let (data, home) = earlier.unwrap_or_else(|| {
            // A Unix socket path is at most about 100 bytes.
            let data = tempfile::Builder::new()
                .prefix("fm")
                .tempdir_in("/tmp")
                .unwrap();
            (data, tempfile::tempdir().unwrap())
        });
        let agent = built("foundry-fake-agent");
        let claude: Vec<String> = [
            "sh".into(),
            "-c".into(),
            shim(SHIM),
            "sh".into(),
            agent.display().to_string(),
            scripts.display().to_string(),
            marks.display().to_string(),
        ]
        .to_vec();
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            data.path(),
            built("foundry-holder"),
        ));
        if restarted {
            terminals.reattach_all().await.unwrap();
        }
        let held: Arc<dyn Secrets> = secrets.clone();
        let workspaces = Arc::new(
            Workspaces::new(me, store.clone(), data.path(), terminals.clone())
                .with_secrets(held.clone()),
        );
        if restarted {
            workspaces.sweep().await.unwrap();
        }
        let hooks = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sessions = Arc::new(
            Sessions::new(
                me,
                store.clone(),
                terminals.clone(),
                data.path(),
                sessions::Config {
                    codex: if codex {
                        codex::command(&agent, scripts, marks)
                    } else {
                        vec!["codex".into()]
                    },
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: if codex {
                        built("foundryd")
                    } else {
                        "foundryd".into()
                    },
                    claude,
                    claude_json: home.path().join(".claude.json"),
                    hook_port: hooks.local_addr().unwrap().port(),
                    gateway_url: match persona {
                        Some(_) => None,
                        None => Some("http://127.0.0.1:9/gateway".into()),
                    },
                    sandbox: None,
                },
            )
            .with_secrets(held),
        );
        if codex {
            sessions.login().hold(me, store.clone(), None);
            sessions
                .login()
                .set_codex(codex::command(&agent, scripts, marks));
            codex::sign_in(me, &store, &secrets, home.path());
        }
        if let Some(persona) = persona {
            sessions.login().hold(
                me,
                store.clone(),
                foundryd::claude_auth::default_location(None, Some(home.path().into())),
            );
            persona.sign_in(me, &store, home.path());
        }
        if restarted {
            sessions.adopt().await;
        }
        let hook_router = sessions.router();
        let mut api = Api::new(
            store,
            peers.clone(),
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
        let relay = vims.clone().map(|vims| {
            let secrets = secrets.clone();
            let hide: Hide =
                Arc::new(move |text: &str| foundryd::secrets::hide_known(text, &*secrets));
            Arc::new(Relay::new(
                me,
                daemon.store.clone(),
                data.path().join("relay"),
                clock.clone(),
                Box::new(move || Some(vims.clone())),
                None,
                hide,
            ))
        });
        api.secrets = Some(secrets.clone());
        api.relay = relay.clone();
        if let Some(relay) = &relay {
            peers.serve_relay(relay.clone());
        }
        let listener = api::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        peers.serve_calls(addr, foundryd::api::carries);
        let freshness = Arc::new(Freshness::new(clock.clone()));
        peers.hear_statuses(freshness.clone());
        let host = Arc::new(FleetHost {
            me,
            coordinator: daemon.coordinator(),
            api: api.clone(),
            secrets: secrets.clone(),
            github,
            clock: clock.clone(),
            data: data.path().to_path_buf(),
            runtime: tokio::runtime::Handle::current(),
            sent,
            vims,
            reviews,
        });
        let clock = clock as Arc<dyn Clock>;
        let factory = Factory::new(
            daemon.store.clone(),
            me,
            host,
            freshness.clone(),
            clock.clone(),
        )
        .with_skills(foundryd::skills::hub::path(std::env::var_os("HOME")).unwrap());
        let factory = match &relay {
            Some(relay) => factory.with_relay(relay.clone()),
            None => factory,
        };
        let reader = secrets.gateway().map(|url| {
            let secrets: Arc<dyn Secrets> = secrets.clone();
            Arc::new(Reader::new(Some(url), secrets).with_clock(clock.clone()))
        });
        let factory = match &reader {
            Some(reader) => factory.with_pool(reader.clone()),
            None => factory,
        };
        let (placing, served) = (api.clone(), api.clone());
        let mut servers = vec![
            tokio::spawn(placing.place_waiting()),
            tokio::spawn(async move {
                axum::serve(
                    hooks,
                    hook_router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                .unwrap();
            }),
            tokio::spawn(async move {
                axum::serve(listener, api::router(served)).await.unwrap();
            }),
            tokio::spawn(factory.serve()),
            tokio::spawn(foundryd::factory::cutoff::run(
                daemon.store.clone(),
                me,
                api.sessions.clone(),
                freshness,
                clock,
            )),
        ];
        if let Some(relay) = relay {
            servers.push(tokio::spawn(relay.run()));
        }
        if let Some(reader) = reader {
            servers.push(tokio::spawn(async move {
                loop {
                    reader.read_once().await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }));
        }
        Machine {
            data,
            servers,
            _home: home,
            api,
        }
    }
}

#[test]
fn a_bulk_issue_waits_while_every_account_cools_down_and_is_claimed_once_one_is_free() {
    isolated(
        module_path!(),
        "a_bulk_issue_waits_while_every_account_cools_down_and_is_claimed_once_one_is_free",
        || async {
            let gateway = Gateway::start(true).await;
            let h = Harness::start(Options {
                gateway: Some(gateway.clone()),
                ..Options::default()
            })
            .await;
            h.edit_settings(|settings| {
                if let Some(factory) = settings.factory.as_mut() {
                    factory.pool = PoolMode::DeferBulk;
                }
            })
            .await;
            h.script(
                30,
                "agent '- hook: {event: SessionStart}\n- wait_prompt\n- wait_input'\n",
            );
            h.ready(30, "Make the widgets slower");

            until(WAIT, "the issue waits on the pool", || {
                h.waiting_in_fleet(30)
                    .is_some_and(|why| why.starts_with("the model pool is spent"))
            })
            .await;
            for _ in 0..8 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert_eq!(
                    h.state(30),
                    BTreeSet::from(["factory:ready".to_owned()]),
                    "{:#?}",
                    h.github.comments_on(30)
                );
            }
            assert!(h.github.comments_on(30).is_empty());

            gateway.cooling_down(false);
            until(WAIT, "the issue is claimed", || {
                !h.state(30).contains("factory:ready")
            })
            .await;
        },
    );
}
