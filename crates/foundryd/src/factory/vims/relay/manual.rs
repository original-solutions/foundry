use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use crate::factory::vims::Refusal;
use foundry_proto::factory::{ManualWorkspace, Power, SessionTask};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::messages::HOST_SESSIONS_SINCE;
use foundry_proto::settings::{Project, SharedSettings};
use serde::Deserialize;
use uuid::Uuid;

use super::keys::{self, WorkspaceStep};
use super::owner::{self, Plan};
use super::schedule::READ_EVERY;
use super::scripts::{self, Kind, Launch};
use super::{POLL, Relay, UNSIZED_VCPU, hook, lock};
use crate::clock::SystemClock;
use crate::factory::text::{for_comment, sanitize, tail};
use crate::factory::vims::admission::{Admitted, AskKind, RoomAsk};
use crate::factory::vims::worker::GIT;
use crate::factory::vims::{
    Call, Egress, Exec, OpState, Operation, PRECONDITION_FAILED, Vims, VimsError, cli, rules,
};
use crate::placement::{Outcome, Queue, Want, vims_reason};
use crate::process;
use crate::workspaces::{branch_refused, safe_branch};

const REFUSED_WAIT: Duration = Duration::from_secs(30);
const FAILURE_CHARS: usize = 2000;
const MOST_ATTEMPTS: u32 = 5;
const MOST_CREATES: u32 = 64;
const CREATES: &str = "creates";
const SETTLE_AFTER: Duration = cli::LIMIT.saturating_mul(2);
const PS_BYTES: usize = 16 * 1024 * 1024;
const FOLLOW_FOR: Duration = Duration::from_secs(30 * 60);
const NO_ASKER: &str = "no acting coordinator can be asked for room on Vims";
const NO_TOKEN: &str = "this machine holds no Vims token, so it cannot start a task on Vims";
const BASE_REF: &str = "refs/foundry/base";
const FETCH_SCRIPT: &str =
    "# foundry:manual-fetch\nset -e\nGIT fetch --quiet --no-tags -- origin \"$1\"";
const BRANCH_SCRIPT: &str = "# foundry:manual-branch\nset -e\nGIT branch --quiet --no-track -- \"$1\" BASE\nGIT switch --quiet -- \"$1\"";
const CONFIG_SCRIPT: &str = "# foundry:manual-config\ncat .dw/config.yml 2>/dev/null\nexit 0";
const PROVISION_SCRIPT: &str = "# foundry:manual-provision\nfor command do\n  printf '$ %s\\n' \"$command\"\n  /bin/sh -c \"$command\" || { code=$?; printf 'setup failed: %s exited %s\\n' \"$command\" \"$code\"; exit \"$code\"; }\ndone\nprintf 'setup passed\\n'";

#[derive(Clone, Debug)]
pub struct Start {
    pub project: ProjectId,
    pub base: String,
    pub name: String,
    pub model: String,
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    pub field: Option<&'static str>,
}

impl Refused {
    fn of(why: impl Into<String>, field: Option<&'static str>) -> Self {
        Self {
            why: why.into(),
            field,
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Begun {
    Going { workspace: WorkspaceId },
    Waiting { request: Uuid, reasons: Vec<String> },
}

pub fn refused(
    held: &SharedSettings,
    me: MachineId,
    protocols: &BTreeMap<MachineId, u16>,
    holds_vims: bool,
    start: &Start,
) -> Result<(Project, String), Refused> {
    let Some(project) = held.projects.iter().find(|p| p.id == start.project) else {
        return Err(Refused::of(
            format!("project {} is not in the shared settings", start.project),
            Some("project"),
        ));
    };
    if let Some((machine, speaks)) = held.behind(me, protocols, HOST_SESSIONS_SINCE) {
        let name = held
            .machines
            .iter()
            .find(|m| m.id == machine)
            .map_or_else(|| machine.to_string(), |m| m.name.clone());
        let why = match speaks {
            Some(speaks) => format!(
                "no task starts on Vims while {name} speaks protocol {speaks}, below \
                 HOST_SESSIONS_SINCE"
            ),
            None => format!(
                "no task starts on Vims while the protocol of {name} is not known, so it may be \
                 below HOST_SESSIONS_SINCE"
            ),
        };
        return Err(Refused::of(why, None));
    }
    if !rules::on_github(&project.repo) {
        return Err(Refused::of(rules::NOT_ON_GITHUB, Some("project")));
    }
    let template = held
        .project_host
        .get(&project.id)
        .and_then(|host| match &host.options {
            foundry_proto::factory::HostOptions::Vims(options) => options.template(),
        })
        .map(str::to_owned);
    let Some(template) = template else {
        return Err(Refused::of(
            format!(
                "{} has no Vims template in its host setting, so its tasks do not start on Vims",
                project.name
            ),
            Some("project"),
        ));
    };
    if !holds_vims {
        return Err(Refused::of(NO_TOKEN, None));
    }
    if branch_refused(&safe_branch(&start.name)) {
        return Err(Refused::of(
            format!("{:?} does not make a plain branch name", start.name),
            Some("name"),
        ));
    }
    if !start.base.is_empty() && branch_refused(&start.base) {
        return Err(Refused::of(
            format!("{:?} is not a plain branch name", start.base),
            Some("base"),
        ));
    }
    Ok((project.clone(), template))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Room,
    Create,
    Fetch,
    Branch,
    Provision,
    Launch,
}

enum Heard {
    Read(Creation),
    Followed(Creation),
    Refused(Refusal),
    Unknown(String),
    Waiting,
}

enum Called {
    Op(Operation),
    Refused(String),
    Gave(String),
    Waiting,
}

enum Ran {
    Exited { code: i32, output: String },
    Ended(String),
    Waiting,
}

#[derive(Deserialize)]
struct Config {
    factory: Option<Factory>,
}

#[derive(Deserialize)]
struct Factory {
    #[serde(default)]
    provision: Vec<String>,
}

const UNKEPT: &str = "create keep";

const PROBE: &str = "{key}";

enum Cut {
    Removed,
    Named(String),
    SetupFailed,
}

#[derive(Debug, PartialEq)]
enum Creation {
    Unsent,
    Named(String),
    Refused {
        operation: Operation,
        made: Option<String>,
    },
    Ended {
        operation: Operation,
        made: Option<String>,
    },
    Running {
        operation: Operation,
        made: Option<String>,
    },
    Unnamed(Operation),
}

enum Walked {
    Settle(Cut),
    Pending,
    Unnamed,
    Unknown,
}

#[derive(Default)]
struct Pass {
    pending: BTreeSet<WorkspaceId>,
    unnamed: BTreeSet<WorkspaceId>,
    left: BTreeSet<WorkspaceId>,
}

pub struct Manual {
    relay: Arc<Relay>,
    queue: Arc<Queue>,
    start: Start,
    project: Project,
    record: ManualWorkspace,
    path: String,
    stage: Stage,
    request: Option<Uuid>,
    attempts: HashMap<String, u32>,
    sent: u32,
    held_until: Option<Duration>,
    inflight: HashMap<String, Option<String>>,
    commands: Option<Vec<String>>,
    config_op: Option<String>,
    trouble: HashMap<String, u32>,
    warned: HashSet<String>,
    unwritten: bool,
    done: bool,
}

impl Relay {
    pub fn start_manual(
        self: &Arc<Self>,
        queue: &Arc<Queue>,
        start: Start,
    ) -> Result<(Begun, Manual), Refused> {
        let vims = (self.vims)();
        let (held, protocols) = self.fleet()?;
        let (project, template) = refused(&held, self.me, &protocols, vims.is_some(), &start)?;
        let vims = vims.ok_or_else(|| Refused::of(NO_TOKEN, None))?;
        let repo = crate::factory::github_repo(&project.repo).unwrap_or_default();
        let (source, path, vcpu) = self.build_template(&*vims, &template, &repo)?;
        let record = ManualWorkspace {
            workspace: keys::new_workspace(),
            owner: self.me,
            vims_id: None,
            name: start.name.clone(),
            project: project.id,
            branch: safe_branch(&start.name),
            source,
            vcpu: Some(vcpu),
            power: Power::Unknown,
            created: None,
            setup_failed: false,
            removal_asked: false,
            removed: false,
        };
        if let Err(error) = self.keep_sent(record.workspace, 0) {
            tracing::warn!(
                "relay: the create attempts of manual workspace {} could not be kept, so a settle reads every key it could have used: {error}",
                record.workspace
            );
        }
        lock(&self.starts).insert(record.workspace);
        let mut manual = Manual {
            relay: self.clone(),
            queue: queue.clone(),
            start,
            project,
            record: record.clone(),
            path,
            stage: Stage::Room,
            request: None,
            attempts: HashMap::new(),
            sent: 0,
            held_until: None,
            inflight: HashMap::new(),
            commands: None,
            config_op: None,
            trouble: HashMap::new(),
            warned: HashSet::new(),
            unwritten: true,
            done: false,
        };
        if !manual.write(|_| {}) {
            return Err(Refused::of(
                "the workspace could not be recorded, so nothing was started",
                None,
            ));
        }
        let begun = match manual.ask_room() {
            Some(_) => {
                let reasons = manual
                    .request
                    .and_then(|id| queue.list().into_iter().find(|listed| listed.id == id))
                    .map(|listed| listed.reasons)
                    .unwrap_or_default();
                Begun::Waiting {
                    request: manual.request.unwrap_or_default(),
                    reasons,
                }
            }
            None => Begun::Going {
                workspace: record.workspace,
            },
        };
        Ok((begun, manual))
    }

    fn fleet(&self) -> Result<(SharedSettings, BTreeMap<MachineId, u16>), Refused> {
        let store = lock(&self.store);
        let unread = |error: &dyn fmt::Display| {
            Refused::of(
                format!(
                    "the machine list could not be read: {}",
                    self.failure(&error.to_string())
                ),
                None,
            )
        };
        let held = store.settings().map_err(|error| unread(&error))?;
        let mut protocols = BTreeMap::new();
        for machine in held.machines.iter().filter(|m| m.id != self.me) {
            let caught = store
                .factory_catch_up(machine.id)
                .map_err(|error| unread(&error))?;
            if let Some(speaks) = caught.spoke {
                protocols.insert(machine.id, speaks);
            }
        }
        Ok((held, protocols))
    }

    fn build_template(
        &self,
        vims: &dyn Vims,
        name: &str,
        repo: &str,
    ) -> Result<(String, String, u32), Refused> {
        let template = vims.template(name).map_err(|error| {
            Refused::of(
                format!(
                    "the Vims template {name} could not be read: {}",
                    self.failure(&error.to_string())
                ),
                None,
            )
        })?;
        if template.retired {
            return Err(Refused::of(
                format!("the Vims template {name} is retired"),
                Some("project"),
            ));
        }
        let Some(source) = template.source_key.clone() else {
            return Err(Refused::of(
                format!("the Vims template {name} gives no source key"),
                Some("project"),
            ));
        };
        let Some(path) = rules::repo_source(&template, repo)
            .map(|source| source.path.trim_start_matches('/').to_owned())
        else {
            return Err(Refused::of(
                format!("the Vims template {name} has no source for {repo}"),
                Some("project"),
            ));
        };
        Ok((source, path, template.vcpu.unwrap_or(UNSIZED_VCPU)))
    }

    fn failure(&self, text: &str) -> String {
        let hidden = for_comment(&(self.hide)(&sanitize(text.trim(), true)));
        tail(&hidden, FAILURE_CHARS).to_owned()
    }
}

impl Relay {
    #[cfg(test)]
    pub(super) fn settle_cut_off(&self) -> BTreeSet<WorkspaceId> {
        let passed = self.settle_these(None);
        passed.pending.union(&passed.unnamed).copied().collect()
    }

    fn settle_these(&self, only: Option<&BTreeSet<WorkspaceId>>) -> Pass {
        let mut pass = Pass::default();
        let held = match lock(&self.store).manual_workspaces() {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(
                    "relay: the manual workspaces cut off before launch could not be read: {error}"
                );
                if let Some(only) = only {
                    pass.left.clone_from(only);
                }
                return pass;
            }
        };
        let vims = (self.vims)();
        let mut live = None;
        for record in held {
            if only.is_some_and(|only| !only.contains(&record.workspace))
                || !self.unsettled(&record)
                || self.taken_up(record.workspace)
            {
                continue;
            }
            let walked = match (&record.vims_id, vims.as_deref()) {
                (Some(_), _) => Walked::Settle(Cut::SetupFailed),
                (None, Some(vims)) => self.walk_creates(vims, record.workspace, &mut live),
                (None, None) => Walked::Unknown,
            };
            match walked {
                Walked::Settle(cut) => self.settle(record.workspace, cut),
                Walked::Pending => {
                    pass.pending.insert(record.workspace);
                }
                Walked::Unnamed => {
                    pass.unnamed.insert(record.workspace);
                }
                Walked::Unknown => {
                    pass.left.insert(record.workspace);
                }
            }
        }
        pass
    }

    fn unsettled(&self, record: &ManualWorkspace) -> bool {
        record.owner == self.me && !record.removed && !record.removal_asked && !record.setup_failed
    }

    fn taken_up(&self, workspace: WorkspaceId) -> bool {
        lock(&self.starts).contains(&workspace)
            || lock(&self.owners).contains_key(&keys::session_of(workspace))
    }

    fn walk_creates(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
        live: &mut Option<Option<HashSet<String>>>,
    ) -> Walked {
        let kept = match self.sent_creates(workspace) {
            Ok(kept) => kept,
            Err(error) => {
                tracing::warn!(
                    "relay: the create attempts of manual workspace {workspace} could not be read, so it is left for the next start: {error}"
                );
                return Walked::Unknown;
            }
        };
        let sent: Vec<String> = (1..=kept.unwrap_or(MOST_CREATES))
            .map(|attempt| keys::workspace_key(workspace, &WorkspaceStep::Create, attempt))
            .collect();
        if !sent.is_empty() {
            match live.get_or_insert_with(|| (self.live_creates)()) {
                Some(live) if sent.iter().any(|key| live.contains(key)) => return Walked::Pending,
                Some(_) => {}
                None => {
                    tracing::warn!(
                        "relay: the running processes could not be read, so manual workspace {workspace} is left for the next start"
                    );
                    return Walked::Unknown;
                }
            }
        }
        for key in sent {
            let found = match vims.operations_by_key(&key) {
                Ok(found) => found,
                Err(error) => {
                    tracing::warn!(
                        "relay: the create of manual workspace {workspace} could not be read, so it is left for the next start: {}",
                        self.failure(&error.to_string())
                    );
                    return Walked::Unknown;
                }
            };
            match creation(found) {
                Creation::Unsent
                | Creation::Refused { made: None, .. }
                | Creation::Ended { made: None, .. } => {}
                Creation::Running { made: None, .. } => return Walked::Pending,
                Creation::Unnamed(_) => return Walked::Unnamed,
                Creation::Named(made)
                | Creation::Refused {
                    made: Some(made), ..
                }
                | Creation::Ended {
                    made: Some(made), ..
                }
                | Creation::Running {
                    made: Some(made), ..
                } => return Walked::Settle(Cut::Named(made)),
            }
        }
        Walked::Settle(Cut::Removed)
    }

    fn creates(&self) -> PathBuf {
        self.dir.join(CREATES)
    }

    fn keep_sent(&self, workspace: WorkspaceId, attempt: u32) -> std::io::Result<()> {
        owner::store_text(
            &self.creates(),
            &workspace.to_string(),
            &attempt.to_string(),
        )
    }

    fn sent_creates(&self, workspace: WorkspaceId) -> std::io::Result<Option<u32>> {
        match std::fs::read_to_string(self.creates().join(workspace.to_string())) {
            Ok(text) => text.trim().parse().map(Some).map_err(std::io::Error::other),
            Err(error) if absent(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn forget_creates(&self, workspace: WorkspaceId) -> bool {
        match std::fs::remove_file(self.creates().join(workspace.to_string())) {
            Ok(()) => true,
            Err(error) if absent(&error) => true,
            Err(error) => {
                tracing::warn!(
                    "relay: the create attempts of manual workspace {workspace} could not be forgotten: {error}"
                );
                false
            }
        }
    }

    pub(super) fn settle_cut_off_in_background(self: &Arc<Self>) -> Settling {
        Settling(tokio::spawn(self.clone().settle_cut_off_after(self.clock.now())).abort_handle())
    }

    pub(super) async fn settle_cut_off_after(self: Arc<Self>, began: Duration) {
        let mut since = began;
        let mut wait = SETTLE_AFTER;
        let mut only: Option<BTreeSet<WorkspaceId>> = None;
        let mut misses: BTreeMap<WorkspaceId, u32> = BTreeMap::new();
        let mut followed: BTreeMap<WorkspaceId, Duration> = BTreeMap::new();
        loop {
            while self.clock.now().saturating_sub(since) < wait {
                tokio::time::sleep(POLL).await;
            }
            since = self.clock.now();
            wait = READ_EVERY;
            let relay = self.clone();
            let these = only.take();
            let following = these.is_some();
            let settled = tokio::task::spawn_blocking(move || relay.settle_these(these.as_ref()));
            match settled.await {
                Ok(passed) => {
                    misses.retain(|workspace, _| {
                        passed.left.contains(workspace) || passed.unnamed.contains(workspace)
                    });
                    let now = self.clock.now();
                    let mut next = BTreeSet::new();
                    for workspace in passed.pending {
                        let first = *followed.entry(workspace).or_insert(now);
                        if now.saturating_sub(first) < FOLLOW_FOR {
                            next.insert(workspace);
                        } else {
                            tracing::warn!(
                                "relay: the create of manual workspace {workspace} cut off before launch is still running, so it is left for the next start"
                            );
                        }
                    }
                    let missed: Vec<WorkspaceId> = if following {
                        passed.left.into_iter().chain(passed.unnamed).collect()
                    } else {
                        passed.unnamed.into_iter().collect()
                    };
                    for workspace in missed {
                        let missed = misses.entry(workspace).or_insert(0);
                        *missed += 1;
                        if *missed < MOST_ATTEMPTS {
                            next.insert(workspace);
                        } else {
                            tracing::warn!(
                                "relay: manual workspace {workspace} cut off before launch could not be read or named, so it is left for the next start"
                            );
                        }
                    }
                    if next.is_empty() {
                        return;
                    }
                    only = Some(next);
                }
                Err(error) => {
                    tracing::warn!(
                        "relay: settling the manual starts cut off before launch failed: {error}"
                    );
                    return;
                }
            }
        }
    }

    fn settle(&self, workspace: WorkspaceId, cut: Cut) {
        let mut store = lock(&self.store);
        let fresh = match store.manual_workspace(workspace) {
            Ok(Some(fresh)) => fresh,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!("relay: manual workspace {workspace} could not be read: {error}");
                return;
            }
        };
        if !self.unsettled(&fresh) || lock(&self.starts).contains(&workspace) {
            return;
        }
        match store.newest_host_session(keys::session_of(workspace)) {
            Ok(None) => {}
            Ok(Some(_)) => return,
            Err(error) => {
                tracing::warn!(
                    "relay: the sessions of manual workspace {workspace} could not be read: {error}"
                );
                return;
            }
        }
        let mut next = fresh;
        match (cut, next.vims_id.is_some()) {
            (Cut::Removed, false) => next.removed = true,
            (Cut::Named(made), false) => {
                next.vims_id = Some(made);
                next.setup_failed = true;
            }
            (Cut::SetupFailed, true) => next.setup_failed = true,
            _ => return,
        }
        let written = self.write_workspace(&mut store, &next);
        drop(store);
        if written {
            self.forget_creates(workspace);
        } else {
            tracing::warn!(
                "relay: manual workspace {workspace} cut off before launch was not settled"
            );
        }
    }
}

fn absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

fn create_shape() -> Option<(String, String)> {
    let probe = Call::new("new").keyed(PROBE).argv();
    let at = probe.iter().position(|word| word == PROBE)?;
    Some((
        probe.first()?.clone(),
        probe.get(at.checked_sub(1)?)?.clone(),
    ))
}

pub(super) fn live_creates() -> Option<HashSet<String>> {
    let (command_word, flag) = create_shape()?;
    let mut command = Command::new("ps");
    command.args(["-A", "-ww", "-o", "args="]);
    match process::run_bounded(&mut command, cli::LIMIT, PS_BYTES, &SystemClock, None) {
        process::Ran::Exit {
            code: Some(0),
            stdout,
            truncated: false,
            ..
        } => Some(
            String::from_utf8_lossy(&stdout)
                .lines()
                .flat_map(|line| {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    let creating = words.contains(&command_word.as_str());
                    words
                        .windows(2)
                        .filter(|pair| creating && pair[0] == flag)
                        .map(|pair| pair[1].to_owned())
                        .collect::<Vec<_>>()
                })
                .collect(),
        ),
        _ => None,
    }
}

fn made_in(found: &[Operation]) -> Option<String> {
    found
        .iter()
        .find(|entry| entry.is_workspace())
        .map(|entry| entry.id.clone())
}

fn named(found: &[Operation]) -> Option<String> {
    made_in(found).or_else(|| found.iter().find_map(|entry| entry.workspace.clone()))
}

fn open(operation: &Operation) -> bool {
    match &operation.state {
        OpState::Running => true,
        OpState::Other(_) => !refusal_state(operation),
        OpState::Finished | OpState::Failed | OpState::Cancelled => false,
    }
}

fn creation(found: Vec<Operation>) -> Creation {
    let made = named(&found);
    let entry = made_in(&found);
    let mut taken = taken(found);
    let finished = |operation: &Operation| operation.state == OpState::Finished;
    if let Some(made) = entry
        .filter(|_| taken.is_empty() || taken.iter().any(finished))
        .or_else(|| {
            taken
                .iter()
                .filter(|operation| finished(operation))
                .find_map(|operation| operation.workspace.clone())
        })
    {
        return Creation::Named(made);
    }
    if let Some(at) = taken.iter().position(open) {
        return Creation::Running {
            operation: taken.swap_remove(at),
            made,
        };
    }
    if made.is_some() {
        let at = taken
            .iter()
            .position(|operation| operation.workspace.is_some())
            .or_else(|| last_ended(&taken));
        if let Some(at) = at {
            return ended(taken.swap_remove(at), made);
        }
    }
    if let Some(at) = taken.iter().position(finished) {
        return Creation::Unnamed(taken.swap_remove(at));
    }
    last_ended(&taken).map_or(Creation::Unsent, |at| ended(taken.swap_remove(at), None))
}

fn last_ended(taken: &[Operation]) -> Option<usize> {
    taken
        .iter()
        .rposition(|operation| !refusal_state(operation))
        .or_else(|| taken.len().checked_sub(1))
}

fn ended(operation: Operation, made: Option<String>) -> Creation {
    if refusal_state(&operation) {
        Creation::Refused { operation, made }
    } else {
        Creation::Ended { operation, made }
    }
}

pub(crate) fn refusal_state(operation: &Operation) -> bool {
    matches!(&operation.state, OpState::Other(state) if state == "refused" || state == "rejected")
}

pub(crate) fn taken(found: Vec<Operation>) -> Vec<Operation> {
    found
        .into_iter()
        .filter(|operation| !operation.is_workspace())
        .collect()
}

impl Manual {
    pub fn workspace(&self) -> WorkspaceId {
        self.record.workspace
    }

    pub fn step(&mut self) -> bool {
        if self.done {
            return true;
        }
        if self.unwritten && !self.write(|_| {}) {
            return false;
        }
        if self
            .held_until
            .is_some_and(|until| self.relay.clock.now() < until)
        {
            return false;
        }
        let Some(vims) = (self.relay.vims)() else {
            return false;
        };
        match self.stage {
            Stage::Room => {
                self.ask_room();
            }
            Stage::Create => self.create(&*vims),
            Stage::Fetch => self.fetch(&*vims),
            Stage::Branch => self.branch(&*vims),
            Stage::Provision => self.provision(&*vims),
            Stage::Launch => self.launch(),
        }
        self.done
    }

    fn key(&self, step: &WorkspaceStep) -> String {
        keys::workspace_key(self.record.workspace, step, self.attempt(step))
    }

    fn attempt(&self, step: &WorkspaceStep) -> u32 {
        self.attempts.get(&step.to_string()).copied().unwrap_or(1)
    }

    fn vcpu(&self) -> u32 {
        self.record.vcpu.unwrap_or(UNSIZED_VCPU)
    }

    fn want(&self) -> Want {
        Want {
            project: self.start.project,
            base: self.start.base.clone(),
            name: self.start.name.clone(),
            model: self.start.model.clone(),
            prompt: self.start.prompt.clone(),
        }
    }

    fn hold(&mut self) {
        self.held_until = Some(self.relay.clock.now() + REFUSED_WAIT);
    }

    fn cancelled(&mut self) {
        self.write(|record| record.removed = true);
        self.request = None;
        self.done = true;
    }

    fn ask_room(&mut self) -> Option<String> {
        if self.request.is_some_and(|id| !self.queue.holds(id)) {
            self.cancelled();
            return None;
        }
        let ask = RoomAsk {
            key: self.key(&WorkspaceStep::Create),
            kind: AskKind::ManualCreate,
            vcpu: self.vcpu(),
        };
        let admitted = match &self.relay.asker {
            Some(asker) => asker.ask(ask),
            None => Admitted::Waiting(NO_ASKER.to_owned()),
        };
        match admitted {
            Admitted::Granted => {
                if let Some(id) = self.request
                    && self.queue.begin(id).is_none()
                {
                    self.cancelled();
                    return None;
                }
                self.stage = Stage::Create;
                None
            }
            Admitted::Waiting(reason) => {
                let reason = self.relay.failure(&reason);
                self.park(&reason);
                Some(reason)
            }
        }
    }

    fn park(&mut self, reason: &str) {
        match self.request {
            Some(id) if self.queue.holds(id) => self.queue.reword_vims(id, reason),
            _ => self.request = Some(self.queue.wait_on_vims(self.want(), reason)),
        }
    }

    fn turned_back(&mut self, reason: &str) {
        let reason = self.relay.failure(reason);
        match self.request {
            Some(id) if self.queue.holds(id) => {
                self.queue
                    .finish(id, Outcome::Wait(Some(vec![vims_reason(&reason)])));
            }
            _ => self.request = Some(self.queue.wait_on_vims(self.want(), &reason)),
        }
        self.stage = Stage::Room;
    }

    fn bump(&mut self, step: &WorkspaceStep) {
        let next = self.attempt(step) + 1;
        self.attempts.insert(step.to_string(), next);
        self.hold();
    }

    fn note_trouble(&mut self, name: &str, why: &str) -> Option<String> {
        let count = {
            let count = self.trouble.entry(name.to_owned()).or_insert(0);
            *count += 1;
            *count
        };
        let why = self.relay.failure(why);
        tracing::warn!(
            "relay: {name} of manual workspace {} could not be read: {why}",
            self.record.workspace
        );
        self.hold();
        (count >= MOST_ATTEMPTS).then_some(why)
    }

    fn trouble(&mut self, step: &WorkspaceStep, why: &str) -> Called {
        match self.note_trouble(&step.to_string(), why) {
            Some(why) => Called::Gave(why),
            None => Called::Waiting,
        }
    }

    fn called(
        &mut self,
        vims: &dyn Vims,
        step: &WorkspaceStep,
        send: impl Fn(&str) -> Result<Operation, VimsError>,
    ) -> Called {
        let key = self.key(step);
        match self.reach(vims, step, &key, send) {
            Called::Op(operation) => {
                if refusal_state(&operation) {
                    self.inflight.remove(&key);
                    self.bump(step);
                    Called::Refused(Self::ended_text(&operation))
                } else {
                    Called::Op(operation)
                }
            }
            other => other,
        }
    }

    fn reach(
        &mut self,
        vims: &dyn Vims,
        step: &WorkspaceStep,
        key: &str,
        send: impl Fn(&str) -> Result<Operation, VimsError>,
    ) -> Called {
        match self.inflight.get(key).cloned() {
            Some(Some(id)) => {
                return match vims.operation(&id) {
                    Ok(operation) => {
                        self.trouble.remove(&step.to_string());
                        Called::Op(operation)
                    }
                    Err(error) => self.trouble(step, &error.to_string()),
                };
            }
            Some(None) => match vims.operations_by_key(key) {
                Ok(found) => match taken(found).pop() {
                    Some(operation) => return Called::Op(operation),
                    None => {
                        self.inflight.remove(key);
                    }
                },
                Err(error) => return self.trouble(step, &error.to_string()),
            },
            None => {}
        }
        match send(key) {
            Ok(operation) => Called::Op(operation),
            Err(VimsError::Refused { refusal, .. }) => {
                let reason = if refusal.code == PRECONDITION_FAILED {
                    format!("the workspace is not running: {refusal}")
                } else {
                    refusal.to_string()
                };
                self.bump(step);
                Called::Refused(reason)
            }
            Err(VimsError::Timeout { .. } | VimsError::Unknown { .. }) => {
                self.inflight.insert(key.to_owned(), None);
                Called::Waiting
            }
            Err(VimsError::NotRun { .. }) => {
                self.hold();
                Called::Waiting
            }
        }
    }

    fn waits_on(&mut self, operation: &Operation) -> bool {
        let waits = open(operation);
        if waits {
            self.note_unknown_state(operation);
        }
        waits
    }

    fn note_unknown_state(&mut self, operation: &Operation) {
        if let OpState::Other(state) = &operation.state
            && self.warned.insert(operation.id.clone())
        {
            tracing::warn!(
                "relay: Vims reports operation {} of manual workspace {} as {state:?}, \
                 a state this build does not know; it waits for it",
                operation.id,
                self.record.workspace
            );
        }
    }

    fn running(&mut self, step: &WorkspaceStep, operation: &Operation) -> bool {
        let going = self.waits_on(operation);
        if going {
            let key = self.key(step);
            self.inflight.insert(key, Some(operation.id.clone()));
        }
        going
    }

    fn ended_text(operation: &Operation) -> String {
        let reason = [operation.error.clone(), operation.error_message.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(": ");
        if reason.is_empty() {
            format!("Vims ended the operation as {:?}", operation.state)
        } else {
            reason
        }
    }

    fn create_answer(&mut self, vims: &dyn Vims, key: &str) -> Heard {
        match self.inflight.get(key).cloned() {
            Some(Some(id)) => {
                return match vims.operation(&id) {
                    Ok(operation) => Heard::Followed(creation(vec![operation])),
                    Err(error) => Heard::Unknown(error.to_string()),
                };
            }
            Some(None) => match vims.operations_by_key(key) {
                Err(error) => return Heard::Unknown(error.to_string()),
                Ok(found) => match creation(found) {
                    Creation::Unsent => {
                        self.inflight.remove(key);
                    }
                    read => return Heard::Read(read),
                },
            },
            None => {}
        }
        let attempt = self.attempt(&WorkspaceStep::Create);
        if attempt > self.sent {
            if let Err(error) = self.relay.keep_sent(self.record.workspace, attempt) {
                if attempt > MOST_CREATES || !self.relay.forget_creates(self.record.workspace) {
                    self.unkept(&error.to_string());
                    return Heard::Waiting;
                }
                tracing::warn!(
                    "relay: the create attempt of manual workspace {} could not be kept, so a settle reads every key it could have used: {error}",
                    self.record.workspace
                );
            }
            self.trouble.remove(UNKEPT);
            self.sent = attempt;
        }
        let source = self.record.source.clone();
        match vims.new_workspace(&source, Egress::Open, key) {
            Ok(operation) => Heard::Followed(creation(vec![operation])),
            Err(VimsError::Refused { refusal, .. }) => Heard::Refused(refusal),
            Err(VimsError::Timeout { .. } | VimsError::Unknown { .. }) => {
                self.inflight.insert(key.to_owned(), None);
                Heard::Waiting
            }
            Err(VimsError::NotRun { .. }) => {
                self.hold();
                Heard::Waiting
            }
        }
    }

    fn unkept(&mut self, why: &str) {
        let reason = format!(
            "the create attempt could not be kept on this machine, so the create is not sent: {}",
            self.relay.failure(why)
        );
        tracing::warn!(
            "relay: manual workspace {}: {reason}",
            self.record.workspace
        );
        let count = {
            let count = self.trouble.entry(UNKEPT.to_owned()).or_insert(0);
            *count += 1;
            *count
        };
        if count >= MOST_ATTEMPTS {
            self.abandon_create(&reason);
        } else {
            self.hold();
            self.park(&reason);
        }
    }

    fn name_workspace(&mut self, made: String) {
        if self.record.vims_id.is_none() {
            self.write(|record| {
                record.vims_id = Some(made);
                record.power = Power::Running;
                record.created = Some(jiff::Timestamp::now().to_string());
            });
        }
    }

    fn created(&mut self) {
        if let Some(id) = self.request.take() {
            self.queue.finish(id, Outcome::Placed);
        }
        self.stage = Stage::Fetch;
    }

    fn unknown_create(&mut self, why: &str) {
        let why = self.relay.failure(why);
        tracing::warn!(
            "relay: Vims has not said whether manual workspace {} was made: {why}",
            self.record.workspace
        );
        self.hold();
        let reason = format!("Vims has not said whether the workspace was made: {why}");
        match self.request {
            Some(id) if self.queue.holds(id) => self.queue.reword_vims(id, &reason),
            _ => self.request = Some(self.queue.wait_on_vims(self.want(), &reason)),
        }
    }

    fn create_refused(&mut self, refusal: &Refusal) {
        let reason = refusal.to_string();
        if refusal.limit.is_some() {
            self.bump(&WorkspaceStep::Create);
            self.turned_back(&reason);
        } else {
            self.abandon_create(&reason);
        }
    }

    fn create(&mut self, vims: &dyn Vims) {
        let key = self.key(&WorkspaceStep::Create);
        let read = match self.create_answer(vims, &key) {
            Heard::Read(read) => read,
            Heard::Followed(read) => match self.follow_up(vims, &key, read) {
                Some(read) => read,
                None => return,
            },
            Heard::Refused(refusal) => {
                self.create_refused(&refusal);
                return;
            }
            Heard::Unknown(why) => {
                self.unknown_create(&why);
                return;
            }
            Heard::Waiting => return,
        };
        self.act_on(key, read);
    }

    fn follow_up(&mut self, vims: &dyn Vims, key: &str, read: Creation) -> Option<Creation> {
        let id = match &read {
            Creation::Unnamed(operation)
            | Creation::Ended {
                operation,
                made: None,
            } if self.record.vims_id.is_none() => operation.id.clone(),
            _ => return Some(read),
        };
        match vims.operations_by_key(key) {
            Ok(found) => match creation(found) {
                Creation::Unsent
                | Creation::Refused { made: None, .. }
                | Creation::Ended { made: None, .. } => Some(read),
                again => Some(again),
            },
            Err(error) => {
                self.inflight.insert(key.to_owned(), Some(id));
                self.unknown_create(&error.to_string());
                None
            }
        }
    }

    fn act_on(&mut self, key: String, read: Creation) {
        match read {
            Creation::Unsent => {
                self.inflight.remove(&key);
            }
            Creation::Named(made) => {
                self.name_workspace(made);
                self.inflight.remove(&key);
                self.created();
            }
            Creation::Running { operation, .. } => {
                if let Some(made) = operation.workspace.clone() {
                    self.name_workspace(made);
                }
                self.note_unknown_state(&operation);
                self.inflight.insert(key, Some(operation.id));
            }
            Creation::Unnamed(operation) => {
                if self.record.vims_id.is_some() {
                    self.inflight.remove(&key);
                    self.created();
                } else {
                    self.inflight.insert(key, Some(operation.id));
                    self.unknown_create("Vims ended the create without naming a workspace");
                }
            }
            Creation::Ended { operation, made } => {
                if let Some(made) = made {
                    self.name_workspace(made);
                }
                self.inflight.remove(&key);
                self.abandon_create(&Self::ended_text(&operation));
            }
            Creation::Refused { operation, made } => {
                let refusal = Refusal::new(
                    operation.error.clone().unwrap_or_default(),
                    operation.error_message.clone().unwrap_or_default(),
                );
                if let Some(made) = made {
                    self.name_workspace(made);
                }
                self.inflight.remove(&key);
                if self.record.vims_id.is_some() {
                    self.abandon_create(&refusal.to_string());
                } else {
                    self.create_refused(&refusal);
                }
            }
        }
    }

    fn report(&mut self, text: &str) {
        let text = self.relay.failure(text);
        match self.request.take() {
            Some(id) if self.queue.holds(id) => self.queue.finish(id, Outcome::Failed(text)),
            _ => {
                self.queue.fail_on_vims(self.want(), text);
            }
        }
    }

    fn abandon_create(&mut self, why: &str) {
        let unnamed = self.record.vims_id.is_none();
        tracing::warn!(
            "relay: the create of manual workspace {} failed and its start ends: {}",
            self.record.workspace,
            self.relay.failure(why)
        );
        self.write(|record| {
            if unnamed {
                record.removed = true;
            } else {
                record.setup_failed = true;
            }
        });
        self.report(&format!("the workspace could not be made: {why}"));
        self.done = true;
    }

    fn exec_of(
        &self,
        name: &str,
        script: &str,
        args: Vec<String>,
        seconds: u64,
        no_wait: bool,
    ) -> Exec {
        Exec::script(script, &format!("foundry-manual-{name}"), args)
            .cwd(self.path.clone())
            .timeout(Some(seconds))
            .no_wait(no_wait)
    }

    fn ran(&mut self, vims: &dyn Vims, step: &WorkspaceStep, exec: &Exec) -> Ran {
        let Some(id) = self.record.vims_id.clone() else {
            return Ran::Waiting;
        };
        let operation = match self.called(vims, step, |key| vims.exec(&id, exec, key)) {
            Called::Op(operation) => operation,
            Called::Refused(reason) => {
                tracing::warn!(
                    "relay: a step of manual workspace {} was refused: {}",
                    self.record.workspace,
                    self.relay.failure(&reason)
                );
                return if self.attempt(step) > MOST_ATTEMPTS {
                    Ran::Ended(reason)
                } else {
                    Ran::Waiting
                };
            }
            Called::Gave(why) => return Ran::Ended(why),
            Called::Waiting => return Ran::Waiting,
        };
        if self.running(step, &operation) {
            return Ran::Waiting;
        }
        let key = self.key(step);
        let (OpState::Finished, Some(code)) = (&operation.state, operation.exit_code) else {
            self.inflight.remove(&key);
            self.trouble.remove(&step.to_string());
            return Ran::Ended(Self::ended_text(&operation));
        };
        match vims.operation_logs(&operation.id) {
            Ok(output) => {
                self.inflight.remove(&key);
                self.trouble.remove(&format!("{step} logs"));
                Ran::Exited {
                    code,
                    output: self.relay.failure(&output),
                }
            }
            Err(error) => {
                self.inflight.insert(key, Some(operation.id));
                match self.note_trouble(&format!("{step} logs"), &error.to_string()) {
                    Some(why) => Ran::Ended(why),
                    None => Ran::Waiting,
                }
            }
        }
    }

    fn provision_failed(&mut self, step: &str, output: &str) {
        tracing::warn!(
            "relay: {step} of manual workspace {} failed: {}",
            self.record.workspace,
            self.relay.failure(output)
        );
        self.write(|record| record.setup_failed = true);
        self.stage = Stage::Launch;
    }

    fn abandoned(&mut self, step: &str, why: &str) {
        tracing::warn!(
            "relay: {step} of manual workspace {} failed and its start ends: {}",
            self.record.workspace,
            self.relay.failure(why)
        );
        self.write(|record| record.setup_failed = true);
        self.report(&format!("{step} failed: {why}"));
        self.done = true;
    }

    fn fetch(&mut self, vims: &dyn Vims) {
        let refspec = if self.start.base.is_empty() {
            format!("+HEAD:{BASE_REF}")
        } else {
            format!("+refs/heads/{}:{BASE_REF}", self.start.base)
        };
        let script = FETCH_SCRIPT.replace("GIT", GIT);
        let exec = self.exec_of("fetch", &script, vec![refspec], 600, true);
        match self.ran(vims, &WorkspaceStep::Fetch, &exec) {
            Ran::Exited { code: 0, .. } => self.stage = Stage::Branch,
            Ran::Exited { output: why, .. } | Ran::Ended(why) => self.abandoned("the fetch", &why),
            Ran::Waiting => {}
        }
    }

    fn branch(&mut self, vims: &dyn Vims) {
        let script = BRANCH_SCRIPT.replace("GIT", GIT).replace("BASE", BASE_REF);
        let exec = self.exec_of(
            "branch",
            &script,
            vec![self.record.branch.clone()],
            120,
            true,
        );
        match self.ran(vims, &WorkspaceStep::Branch, &exec) {
            Ran::Exited { code: 0, .. } => self.stage = Stage::Provision,
            Ran::Exited { output: why, .. } | Ran::Ended(why) => {
                self.abandoned("making the branch", &why);
            }
            Ran::Waiting => {}
        }
    }

    fn config_trouble(&mut self, name: &str, why: &str) -> Option<Result<Vec<String>, String>> {
        self.note_trouble(name, why)
            .map(|why| Err(format!("the configuration could not be read: {why}")))
    }

    fn read_config(&mut self, vims: &dyn Vims) -> Option<Result<Vec<String>, String>> {
        let id = self.record.vims_id.clone()?;
        let looked = match self.config_op.clone() {
            Some(op) => vims.operation(&op),
            None => vims.run(
                &id,
                &self.exec_of("config", CONFIG_SCRIPT, Vec::new(), 60, false),
            ),
        };
        let operation = match looked {
            Ok(operation) => operation,
            Err(error) => return self.config_trouble("config", &error.to_string()),
        };
        self.trouble.remove("config");
        if self.waits_on(&operation) {
            self.config_op = Some(operation.id);
            return None;
        }
        self.config_op = None;
        let (OpState::Finished, Some(0)) = (&operation.state, operation.exit_code) else {
            return Some(Err(format!(
                "the configuration could not be read: {}",
                self.relay.failure(&Self::ended_text(&operation))
            )));
        };
        let text = match vims.operation_stdout(&operation.id) {
            Ok(text) => text,
            Err(error) => return self.config_trouble("config logs", &error.to_string()),
        };
        self.trouble.remove("config logs");
        if text.trim().is_empty() {
            return Some(Ok(Vec::new()));
        }
        Some(match serde_yaml_ng::from_str::<Config>(&text) {
            Ok(Config {
                factory: Some(Factory { provision }),
            }) => Ok(provision),
            Ok(_) => Ok(Vec::new()),
            Err(error) => Err(format!(
                ".dw/config.yml could not be read: {}",
                self.relay.failure(&error.to_string())
            )),
        })
    }

    fn provision(&mut self, vims: &dyn Vims) {
        if self.commands.is_none() {
            match self.read_config(vims) {
                None => {}
                Some(Ok(commands)) => self.commands = Some(commands),
                Some(Err(why)) => self.provision_failed("reading the configuration", &why),
            }
            return;
        }
        let commands = self.commands.clone().unwrap_or_default();
        if commands.is_empty() {
            self.stage = Stage::Launch;
            return;
        }
        let exec = self.exec_of("provision", PROVISION_SCRIPT, commands, 3600, true);
        match self.ran(vims, &WorkspaceStep::Provision, &exec) {
            Ran::Exited { code: 0, .. } => self.stage = Stage::Launch,
            Ran::Exited { output: why, .. } | Ran::Ended(why) => {
                self.provision_failed("provision", &why);
            }
            Ran::Waiting => {}
        }
    }

    fn launch(&mut self) {
        let Some(vims_id) = self.record.vims_id.clone() else {
            return;
        };
        let workspace = self.record.workspace;
        match self.relay.marked(workspace) {
            Ok(true) => self.done = true,
            Ok(false) => self.own_session(vims_id),
            Err(refusal) => {
                tracing::warn!(
                    "relay: manual workspace {workspace} could not be read: {refusal:?}"
                );
            }
        }
    }

    fn own_session(&mut self, vims_id: String) {
        let workspace = self.record.workspace;
        let session = keys::session_of(workspace);
        let repo = crate::factory::github_repo(&self.project.repo).unwrap_or_default();
        let hooks =
            hook::settings(&Kind::Manual, &scripts::session_dir(session), &repo).to_string();
        self.relay.own(Plan {
            session,
            workspace,
            vims: vims_id,
            project: self.project.id,
            task: SessionTask::Manual,
            generation: 1,
            vcpu: self.vcpu(),
            power: Power::Running,
            launch: Some(Launch {
                checkout: format!("/{}", self.path),
                model: self.start.model.clone(),
                resume: None,
                kind: Kind::Manual,
                hooks,
            }),
            prompt: self.start.prompt.clone(),
        });
        match self.relay.marked(workspace) {
            Ok(false) => {}
            Ok(true) => self.relay.retire_on(workspace),
            Err(refusal) => {
                tracing::warn!(
                    "relay: manual workspace {workspace} could not be read after its owner was made, so the owner is retired: {refusal:?}"
                );
                self.relay.retire_on(workspace);
            }
        }
        self.done = true;
    }

    fn write(&mut self, change: impl FnOnce(&mut ManualWorkspace)) -> bool {
        let mut next = self.record.clone();
        change(&mut next);
        let written = {
            let mut store = lock(&self.relay.store);
            match store.manual_workspace(next.workspace) {
                Ok(stored) => {
                    if let Some(stored) = stored {
                        next.removal_asked |= stored.removal_asked;
                        next.removed |= stored.removed;
                    }
                    self.relay.write_workspace(&mut store, &next)
                }
                Err(error) => {
                    tracing::warn!(
                        "relay: manual workspace {} could not be read: {error}",
                        next.workspace
                    );
                    false
                }
            }
        };
        if written && (next.vims_id.is_some() || next.removed || next.setup_failed) {
            self.relay.forget_creates(next.workspace);
        }
        self.record = next;
        self.unwritten = !written;
        written
    }
}

pub(super) struct Settling(tokio::task::AbortHandle);

impl Drop for Settling {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Drop for Manual {
    fn drop(&mut self) {
        lock(&self.relay.starts).remove(&self.record.workspace);
    }
}

pub async fn drive(mut manual: Manual) {
    loop {
        let clock = manual.relay.clock.clone();
        let began = clock.now();
        let stepped = tokio::task::spawn_blocking(move || {
            let done = manual.step();
            (manual, done)
        })
        .await;
        match stepped {
            Ok((_, true)) => return,
            Ok((back, false)) => manual = back,
            Err(error) => {
                tracing::warn!("relay: a manual workspace's start failed: {error}");
                return;
            }
        }
        while clock.now().saturating_sub(began) < READ_EVERY {
            tokio::time::sleep(POLL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use bytes::Bytes;
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, HostKind, HostOptions, HostSettings, ManualWorkspace,
        ProjectHost, VimsOptions, VimsSettings,
    };
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
    use foundry_proto::messages::HOST_SESSIONS_SINCE;
    use foundry_proto::settings::{Machine, Project, SharedSettings};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::vims::admission::{Asker, Carry, RoomAsk};
    use crate::factory::vims::fake::real;
    use crate::factory::vims::relay::keys::{self, WorkspaceStep};
    use crate::factory::vims::relay::schedule::READ_EVERY;
    use crate::factory::vims::relay::{Client, Relay};
    use crate::factory::vims::{Call, FakeVims, Reply, Vims};
    use crate::placement::Queue;
    use crate::store::Store;
    use crate::sync::call::{Answer, CallError};

    const MADE: &str = "wsp_made";
    const REPO: &str = "https://github.com/original-solutions/foundry";
    const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;
    const FULL: &str = "Vims is full: 8 of 8 vCPU in use";
    const PROMPT: &str = "fix the flaky test";

    fn hide() -> crate::factory::ledger::Hide {
        Arc::new(|text: &str| text.replace("gw-key-old-0123", "***"))
    }

    fn me() -> MachineId {
        MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0001))
    }

    fn peer() -> MachineId {
        MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0002))
    }

    fn project() -> ProjectId {
        ProjectId(Uuid::from_u128(5))
    }

    fn machine(id: MachineId, name: &str) -> Machine {
        Machine {
            id,
            name: name.into(),
            address: "a".into(),
            key: Hex::default(),
        }
    }

    fn settings(template: &str) -> SharedSettings {
        let mut settings = SharedSettings {
            seq: 1,
            machines: vec![machine(me(), "here")],
            projects: vec![Project {
                id: project(),
                name: "foundry".into(),
                repo: REPO.into(),
            }],
            ..SharedSettings::default()
        };
        settings
            .host
            .insert(HostKind::Vims, HostSettings::Vims(VimsSettings::default()));
        settings.project_host.insert(
            project(),
            ProjectHost {
                on: false,
                paused: false,
                login: String::new(),
                options: HostOptions::Vims(VimsOptions {
                    template: template.into(),
                    gate_template: String::new(),
                }),
            },
        );
        settings
    }

    fn ready() -> SharedSettings {
        settings("portal")
    }

    fn typed(name: &str, base: &str) -> Start {
        Start {
            project: project(),
            base: base.into(),
            name: name.into(),
            model: "claude-opus-5-5".into(),
            prompt: Some(PROMPT.into()),
        }
    }

    fn start() -> Start {
        typed("fix the flaky test", "")
    }

    fn op(id: &str, code: i32) -> String {
        json!({"id": id, "status": "succeeded", "exitCode": code}).to_string()
    }

    struct Room {
        granted: Mutex<bool>,
        asked: Mutex<Vec<RoomAsk>>,
    }

    impl Carry for Room {
        fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
            self.asked
                .lock()
                .unwrap()
                .push(serde_json::from_slice(body).unwrap());
            let reply = if *self.granted.lock().unwrap() {
                json!({"granted": true})
            } else {
                json!({"granted": false, "reason": FULL})
            };
            Ok(Answer {
                status: 200,
                body: Bytes::from(reply.to_string()),
            })
        }
    }

    struct Rig {
        _dir: tempfile::TempDir,
        vims: Arc<FakeVims>,
        store: Arc<Mutex<Store>>,
        clock: Arc<FakeClock>,
        room: Arc<Room>,
        relay: Arc<Relay>,
        queue: Arc<Queue>,
        live: Arc<Mutex<Option<HashSet<String>>>>,
    }

    impl Rig {
        fn new() -> Self {
            let vims = Arc::new(FakeVims::new());
            let client: Arc<dyn Vims> = vims.clone();
            Self::with(vims, Box::new(move || Some(client.clone())), ready())
        }

        fn with(vims: Arc<FakeVims>, client: Client, held: SharedSettings) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Mutex::new(Store::open(dir.path().join("a.db")).unwrap()));
            assert!(store.lock().unwrap().apply_settings(held).unwrap());
            let clock = Arc::new(FakeClock::new());
            let room = Arc::new(Room {
                granted: Mutex::new(true),
                asked: Mutex::default(),
            });
            let mut relay = Relay::new(
                me(),
                store.clone(),
                dir.path().join("relay"),
                clock.clone(),
                client,
                Some(Asker::new(room.clone())),
                hide(),
            );
            let live = Arc::new(Mutex::new(Some(HashSet::new())));
            let answer = live.clone();
            relay.live_creates = Box::new(move || answer.lock().unwrap().clone());
            Self {
                _dir: dir,
                vims,
                store,
                clock,
                room,
                relay: Arc::new(relay),
                queue: Arc::new(Queue::new(me())),
                live,
            }
        }

        fn script(&self, config: &str, provision: i32) {
            self.vims.on(
                "templates show",
                Reply::ok(real::template(
                    "portal",
                    Some("golden:abc"),
                    &[("original-solutions/foundry", "/workspace/foundry")],
                    Some(4),
                )),
            );
            self.vims.workspace(MADE);
            self.vims.on(
                "new",
                Reply::ok(
                    json!({"id": "op_new", "status": "succeeded", "workspaceId": MADE}).to_string(),
                ),
            );
            for (step, id, code, logs) in [
                ("fetch", "op_fetch", 0, "fetched"),
                ("branch", "op_branch", 0, "switched"),
                ("config", "op_config", 0, config),
                ("provision", "op_provision", provision, "setup output"),
            ] {
                self.vims.when(
                    "exec",
                    &format!("foundry-manual-{step}"),
                    Reply::ok(op(id, code)),
                );
                self.vims.when("operation logs", id, Reply::ok(logs));
            }
        }

        fn grant(&self, granted: bool) {
            *self.room.granted.lock().unwrap() = granted;
        }

        fn begin(&self, start: Start) -> Result<(Begun, Manual), Refused> {
            self.relay.start_manual(&self.queue, start)
        }

        fn finish(&self, manual: &mut Manual) {
            for _ in 0..200 {
                if manual.step() {
                    return;
                }
                self.clock.advance(READ_EVERY);
            }
            panic!("the start never ended: {:?}", self.vims.calls());
        }

        fn records(&self) -> Vec<ManualWorkspace> {
            self.store.lock().unwrap().manual_workspaces().unwrap()
        }

        fn calls(&self, command: &str) -> Vec<Call> {
            self.vims
                .calls()
                .into_iter()
                .filter(|call| call.command() == command)
                .collect()
        }

        fn execs(&self, step: &str) -> Vec<Call> {
            let name = format!("foundry-{step}");
            self.calls("exec")
                .into_iter()
                .filter(|call| call.argv().contains(&name))
                .collect()
        }

        fn ready_and_started(&self) -> (WorkspaceId, Manual) {
            self.script("", 0);
            let (begun, manual) = self.begin(start()).unwrap();
            let Begun::Going { workspace } = begun else {
                panic!("{begun:?}");
            };
            (workspace, manual)
        }
    }

    mod refusals {
        use super::*;

        fn protocols(pairs: &[(MachineId, u16)]) -> BTreeMap<MachineId, u16> {
            pairs.iter().copied().collect()
        }

        fn check(held: &SharedSettings, holds: bool, start: &Start) -> Result<(), Refused> {
            refused(held, me(), &protocols(&[]), holds, start).map(|_| ())
        }

        #[test]
        fn an_unknown_project_is_refused() {
            let other = Start {
                project: ProjectId(Uuid::from_u128(99)),
                ..start()
            };
            let why = check(&ready(), true, &other).unwrap_err();
            assert!(why.why.contains("project"), "{why:?}");
            assert_eq!(why.field, Some("project"));
        }

        #[test]
        fn a_machine_below_the_floor_or_with_no_known_protocol_refuses_the_whole_fleet() {
            let mut held = ready();
            held.machines.push(machine(peer(), "old-mini"));
            let none = refused(&held, me(), &protocols(&[]), true, &start()).unwrap_err();
            assert!(none.why.contains("old-mini"), "{none:?}");
            assert!(none.why.contains("HOST_SESSIONS_SINCE"), "{none:?}");

            let below = protocols(&[(peer(), HOST_SESSIONS_SINCE - 1)]);
            let old = refused(&held, me(), &below, true, &start()).unwrap_err();
            assert!(old.why.contains("old-mini"), "{old:?}");
            assert!(
                old.why.contains(&(HOST_SESSIONS_SINCE - 1).to_string()),
                "{old:?}"
            );
            assert!(old.why.contains("HOST_SESSIONS_SINCE"), "{old:?}");

            let level = protocols(&[(peer(), HOST_SESSIONS_SINCE)]);
            assert!(refused(&held, me(), &level, true, &start()).is_ok());
        }

        #[test]
        fn a_github_project_of_any_owner_with_a_template_starts() {
            for repo in [
                "https://github.com/someone-else/foundry",
                "https://github.com/Acme/widget.git",
            ] {
                let mut held = settings("portal");
                held.projects[0].repo = repo.into();
                assert!(check(&held, true, &start()).is_ok(), "{repo}");
            }
        }

        #[test]
        fn a_repo_that_is_not_on_github_is_refused_with_the_not_on_github_reason() {
            let mut held = settings("portal");
            held.projects[0].repo = "https://example.invalid/original-solutions/foundry".into();
            let why = check(&held, true, &start()).unwrap_err();
            assert_eq!(why.why, rules::NOT_ON_GITHUB);
            assert_eq!(why.field, Some("project"));
        }

        #[test]
        fn a_project_with_no_template_is_refused() {
            let held = settings("  ");
            let why = check(&held, true, &start()).unwrap_err();
            assert!(why.why.contains("template"), "{why:?}");
            assert_eq!(why.field, Some("project"));
            let mut bare = ready();
            bare.project_host.clear();
            assert!(check(&bare, true, &start()).is_err());
        }

        #[test]
        fn a_machine_with_no_vims_token_is_refused() {
            let why = check(&ready(), false, &start()).unwrap_err();
            assert!(why.why.contains("Vims token"), "{why:?}");
        }

        #[test]
        fn a_name_or_a_base_git_would_read_as_a_flag_is_refused() {
            assert!(
                check(&ready(), true, &typed("fix", "-x"))
                    .unwrap_err()
                    .field
                    == Some("base")
            );
            assert!(check(&ready(), true, &typed("fix", "a..b")).is_err());
            assert!(check(&ready(), true, &typed("fix", "release/1.2")).is_ok());
            assert!(check(&ready(), true, &typed("fix it", "main")).is_ok());
        }

        #[test]
        fn start_reads_the_protocols_the_links_noted_and_the_token_of_the_relay() {
            let mut held = ready();
            held.machines.push(machine(peer(), "old-mini"));
            let vims = Arc::new(FakeVims::new());
            let client: Arc<dyn Vims> = vims.clone();
            let rig = Rig::with(vims, Box::new(move || Some(client.clone())), held.clone());
            let why = rig.begin(start()).err().unwrap();
            assert!(why.why.contains("old-mini"), "{why:?}");
            assert!(rig.records().is_empty());
            assert!(rig.vims.calls().is_empty());

            let vims = Arc::new(FakeVims::new());
            let rig = Rig::with(vims, Box::new(|| None), ready());
            let why = rig.begin(start()).err().unwrap();
            assert!(why.why.contains("Vims token"), "{why:?}");
            assert!(rig.records().is_empty());
        }

        #[test]
        fn a_retired_template_or_one_without_a_source_is_refused_before_anything_is_written() {
            for (answer, word) in [
                (
                    real::retired(&real::template(
                        "portal",
                        Some("golden:abc"),
                        &[("original-solutions/foundry", "/w")],
                        Some(4),
                    )),
                    "retired",
                ),
                (
                    real::template(
                        "portal",
                        None,
                        &[("original-solutions/foundry", "/w")],
                        Some(4),
                    ),
                    "source key",
                ),
                (
                    real::template(
                        "portal",
                        Some("golden:abc"),
                        &[("other/repo", "/w")],
                        Some(4),
                    ),
                    "no source for",
                ),
            ] {
                let rig = Rig::new();
                rig.vims.on("templates show", Reply::ok(answer));
                let why = rig.begin(start()).err().unwrap();
                assert!(why.why.contains(word), "{why:?}");
                assert!(rig.records().is_empty());
                assert!(rig.calls("new").is_empty());
            }
        }
    }

    mod starts {
        use super::*;

        #[test]
        fn a_create_that_waits_for_room_is_recorded_first_and_starts_when_room_comes() {
            let rig = Rig::new();
            rig.script("factory:\n  provision:\n    - make setup\n", 0);
            rig.grant(false);

            let (begun, mut manual) = rig.begin(start()).unwrap();
            let Begun::Waiting { request, reasons } = begun else {
                panic!("{begun:?}");
            };
            assert_eq!(reasons, [format!("Vims: {FULL}")]);
            let records = rig.records();
            assert_eq!(records.len(), 1);
            let record = &records[0];
            assert_eq!(record.owner, me());
            assert_eq!(record.vims_id, None);
            assert_eq!(record.name, "fix the flaky test");
            assert_eq!(record.branch, "fix-the-flaky-test");
            assert_eq!(record.project, project());
            assert_eq!(record.source, "golden:abc");
            assert_eq!(record.vcpu, Some(4));
            assert!(!record.setup_failed && !record.removed);
            assert!(rig.calls("new").is_empty());
            assert!(rig.calls("exec").is_empty());
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, request);
            assert_eq!(listed[0].reasons, [format!("Vims: {FULL}")]);

            assert!(!manual.step());
            assert!(rig.calls("new").is_empty());
            assert!(rig.room.asked.lock().unwrap().len() >= 2);

            rig.grant(true);
            rig.finish(&mut manual);

            let workspace = record.workspace;
            let key = |step: WorkspaceStep| keys::workspace_key(workspace, &step, 1);
            assert_eq!(
                rig.calls("new")[0].key(),
                Some(key(WorkspaceStep::Create).as_str())
            );
            for (step, name) in [
                (WorkspaceStep::Fetch, "fetch"),
                (WorkspaceStep::Branch, "branch"),
                (WorkspaceStep::Provision, "provision"),
            ] {
                let sent = rig.execs(&format!("manual-{name}"));
                assert_eq!(sent.len(), 1, "{name}");
                assert_eq!(sent[0].key(), Some(key(step).as_str()));
            }
            let calls = rig.vims.calls();
            let at = |needle: &str| {
                calls
                    .iter()
                    .position(|call| call.argv().iter().any(|arg| arg.contains(needle)))
                    .unwrap()
            };
            assert!(at("golden:abc") < at("foundry-manual-fetch"));
            assert!(at("foundry-manual-fetch") < at("foundry-manual-branch"));
            assert!(at("foundry-manual-branch") < at("foundry-manual-config"));
            assert!(at("foundry-manual-config") < at("foundry-manual-provision"));
            let record = rig.records().remove(0);
            assert_eq!(record.vims_id.as_deref(), Some(MADE));
            assert!(!record.setup_failed);
            assert!(rig.queue.list().is_empty());
            assert!(rig.relay.owns(keys::session_of(workspace)));
        }

        #[test]
        fn a_request_cancelled_while_it_waits_marks_the_record_removed_and_makes_nothing() {
            let rig = Rig::new();
            rig.script("", 0);
            rig.grant(false);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            let Begun::Waiting { request, .. } = begun else {
                panic!("{begun:?}");
            };
            rig.queue.cancel(request).unwrap();
            rig.grant(true);
            rig.finish(&mut manual);
            assert!(rig.records()[0].removed);
            assert!(rig.calls("new").is_empty());
            assert!(!rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
        }

        #[test]
        fn a_create_vims_refuses_waits_thirty_seconds_and_asks_again_with_vimss_reason() {
            let rig = Rig::new();
            rig.vims.on(
                "new",
                Reply::refused("CREDIT_EXHAUSTED", "out of credit gw-key-old-0123"),
            );
            rig.script("", 0);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            assert!(matches!(begun, Begun::Going { .. }));
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 1);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert!(listed[0].reasons[0].starts_with("Vims: "), "{listed:?}");
            assert!(listed[0].reasons[0].contains("out of credit"), "{listed:?}");
            assert!(
                !listed[0].reasons[0].contains("gw-key-old-0123"),
                "{listed:?}"
            );
            assert_eq!(listed[0].error, None);

            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 1, "nothing is sent inside the wait");
            rig.clock.advance(std::time::Duration::from_secs(30));
            rig.finish(&mut manual);
            let new = rig.calls("new");
            assert_eq!(new.len(), 2);
            let workspace = rig.records()[0].workspace;
            assert_eq!(
                new[1].key(),
                Some(keys::workspace_key(workspace, &WorkspaceStep::Create, 2).as_str())
            );
            assert!(rig.queue.list().is_empty());
            assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
        }

        #[test]
        fn a_failed_provision_marks_the_record_and_the_workspace_is_still_launched() {
            let rig = Rig::new();
            rig.script(
                "factory:\n  provision:\n    - make setup\n    - make more\n",
                1,
            );
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);

            let record = rig.records().remove(0);
            assert!(record.setup_failed, "{record:?}");
            assert_eq!(record.vims_id.as_deref(), Some(MADE));
            assert!(!record.removed);
            assert!(rig.relay.owns(keys::session_of(record.workspace)));
            let provision = rig.execs("manual-provision");
            assert_eq!(provision.len(), 1);
            let argv = provision[0].argv();
            assert!(argv.contains(&"make setup".to_owned()), "{argv:?}");
            assert!(argv.contains(&"make more".to_owned()), "{argv:?}");
        }

        #[test]
        fn a_workspace_with_no_provision_commands_runs_none() {
            let rig = Rig::new();
            rig.script("factory:\n  gate: []\n", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert!(rig.execs("manual-provision").is_empty());
            assert!(!rig.records()[0].setup_failed);
        }

        #[test]
        fn a_config_that_does_not_parse_marks_the_record_and_the_workspace_is_launched() {
            let rig = Rig::new();
            rig.script("factory: [unclosed", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert!(rig.records()[0].setup_failed);
            assert!(rig.execs("manual-provision").is_empty());
            assert!(rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
        }

        #[test]
        fn the_first_prompt_reaches_the_workspace_on_standard_input_and_in_no_argument() {
            let rig = Rig::new();
            let (workspace, mut manual) = rig.ready_and_started();
            rig.finish(&mut manual);
            let session = keys::session_of(workspace);

            for _ in 0..4 {
                rig.clock.advance(READ_EVERY);
                rig.relay.tick();
            }
            assert!(
                rig.execs("relay-prompt").is_empty(),
                "not before SessionStart"
            );
            rig.vims.append(MADE, session, START);
            for _ in 0..4 {
                rig.clock.advance(READ_EVERY);
                rig.relay.tick();
            }

            let prompts = rig.execs("relay-prompt");
            assert_eq!(prompts.len(), 1, "{:?}", rig.vims.calls());
            assert_eq!(prompts[0].stdin(), PROMPT.as_bytes());
            for call in rig.vims.calls() {
                assert!(
                    !call.argv().iter().any(|arg| arg.contains(PROMPT)),
                    "{call:?}"
                );
            }
            let launches = rig.execs("relay-launch");
            assert_eq!(launches.len(), 1);
            assert!(
                launches[0]
                    .argv()
                    .contains(&"/workspace/foundry".to_owned())
            );
            assert!(launches[0].argv().contains(&"claude-opus-5-5".to_owned()));
        }

        #[test]
        fn a_lost_answer_to_the_create_is_looked_up_by_its_key_and_makes_one_workspace() {
            let rig = Rig::new();
            rig.script("", 0);
            rig.vims.lose("golden:abc");
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.calls("new").len(), 1);
            assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
        }
    }

    mod review {
        use super::*;
        use crate::placement::Phase;

        const CONFIG: &str = "factory:\n  provision:\n    - make setup\n";

        fn session(rig: &Rig) -> foundry_proto::ids::SessionId {
            keys::session_of(rig.records()[0].workspace)
        }

        fn ended(id: &str, state: &str, workspace: Option<&str>) -> Reply {
            let mut body = json!({"id": id, "status": state});
            if let Some(workspace) = workspace {
                body["workspaceId"] = json!(workspace);
            }
            Reply::ok(body.to_string())
        }

        #[test]
        fn a_create_that_ended_failed_naming_a_workspace_keeps_it_and_is_never_sent_again() {
            let rig = Rig::new();
            rig.vims.on("new", ended("op_new", "failed", Some("wsp_x")));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            let record = rig.records().remove(0);
            assert_eq!(record.vims_id.as_deref(), Some("wsp_x"));
            assert!(record.setup_failed);
            assert_eq!(rig.calls("new").len(), 1);
            assert!(rig.relay.standing(session(&rig)).is_none());
        }

        #[test]
        fn a_create_that_finished_naming_no_workspace_is_never_sent_again() {
            let rig = Rig::new();
            rig.vims.on("new", ended("op_new", "succeeded", None));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            for _ in 0..6 {
                assert!(!manual.step());
                rig.clock.advance(std::time::Duration::from_secs(31));
            }
            let record = rig.records().remove(0);
            assert_eq!(record.vims_id, None);
            assert!(!record.removed);
            assert_eq!(rig.calls("new").len(), 1);
            assert!(rig.relay.standing(session(&rig)).is_none());
        }

        #[test]
        fn a_provision_that_ended_with_no_exit_code_is_run_once_and_the_session_still_launches() {
            let rig = Rig::new();
            rig.vims.when(
                "exec",
                "foundry-manual-provision",
                ended("op_prov", "failed", None),
            );
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.execs("manual-provision").len(), 1);
            assert!(rig.records()[0].setup_failed);
            assert!(rig.relay.owns(session(&rig)));
        }

        #[test]
        fn a_fetch_or_a_branch_that_exits_non_zero_ends_the_start_with_no_launch() {
            for (step, later) in [("fetch", "manual-branch"), ("branch", "manual-provision")] {
                let rig = Rig::new();
                rig.vims.when(
                    "exec",
                    &format!("foundry-manual-{step}"),
                    Reply::ok(op("op_bad", 1)),
                );
                rig.vims
                    .when("operation logs", "op_bad", Reply::ok("fatal"));
                rig.script(CONFIG, 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                assert!(rig.records()[0].setup_failed, "{step}");
                assert!(rig.execs(later).is_empty(), "{step}");
                assert!(rig.relay.standing(session(&rig)).is_none(), "{step}");
            }
        }

        #[test]
        fn a_create_whose_key_lists_a_refused_operation_is_sent_again_under_the_next_attempt() {
            let rig = Rig::new();
            rig.vims.on(
                "new",
                Reply::ok(
                    json!({"id": "op_r", "status": "refused", "error": {"code": "CREDIT_EXHAUSTED", "message": "no"}})
                        .to_string(),
                ),
            );
            rig.vims.lose("golden:abc");
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            assert!(!manual.step());
            assert!(!manual.step());
            assert_eq!(rig.queue.list().len(), 1);
            rig.finish(&mut manual);
            let workspace = rig.records()[0].workspace;
            let new = rig.calls("new");
            assert_eq!(new.len(), 2);
            assert_eq!(
                new[1].key(),
                Some(keys::workspace_key(workspace, &WorkspaceStep::Create, 2).as_str())
            );
            assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
        }

        #[test]
        fn a_provision_refused_past_the_cap_marks_the_record_and_launches() {
            let rig = Rig::new();
            for _ in 0..MOST_ATTEMPTS + 2 {
                rig.vims.when(
                    "exec",
                    "foundry-manual-provision",
                    Reply::refused("QUOTA_EXCEEDED", "busy"),
                );
            }
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.execs("manual-provision").len(), MOST_ATTEMPTS as usize);
            assert!(rig.records()[0].setup_failed);
            assert!(rig.relay.owns(session(&rig)));
        }

        #[test]
        fn the_fleet_at_the_floor_starts_and_one_below_it_is_refused_naming_its_protocol() {
            let mut held = ready();
            held.machines.push(machine(peer(), "old-mini"));
            let vims = Arc::new(FakeVims::new());
            let client: Arc<dyn Vims> = vims.clone();
            let rig = Rig::with(vims, Box::new(move || Some(client.clone())), held);
            rig.script("", 0);
            let below = HOST_SESSIONS_SINCE - 1;
            rig.store
                .lock()
                .unwrap()
                .note_factory_link(peer(), below)
                .unwrap();
            let why = rig.begin(start()).err().unwrap();
            assert!(why.why.contains(&below.to_string()), "{why:?}");
            assert!(rig.records().is_empty());
            rig.store
                .lock()
                .unwrap()
                .note_factory_link(peer(), HOST_SESSIONS_SINCE)
                .unwrap();
            assert!(rig.begin(start()).is_ok());
            assert_eq!(rig.records().len(), 1);
        }

        #[test]
        fn the_fetch_names_the_base_and_the_branch_the_typed_name() {
            for (base, refspec) in [
                ("release/1.2", "+refs/heads/release/1.2:refs/foundry/base"),
                ("", "+HEAD:refs/foundry/base"),
            ] {
                let rig = Rig::new();
                rig.script("", 0);
                let (_, mut manual) = rig.begin(typed("fix the flaky test", base)).unwrap();
                rig.finish(&mut manual);
                assert!(
                    rig.execs("manual-fetch")[0]
                        .argv()
                        .contains(&refspec.to_owned())
                );
                assert!(
                    rig.execs("manual-branch")[0]
                        .argv()
                        .contains(&"fix-the-flaky-test".to_owned())
                );
            }
        }

        #[test]
        fn a_name_that_is_not_a_plain_branch_once_made_safe_is_refused_on_the_name() {
            let why = refused(
                &ready(),
                me(),
                &BTreeMap::new(),
                true,
                &typed("caf\u{e9}", ""),
            )
            .unwrap_err();
            assert_eq!(why.field, Some("name"));
        }

        #[test]
        fn a_refused_create_after_a_grant_leaves_the_one_request_waiting_under_its_id() {
            let rig = Rig::new();
            rig.grant(false);
            rig.vims
                .on("new", Reply::refused("CREDIT_EXHAUSTED", "no credit"));
            rig.script("", 0);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            let Begun::Waiting { request, .. } = begun else {
                panic!("{begun:?}");
            };
            rig.grant(true);
            assert!(!manual.step());
            assert!(!manual.step());
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, request);
            assert_eq!(listed[0].state, Phase::Waiting);
            assert!(listed[0].reasons[0].contains("no credit"), "{listed:?}");
        }

        #[test]
        fn a_cancelled_request_is_never_asked_for_again() {
            let rig = Rig::new();
            rig.script("", 0);
            rig.grant(false);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            let Begun::Waiting { request, .. } = begun else {
                panic!("{begun:?}");
            };
            rig.queue.cancel(request).unwrap();
            let asked = rig.room.asked.lock().unwrap().len();
            rig.grant(true);
            rig.finish(&mut manual);
            assert_eq!(rig.room.asked.lock().unwrap().len(), asked);
        }
    }

    mod cycle_two {
        use super::*;
        use crate::placement::Phase;

        const CONFIG: &str = "factory:\n  provision:\n    - make setup\n";

        fn session(rig: &Rig) -> foundry_proto::ids::SessionId {
            keys::session_of(rig.records()[0].workspace)
        }

        fn status(id: &str, state: &str, extra: serde_json::Value) -> Reply {
            let mut body = json!({"id": id, "status": state});
            if let serde_json::Value::Object(extra) = extra {
                for (key, value) in extra {
                    body[key] = value;
                }
            }
            Reply::ok(body.to_string())
        }

        #[test]
        fn a_create_in_a_state_this_build_does_not_know_is_waited_for_and_sent_once() {
            let rig = Rig::new();
            rig.vims
                .on("new", status("op_new", "provisioning", json!({})));
            rig.vims.on(
                "operation show",
                status("op_new", "succeeded", json!({"workspaceId": MADE})),
            );
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.calls("new").len(), 1);
            assert_eq!(rig.execs("manual-fetch").len(), 1);
            assert!(rig.relay.owns(session(&rig)));
            assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
        }

        #[test]
        fn a_provision_in_an_unknown_state_is_waited_for_and_launches_when_it_finished() {
            let rig = Rig::new();
            rig.vims.when(
                "exec",
                "foundry-manual-provision",
                status("op_p", "provisioning", json!({})),
            );
            rig.vims.when(
                "operation show",
                "op_p",
                status("op_p", "succeeded", json!({"exitCode": 0})),
            );
            rig.vims.when("operation logs", "op_p", Reply::ok("done"));
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            for _ in 0..4 {
                manual.step();
                rig.clock.advance(READ_EVERY);
                if !rig.execs("manual-provision").is_empty() {
                    break;
                }
            }
            assert!(!rig.relay.owns(session(&rig)));
            rig.finish(&mut manual);
            assert_eq!(rig.execs("manual-provision").len(), 1);
            assert!(!rig.records()[0].setup_failed);
            assert!(rig.relay.owns(session(&rig)));
        }

        #[test]
        fn a_config_read_in_an_unknown_state_is_waited_for_and_its_provision_runs() {
            let rig = Rig::new();
            rig.vims.when(
                "exec",
                "foundry-manual-config",
                status("op_cfg", "provisioning", json!({})),
            );
            rig.vims.when(
                "operation show",
                "op_cfg",
                status("op_cfg", "succeeded", json!({"exitCode": 0})),
            );
            rig.vims.when("operation logs", "op_cfg", Reply::ok(CONFIG));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.execs("manual-provision").len(), 1);
            assert!(!rig.records()[0].setup_failed);
        }

        #[test]
        fn a_config_read_takes_only_what_it_printed_on_stdout() {
            let rig = Rig::new();
            rig.vims.when(
                "exec",
                "foundry-manual-config",
                status("op_cfg", "provisioning", json!({})),
            );
            rig.vims.when(
                "operation show",
                "op_cfg",
                status("op_cfg", "succeeded", json!({"exitCode": 0})),
            );
            rig.vims.when(
                "operation logs",
                "op_cfg",
                Reply::ok(crate::factory::vims::fake::real::streamed(
                    "bash: line 1: warning: setlocale: LC_ALL: cannot change locale\n",
                    CONFIG,
                    0,
                )),
            );
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.execs("manual-provision").len(), 1);
            assert!(!rig.records()[0].setup_failed);
        }

        #[test]
        fn a_fetch_that_exits_128_on_a_start_that_went_ahead_lists_one_failed_request() {
            let rig = Rig::new();
            rig.vims
                .when("exec", "foundry-manual-fetch", Reply::ok(op("op_bad", 128)));
            rig.vims
                .when("operation logs", "op_bad", Reply::ok("fatal: no remote"));
            rig.script(CONFIG, 0);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            assert!(matches!(begun, Begun::Going { .. }));
            rig.finish(&mut manual);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].state, Phase::Failed);
            assert!(
                listed[0]
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("fatal: no remote")),
                "{listed:?}"
            );
            assert!(rig.records()[0].setup_failed);
            assert!(rig.relay.standing(session(&rig)).is_none());
        }

        #[test]
        fn a_create_that_ended_failed_is_never_listed_placed_first() {
            let rig = Rig::new();
            rig.grant(false);
            rig.vims.on("new", status("op_new", "failed", json!({})));
            rig.script("", 0);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            let Begun::Waiting { request, .. } = begun else {
                panic!("{begun:?}");
            };
            rig.grant(true);
            assert!(!manual.step());
            assert!(manual.step());
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].id, request);
            assert_eq!(listed[0].state, Phase::Failed);
            assert!(rig.records()[0].removed);
        }

        #[test]
        fn an_exec_whose_operation_cannot_be_read_ends_its_step_after_the_most_attempts() {
            let rig = Rig::new();
            rig.vims.when(
                "exec",
                "foundry-manual-provision",
                status("op_p", "running", json!({})),
            );
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            for _ in 0..200 {
                if manual.step() {
                    break;
                }
                rig.clock.advance(std::time::Duration::from_secs(31));
            }
            assert_eq!(rig.execs("manual-provision").len(), 1);
            assert!(rig.records()[0].setup_failed);
            assert!(rig.relay.owns(session(&rig)));
            let shows = rig
                .calls("operation show")
                .into_iter()
                .filter(|call| call.argv().contains(&"op_p".to_owned()))
                .count();
            assert_eq!(shows, MOST_ATTEMPTS as usize);
        }

        #[test]
        fn a_config_that_cannot_be_read_the_most_times_marks_the_record_and_launches() {
            let rig = Rig::new();
            for _ in 0..MOST_ATTEMPTS {
                rig.vims
                    .when("exec", "foundry-manual-config", Reply::ok(op("op_cfg", 0)));
            }
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            for _ in 0..200 {
                if manual.step() {
                    break;
                }
                rig.clock.advance(std::time::Duration::from_secs(31));
            }
            assert_eq!(rig.execs("manual-config").len(), MOST_ATTEMPTS as usize);
            assert!(rig.records()[0].setup_failed);
            assert!(rig.relay.owns(session(&rig)));
        }

        #[test]
        fn a_config_read_that_fails_fewer_times_than_the_most_then_succeeds_is_not_a_failure() {
            let rig = Rig::new();
            for _ in 0..MOST_ATTEMPTS {
                rig.vims
                    .when("exec", "foundry-manual-config", Reply::ok(op("op_cfg", 0)));
            }
            for _ in 0..MOST_ATTEMPTS - 1 {
                rig.vims
                    .when("operation logs", "op_cfg", Reply::exit(1, "", "boom"));
            }
            rig.vims.when("operation logs", "op_cfg", Reply::ok(CONFIG));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            for _ in 0..200 {
                if manual.step() {
                    break;
                }
                rig.clock.advance(std::time::Duration::from_secs(31));
            }
            assert!(!rig.records()[0].setup_failed);
            assert_eq!(rig.execs("manual-provision").len(), 1);
        }

        #[test]
        fn a_lost_create_whose_key_lists_a_workspace_entry_beside_its_operation_is_read() {
            let rig = Rig::new();
            rig.vims.lose("golden:abc");
            rig.vims.when(
                "operation list",
                ":create:1",
                Reply::ok(
                    json!([
                        {"id": "op_new", "status": "succeeded", "workspaceId": MADE},
                        {"id": "wsp_made", "status": "ready"}
                    ])
                    .to_string(),
                ),
            );
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
            assert_eq!(rig.execs("manual-fetch").len(), 1);
            assert!(rig.relay.owns(session(&rig)));
        }
    }

    mod cycle_three {
        use super::*;
        use crate::placement::Phase;
        use std::time::Duration;

        const CONFIG: &str = "factory:\n  provision:\n    - make setup\n";

        fn status(id: &str, state: &str) -> Reply {
            Reply::ok(json!({"id": id, "status": state}).to_string())
        }

        fn run_for(rig: &Rig, manual: &mut Manual, steps: usize) {
            for _ in 0..steps {
                if manual.step() {
                    return;
                }
                rig.clock.advance(Duration::from_secs(31));
            }
        }

        fn waiting_with_a_reason(rig: &Rig) {
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_ne!(listed[0].state, Phase::Failed);
            assert!(
                listed[0].reasons[0].contains("Vims has not said"),
                "{listed:?}"
            );
            assert!(!rig.records()[0].removed);
            assert_eq!(rig.calls("new").len(), 1);
        }

        #[test]
        fn a_lost_create_whose_key_lookup_errors_every_time_is_never_given_up_on() {
            let rig = Rig::new();
            rig.grant(false);
            rig.vims.lose("golden:abc");
            for _ in 0..140 {
                rig.vims
                    .when("operation list", ":create:1", Reply::exit(1, "", "boom"));
            }
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.grant(true);
            run_for(&rig, &mut manual, 100);
            waiting_with_a_reason(&rig);
            let lookups = rig
                .calls("operation list")
                .into_iter()
                .filter(|call| call.argv().iter().any(|arg| arg.contains(":create:1")))
                .count();
            assert!(lookups > 32, "{lookups}");
        }

        #[test]
        fn a_running_create_whose_operation_cannot_be_read_is_never_given_up_on() {
            let rig = Rig::new();
            rig.grant(false);
            rig.vims.on("new", status("op_new", "running"));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.grant(true);
            run_for(&rig, &mut manual, 100);
            waiting_with_a_reason(&rig);
            let lookups = rig.calls("operation show").len();
            assert!(lookups > 32, "{lookups}");
        }

        #[test]
        fn a_create_that_succeeded_naming_none_but_whose_key_lists_a_workspace_goes_on() {
            let rig = Rig::new();
            rig.vims.on("new", status("op_new", "succeeded"));
            rig.vims.when(
                "operation list",
                ":create:1",
                Reply::ok(
                    json!([
                        {"id": "op_new", "status": "succeeded"},
                        {"id": "wsp_made", "status": "ready"}
                    ])
                    .to_string(),
                ),
            );
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
            assert_eq!(rig.execs("manual-fetch").len(), 1);
            assert!(rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
        }

        #[test]
        fn a_create_that_succeeded_naming_none_and_listing_none_stays_unknown() {
            let rig = Rig::new();
            rig.grant(false);
            rig.vims.on("new", status("op_new", "succeeded"));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.grant(true);
            run_for(&rig, &mut manual, 8);
            waiting_with_a_reason(&rig);
        }

        #[test]
        fn a_create_refused_for_a_limit_waits_with_no_end() {
            let rig = Rig::new();
            for _ in 0..80 {
                rig.vims
                    .on("new", Reply::refused("CREDIT_EXHAUSTED", "no credit"));
            }
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            run_for(&rig, &mut manual, 100);
            assert!(rig.calls("new").len() > 32, "{}", rig.calls("new").len());
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_ne!(listed[0].state, Phase::Failed);
            assert!(listed[0].reasons[0].starts_with("Vims: "), "{listed:?}");
            assert!(!rig.records()[0].removed);
        }

        #[test]
        fn a_create_refused_for_any_other_reason_ends_after_one_call_with_the_record_removed() {
            let rig = Rig::new();
            rig.vims
                .on("new", Reply::refused("INVALID_ARGUMENT", "bad source"));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            run_for(&rig, &mut manual, 6);
            assert_eq!(rig.calls("new").len(), 1);
            assert!(rig.records()[0].removed);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].state, Phase::Failed);
            assert!(
                listed[0]
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("bad source"))
            );
        }

        #[test]
        fn a_refused_operation_found_by_key_with_a_limit_code_waits_and_one_without_ends() {
            for (code, ends) in [("CREDIT_EXHAUSTED", false), ("INVALID_ARGUMENT", true)] {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(
                        json!({"id": "op_r", "status": "refused",
                               "error": {"code": code, "message": "no"}})
                        .to_string(),
                    ),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                run_for(&rig, &mut manual, 4);
                assert_eq!(rig.records()[0].removed, ends, "{code}");
            }
        }

        #[test]
        fn a_finished_provision_whose_logs_cannot_be_read_ends_the_step_after_the_most_attempts() {
            let rig = Rig::new();
            for _ in 0..MOST_ATTEMPTS + 2 {
                rig.vims
                    .when("operation logs", "op_provision", Reply::exit(1, "", "boom"));
                rig.vims.when(
                    "operation show",
                    "op_provision",
                    Reply::ok(op("op_provision", 0)),
                );
            }
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            run_for(&rig, &mut manual, 100);
            let reads = rig
                .calls("operation logs")
                .into_iter()
                .filter(|call| call.argv().contains(&"op_provision".to_owned()))
                .count();
            assert_eq!(reads, MOST_ATTEMPTS as usize);
            assert!(rig.records()[0].setup_failed);
            assert!(rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
        }

        #[test]
        fn a_finished_fetch_whose_logs_cannot_be_read_ends_the_start_with_its_request_failed() {
            let rig = Rig::new();
            for _ in 0..MOST_ATTEMPTS + 2 {
                rig.vims
                    .when("operation logs", "op_fetch", Reply::exit(1, "", "boom"));
                rig.vims
                    .when("operation show", "op_fetch", Reply::ok(op("op_fetch", 0)));
            }
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            run_for(&rig, &mut manual, 100);
            let reads = rig
                .calls("operation logs")
                .into_iter()
                .filter(|call| call.argv().contains(&"op_fetch".to_owned()))
                .count();
            assert_eq!(reads, MOST_ATTEMPTS as usize);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].state, Phase::Failed);
            assert!(rig.execs("manual-branch").is_empty());
        }
    }

    mod cycle_four {
        use super::*;
        use crate::placement::Phase;
        use std::time::Duration;

        const CONFIG: &str = "factory:\n  provision:\n    - make setup\n";

        fn status(id: &str, state: &str) -> Reply {
            Reply::ok(json!({"id": id, "status": state}).to_string())
        }

        fn run_for(rig: &Rig, manual: &mut Manual, steps: usize) {
            for _ in 0..steps {
                if manual.step() {
                    return;
                }
                rig.clock.advance(Duration::from_secs(31));
            }
        }

        #[test]
        fn a_running_provision_whose_reads_fail_only_every_other_time_is_not_ended() {
            let rig = Rig::new();
            rig.vims.when(
                "exec",
                "foundry-manual-provision",
                status("op_p", "running"),
            );
            for _ in 0..2 * MOST_ATTEMPTS {
                rig.vims
                    .when("operation show", "op_p", Reply::exit(1, "", "boom"));
                rig.vims
                    .when("operation show", "op_p", status("op_p", "running"));
            }
            rig.vims
                .when("operation show", "op_p", Reply::ok(op("op_p", 0)));
            rig.vims.when("operation logs", "op_p", Reply::ok("done"));
            rig.script(CONFIG, 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            run_for(&rig, &mut manual, 200);
            assert_eq!(rig.execs("manual-provision").len(), 1);
            assert!(!rig.records()[0].setup_failed);
            assert!(rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
        }

        #[test]
        fn a_start_that_went_ahead_and_cannot_learn_the_outcome_lists_one_waiting_request() {
            let rig = Rig::new();
            rig.vims.lose("golden:abc");
            for _ in 0..140 {
                rig.vims
                    .when("operation list", ":create:1", Reply::exit(1, "", "boom"));
            }
            rig.script("", 0);
            let (begun, mut manual) = rig.begin(start()).unwrap();
            assert!(matches!(begun, Begun::Going { .. }));
            run_for(&rig, &mut manual, 100);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_ne!(listed[0].state, Phase::Failed);
            assert!(listed[0].reasons[0].contains("Vims has not said"));
            assert!(!rig.records()[0].removed);
        }

        #[test]
        fn a_failed_or_cancelled_create_whose_key_lists_a_workspace_keeps_the_record() {
            for state in ["failed", "cancelled"] {
                let rig = Rig::new();
                rig.vims.on("new", status("op_new", state));
                rig.vims.when(
                    "operation list",
                    ":create:1",
                    Reply::ok(
                        json!([
                            {"id": "op_new", "status": state},
                            {"id": "wsp_made", "status": "ready"}
                        ])
                        .to_string(),
                    ),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed, "{state}");
                assert_eq!(record.vims_id.as_deref(), Some(MADE), "{state}");
                assert!(record.setup_failed, "{state}");
            }
        }

        #[test]
        fn a_failed_create_whose_key_lookup_errors_every_time_is_not_removed() {
            let rig = Rig::new();
            rig.grant(false);
            rig.vims.on("new", status("op_new", "failed"));
            for _ in 0..40 {
                rig.vims
                    .when("operation list", ":create:1", Reply::exit(1, "", "boom"));
            }
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            rig.grant(true);
            run_for(&rig, &mut manual, 20);
            assert!(!rig.records()[0].removed);
            assert_eq!(rig.calls("new").len(), 1);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1);
            assert_ne!(listed[0].state, Phase::Failed);
        }
    }

    mod cut_off_starts {
        use super::*;
        use crate::clock::Clock as _;
        use crate::coordinator::Coordinator;
        use crate::placement::Phase;
        use crate::sync::{Conn, Dialer, Peers};
        use foundry_proto::factory::{FactoryBody, FactoryRecord, HostSession};
        use futures::future::BoxFuture;

        struct NoDial;

        impl Dialer for NoDial {
            fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
                Box::pin(async { Err(std::io::Error::other("no peers here")) })
            }
        }

        fn held(vims_id: Option<&str>) -> ManualWorkspace {
            ManualWorkspace {
                workspace: keys::new_workspace(),
                owner: me(),
                vims_id: vims_id.map(str::to_owned),
                name: "fix the flaky test".into(),
                project: project(),
                branch: "fix-the-flaky-test".into(),
                source: "golden:abc".into(),
                vcpu: Some(4),
                power: Power::Unknown,
                created: None,
                setup_failed: false,
                removal_asked: false,
                removed: false,
            }
        }

        fn put(rig: &Rig, body: FactoryBody) {
            let mut store = rig.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: me(),
                        version,
                        body,
                    },
                    me(),
                )
                .unwrap();
        }

        fn keep(rig: &Rig, record: &ManualWorkspace) {
            put(rig, FactoryBody::ManualWorkspace(record.clone()));
        }

        fn create(workspace: WorkspaceId, attempt: u32) -> String {
            keys::workspace_key(workspace, &WorkspaceStep::Create, attempt)
        }

        fn lists(rig: &Rig, workspace: WorkspaceId, attempt: u32, reply: Reply) {
            rig.vims
                .when("operation list", &create(workspace, attempt), reply);
        }

        fn found(entries: serde_json::Value) -> Reply {
            Reply::ok(entries.to_string())
        }

        fn now(rig: &Rig, workspace: WorkspaceId) -> ManualWorkspace {
            rig.store
                .lock()
                .unwrap()
                .manual_workspace(workspace)
                .unwrap()
                .unwrap()
        }

        fn list_calls(rig: &Rig) -> usize {
            rig.calls("operation list").len()
        }

        #[test]
        fn a_create_vims_never_took_is_marked_removed() {
            let rig = Rig::new();
            let never_sent = held(None);
            let refused_then_never_sent = held(None);
            keep(&rig, &never_sent);
            keep(&rig, &refused_then_never_sent);
            rig.relay.keep_sent(never_sent.workspace, 1).unwrap();
            rig.relay
                .keep_sent(refused_then_never_sent.workspace, 3)
                .unwrap();
            lists(&rig, never_sent.workspace, 1, found(json!([])));
            lists(
                &rig,
                refused_then_never_sent.workspace,
                1,
                found(json!([{"id": "op_1", "status": "refused"}])),
            );
            lists(
                &rig,
                refused_then_never_sent.workspace,
                2,
                found(json!([{"id": "op_2", "status": "rejected"}])),
            );
            lists(&rig, refused_then_never_sent.workspace, 3, found(json!([])));
            rig.relay.settle_cut_off();
            for record in [never_sent, refused_then_never_sent] {
                let settled = now(&rig, record.workspace);
                assert!(settled.removed, "{settled:?}");
                assert!(!settled.setup_failed, "{settled:?}");
                assert_eq!(settled.vims_id, None);
            }
        }

        #[test]
        fn a_create_that_failed_naming_no_workspace_is_marked_removed() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "failed"}])),
            );
            rig.relay.settle_cut_off();
            assert!(now(&rig, record.workspace).removed);
        }

        #[test]
        fn a_key_that_lists_a_workspace_names_it_on_the_record_and_marks_setup_failed() {
            let rig = Rig::new();
            let entry = held(None);
            let named = held(None);
            let later = held(None);
            keep(&rig, &entry);
            keep(&rig, &named);
            keep(&rig, &later);
            lists(
                &rig,
                entry.workspace,
                1,
                found(json!([
                    {"id": "op_1", "status": "failed"},
                    {"id": "wsp_entry", "status": "ready"}
                ])),
            );
            lists(
                &rig,
                named.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded", "workspaceId": "wsp_named"}])),
            );
            lists(
                &rig,
                later.workspace,
                1,
                found(json!([{"id": "op_1", "status": "refused"}])),
            );
            lists(
                &rig,
                later.workspace,
                2,
                found(json!([{"id": "op_2", "status": "running", "workspaceId": "wsp_later"}])),
            );
            rig.relay.settle_cut_off();
            for (record, id) in [
                (entry, "wsp_entry"),
                (named, "wsp_named"),
                (later, "wsp_later"),
            ] {
                let settled = now(&rig, record.workspace);
                assert_eq!(settled.vims_id.as_deref(), Some(id), "{settled:?}");
                assert!(settled.setup_failed, "{settled:?}");
                assert!(!settled.removed, "{settled:?}");
            }
        }

        #[test]
        fn a_named_workspace_with_no_launched_session_is_marked_setup_failed() {
            let rig = Rig::new();
            let record = held(Some(MADE));
            keep(&rig, &record);
            rig.relay.settle_cut_off();
            let settled = now(&rig, record.workspace);
            assert!(settled.setup_failed, "{settled:?}");
            assert!(!settled.removed, "{settled:?}");
            assert_eq!(settled.vims_id.as_deref(), Some(MADE));
            assert_eq!(list_calls(&rig), 0);
        }

        #[test]
        fn a_workspace_whose_session_was_launched_is_left_as_it_is() {
            let rig = Rig::new();
            let record = held(Some(MADE));
            keep(&rig, &record);
            let session: HostSession = serde_json::from_value(json!({
                "session": keys::session_of(record.workspace),
                "generation": 1,
                "owner": me(),
                "workspace": record.workspace,
                "project": project(),
                "task": {"kind": "manual"},
                "state": "finished",
                "offset": 0,
                "prompts": 1
            }))
            .unwrap();
            put(&rig, FactoryBody::HostSession(session));
            rig.relay.settle_cut_off();
            assert_eq!(now(&rig, record.workspace), record);
        }

        #[test]
        fn a_record_another_machine_owns_or_one_already_settled_is_left_as_it_is() {
            let rig = Rig::new();
            let removed = ManualWorkspace {
                removed: true,
                ..held(None)
            };
            let removing = ManualWorkspace {
                removal_asked: true,
                ..held(Some(MADE))
            };
            let failed = ManualWorkspace {
                setup_failed: true,
                ..held(Some(MADE))
            };
            for record in [&removed, &removing, &failed] {
                keep(&rig, record);
            }
            let theirs = ManualWorkspace {
                owner: peer(),
                ..held(Some(MADE))
            };
            rig.store
                .lock()
                .unwrap()
                .apply_factory(
                    &FactoryRecord {
                        owner: peer(),
                        version: 1,
                        body: FactoryBody::ManualWorkspace(theirs.clone()),
                    },
                    peer(),
                )
                .unwrap();
            rig.relay.settle_cut_off();
            for record in [removed, removing, failed, theirs] {
                assert_eq!(now(&rig, record.workspace), record);
            }
            assert_eq!(list_calls(&rig), 0);
        }

        #[test]
        fn a_key_read_that_errors_is_left_for_the_next_start_and_a_create_still_unnamed_is_pending()
        {
            let rig = Rig::new();
            let errors = held(None);
            let running = held(None);
            let succeeded = held(None);
            for record in [&errors, &running, &succeeded] {
                keep(&rig, record);
                rig.relay.keep_sent(record.workspace, 1).unwrap();
            }
            lists(&rig, errors.workspace, 1, Reply::exit(1, "", "boom"));
            lists(
                &rig,
                running.workspace,
                1,
                found(json!([{"id": "op_1", "status": "running"}])),
            );
            lists(
                &rig,
                succeeded.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded"}])),
            );
            let pending = rig.relay.settle_cut_off();
            for record in [&errors, &running, &succeeded] {
                assert_eq!(&now(&rig, record.workspace), record);
            }
            assert_eq!(
                pending,
                BTreeSet::from([running.workspace, succeeded.workspace])
            );
            lists(&rig, errors.workspace, 1, found(json!([])));
            lists(&rig, running.workspace, 1, found(json!([])));
            lists(
                &rig,
                succeeded.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded", "workspaceId": "wsp_done"}])),
            );
            rig.relay.settle_cut_off();
            assert!(now(&rig, errors.workspace).removed);
            assert!(now(&rig, running.workspace).removed);
            let named = now(&rig, succeeded.workspace);
            assert_eq!(named.vims_id.as_deref(), Some("wsp_done"), "{named:?}");
            assert!(named.setup_failed, "{named:?}");
        }

        #[test]
        fn a_relay_with_no_vims_token_leaves_an_unnamed_record_and_settles_a_named_one() {
            let vims = Arc::new(FakeVims::new());
            let rig = Rig::with(vims, Box::new(|| None), ready());
            let unnamed = held(None);
            let named = held(Some(MADE));
            keep(&rig, &unnamed);
            keep(&rig, &named);
            rig.relay.settle_cut_off();
            assert_eq!(now(&rig, unnamed.workspace), unnamed);
            assert!(now(&rig, named.workspace).setup_failed);
        }

        #[test]
        fn a_start_still_running_in_this_daemon_is_not_touched() {
            let rig = Rig::new();
            rig.grant(false);
            rig.script("", 0);
            let (_, manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            let before = now(&rig, workspace);
            lists(&rig, workspace, 1, found(json!([])));
            rig.relay.settle_cut_off();
            assert_eq!(now(&rig, workspace), before);
            assert_eq!(list_calls(&rig), 0);
            drop(manual);
            rig.relay.settle_cut_off();
            assert!(now(&rig, workspace).removed);
        }

        #[test]
        fn a_start_that_launched_is_left_to_its_session() {
            let rig = Rig::new();
            let (workspace, mut manual) = rig.ready_and_started();
            rig.finish(&mut manual);
            drop(manual);
            let before = now(&rig, workspace);
            rig.relay.settle_cut_off();
            assert_eq!(now(&rig, workspace), before);
        }

        #[test]
        fn a_record_released_as_removed_adds_no_operation_list_call_on_the_next_pass() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let coordinator = Coordinator::new(
                me(),
                rig.store.clone(),
                Peers::new(me(), rig.store.clone(), Arc::new(NoDial)),
            );
            let vims: Arc<dyn Vims> = rig.vims.clone();
            let probed = || {
                rig.calls("operation list")
                    .iter()
                    .filter(|call| call.argv().contains(&create(record.workspace, 1)))
                    .count()
            };
            let pass = |at: u64| {
                rig.vims.on("ls", Reply::ok(real::list(&[])));
                coordinator.room(RoomAsk {
                    key: create(keys::new_workspace(), 1),
                    kind: AskKind::ManualCreate,
                    vcpu: 4,
                });
                coordinator.grant_room(&[], Some(&*vims), 8, Duration::from_secs(at));
            };
            lists(&rig, record.workspace, 1, found(json!([])));
            pass(1_000);
            let before = probed();
            assert!(before > 0);
            pass(1_002);
            assert!(probed() > before);
            lists(&rig, record.workspace, 1, found(json!([])));
            rig.relay.settle_cut_off();
            assert!(now(&rig, record.workspace).removed);
            let settled = probed();
            pass(1_005);
            assert_eq!(probed(), settled);
        }

        fn creates_dir(rig: &Rig) -> std::path::PathBuf {
            rig._dir.path().join("relay").join("creates")
        }

        fn step_until_sent(rig: &Rig, manual: &mut Manual, sent: usize) {
            for _ in 0..20 {
                if rig.calls("new").len() >= sent {
                    return;
                }
                manual.step();
                rig.clock.advance(READ_EVERY);
            }
            panic!("the create was never sent again: {:?}", rig.vims.calls());
        }

        #[test]
        fn a_create_refused_at_the_call_and_sent_again_is_found_under_its_later_key() {
            let rig = Rig::new();
            rig.vims
                .on("new", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
            rig.vims.on("new", Reply::timeout());
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 1);
            rig.clock.advance(Duration::from_secs(30));
            step_until_sent(&rig, &mut manual, 2);
            let workspace = manual.workspace();
            drop(manual);
            lists(&rig, workspace, 1, found(json!([])));
            lists(
                &rig,
                workspace,
                2,
                found(json!([{"id": "op_2", "status": "running", "workspaceId": "wsp_later"}])),
            );
            rig.relay.settle_cut_off();
            let settled = now(&rig, workspace);
            assert_eq!(settled.vims_id.as_deref(), Some("wsp_later"), "{settled:?}");
            assert!(settled.setup_failed, "{settled:?}");
            assert!(!settled.removed, "{settled:?}");
        }

        #[test]
        fn a_create_refused_at_the_call_and_not_sent_again_is_marked_removed() {
            let rig = Rig::new();
            rig.vims
                .on("new", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            assert!(!manual.step());
            let workspace = manual.workspace();
            drop(manual);
            lists(&rig, workspace, 1, found(json!([])));
            rig.relay.settle_cut_off();
            assert!(now(&rig, workspace).removed);
            assert_eq!(list_calls(&rig), 1);
        }

        #[test]
        fn a_start_cut_off_before_its_create_was_sent_is_removed_with_no_key_read() {
            let rig = Rig::new();
            rig.grant(false);
            rig.script("", 0);
            let (_, manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            drop(manual);
            rig.relay.settle_cut_off();
            assert!(now(&rig, workspace).removed);
            assert_eq!(list_calls(&rig), 0);
        }

        #[test]
        fn a_create_whose_attempt_cannot_be_kept_is_not_sent_until_it_can_be() {
            let rig = Rig::new();
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            let kept = creates_dir(&rig).join(manual.workspace().to_string());
            std::fs::remove_file(&kept).unwrap();
            std::fs::create_dir_all(kept.join("in-the-way")).unwrap();
            assert!(!manual.step());
            rig.clock.advance(READ_EVERY);
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 0);
            std::fs::remove_dir_all(&kept).unwrap();
            rig.finish(&mut manual);
            assert_eq!(rig.calls("new").len(), 1);
        }

        #[test]
        fn a_start_whose_attempts_cannot_be_kept_sends_its_create_and_is_settled_by_reading_every_key()
         {
            let rig = Rig::new();
            rig.vims.on("new", Reply::timeout());
            rig.script("", 0);
            std::fs::create_dir_all(rig._dir.path().join("relay")).unwrap();
            std::fs::write(creates_dir(&rig), "in the way").unwrap();
            let (_, mut manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 1);
            drop(manual);
            let pending = rig.relay.settle_cut_off();
            assert!(now(&rig, workspace).removed);
            assert_eq!(list_calls(&rig), MOST_CREATES as usize);
            assert!(pending.is_empty(), "{pending:?}");
        }

        #[test]
        fn a_create_whose_attempt_can_be_neither_kept_nor_cleared_ends_its_start_with_the_reason() {
            let rig = Rig::new();
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            let kept = creates_dir(&rig).join(workspace.to_string());
            std::fs::remove_file(&kept).unwrap();
            std::fs::create_dir_all(kept.join("in-the-way")).unwrap();
            assert!(!manual.step());
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_ne!(listed[0].state, Phase::Failed);
            assert!(
                listed[0]
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("could not be kept")),
                "{listed:?}"
            );
            for tried in 2..=MOST_ATTEMPTS {
                rig.clock.advance(REFUSED_WAIT);
                assert_eq!(manual.step(), tried == MOST_ATTEMPTS);
            }
            assert_eq!(rig.calls("new").len(), 0);
            assert!(now(&rig, workspace).removed);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_eq!(listed[0].state, Phase::Failed);
            assert!(
                listed[0]
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("could not be kept")),
                "{listed:?}"
            );
        }

        #[test]
        fn a_record_that_kept_no_attempts_is_settled_by_reading_every_key_and_a_garbled_one_is_left()
         {
            let rig = Rig::new();
            let unkept = held(None);
            let still_going = held(None);
            let unread = held(None);
            keep(&rig, &unkept);
            keep(&rig, &still_going);
            keep(&rig, &unread);
            std::fs::create_dir_all(creates_dir(&rig)).unwrap();
            std::fs::write(
                creates_dir(&rig).join(unread.workspace.to_string()),
                "garbled",
            )
            .unwrap();
            lists(
                &rig,
                unkept.workspace,
                1,
                found(json!([{"id": "op_1", "status": "refused"}])),
            );
            lists(
                &rig,
                still_going.workspace,
                3,
                found(json!([{"id": "op_3", "status": "running"}])),
            );
            let pending = rig.relay.settle_cut_off();
            assert!(now(&rig, unkept.workspace).removed);
            assert_eq!(now(&rig, still_going.workspace), still_going);
            assert_eq!(now(&rig, unread.workspace), unread);
            assert_eq!(list_calls(&rig), MOST_CREATES as usize + 3);
            assert_eq!(pending, BTreeSet::from([still_going.workspace]));
        }

        #[test]
        fn a_create_call_still_live_leaves_the_record_until_it_ends() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 2).unwrap();
            *rig.live.lock().unwrap() = Some(HashSet::from([create(record.workspace, 2)]));
            let pending = rig.relay.settle_cut_off();
            *rig.live.lock().unwrap() = Some(HashSet::new());
            assert_eq!(now(&rig, record.workspace), record);
            assert!(pending.contains(&record.workspace), "{pending:?}");
            assert_eq!(list_calls(&rig), 0);
            lists(&rig, record.workspace, 1, found(json!([])));
            lists(&rig, record.workspace, 2, found(json!([])));
            let pending = rig.relay.settle_cut_off();
            assert!(now(&rig, record.workspace).removed);
            assert!(pending.is_empty(), "{pending:?}");
        }

        async fn until(done: impl Fn() -> bool) {
            for _ in 0..250 {
                if done() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("never happened");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_create_still_running_when_settled_is_named_without_a_restart() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "running"}])),
            );
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            assert_eq!(now(&rig, record.workspace), record);
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded", "workspaceId": "wsp_late"}])),
            );
            rig.clock.advance(READ_EVERY);
            until(|| now(&rig, record.workspace).vims_id.is_some()).await;
            let settled = now(&rig, record.workspace);
            assert_eq!(settled.vims_id.as_deref(), Some("wsp_late"), "{settled:?}");
            assert!(settled.setup_failed, "{settled:?}");
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle went on after nothing was left")
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_pending_record_whose_next_read_errors_is_still_settled_on_the_pass_after() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "running"}])),
            );
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            lists(&rig, record.workspace, 1, Reply::exit(1, "", "boom"));
            rig.clock.advance(READ_EVERY);
            until(|| list_calls(&rig) == 2).await;
            assert_eq!(now(&rig, record.workspace), record);
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded", "workspaceId": "wsp_late"}])),
            );
            rig.clock.advance(READ_EVERY);
            until(|| now(&rig, record.workspace).vims_id.is_some()).await;
            assert!(now(&rig, record.workspace).setup_failed);
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle went on after nothing was left")
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_pending_record_whose_reads_keep_erroring_is_left_for_the_next_start() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "running"}])),
            );
            for _ in 0..MOST_ATTEMPTS {
                lists(&rig, record.workspace, 1, Reply::exit(1, "", "boom"));
            }
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            for read in 2..=1 + MOST_ATTEMPTS as usize {
                rig.clock.advance(READ_EVERY);
                until(|| list_calls(&rig) == read).await;
            }
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle went on reading a record it could not read")
                .unwrap();
            assert_eq!(now(&rig, record.workspace), record);
            assert_eq!(list_calls(&rig), 1 + MOST_ATTEMPTS as usize);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_create_that_ended_naming_no_workspace_is_read_a_bounded_number_of_times_and_left_for_the_next_start()
         {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            for _ in 0..=MOST_ATTEMPTS {
                lists(
                    &rig,
                    record.workspace,
                    1,
                    found(json!([{"id": "op_1", "status": "succeeded"}])),
                );
            }
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            for read in 2..=MOST_ATTEMPTS as usize {
                rig.clock.advance(READ_EVERY);
                until(|| list_calls(&rig) == read).await;
            }
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle went on reading a create that names no workspace")
                .unwrap();
            assert_eq!(now(&rig, record.workspace), record);
            assert_eq!(list_calls(&rig), MOST_ATTEMPTS as usize);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_record_read_again_after_its_misses_starts_its_count_afresh() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let running = || found(json!([{"id": "op_1", "status": "running"}]));
            lists(&rig, record.workspace, 1, running());
            for _ in 1..MOST_ATTEMPTS {
                lists(&rig, record.workspace, 1, Reply::exit(1, "", "boom"));
            }
            lists(&rig, record.workspace, 1, running());
            for _ in 1..MOST_ATTEMPTS {
                lists(&rig, record.workspace, 1, Reply::exit(1, "", "boom"));
            }
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded", "workspaceId": "wsp_late"}])),
            );
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            for read in 2..=2 * MOST_ATTEMPTS as usize {
                rig.clock.advance(READ_EVERY);
                until(|| list_calls(&rig) == read).await;
            }
            rig.clock.advance(READ_EVERY);
            until(|| now(&rig, record.workspace).vims_id.is_some()).await;
            assert!(now(&rig, record.workspace).setup_failed);
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle went on after nothing was left")
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_followed_record_is_still_followed_after_a_pass_that_could_not_read_the_store() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "running"}])),
            );
            lists(
                &rig,
                record.workspace,
                1,
                found(json!([{"id": "op_1", "status": "succeeded", "workspaceId": "wsp_late"}])),
            );
            let mut settling =
                tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            let db = rig._dir.path().join("a.db");
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute_batch("ALTER TABLE factory_records RENAME TO factory_records_away")
                .unwrap();
            rig.clock.advance(READ_EVERY);
            assert!(
                tokio::time::timeout(Duration::from_secs(1), &mut settling)
                    .await
                    .is_err(),
                "the settle gave up a followed record on one store error"
            );
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute_batch("ALTER TABLE factory_records_away RENAME TO factory_records")
                .unwrap();
            assert_eq!(list_calls(&rig), 1);
            rig.clock.advance(READ_EVERY);
            until(|| now(&rig, record.workspace).vims_id.is_some()).await;
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle went on after nothing was left")
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_record_that_cannot_be_read_on_the_first_pass_is_left_for_the_next_start() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(&rig, record.workspace, 1, Reply::exit(1, "", "boom"));
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle followed a record it could not read on its first pass")
                .unwrap();
            assert_eq!(now(&rig, record.workspace), record);
            assert_eq!(list_calls(&rig), 1);
        }

        #[test]
        fn a_record_whose_running_processes_cannot_be_read_is_left_with_no_key_read() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let vims = (rig.relay.vims)().unwrap();
            let walked = rig
                .relay
                .walk_creates(&*vims, record.workspace, &mut Some(None));
            assert!(matches!(walked, Walked::Unknown));
            assert_eq!(list_calls(&rig), 0);
        }

        #[test]
        fn a_start_running_in_this_daemon_after_its_create_was_sent_has_no_key_read() {
            let rig = Rig::new();
            rig.vims.on("new", Reply::timeout());
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 1);
            let pending = rig.relay.settle_cut_off();
            assert_eq!(list_calls(&rig), 0);
            assert!(pending.is_empty(), "{pending:?}");
            assert!(!now(&rig, workspace).removed);
        }

        #[test]
        fn a_create_kept_between_two_failed_keeps_starts_its_count_afresh() {
            let rig = Rig::new();
            rig.vims.on("new", Reply::refused("QUOTA_EXCEEDED", "busy"));
            rig.script("", 0);
            let (_, mut manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            let kept = creates_dir(&rig).join(workspace.to_string());
            std::fs::remove_file(&kept).unwrap();
            std::fs::create_dir_all(kept.join("in-the-way")).unwrap();
            for _ in 1..MOST_ATTEMPTS {
                assert!(!manual.step());
                rig.clock.advance(REFUSED_WAIT);
            }
            assert_eq!(rig.calls("new").len(), 0);
            std::fs::remove_dir_all(&kept).unwrap();
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 1);
            let unkept = |rig: &Rig| {
                rig.queue.list().iter().any(|entry| {
                    entry
                        .reasons
                        .iter()
                        .any(|reason| reason.contains("could not be kept"))
                })
            };
            assert!(!unkept(&rig), "{:?}", rig.queue.list());
            std::fs::remove_file(&kept).unwrap();
            std::fs::create_dir_all(kept.join("in-the-way")).unwrap();
            for _ in 0..20 {
                if unkept(&rig) || now(&rig, workspace).removed {
                    break;
                }
                rig.clock.advance(REFUSED_WAIT);
                manual.step();
            }
            assert!(unkept(&rig), "{:?}", rig.queue.list());
            assert_eq!(rig.calls("new").len(), 1);
            assert!(!now(&rig, workspace).removed);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_ne!(listed[0].state, Phase::Failed, "{listed:?}");
        }

        #[test]
        fn a_create_past_the_last_attempt_a_settle_reads_is_not_sent_when_it_cannot_be_kept() {
            let rig = Rig::new();
            rig.script("", 0);
            std::fs::create_dir_all(rig._dir.path().join("relay")).unwrap();
            std::fs::write(creates_dir(&rig), "in the way").unwrap();
            let (_, mut manual) = rig.begin(start()).unwrap();
            manual
                .attempts
                .insert(WorkspaceStep::Create.to_string(), MOST_CREATES + 1);
            manual.sent = MOST_CREATES;
            assert!(!manual.step());
            assert_eq!(rig.calls("new").len(), 0);
            let listed = rig.queue.list();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert!(
                listed[0]
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("could not be kept")),
                "{listed:?}"
            );
        }

        #[test]
        fn the_process_list_names_a_live_create_call_and_not_a_call_that_only_reads_its_key() {
            let creating = create(keys::new_workspace(), 1);
            let reading = create(keys::new_workspace(), 1);
            let spawn = |argv: Vec<String>| {
                std::process::Command::new("sh")
                    .args(["-c", "read line", "vims"])
                    .args(argv)
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            };
            let mut calls = [
                spawn(
                    Call::new("new")
                        .arg("golden:abc")
                        .arg("--egress")
                        .arg("closed")
                        .keyed(creating.clone())
                        .argv(),
                ),
                spawn(
                    Call::new("operation list")
                        .arg(crate::factory::vims::KEY_FLAG)
                        .arg(reading.clone())
                        .argv(),
                ),
            ];
            let live = live_creates();
            for call in &mut calls {
                drop(call.stdin.take());
                call.wait().unwrap();
            }
            let live = live.expect("the process list could not be read");
            assert!(live.contains(&creating), "{live:?}");
            assert!(!live.contains(&reading), "{live:?}");
        }

        #[test]
        fn a_relay_whose_live_calls_cannot_be_read_leaves_a_record_with_no_key_read() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            *rig.live.lock().unwrap() = None;
            rig.relay.settle_cut_off();
            assert_eq!(now(&rig, record.workspace), record);
            assert_eq!(list_calls(&rig), 0);
        }

        #[test]
        fn a_start_running_in_one_relay_does_not_hold_the_same_record_in_another() {
            let starting = Rig::new();
            starting.grant(false);
            starting.script("", 0);
            let (_, manual) = starting.begin(start()).unwrap();
            let mut record = held(None);
            record.workspace = manual.workspace();
            let other = Rig::new();
            keep(&other, &record);
            other.relay.keep_sent(record.workspace, 1).unwrap();
            lists(&other, record.workspace, 1, found(json!([])));
            other.relay.settle_cut_off();
            drop(manual);
            assert!(now(&other, record.workspace).removed);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_create_still_running_after_the_follow_span_is_left_for_the_next_start() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            for _ in 0..3 {
                lists(
                    &rig,
                    record.workspace,
                    1,
                    found(json!([{"id": "op_1", "status": "running"}])),
                );
            }
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            rig.clock.advance(FOLLOW_FOR - READ_EVERY);
            until(|| list_calls(&rig) == 2).await;
            rig.clock.advance(READ_EVERY);
            until(|| list_calls(&rig) == 3).await;
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the settle followed a running create past its span")
                .unwrap();
            assert_eq!(now(&rig, record.workspace), record);
        }

        #[test]
        fn a_named_or_ended_start_keeps_no_attempt() {
            let rig = Rig::new();
            let (workspace, mut manual) = rig.ready_and_started();
            rig.finish(&mut manual);
            drop(manual);
            assert!(!creates_dir(&rig).join(workspace.to_string()).exists());
            let cut = Rig::new();
            cut.grant(false);
            cut.script("", 0);
            let (_, manual) = cut.begin(start()).unwrap();
            let workspace = manual.workspace();
            drop(manual);
            assert!(creates_dir(&cut).join(workspace.to_string()).exists());
            cut.relay.settle_cut_off();
            assert!(!creates_dir(&cut).join(workspace.to_string()).exists());
        }

        #[test]
        fn a_settle_that_finds_the_start_running_writes_nothing() {
            let rig = Rig::new();
            rig.grant(false);
            rig.script("", 0);
            let (_, manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            let before = now(&rig, workspace);
            rig.relay.settle(workspace, Cut::Removed);
            assert_eq!(now(&rig, workspace), before);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_running_relay_settles_a_cut_off_start_only_once_its_last_call_could_have_landed()
         {
            let vims = Arc::new(FakeVims::new());
            let client: Arc<dyn Vims> = vims.clone();
            let rounds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = rounds.clone();
            let rig = Rig::with(
                vims,
                Box::new(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Some(client.clone())
                }),
                ready(),
            );
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let running = tokio::spawn(rig.relay.clone().run());
            for _ in 0..250 {
                if rounds.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(
                rounds.load(std::sync::atomic::Ordering::SeqCst) > 0,
                "the relay never ran"
            );
            let quiet = crate::factory::vims::cli::LIMIT * 2;
            rig.clock.advance(quiet - Duration::from_secs(1));
            for _ in 0..15 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let early = now(&rig, record.workspace);
            rig.clock.advance(Duration::from_secs(1));
            let mut settled = None;
            for _ in 0..250 {
                let read = now(&rig, record.workspace);
                if read.removed {
                    settled = Some(read);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            running.abort();
            assert_eq!(
                early, record,
                "settled before a cut-off call could have landed"
            );
            assert!(settled.is_some(), "never settled");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_running_create_whose_reads_also_error_is_still_followed_for_at_most_the_span() {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let running = || found(json!([{"id": "op_1", "status": "running"}]));
            lists(&rig, record.workspace, 1, running());
            lists(&rig, record.workspace, 1, Reply::exit(1, "", "boom"));
            for _ in 0..3 {
                lists(&rig, record.workspace, 1, running());
            }
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            rig.clock.advance(FOLLOW_FOR - READ_EVERY);
            until(|| list_calls(&rig) == 2).await;
            rig.clock.advance(READ_EVERY);
            until(|| list_calls(&rig) == 3).await;
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("a read error restarted the follow span of a running create")
                .unwrap();
            assert_eq!(now(&rig, record.workspace), record);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_follow_span_of_a_running_create_counts_from_when_its_first_read_began() {
            let vims = Arc::new(FakeVims::new());
            let client: Arc<dyn Vims> = vims.clone();
            let slow: Arc<std::sync::OnceLock<Arc<FakeClock>>> = Arc::default();
            let reading = slow.clone();
            let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let read_took = Duration::from_secs(1);
            let rig = Rig::with(
                vims,
                Box::new(move || {
                    if first.swap(false, std::sync::atomic::Ordering::SeqCst)
                        && let Some(clock) = reading.get()
                    {
                        clock.advance(read_took);
                    }
                    Some(client.clone())
                }),
                ready(),
            );
            slow.set(rig.clock.clone()).ok().unwrap();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            for _ in 0..2 {
                lists(
                    &rig,
                    record.workspace,
                    1,
                    found(json!([{"id": "op_1", "status": "running"}])),
                );
            }
            let settling = tokio::spawn(rig.relay.clone().settle_cut_off_after(rig.clock.now()));
            rig.clock.advance(SETTLE_AFTER);
            until(|| list_calls(&rig) == 1).await;
            rig.clock.advance(FOLLOW_FOR - read_took);
            until(|| list_calls(&rig) == 2).await;
            tokio::time::timeout(Duration::from_secs(5), settling)
                .await
                .expect("the follow span counted from when the first read ended")
                .unwrap();
            assert_eq!(list_calls(&rig), 2);
            assert_eq!(now(&rig, record.workspace), record);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_relay_that_stops_running_settles_nothing_after() {
            let vims = Arc::new(FakeVims::new());
            let client: Arc<dyn Vims> = vims.clone();
            let rounds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = rounds.clone();
            let rig = Rig::with(
                vims,
                Box::new(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Some(client.clone())
                }),
                ready(),
            );
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            let running = tokio::spawn(rig.relay.clone().run());
            until(|| rounds.load(std::sync::atomic::Ordering::SeqCst) > 0).await;
            running.abort();
            assert!(running.await.unwrap_err().is_cancelled());
            rig.clock.advance(SETTLE_AFTER);
            for _ in 0..15 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(now(&rig, record.workspace), record);
            assert_eq!(list_calls(&rig), 0);
        }

        fn settled_from(entries: serde_json::Value) -> ManualWorkspace {
            let rig = Rig::new();
            let record = held(None);
            keep(&rig, &record);
            rig.relay.keep_sent(record.workspace, 1).unwrap();
            lists(&rig, record.workspace, 1, found(entries));
            rig.relay.settle_cut_off();
            now(&rig, record.workspace)
        }

        #[test]
        fn a_cut_off_create_whose_key_lists_a_refusal_beside_a_workspace_keeps_the_workspace() {
            let settled = settled_from(json!([
                {"id": "op_1", "status": "refused"},
                {"id": "wsp_kept", "status": "ready"}
            ]));
            assert_eq!(settled.vims_id.as_deref(), Some("wsp_kept"), "{settled:?}");
            assert!(settled.setup_failed, "{settled:?}");
            assert!(!settled.removed, "{settled:?}");
        }

        #[test]
        fn a_cut_off_create_whose_key_lists_a_failure_naming_a_workspace_beside_a_finished_one_keeps_the_workspace()
         {
            let settled = settled_from(json!([
                {"id": "op_1", "status": "failed", "workspaceId": "wsp_kept"},
                {"id": "op_2", "status": "succeeded"}
            ]));
            assert_eq!(settled.vims_id.as_deref(), Some("wsp_kept"), "{settled:?}");
            assert!(settled.setup_failed, "{settled:?}");
            assert!(!settled.removed, "{settled:?}");
        }
    }

    mod create_reading {
        use super::*;

        fn entry(id: &str, state: OpState, workspace: Option<&str>) -> Operation {
            Operation {
                id: id.to_owned(),
                state,
                exit_code: None,
                error: None,
                error_message: None,
                workspace: workspace.map(str::to_owned),
            }
        }

        fn refused(id: &str) -> Operation {
            entry(id, OpState::Other("refused".to_owned()), None)
        }

        #[test]
        fn a_create_keys_operations_read_as_one_answer() {
            let running = entry("op_1", OpState::Running, None);
            let unknown = entry("op_1", OpState::Other("paused".to_owned()), None);
            let finished = entry("op_1", OpState::Finished, None);
            let failed = entry("op_1", OpState::Failed, None);
            let cancelled = entry("op_1", OpState::Cancelled, None);
            let rejected = entry("op_1", OpState::Other("rejected".to_owned()), None);
            let rows: Vec<(&str, Vec<Operation>, Creation)> = vec![
                ("nothing under the key", vec![], Creation::Unsent),
                (
                    "a wsp entry names the workspace",
                    vec![
                        entry("op_1", OpState::Finished, None),
                        entry(MADE, OpState::Running, None),
                    ],
                    Creation::Named(MADE.to_owned()),
                ),
                (
                    "a wsp entry alone names the workspace",
                    vec![entry(MADE, OpState::Running, None)],
                    Creation::Named(MADE.to_owned()),
                ),
                (
                    "a finished operation names the workspace",
                    vec![entry("op_1", OpState::Finished, Some(MADE))],
                    Creation::Named(MADE.to_owned()),
                ),
                (
                    "a refusal",
                    vec![refused("op_1")],
                    Creation::Refused {
                        operation: refused("op_1"),
                        made: None,
                    },
                ),
                (
                    "a refusal beside a wsp entry",
                    vec![refused("op_1"), entry(MADE, OpState::Running, None)],
                    Creation::Refused {
                        operation: refused("op_1"),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a rejection",
                    vec![rejected.clone()],
                    Creation::Refused {
                        operation: rejected,
                        made: None,
                    },
                ),
                (
                    "a failure made nothing",
                    vec![failed.clone()],
                    Creation::Ended {
                        operation: failed,
                        made: None,
                    },
                ),
                (
                    "a cancel made nothing",
                    vec![cancelled.clone()],
                    Creation::Ended {
                        operation: cancelled,
                        made: None,
                    },
                ),
                (
                    "a failure that named a workspace",
                    vec![entry("op_1", OpState::Failed, Some(MADE))],
                    Creation::Ended {
                        operation: entry("op_1", OpState::Failed, Some(MADE)),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "still running",
                    vec![running.clone()],
                    Creation::Running {
                        operation: running,
                        made: None,
                    },
                ),
                (
                    "a state this build does not know is still running",
                    vec![unknown.clone()],
                    Creation::Running {
                        operation: unknown,
                        made: None,
                    },
                ),
                (
                    "still running and naming its workspace",
                    vec![entry("op_1", OpState::Running, Some(MADE))],
                    Creation::Running {
                        operation: entry("op_1", OpState::Running, Some(MADE)),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a running operation outranks a finished one",
                    vec![
                        entry("op_1", OpState::Running, None),
                        entry("op_2", OpState::Finished, None),
                    ],
                    Creation::Running {
                        operation: entry("op_1", OpState::Running, None),
                        made: None,
                    },
                ),
                (
                    "a finished operation beside a workspace outranks a running one",
                    vec![
                        entry("op_1", OpState::Running, None),
                        entry("op_2", OpState::Finished, None),
                        entry(MADE, OpState::Running, None),
                    ],
                    Creation::Named(MADE.to_owned()),
                ),
                (
                    "finished naming no workspace",
                    vec![finished.clone()],
                    Creation::Unnamed(finished),
                ),
                (
                    "a finished operation outranks a refusal and a failure",
                    vec![
                        entry("op_1", OpState::Finished, None),
                        refused("op_2"),
                        entry("op_3", OpState::Failed, None),
                    ],
                    Creation::Unnamed(entry("op_1", OpState::Finished, None)),
                ),
                (
                    "a failure outranks a refusal listed before it",
                    vec![refused("op_1"), entry("op_2", OpState::Failed, None)],
                    Creation::Ended {
                        operation: entry("op_2", OpState::Failed, None),
                        made: None,
                    },
                ),
                (
                    "a failure outranks a refusal listed after it",
                    vec![entry("op_1", OpState::Failed, None), refused("op_2")],
                    Creation::Ended {
                        operation: entry("op_1", OpState::Failed, None),
                        made: None,
                    },
                ),
                (
                    "a failure naming a workspace outranks a finished operation naming none",
                    vec![
                        entry("op_1", OpState::Failed, Some(MADE)),
                        entry("op_2", OpState::Finished, None),
                    ],
                    Creation::Ended {
                        operation: entry("op_1", OpState::Failed, Some(MADE)),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a failure naming a workspace outranks a finished operation listed before it",
                    vec![
                        entry("op_1", OpState::Finished, None),
                        entry("op_2", OpState::Failed, Some(MADE)),
                    ],
                    Creation::Ended {
                        operation: entry("op_2", OpState::Failed, Some(MADE)),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a running operation naming a workspace beside a finished one still runs",
                    vec![
                        entry("op_1", OpState::Running, Some(MADE)),
                        entry("op_2", OpState::Finished, None),
                    ],
                    Creation::Running {
                        operation: entry("op_1", OpState::Running, Some(MADE)),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a wsp entry beside a running operation still runs",
                    vec![
                        entry("op_1", OpState::Running, None),
                        entry(MADE, OpState::Running, None),
                    ],
                    Creation::Running {
                        operation: entry("op_1", OpState::Running, None),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a wsp entry beside a failure ends it naming the workspace",
                    vec![
                        entry("op_1", OpState::Failed, None),
                        entry(MADE, OpState::Running, None),
                    ],
                    Creation::Ended {
                        operation: entry("op_1", OpState::Failed, None),
                        made: Some(MADE.to_owned()),
                    },
                ),
                (
                    "a finished operation naming none outranks a failure naming none",
                    vec![
                        entry("op_1", OpState::Failed, None),
                        entry("op_2", OpState::Finished, None),
                    ],
                    Creation::Unnamed(entry("op_2", OpState::Finished, None)),
                ),
            ];
            for (row, found, want) in rows {
                assert_eq!(creation(found), want, "{row}");
            }
        }

        mod live_start {
            use super::*;
            use crate::placement::Phase;
            use std::time::Duration;

            fn listed(rig: &Rig, times: usize, found: serde_json::Value) {
                for _ in 0..times {
                    rig.vims
                        .when("operation list", ":create:1", Reply::ok(found.to_string()));
                }
            }

            fn run_for(rig: &Rig, manual: &mut Manual, steps: usize) {
                for _ in 0..steps {
                    if manual.step() {
                        return;
                    }
                    rig.clock.advance(Duration::from_secs(31));
                }
            }

            fn waiting_on_vims(rig: &Rig) {
                let listed = rig.queue.list();
                assert_eq!(listed.len(), 1, "{listed:?}");
                assert_ne!(listed[0].state, Phase::Failed);
                assert!(
                    listed[0].reasons[0].contains("Vims has not said"),
                    "{listed:?}"
                );
                assert!(!rig.records()[0].removed);
                assert_eq!(rig.calls("new").len(), 1);
            }

            #[test]
            fn a_finished_create_whose_key_lists_an_operation_naming_its_workspace_goes_on() {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(json!({"id": "op_new", "status": "succeeded"}).to_string()),
                );
                listed(
                    &rig,
                    1,
                    json!([{"id": "op_new", "status": "succeeded", "workspaceId": MADE}]),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.execs("manual-fetch").len(), 1);
            }

            #[test]
            fn a_failed_create_whose_key_lists_an_operation_naming_its_workspace_keeps_the_record()
            {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(json!({"id": "op_new", "status": "failed"}).to_string()),
                );
                listed(
                    &rig,
                    1,
                    json!([{"id": "op_new", "status": "failed", "workspaceId": MADE}]),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert!(record.setup_failed);
            }

            #[test]
            fn a_lost_create_whose_key_lists_a_running_and_a_failed_operation_waits_on_the_running_one()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "failed"}
                    ]),
                );
                rig.vims.when(
                    "operation show",
                    "op_1",
                    Reply::ok(
                        json!({"id": "op_1", "status": "succeeded", "workspaceId": MADE})
                            .to_string(),
                    ),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("new").len(), 1);
                assert_eq!(rig.execs("manual-fetch").len(), 1);
            }

            #[test]
            fn a_lost_create_whose_key_lists_a_finished_unnamed_and_a_refused_operation_waits_on_vims()
             {
                let rig = Rig::new();
                rig.grant(false);
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    2,
                    json!([
                        {"id": "op_1", "status": "succeeded"},
                        {"id": "op_2", "status": "refused",
                         "error": {"code": "INVALID_ARGUMENT", "message": "no"}}
                    ]),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.grant(true);
                run_for(&rig, &mut manual, 8);
                waiting_on_vims(&rig);
            }

            #[test]
            fn a_failed_create_naming_its_workspace_ends_with_it_kept_when_its_key_cannot_be_read()
            {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(
                        json!({"id": "op_new", "status": "failed", "workspaceId": MADE})
                            .to_string(),
                    ),
                );
                for _ in 0..20 {
                    rig.vims
                        .when("operation list", ":create:1", Reply::exit(1, "", "boom"));
                }
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert!(record.setup_failed);
                assert_eq!(rig.calls("new").len(), 1);
            }

            #[test]
            fn a_running_create_naming_its_workspace_names_it_before_its_operation_is_read_again() {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(
                        json!({"id": "op_new", "status": "running", "workspaceId": MADE})
                            .to_string(),
                    ),
                );
                rig.vims
                    .when("operation show", "op_new", Reply::exit(1, "", "boom"));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                for _ in 0..20 {
                    if !rig.calls("new").is_empty() {
                        break;
                    }
                    assert!(!manual.step());
                    rig.clock.advance(Duration::from_secs(31));
                }
                assert_eq!(rig.calls("new").len(), 1);
                assert!(rig.calls("operation show").is_empty());
                assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
            }

            #[test]
            fn a_lost_create_whose_key_lists_a_workspace_beside_a_running_operation_waits_on_it_and_goes_on_once_it_finishes()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": MADE, "status": "ready"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "succeeded"},
                        {"id": MADE, "status": "ready"}
                    ]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "succeeded"}));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                for _ in 0..20 {
                    if !rig.calls("operation list").is_empty() {
                        break;
                    }
                    assert!(!manual.step());
                    rig.clock.advance(Duration::from_secs(31));
                }
                assert_eq!(rig.calls("operation list").len(), 1);
                assert!(rig.calls("operation show").is_empty());
                assert_eq!(rig.records()[0].vims_id, None);
                assert!(rig.execs("manual-fetch").is_empty());
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert!(!record.setup_failed);
                assert_eq!(rig.calls("operation list").len(), 2);
                assert_eq!(rig.execs("manual-fetch").len(), 1);
            }

            #[test]
            fn a_lost_create_whose_key_lists_a_refusal_beside_a_workspace_keeps_the_workspace() {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    2,
                    json!([
                        {"id": "op_1", "status": "refused",
                         "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}},
                        {"id": MADE, "status": "ready"}
                    ]),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert!(record.setup_failed);
                assert_eq!(rig.calls("new").len(), 1);
            }

            #[test]
            fn a_lost_create_whose_followed_operation_fails_beside_a_finished_one_waits_on_vims() {
                let rig = Rig::new();
                rig.grant(false);
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "succeeded"}
                    ]),
                );
                listed(
                    &rig,
                    8,
                    json!([
                        {"id": "op_1", "status": "failed"},
                        {"id": "op_2", "status": "succeeded"}
                    ]),
                );
                for _ in 0..8 {
                    rig.vims.when(
                        "operation show",
                        "op_1",
                        Reply::ok(json!({"id": "op_1", "status": "failed"}).to_string()),
                    );
                    rig.vims.when(
                        "operation show",
                        "op_2",
                        Reply::ok(json!({"id": "op_2", "status": "succeeded"}).to_string()),
                    );
                }
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.grant(true);
                run_for(&rig, &mut manual, 8);
                waiting_on_vims(&rig);
            }

            #[test]
            fn a_lost_create_whose_followed_operation_fails_beside_a_running_one_follows_that_one()
            {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "failed"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                rig.vims.when(
                    "operation show",
                    "op_1",
                    Reply::ok(json!({"id": "op_1", "status": "failed"}).to_string()),
                );
                rig.vims.when(
                    "operation show",
                    "op_2",
                    Reply::ok(
                        json!({"id": "op_2", "status": "succeeded", "workspaceId": MADE})
                            .to_string(),
                    ),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(!record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("new").len(), 1);
                assert_eq!(rig.execs("manual-fetch").len(), 1);
            }

            #[test]
            fn a_create_answered_with_its_workspace_names_it_and_goes_on() {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(json!({"id": MADE, "status": "ready"}).to_string()),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.execs("manual-fetch").len(), 1);
                assert!(rig.calls("operation show").is_empty());
            }

            fn shown(rig: &Rig, id: &str) -> bool {
                rig.calls("operation show")
                    .iter()
                    .any(|call| call.argv().iter().any(|arg| arg == id))
            }

            fn shows(rig: &Rig, id: &str, found: serde_json::Value) {
                rig.vims
                    .when("operation show", id, Reply::ok(found.to_string()));
            }

            #[test]
            fn a_lost_create_whose_followed_operation_fails_beside_a_finished_one_naming_the_workspace_goes_on()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "failed"},
                        {"id": "op_2", "status": "succeeded", "workspaceId": MADE}
                    ]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "failed"}));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(!record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("new").len(), 1);
                assert_eq!(rig.execs("manual-fetch").len(), 1);
                assert!(!shown(&rig, "op_2"));
            }

            #[test]
            fn a_lost_create_whose_followed_operation_finishes_unnamed_beside_a_running_one_follows_that_one()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "succeeded"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "succeeded"}));
                shows(
                    &rig,
                    "op_2",
                    json!({"id": "op_2", "status": "succeeded", "workspaceId": MADE}),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(!record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("new").len(), 1);
                assert_eq!(rig.execs("manual-fetch").len(), 1);
                assert!(shown(&rig, "op_2"));
                assert!(rig.queue.list().is_empty(), "{:?}", rig.queue.list());
            }

            #[test]
            fn a_lost_create_whose_followed_operation_finishes_unnamed_beside_a_running_one_and_a_workspace_goes_on()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "succeeded"},
                        {"id": "op_2", "status": "running"},
                        {"id": MADE, "status": "ready"}
                    ]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "succeeded"}));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(!record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.execs("manual-fetch").len(), 1);
                assert!(!shown(&rig, "op_2"));
            }

            #[test]
            fn a_lost_create_whose_key_lists_a_workspace_beside_two_running_operations_follows_the_other_when_its_own_fails()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "running"},
                        {"id": MADE, "status": "ready"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "failed"},
                        {"id": "op_2", "status": "running"},
                        {"id": MADE, "status": "ready"}
                    ]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "failed"}));
                shows(
                    &rig,
                    "op_2",
                    json!({"id": "op_2", "status": "succeeded", "workspaceId": MADE}),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(!record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.execs("manual-fetch").len(), 1);
                assert!(shown(&rig, "op_2"));
            }

            #[test]
            fn a_lost_create_whose_key_lists_a_failure_naming_its_workspace_beside_a_finished_one_keeps_it_without_fetching()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "failed", "workspaceId": MADE},
                        {"id": "op_2", "status": "succeeded"}
                    ]),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert!(record.setup_failed);
                assert!(rig.execs("manual-fetch").is_empty());
                assert_eq!(rig.calls("new").len(), 1);
            }

            #[test]
            fn a_lost_create_whose_followed_operation_finishes_unnamed_beside_a_failure_naming_the_workspace_keeps_it_without_fetching()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "running"},
                        {"id": "op_2", "status": "running"}
                    ]),
                );
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "succeeded"},
                        {"id": "op_2", "status": "failed", "workspaceId": MADE}
                    ]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "succeeded"}));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert!(record.setup_failed);
                assert!(rig.execs("manual-fetch").is_empty());
                assert_eq!(rig.calls("operation list").len(), 2);
            }

            #[test]
            fn a_failed_create_naming_nothing_waits_on_vims_when_its_key_cannot_be_read() {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(json!({"id": "op_new", "status": "failed"}).to_string()),
                );
                rig.vims
                    .when("operation list", ":create:1", Reply::exit(1, "", "boom"));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                for _ in 0..20 {
                    if !rig.calls("operation list").is_empty() {
                        break;
                    }
                    assert!(!manual.step());
                    rig.clock.advance(Duration::from_secs(31));
                }
                assert_eq!(rig.calls("operation list").len(), 1);
                waiting_on_vims(&rig);
                assert_eq!(rig.records()[0].vims_id, None);
            }

            #[test]
            fn a_failed_create_whose_key_lists_nothing_yet_ends_as_its_own_answer() {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(json!({"id": "op_new", "status": "failed"}).to_string()),
                );
                listed(&rig, 1, json!([]));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                assert!(rig.records()[0].removed);
                assert_eq!(rig.calls("operation list").len(), 1);
                assert_eq!(rig.calls("new").len(), 1);
            }

            #[test]
            fn a_create_named_while_running_then_rejected_for_a_limit_keeps_the_workspace_and_sends_no_second_create()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([{"id": "op_1", "status": "running", "workspaceId": MADE}]),
                );
                shows(
                    &rig,
                    "op_1",
                    json!({"id": "op_1", "status": "rejected",
                           "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}}),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("new").len(), 1);
                assert_eq!(rig.calls("operation list").len(), 1);
                assert!(rig.execs("manual-fetch").is_empty());
            }

            #[test]
            fn a_followed_failure_ends_as_its_own_answer_when_its_key_adds_only_a_sibling_refusal()
            {
                for listing in [
                    json!([
                        {"id": "op_new", "status": "failed"},
                        {"id": "op_2", "status": "rejected",
                         "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}}
                    ]),
                    json!([
                        {"id": "op_2", "status": "rejected",
                         "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}},
                        {"id": "op_new", "status": "failed"}
                    ]),
                    json!([
                        {"id": "op_2", "status": "rejected",
                         "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}}
                    ]),
                ] {
                    let rig = Rig::new();
                    rig.vims.on(
                        "new",
                        Reply::ok(json!({"id": "op_new", "status": "failed"}).to_string()),
                    );
                    listed(&rig, 1, listing.clone());
                    rig.script("", 0);
                    let (_, mut manual) = rig.begin(start()).unwrap();
                    rig.finish(&mut manual);
                    assert!(rig.records()[0].removed, "{listing}");
                    assert_eq!(rig.calls("new").len(), 1, "{listing}");
                    assert_eq!(rig.calls("operation list").len(), 1, "{listing}");
                }
            }

            #[test]
            fn a_lost_create_whose_followed_operation_is_rejected_is_sent_again_without_reading_its_key_again()
             {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([
                        {"id": "op_1", "status": "queued"},
                        {"id": "op_2", "status": "succeeded"}
                    ]),
                );
                shows(
                    &rig,
                    "op_1",
                    json!({"id": "op_1", "status": "rejected",
                           "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}}),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                for _ in 0..40 {
                    if rig.calls("new").len() == 2 {
                        break;
                    }
                    assert!(!manual.step());
                    rig.clock.advance(Duration::from_secs(31));
                }
                assert!(shown(&rig, "op_1"));
                assert_eq!(rig.calls("operation list").len(), 1);
                let workspace = rig.records()[0].workspace;
                let new = rig.calls("new");
                assert_eq!(new.len(), 2);
                assert_eq!(
                    new[1].key(),
                    Some(keys::workspace_key(workspace, &WorkspaceStep::Create, 2).as_str())
                );
            }

            #[test]
            fn a_lost_create_named_while_running_goes_on_when_it_finishes_unnamed() {
                let rig = Rig::new();
                rig.vims.lose("golden:abc");
                listed(
                    &rig,
                    1,
                    json!([{"id": "op_1", "status": "running", "workspaceId": MADE}]),
                );
                shows(&rig, "op_1", json!({"id": "op_1", "status": "succeeded"}));
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(!record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("operation list").len(), 1);
                assert_eq!(rig.execs("manual-fetch").len(), 1);
                assert!(rig.queue.list().is_empty(), "{:?}", rig.queue.list());
            }

            #[test]
            fn a_create_answered_with_a_refusal_naming_its_workspace_keeps_the_workspace() {
                let rig = Rig::new();
                rig.vims.on(
                    "new",
                    Reply::ok(
                        json!({"id": "op_1", "status": "refused", "workspaceId": MADE,
                               "error": {"code": "CREDIT_EXHAUSTED", "message": "no credit"}})
                        .to_string(),
                    ),
                );
                rig.script("", 0);
                let (_, mut manual) = rig.begin(start()).unwrap();
                rig.finish(&mut manual);
                let record = rig.records().remove(0);
                assert!(!record.removed);
                assert!(record.setup_failed);
                assert_eq!(record.vims_id.as_deref(), Some(MADE));
                assert_eq!(rig.calls("new").len(), 1);
                assert!(rig.execs("manual-fetch").is_empty());
            }
        }
    }

    mod archive_mark {
        use super::*;

        fn mark(rig: &Rig, workspace: WorkspaceId, removed: bool) {
            let mut store = rig.store.lock().unwrap();
            let marked = ManualWorkspace {
                removal_asked: true,
                removed,
                ..store.manual_workspace(workspace).unwrap().unwrap()
            };
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: me(),
                        version,
                        body: FactoryBody::ManualWorkspace(marked),
                    },
                    me(),
                )
                .unwrap();
        }

        fn stored(rig: &Rig, workspace: WorkspaceId) -> ManualWorkspace {
            rig.store
                .lock()
                .unwrap()
                .manual_workspace(workspace)
                .unwrap()
                .unwrap()
        }

        fn provision_failed(rig: &Rig) -> (WorkspaceId, Manual) {
            rig.script("factory:\n  provision:\n    - make setup\n", 1);
            let (_, mut manual) = rig.begin(start()).unwrap();
            let workspace = manual.workspace();
            for _ in 0..200 {
                if stored(rig, workspace).setup_failed {
                    break;
                }
                assert!(
                    !manual.step(),
                    "the start ended before its provision failed"
                );
                rig.clock.advance(READ_EVERY);
            }
            assert!(stored(rig, workspace).setup_failed);
            (workspace, manual)
        }

        fn unreadable(rig: &Rig) {
            rusqlite::Connection::open(rig._dir.path().join("a.db"))
                .unwrap()
                .execute(
                    "UPDATE factory_records SET record = '{}' WHERE kind = 'host_workspace'",
                    [],
                )
                .unwrap();
        }

        fn unreadable_rows(rig: &Rig) -> i64 {
            rusqlite::Connection::open(rig._dir.path().join("a.db"))
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM factory_records \
                     WHERE kind = 'host_workspace' AND record = '{}'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        }

        #[test]
        fn an_archive_between_a_failed_provision_and_the_launch_ends_the_start_with_no_launch() {
            for (removal, removed) in [(Reply::ok("{}"), true), (Reply::timeout(), false)] {
                let rig = Rig::new();
                rig.vims.on("remove", removal);
                let (workspace, mut manual) = provision_failed(&rig);
                assert!(rig.execs("relay-launch").is_empty());

                rig.relay.archive(workspace, true).unwrap();
                rig.finish(&mut manual);
                assert!(
                    rig.relay.standing(keys::session_of(workspace)).is_none(),
                    "{removed}"
                );
                for _ in 0..4 {
                    rig.clock.advance(READ_EVERY);
                    rig.relay.tick();
                }

                assert!(
                    rig.execs("relay-launch").is_empty(),
                    "{removed}: {:?}",
                    rig.vims.calls()
                );
                assert!(!rig.relay.owns(keys::session_of(workspace)), "{removed}");
                let record = stored(&rig, workspace);
                assert!(record.removal_asked, "{record:?}");
                assert_eq!(record.removed, removed, "{record:?}");
                assert!(record.setup_failed, "{record:?}");
            }
        }

        #[test]
        fn an_archive_after_the_launch_check_retires_the_owner_before_it_launches() {
            for (removal, removed) in [(Reply::ok("{}"), true), (Reply::timeout(), false)] {
                let rig = Rig::new();
                rig.vims.on("remove", removal);
                let (workspace, mut manual) = provision_failed(&rig);

                rig.relay.archive(workspace, true).unwrap();
                let vims_id = manual.record.vims_id.clone().unwrap();
                manual.own_session(vims_id);
                rig.relay.tick();

                assert!(
                    rig.execs("relay-launch").is_empty(),
                    "{removed}: {:?}",
                    rig.vims.calls()
                );
                assert!(!rig.relay.owns(keys::session_of(workspace)), "{removed}");
                assert!(manual.done, "{removed}");
                let record = stored(&rig, workspace);
                assert!(record.removal_asked, "{record:?}");
                assert_eq!(record.removed, removed, "{record:?}");
            }
        }

        #[test]
        fn a_write_after_an_archive_mark_keeps_the_mark_as_stored() {
            for removed in [false, true] {
                let rig = Rig::new();
                let (workspace, mut manual) = rig.ready_and_started();
                mark(&rig, workspace, removed);

                assert!(manual.write(|record| record.setup_failed = true));

                let record = stored(&rig, workspace);
                assert!(record.removal_asked, "{removed}: {record:?}");
                assert_eq!(record.removed, removed, "{record:?}");
                assert!(record.setup_failed, "{record:?}");
                assert!(!manual.unwritten);
            }
        }

        #[test]
        fn a_write_that_is_not_stored_keeps_its_copy_and_is_left_unwritten() {
            let rig = Rig::new();
            let (workspace, mut manual) = rig.ready_and_started();
            let ahead = stored(&rig, workspace);
            rig.store
                .lock()
                .unwrap()
                .apply_factory(
                    &FactoryRecord {
                        owner: me(),
                        version: 1_000_000,
                        body: FactoryBody::ManualWorkspace(ahead),
                    },
                    me(),
                )
                .unwrap();

            assert!(!manual.write(|record| record.setup_failed = true));

            assert!(manual.unwritten);
            assert!(manual.record.setup_failed);
            assert!(!stored(&rig, workspace).setup_failed);
        }

        #[test]
        fn a_mark_that_cannot_be_read_before_the_launch_holds_the_start_with_no_owner() {
            let rig = Rig::new();
            let (workspace, mut manual) = provision_failed(&rig);
            unreadable(&rig);

            for _ in 0..4 {
                assert!(!manual.step(), "the start ended on an unreadable mark");
                rig.clock.advance(READ_EVERY);
                rig.relay.tick();
            }

            assert!(rig.relay.standing(keys::session_of(workspace)).is_none());
            assert!(
                rig.execs("relay-launch").is_empty(),
                "{:?}",
                rig.vims.calls()
            );
        }

        #[test]
        fn a_mark_that_cannot_be_read_after_the_owner_is_made_retires_it_before_it_launches() {
            let rig = Rig::new();
            let (workspace, mut manual) = provision_failed(&rig);
            unreadable(&rig);

            let vims_id = manual.record.vims_id.clone().unwrap();
            manual.own_session(vims_id);
            rig.relay.tick();

            assert!(
                rig.execs("relay-launch").is_empty(),
                "{:?}",
                rig.vims.calls()
            );
            assert!(!rig.relay.owns(keys::session_of(workspace)));
            assert!(manual.done);
        }

        #[test]
        fn a_write_whose_stored_mark_cannot_be_read_stores_nothing_and_is_left_unwritten() {
            let rig = Rig::new();
            let (_, mut manual) = rig.ready_and_started();
            unreadable(&rig);

            assert!(!manual.write(|record| record.setup_failed = true));

            assert!(manual.unwritten);
            assert!(manual.record.setup_failed);
            assert_eq!(unreadable_rows(&rig), 1);
        }
    }
}
