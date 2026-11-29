//! The Vims host's worker, and the view of Vims a pass reads (P2c, "How a run maps").
//!
//! [`VimsWorker`] makes a run's build workspace in Vims and sets it up one keyed step per pass.
//! `create` writes the run's `host_run` record, then sends `vims new <source key>`; `advance`,
//! which the run calls each pass, reads the step under way with `vims operation show` and, once
//! it has finished, writes the next step's attempt into the record and sends it: `fetch`,
//! `checkout`, then each `provision` command. No pass waits on a workspace, and a call that
//! gets no answer within 30 seconds has failed for that pass: the next pass looks the step up
//! by its key, and sends it again only when Vims never took it.
//!
//! What this holder knows is [`VimsState`], in memory. After a restart it is empty and
//! everything is found again from the `host_run` record, which names the attempt each step is
//! on, and from the keys, which Vims keeps. A step is never sent twice: the record is written
//! before a call, so a holder that dies after Vims took the call finds it by its key, and one
//! that dies before sends it once.
//!
//! [`VimsView`] is what the pass reads of Vims, once: whether `vims` answers, how long it has
//! not, the workspaces the `host_run` records hold, and how each one's setup stands.
//!
//! Turns, the gate's workspace, rest, wake, keep, archive and removal are other issues' (#362,
//! #363, #361); their calls answer as the doc of each says.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, HostKind, HostRun, HostRunBody, RunId, VimsOptions, VimsRun,
    VimsWorkspace,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{Record, Workspace};
use foundry_proto::state::TerminalState;

use super::ids::{session_id, setup_terminal, workspace_id};
use super::{Egress, Exec, OpState, Operation, Role, Step, Vims, VimsError, key};
use crate::factory::github::read::{is_branch_path, is_plain_ref_name};
use crate::factory::github::{OtherKind, Tracker, TrackerError};
use crate::factory::messages::Message;
use crate::factory::worker::{CreateWorkspace, Guard, HostWorker, Target, Worker, WorkerError};
use crate::factory::{config, github_repo, text};
use crate::sessions::factory::{FactoryStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::{Applied, Store, StoreError};
use crate::workspaces::Checkout;

/// The error code Vims gives a command that ran past its limit, which is P2's timed-out command.
pub const HOST_COMMAND_TIMEOUT: &str = "HOST_COMMAND_TIMEOUT";

/// How long a setup command may run, in seconds.
pub const COMMAND_SECONDS: u64 = 1800;

/// The exit code of a command stopped at its limit, as P1's setup terminal exits with one.
const TIMED_OUT: i32 = 124;

/// What this holder knows of one workspace's setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupState {
    /// Steps remain, or the one under way has not finished.
    Running,
    /// Every step finished well.
    Done,
    /// A command ran and failed: a result, never run again. `code` is its exit code, `124` for
    /// one past its limit. `output` is its logs through P2's comment rule.
    Failed { code: Option<i32>, output: String },
    /// The outcome of a step cannot be told, and nothing more is sent.
    Unknown { reason: String },
}

/// What a holder keeps in memory for the life of the factory service: since when `vims` has not
/// answered, and for each workspace how its setup stands, the operation of each key it has seen
/// taken and the path of its checkout. Nothing here is the only note of anything: after a
/// restart it is empty and the record and the keys give it all again.
#[derive(Debug, Default)]
pub struct VimsState {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    silent_since: Option<Duration>,
    workspaces: HashMap<WorkspaceId, Known>,
}

#[derive(Debug, Default)]
struct Known {
    setup: Option<SetupState>,
    ops: HashMap<String, String>,
    checkout: Option<String>,
}

impl VimsState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes whether `vims` answered at `now` on the sleep-counting clock, and says how long it
    /// has not: zero while it does, and counted from the first look that found it silent.
    fn heard(&self, answering: bool, now: Duration) -> Duration {
        let mut inner = self.lock();
        if answering {
            inner.silent_since = None;
            return Duration::ZERO;
        }
        let since = *inner.silent_since.get_or_insert(now);
        now.saturating_sub(since)
    }

    /// How `workspace`'s setup stands, as this holder knows it.
    pub fn setup(&self, workspace: WorkspaceId) -> SetupState {
        let inner = self.lock();
        inner
            .workspaces
            .get(&workspace)
            .and_then(|known| known.setup.clone())
            .unwrap_or(SetupState::Running)
    }

    fn set_setup(&self, workspace: WorkspaceId, setup: SetupState) {
        self.lock().workspaces.entry(workspace).or_default().setup = Some(setup);
    }

    /// Keeps the operation `operation` as the one Vims took for `key`.
    pub fn keep_op(&self, workspace: WorkspaceId, key: &str, operation: &str) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .ops
            .insert(key.to_owned(), operation.to_owned());
    }

    fn op(&self, workspace: WorkspaceId, key: &str) -> Option<String> {
        self.lock()
            .workspaces
            .get(&workspace)?
            .ops
            .get(key)
            .cloned()
    }

    fn checkout(&self, workspace: WorkspaceId) -> Option<String> {
        self.lock().workspaces.get(&workspace)?.checkout.clone()
    }

    fn keep_checkout(&self, workspace: WorkspaceId, path: &str) {
        self.lock()
            .workspaces
            .entry(workspace)
            .or_default()
            .checkout = Some(path.to_owned());
    }
}

/// How a setup reads as a terminal: the run waits while it runs, and reads an exit code when it
/// ends. A command past its limit has no exit code of its own and reads as 124; a failure with
/// none otherwise reads as 1, and an unknown outcome as an exit with no code, which the run
/// takes as a failed setup too.
fn as_terminal(setup: &SetupState) -> (TerminalState, Option<i32>) {
    match setup {
        SetupState::Done => (TerminalState::Exited, Some(0)),
        SetupState::Failed { code, .. } => (TerminalState::Exited, code.or(Some(1))),
        SetupState::Unknown { .. } => (TerminalState::Exited, None),
        SetupState::Running => (TerminalState::Running, None),
    }
}

/// The build workspace's name: `fac/<N>-<attempt>`. The run code names it the same way.
fn build_name(run: &RunId) -> String {
    format!("fac/{}-{}", run.issue(), run.attempt())
}

/// The name of the workspace of `role`, as the run code names it.
fn workspace_name(run: &RunId, role: Role) -> String {
    match role {
        Role::Build => build_name(run),
        Role::Resume(k) => format!("{}-r{k}", build_name(run)),
        Role::Feedback(n) => format!("{}-f{n}", build_name(run)),
        Role::Gate(k) => format!("{}-g{k}", build_name(run)),
    }
}

/// The role of the workspace a create names, from its name: a build, or a resume or feedback
/// round of the run. A gate's workspace is #363's.
fn role_of(run: &RunId, name: &str) -> Result<Role, WorkerError> {
    let refuse = || {
        WorkerError::Failed(format!(
            "the Vims worker makes no workspace named {name:?} for run {run}"
        ))
    };
    let rest = name.strip_prefix(&build_name(run)).ok_or_else(refuse)?;
    if rest.is_empty() {
        return Ok(Role::Build);
    }
    match rest.strip_prefix('-').and_then(|round| round.parse().ok()) {
        Some(Role::Gate(_)) => Err(WorkerError::Failed(format!(
            "the Vims worker does not make gate workspaces yet (#363): {name:?}"
        ))),
        Some(Role::Build) | None => Err(refuse()),
        Some(role) => Ok(role),
    }
}

/// `text` as one shell word: in single quotes, a quote inside it closed, escaped and opened.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Foundry's own git calls run with hooks off, as `git_auth` runs the lease's.
const GIT: &str = "git -c core.hooksPath=/dev/null";

/// Fetches `branch` of `origin`, the name after `--`.
fn fetch_command(branch: &str) -> String {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    format!(
        "{GIT} fetch --quiet --no-tags -- origin {}",
        quote(&refspec)
    )
}

/// Makes `branch` at `commit`, which `fetch_command` brought in, and switches to it. An existing
/// branch is moved to the commit. Every name is after `--`.
fn checkout_command(branch: &str, commit: &str, existing: bool) -> String {
    let force = if existing { " --force" } else { "" };
    let (branch, commit) = (quote(branch), quote(commit));
    format!(
        "{GIT} branch --quiet --no-track{force} -- {branch} {commit} && {GIT} switch --quiet -- {branch}"
    )
}

/// The steps of a workspace's setup, in order: the create, then one for each command of the
/// record's `setup`.
fn steps_of(entry: &VimsWorkspace) -> Vec<Step> {
    let mut steps = vec![Step::Create];
    if entry.setup.len() >= 2 {
        steps.push(Step::Fetch);
        steps.push(Step::Checkout);
        steps.extend((1..=entry.setup.len() - 2).map(Step::Provision));
    }
    steps
}

/// The command of `step` in the record's `setup`.
fn command_of<'a>(entry: &'a VimsWorkspace, step: &Step) -> Option<&'a str> {
    let at = match step {
        Step::Fetch => 0,
        Step::Checkout => 1,
        Step::Provision(i) => 1 + i,
        _ => return None,
    };
    entry.setup.get(at).map(String::as_str)
}

/// What `error` says, with no command line and through P2's comment rule: the command's text
/// holds the repo's own commands, and Vims's words are not known to hold no secret.
fn said(error: &VimsError) -> String {
    let said = match error {
        VimsError::Refused { refusal, .. } => format!("Vims refused it: {refusal}"),
        VimsError::Timeout { seconds, .. } => format!("Vims gave no answer within {seconds} s"),
        VimsError::NotRun { reason, .. } => format!("vims could not run: {reason}"),
        VimsError::Unknown { reason, .. } => format!("Vims gave no answer to read: {reason}"),
    };
    text::for_comment(&said)
}

/// A call to Vims that failed, as a worker's error: a refusal is a failure, and a call with no
/// answer is unreachable, so the run waits.
fn from_vims(doing: &str, error: &VimsError) -> WorkerError {
    match error {
        VimsError::Refused { .. } => WorkerError::Failed(format!("{doing}: {}", said(error))),
        _ => WorkerError::Unreachable(format!("{doing}: {}", said(error))),
    }
}

/// A read of GitHub that failed, as a worker's error: one that may go better later is
/// unreachable. The words go through P2's comment rule.
fn from_tracker(doing: &str, error: &TrackerError) -> WorkerError {
    let text = format!("{doing}: {}", text::for_comment(&error.to_string()));
    match error {
        TrackerError::Timeout { .. }
        | TrackerError::RateLimited { .. }
        | TrackerError::Paused { .. }
        | TrackerError::Other {
            kind: OtherKind::NotStarted | OtherKind::NoAnswer,
            ..
        } => WorkerError::Unreachable(text),
        _ => WorkerError::Failed(text),
    }
}

/// A store error, as a worker's failure.
fn from_store(error: &StoreError) -> WorkerError {
    WorkerError::Failed(format!("the host_run record could not be written: {error}"))
}

/// The `owner/name` a template source names, as a URL or as `owner/name`.
fn source_repo(text: &str) -> String {
    github_repo(text).unwrap_or_else(|| {
        text.trim_end_matches('/')
            .trim_end_matches(".git")
            .to_owned()
    })
}

/// What the worker needs to know of the project it works for.
#[derive(Clone, Debug)]
pub struct Scope {
    /// This machine, the writer of the record.
    pub me: MachineId,
    /// The project's repo, `owner/name`.
    pub repo: String,
    /// The project.
    pub project: ProjectId,
    /// The project's Vims options: its templates.
    pub options: VimsOptions,
}

/// The template a workspace is made from, as far as the worker needs it.
struct Chosen {
    source: String,
    path: String,
}

/// What a create does, once its names have passed P2's refusals.
struct Shape<'a> {
    /// The branch fetched: the base of a new branch, or the branch to check out.
    fetch: &'a str,
    /// The branch made or moved, and whether it exists already.
    branch: &'a str,
    existing: bool,
}

impl<'a> Shape<'a> {
    /// The shape of `checkout`, or why it is refused. A name P2 refuses is refused here: not
    /// empty, not an option, no whitespace, no `..`, and no empty or dot segment.
    fn of(checkout: &'a Checkout) -> Result<Self, WorkerError> {
        let shape = match checkout {
            Checkout::NewBranch {
                base,
                branch: Some(branch),
            } => Shape {
                fetch: base,
                branch,
                existing: false,
            },
            Checkout::NewBranch { branch: None, .. } => {
                return Err(WorkerError::Failed(
                    "a new branch on Vims needs the branch's name".into(),
                ));
            }
            Checkout::Branch { name } => Shape {
                fetch: name,
                branch: name,
                existing: true,
            },
            Checkout::Commit { .. } => {
                return Err(WorkerError::Failed(
                    "the Vims worker does not check out a commit yet (#363)".into(),
                ));
            }
        };
        for name in [shape.fetch, shape.branch] {
            if !is_plain_ref_name(name) || !is_branch_path(name) {
                return Err(WorkerError::Failed(format!(
                    "the branch name {:?} is refused: it cannot go into a git command",
                    text::for_comment(name)
                )));
            }
        }
        Ok(shape)
    }
}

/// The Vims host's [`Worker`], for one project's pass.
pub struct VimsWorker<'a> {
    vims: Option<Arc<dyn Vims>>,
    state: Arc<VimsState>,
    store: &'a Mutex<Store>,
    guard: &'a dyn Guard,
    tracker: &'a dyn Tracker,
    scope: Scope,
}

impl<'a> VimsWorker<'a> {
    /// A worker calling `vims`, which is `None` when this machine holds no Vims token: every
    /// call then waits. It writes records to `store` as `scope.me`, under the generation
    /// `guard` answers, and reads the branch heads and the config through `tracker`.
    pub fn new(
        vims: Option<Arc<dyn Vims>>,
        state: Arc<VimsState>,
        store: &'a Mutex<Store>,
        guard: &'a dyn Guard,
        tracker: &'a dyn Tracker,
        scope: Scope,
    ) -> Self {
        Self {
            vims,
            state,
            store,
            guard,
            tracker,
            scope,
        }
    }

    fn client(&self) -> Result<&dyn Vims, WorkerError> {
        self.vims.as_deref().ok_or_else(|| {
            WorkerError::Unreachable(
                "this machine holds no Vims token, so Vims is not called".into(),
            )
        })
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every workspace the newest record of each run holds, with its run.
    fn held(&self) -> Result<Vec<(RunId, VimsWorkspace)>, WorkerError> {
        let runs = self.lock().host_runs(&self.scope.repo).map_err(|error| {
            WorkerError::Failed(format!("the host_run records could not be read: {error}"))
        })?;
        Ok(runs
            .into_iter()
            .flat_map(|host| {
                let HostRunBody::Vims(vims) = host.body;
                vims.workspaces
                    .into_iter()
                    .map(move |w| (host.run.clone(), w))
            })
            .collect())
    }

    /// The workspace of `role` of `run`, in the newest record.
    fn entry(&self, run: &RunId, role: Role) -> Result<Option<VimsWorkspace>, WorkerError> {
        Ok(self
            .held()?
            .into_iter()
            .find(|(held, w)| held == run && w.role == role)
            .map(|(_, w)| w))
    }

    /// The run and workspace entry whose Foundry id is `id`.
    fn located(&self, id: WorkspaceId) -> Result<Option<(RunId, VimsWorkspace)>, WorkerError> {
        Ok(self
            .held()?
            .into_iter()
            .find(|(run, w)| workspace_id(run, w.role) == id))
    }

    /// Whether `id` is a workspace this worker holds.
    pub fn owns_workspace(&self, id: WorkspaceId) -> bool {
        self.located(id).is_ok_and(|found| found.is_some())
    }

    /// Whether `id` is the setup terminal of a workspace this worker holds.
    pub fn owns_terminal(&self, id: TerminalId) -> bool {
        self.held().is_ok_and(|held| {
            held.iter()
                .any(|(run, w)| setup_terminal(run, w.role) == id)
        })
    }

    /// Whether `id` is the session of a workspace this worker holds.
    pub fn owns_session(&self, id: SessionId) -> bool {
        self.held()
            .is_ok_and(|held| held.iter().any(|(run, w)| session_id(run, w.role) == id))
    }

    /// Writes the record of `run` after `change`, as this machine at its next factory version,
    /// under the generation the guard answers. The record starts from this generation's own, or
    /// else the newest of the run's, so a new holder carries what the old one wrote. A write
    /// that fails is a failure and the caller sends nothing.
    fn write(
        &self,
        run: &RunId,
        change: impl FnOnce(&mut VimsRun),
    ) -> Result<VimsRun, WorkerError> {
        let generation = self
            .guard
            .check()
            .map_err(|lost| WorkerError::Failed(lost.to_string()))?;
        let mut store = self.lock();
        let newest = store
            .host_runs(&self.scope.repo)
            .map_err(|e| from_store(&e))?
            .into_iter()
            .find(|host| host.run == *run);
        let mut body = newest.map_or_else(VimsRun::default, |host| {
            let HostRunBody::Vims(vims) = host.body;
            vims
        });
        change(&mut body);
        let version = store
            .own_next_factory_version()
            .map_err(|e| from_store(&e))?;
        let record = FactoryRecord {
            owner: self.scope.me,
            version,
            body: FactoryBody::HostRun(HostRun {
                run: run.clone(),
                generation,
                body: HostRunBody::Vims(body.clone()),
            }),
        };
        match store
            .apply_factory(&record, self.scope.me)
            .map_err(|e| from_store(&e))?
        {
            Applied::Stored => Ok(body),
            other => Err(WorkerError::Failed(format!(
                "the host_run record was not stored: {other:?}"
            ))),
        }
    }

    /// [`write`](Self::write) with `change` applied to the workspace of `role`, which answers as
    /// written.
    fn write_entry(
        &self,
        run: &RunId,
        role: Role,
        change: impl FnOnce(&mut VimsWorkspace),
    ) -> Result<VimsWorkspace, WorkerError> {
        let body = self.write(run, |vims| {
            if let Some(entry) = vims.workspaces.iter_mut().find(|w| w.role == role) {
                change(entry);
            }
        })?;
        body.workspaces
            .into_iter()
            .find(|w| w.role == role)
            .ok_or_else(|| {
                WorkerError::Failed(format!("the record of {run} holds no {role} workspace"))
            })
    }

    /// The template the project's workspaces are made from: its source key and the path of the
    /// checkout of the project's repo.
    fn template(&self, vims: &dyn Vims) -> Result<Chosen, WorkerError> {
        let name = self.scope.options.template().ok_or_else(|| {
            WorkerError::Failed("the project's host settings name no Vims template".into())
        })?;
        let template = vims
            .template(name)
            .map_err(|error| from_vims("reading the Vims template", &error))?;
        if template.retired {
            return Err(WorkerError::Failed(format!(
                "the Vims template {name} is retired"
            )));
        }
        let source = template.source_key.clone().ok_or_else(|| {
            WorkerError::Failed(format!("the Vims template {name} gives no source key"))
        })?;
        let named = template.sources.iter().find(|s| {
            s.repo
                .as_deref()
                .is_some_and(|repo| source_repo(repo).eq_ignore_ascii_case(&self.scope.repo))
        });
        let only = match template.sources.as_slice() {
            [only] if only.repo.is_none() => Some(only),
            _ => None,
        };
        let path = named.or(only).map(|s| s.path.clone()).ok_or_else(|| {
            WorkerError::Failed(format!(
                "the Vims template {name} has no source for {}",
                self.scope.repo
            ))
        })?;
        Ok(Chosen {
            source,
            path: path.trim_start_matches('/').to_owned(),
        })
    }

    /// The checkout's path for `workspace`: as it was read when the workspace was made, or else
    /// read again from the template.
    fn checkout_path(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
    ) -> Result<String, WorkerError> {
        if let Some(path) = self.state.checkout(workspace) {
            return Ok(path);
        }
        let path = self.template(vims)?.path;
        self.state.keep_checkout(workspace, &path);
        Ok(path)
    }

    /// The head the setup checks out and the commands of the setup: fetch, checkout, then the
    /// `provision` of the config at that head, read through `gh api`.
    fn setup(&self, shape: &Shape<'_>) -> Result<(String, Vec<String>), WorkerError> {
        let repo = &self.scope.repo;
        let head = self
            .tracker
            .branch_tip(repo, shape.fetch)
            .map_err(|e| from_tracker(&format!("reading the head of {}", shape.fetch), &e))?;
        let provision = match self.tracker.file_at(repo, config::PATH, &head) {
            Ok(file) => {
                config::parse(&file)
                    .map_err(|errors| {
                        WorkerError::Failed(format!(
                            "the {} on {} does not load: {}",
                            config::PATH,
                            shape.fetch,
                            text::for_comment(&errors.to_string())
                        ))
                    })?
                    .provision
            }
            Err(TrackerError::NotFound { .. }) => Vec::new(),
            Err(error) => {
                return Err(from_tracker(
                    &format!("reading the {} on {}", config::PATH, shape.fetch),
                    &error,
                ));
            }
        };
        let mut setup = vec![
            fetch_command(shape.fetch),
            checkout_command(shape.branch, &head, shape.existing),
        ];
        setup.extend(provision);
        Ok((head, setup))
    }

    /// Sends `step` at `attempt` under its key, and answers what Vims said. Only a call that
    /// cannot be made at all is an error here.
    fn send(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        attempt: u32,
    ) -> Result<Result<Operation, VimsError>, WorkerError> {
        let key = key(run, entry.role, step, attempt);
        if *step == Step::Create {
            return Ok(vims.new_workspace(&entry.source, Egress::Open, &key));
        }
        let command = command_of(entry, step).ok_or_else(|| {
            WorkerError::Failed(format!(
                "the record of {run} has no command for step {step}"
            ))
        })?;
        let workspace = entry.vims_id.as_deref().ok_or_else(|| {
            WorkerError::Failed(format!(
                "the record of {run} holds no Vims id for step {step}"
            ))
        })?;
        let cwd = self.checkout_path(vims, workspace_id(run, entry.role))?;
        let exec = Exec {
            cwd: Some(cwd),
            timeout_seconds: Some(COMMAND_SECONDS),
            no_wait: true,
            argv: vec!["bash".into(), "-lc".into(), command.into()],
            stdin: Vec::new(),
        };
        Ok(vims.exec(workspace, &exec, &key))
    }

    /// What follows a send of `step` at `attempt`. An answer is kept by its key, and a create's
    /// answer gives the workspace's Vims id for the record. A refusal moves the step to the next
    /// attempt, which the next pass sends. A call with no answer waits: the next pass looks it
    /// up by its key, and sends it again, under the same key, only when Vims never took it.
    fn sent(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        attempt: u32,
        answer: Result<Operation, VimsError>,
    ) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        match answer {
            Ok(operation) => {
                self.state.keep_op(
                    workspace,
                    &key(run, entry.role, step, attempt),
                    &operation.id,
                );
                if *step == Step::Create
                    && entry.vims_id.is_none()
                    && let Some(vims_id) = operation.workspace
                {
                    self.write_entry(run, entry.role, |e| e.vims_id = Some(vims_id))?;
                }
            }
            Err(VimsError::Refused { .. }) => {
                self.write_entry(run, entry.role, |e| {
                    e.attempts.insert(step.to_string(), attempt + 1);
                })?;
            }
            Err(_) => {}
        }
        Ok(())
    }

    /// The step after `at`, written then sent, or the end of the setup. `vims_id` is the
    /// workspace's, which a create's operation gave when the record has none.
    fn next(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        at: usize,
        vims_id: Option<String>,
    ) -> Result<(), WorkerError> {
        let steps = steps_of(entry);
        let workspace = workspace_id(run, entry.role);
        let Some(next) = steps.get(at + 1) else {
            self.state.set_setup(workspace, SetupState::Done);
            return Ok(());
        };
        let name = next.to_string();
        let written = self.write_entry(run, entry.role, |e| {
            if e.vims_id.is_none() {
                e.vims_id = vims_id;
            }
            e.attempts.insert(name, 1);
        })?;
        let answer = self.send(vims, run, &written, next, 1)?;
        self.sent(run, &written, next, 1, answer)
    }

    /// `step` ended with a command that ran and failed: a result, kept and never run again.
    fn failed(&self, vims: &dyn Vims, workspace: WorkspaceId, operation: &str, code: i32) {
        // The logs are the stuck run's reason; a read that fails leaves it empty.
        let output = vims
            .operation_logs(operation)
            .map(|logs| text::for_comment(&logs))
            .unwrap_or_default();
        self.state.set_setup(
            workspace,
            SetupState::Failed {
                code: Some(code),
                output,
            },
        );
    }

    /// The step under way: its operation looked up, read, and the step after it sent once it
    /// has finished.
    fn step(&self, vims: &dyn Vims, run: &RunId, entry: VimsWorkspace) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let steps = steps_of(&entry);
        let Some(at) = steps
            .iter()
            .rposition(|step| entry.attempts.contains_key(&step.to_string()))
        else {
            return Err(WorkerError::Failed(format!(
                "the record of {run} holds no step of its {} workspace",
                entry.role
            )));
        };
        let step = steps[at].clone();
        let attempt = entry.attempts[&step.to_string()];
        let key = key(run, entry.role, &step, attempt);
        let operation = match self.state.op(workspace, &key) {
            Some(operation) => operation,
            None => {
                let found = vims
                    .operations_by_key(&key)
                    .map_err(|e| from_vims(&format!("looking up the {step} step"), &e))?;
                match found.into_iter().next() {
                    Some(operation) => {
                        self.state.keep_op(workspace, &key, &operation.id);
                        operation.id
                    }
                    // Vims never took it: sent now, under its key.
                    None => {
                        let answer = self.send(vims, run, &entry, &step, attempt)?;
                        return self.sent(run, &entry, &step, attempt, answer);
                    }
                }
            }
        };
        let shown = match vims.operation(&operation) {
            Ok(shown) => shown,
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
                self.state.set_setup(
                    workspace,
                    SetupState::Unknown {
                        reason: format!(
                            "Vims no longer knows the operation of the {step} step of the {} workspace (key {key})",
                            entry.role
                        ),
                    },
                );
                return Ok(());
            }
            Err(error) => return Err(from_vims(&format!("reading the {step} step"), &error)),
        };
        let unknown = |why: &str| {
            self.state.set_setup(
                workspace,
                SetupState::Unknown {
                    reason: format!("the {step} step of the {} workspace {why}", entry.role),
                },
            );
            Ok(())
        };
        match shown.state {
            OpState::Running | OpState::Other(_) => Ok(()),
            OpState::Finished if step == Step::Create => {
                match entry.vims_id.clone().or(shown.workspace) {
                    Some(vims_id) => self.next(vims, run, &entry, at, Some(vims_id)),
                    None => unknown("finished and Vims named no workspace for it"),
                }
            }
            OpState::Finished => match shown.exit_code {
                Some(0) => self.next(vims, run, &entry, at, None),
                Some(code) => {
                    self.failed(vims, workspace, &shown.id, code);
                    Ok(())
                }
                None => unknown("finished with no exit code"),
            },
            OpState::Failed | OpState::Cancelled => {
                let code = if step == Step::Create {
                    None
                } else if shown.error.as_deref() == Some(HOST_COMMAND_TIMEOUT) {
                    Some(TIMED_OUT)
                } else {
                    // An exit code of 0 on a call that failed is no success.
                    shown.exit_code.map(|code| if code == 0 { 1 } else { code })
                };
                match code {
                    Some(code) => {
                        self.failed(vims, workspace, &shown.id, code);
                        Ok(())
                    }
                    // The call could not run: tried again under the next attempt, now.
                    None => {
                        let name = step.to_string();
                        let written = self.write_entry(run, entry.role, |e| {
                            e.attempts.insert(name, attempt + 1);
                        })?;
                        let answer = self.send(vims, run, &written, &step, attempt + 1)?;
                        self.sent(run, &written, &step, attempt + 1, answer)
                    }
                }
            }
        }
    }
}

impl Worker for VimsWorker<'_> {
    /// Makes the workspace of a run's build, or of a feedback or resume round, on Vims. The
    /// record is written before `vims new` is sent; the rest of the setup is sent by
    /// [`advance`](Worker::advance), one step a pass. A repeat create is answered with the
    /// first and sends nothing. The answer is the workspace's id once the create is recorded,
    /// whatever Vims answered, since a call with no answer is found by its key later.
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        if target != Target::Host(HostKind::Vims) {
            return Err(WorkerError::Failed(format!(
                "the Vims worker makes no workspace at {target}"
            )));
        }
        let run: RunId = request.tag.run.parse().map_err(|why: String| {
            WorkerError::Failed(format!("{:?} is not a run id: {why}", request.tag.run))
        })?;
        let role = role_of(&run, &request.name)?;
        let id = workspace_id(&run, role);
        if self.entry(&run, role)?.is_some() {
            return Ok(id);
        }
        let shape = Shape::of(&request.checkout)?;
        let vims = self.client()?;
        // Read before every round's first create, never copied from another role's.
        let chosen = self.template(vims)?;
        let (commit, setup) = self.setup(&shape)?;
        let entry = VimsWorkspace {
            role,
            source: chosen.source,
            commit,
            setup,
            attempts: BTreeMap::from([(Step::Create.to_string(), 1)]),
            vims_id: None,
            session: None,
        };
        self.write(&run, |vims| vims.workspaces.push(entry.clone()))?;
        self.state.keep_checkout(id, &chosen.path);
        let answer = self.send(vims, &run, &entry, &Step::Create, 1)?;
        self.sent(&run, &entry, &Step::Create, 1, answer)?;
        Ok(id)
    }

    /// Turns are #362's: the run waits.
    fn start_session(
        &self,
        _workspace: WorkspaceId,
        _start: FactoryStart,
        _first: Message,
    ) -> Result<SessionId, WorkerError> {
        Err(WorkerError::Unreachable(
            "the Vims worker starts no session yet (#362)".into(),
        ))
    }

    /// Turns are #362's: the send could not be made.
    fn send(
        &self,
        _session: SessionId,
        _message: Message,
        _only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        Err(SendRefused::Failed {
            reason: "the Vims worker sends no message yet (#362)".into(),
            prompts: None,
        })
    }

    /// Turns are #362's: the run waits.
    fn turn(&self, _session: SessionId, _n: u64) -> Result<TurnText, WorkerError> {
        Err(WorkerError::Unreachable(
            "the Vims worker reads no turn yet (#362)".into(),
        ))
    }

    /// The output of a failed setup, which went through P2's comment rule when it was read, or
    /// the reason an unknown outcome is unknown.
    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError> {
        let held = self.held()?;
        let Some((run, w)) = held
            .iter()
            .find(|(run, w)| setup_terminal(run, w.role) == terminal)
        else {
            return Err(WorkerError::Failed(
                "the Vims worker holds no such terminal".into(),
            ));
        };
        Ok(match self.state.setup(workspace_id(run, w.role)) {
            SetupState::Failed { output, .. } => output,
            SetupState::Unknown { reason } => text::for_comment(&reason),
            SetupState::Running | SetupState::Done => String::new(),
        })
    }

    /// Sessions on Vims are #362's, and ending them #361's: nothing to end yet.
    fn end_sessions(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    /// Removing a Vims workspace is #361's: nothing is done yet.
    fn archive(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    /// Reads the step under way and, once it has finished, sends the next, at most one a pass.
    /// A workspace whose setup is done, failed or unknown is left alone, and one this worker
    /// does not hold is not its to advance.
    fn advance(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace)? else {
            return Ok(());
        };
        if self.state.setup(workspace) != SetupState::Running {
            return Ok(());
        }
        self.step(self.client()?, &run, entry)
    }

    /// `vims pause` is #361's: nothing is done yet.
    fn rest(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    /// `vims start` is #361's: nothing is done yet.
    fn wake(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    /// `vims stop` is #361's: nothing is done yet.
    fn keep(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }
}

impl HostWorker for VimsWorker<'_> {
    fn kind(&self) -> HostKind {
        HostKind::Vims
    }

    fn owns_workspace(&self, id: WorkspaceId) -> bool {
        VimsWorker::owns_workspace(self, id)
    }

    fn owns_terminal(&self, id: TerminalId) -> bool {
        VimsWorker::owns_terminal(self, id)
    }

    fn owns_session(&self, id: SessionId) -> bool {
        VimsWorker::owns_session(self, id)
    }
}

/// What a pass reads of Vims: one read, whether `vims` answers and since when it has not, and
/// the workspaces of the `host_run` records with how each one's setup stands. It makes the
/// workspaces of the fleet's [`FleetView`](crate::factory::worker::FleetView) for a Vims run.
#[derive(Debug, Default)]
pub struct VimsView {
    online: bool,
    unreachable: Duration,
    workspaces: Vec<Record<Workspace>>,
    terminals: BTreeMap<TerminalId, (TerminalState, Option<i32>)>,
}

impl VimsView {
    /// Reads Vims once, with `vims github`: `vims` answers when it gives an answer or a refusal,
    /// and does not when it times out, cannot run, gives nothing readable, or this machine
    /// holds no token (`vims` is `None`). `now` is the sleep-counting clock; `state` keeps since
    /// when `vims` has not answered. The workspaces are those of the newest `host_run` record
    /// of each run of `repo`, owned by `me`, so a run finds them by name as it finds a fleet
    /// workspace; a workspace's setup is read from `state`.
    pub fn read(
        vims: Option<&dyn Vims>,
        state: &VimsState,
        store: &Store,
        repo: &str,
        project: ProjectId,
        me: MachineId,
        now: Duration,
    ) -> Result<VimsView, StoreError> {
        let online = vims
            .is_some_and(|vims| matches!(vims.github(), Ok(_) | Err(VimsError::Refused { .. })));
        let unreachable = state.heard(online, now);
        let mut workspaces = Vec::new();
        let mut terminals = BTreeMap::new();
        for host in store.host_runs(repo)? {
            let HostRunBody::Vims(vims) = host.body;
            for w in vims.workspaces {
                let id = workspace_id(&host.run, w.role);
                let terminal = setup_terminal(&host.run, w.role);
                let name = workspace_name(&host.run, w.role);
                workspaces.push(Record {
                    owner: me,
                    version: host.generation,
                    deleted: false,
                    body: Workspace {
                        id,
                        project,
                        branch: name.clone(),
                        name,
                        base: String::new(),
                        setup: Some(terminal),
                    },
                });
                terminals.insert(terminal, as_terminal(&state.setup(id)));
            }
        }
        Ok(VimsView {
            online,
            unreachable,
            workspaces,
            terminals,
        })
    }

    /// Whether `vims` answered this pass.
    pub fn online(&self) -> bool {
        self.online
    }

    /// How long `vims` has not answered: zero while it does.
    pub fn unreachable_for(&self) -> Duration {
        self.unreachable
    }

    /// The workspaces of `project` named `name`, from the `host_run` records.
    pub fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
        self.workspaces
            .iter()
            .filter(|r| r.body.project == project && r.body.name == name)
            .collect()
    }

    /// The state and exit code of a workspace's setup terminal, when it is one of these.
    pub fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        self.terminals.get(&terminal).copied()
    }
}

#[cfg(test)]
mod tests;
