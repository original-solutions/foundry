use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{FactoryBody, FactoryRecord, ManualWorkspace, Power, SessionTask};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::messages::HOST_SESSIONS_SINCE;
use foundry_proto::settings::{Project, SharedSettings};
use serde::Deserialize;
use uuid::Uuid;

use super::keys::{self, WorkspaceStep};
use super::owner::Plan;
use super::schedule::READ_EVERY;
use super::scripts::{self, Kind, Launch};
use super::{POLL, Relay, UNSIZED_VCPU, hook, lock};
use crate::factory::text::{for_comment, sanitize, tail};
use crate::factory::vims::admission::{Admitted, AskKind, RoomAsk};
use crate::factory::vims::worker::GIT;
use crate::factory::vims::{
    Egress, Exec, OpState, Operation, PRECONDITION_FAILED, Vims, VimsError, rules,
};
use crate::placement::{Outcome, Queue, Want, vims_reason};
use crate::store::Applied;
use crate::workspaces::{branch_refused, safe_branch};

const REFUSED_WAIT: Duration = Duration::from_secs(30);
const FAILURE_CHARS: usize = 2000;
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
    if !rules::allowed(held, &project.repo) {
        return Err(Refused::of(
            format!(
                "the owner of {} is not in host:vims.owners, so its tasks do not start on Vims",
                project.repo
            ),
            Some("project"),
        ));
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

enum Called {
    Op(Operation),
    Refused(String),
    Waiting,
}

enum Ran {
    Exited { code: i32, output: String },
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
    held_until: Option<Duration>,
    inflight: HashMap<String, Option<String>>,
    commands: Option<Vec<String>>,
    config_op: Option<String>,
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
            held_until: None,
            inflight: HashMap::new(),
            commands: None,
            config_op: None,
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

    fn called(
        &mut self,
        vims: &dyn Vims,
        step: &WorkspaceStep,
        send: impl Fn(&str) -> Result<Operation, VimsError>,
    ) -> Called {
        let key = self.key(step);
        match self.inflight.get(&key).cloned() {
            Some(Some(id)) => {
                return match vims.operation(&id) {
                    Ok(operation) => Called::Op(operation),
                    Err(_) => Called::Waiting,
                };
            }
            Some(None) => match vims.operations_by_key(&key) {
                Ok(found) => match found.into_iter().last() {
                    Some(operation) => return Called::Op(operation),
                    None => {
                        self.inflight.remove(&key);
                    }
                },
                Err(_) => return Called::Waiting,
            },
            None => {}
        }
        match send(&key) {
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
                self.inflight.insert(key, None);
                Called::Waiting
            }
            Err(VimsError::NotRun { .. }) => {
                self.hold();
                Called::Waiting
            }
        }
    }

    fn running(&mut self, step: &WorkspaceStep, operation: &Operation) -> bool {
        let key = self.key(step);
        let going = matches!(operation.state, OpState::Running | OpState::Other(_));
        if going {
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

    fn create(&mut self, vims: &dyn Vims) {
        let step = WorkspaceStep::Create;
        let source = self.record.source.clone();
        let called = self.called(vims, &step, |key| {
            vims.new_workspace(&source, Egress::Open, key)
        });
        let operation = match called {
            Called::Op(operation) => operation,
            Called::Waiting => return,
            Called::Refused(reason) => {
                self.turned_back(&reason);
                return;
            }
        };
        if let Some(id) = self.request.take() {
            self.queue.finish(id, Outcome::Placed);
        }
        if self.running(&step, &operation) {
            return;
        }
        self.inflight.remove(&self.key(&step));
        match (&operation.state, &operation.workspace) {
            (OpState::Finished, Some(made)) => {
                let made = made.clone();
                self.write(|record| {
                    record.vims_id = Some(made);
                    record.power = Power::Running;
                    record.created = Some(jiff::Timestamp::now().to_string());
                });
                self.stage = Stage::Fetch;
            }
            _ => {
                self.bump(&step);
                self.turned_back(&Self::ended_text(&operation));
            }
        }
    }

    fn exec_of(
        &self,
        name: &str,
        script: &str,
        args: Vec<String>,
        seconds: u64,
        wait: bool,
    ) -> Exec {
        let mut argv = vec![
            "bash".to_owned(),
            "-lc".to_owned(),
            script.to_owned(),
            format!("foundry-manual-{name}"),
        ];
        argv.extend(args);
        Exec {
            cwd: Some(self.path.clone()),
            timeout_seconds: Some(seconds),
            no_wait: wait,
            argv,
            stdin: Vec::new(),
        }
    }

    fn ran(&mut self, vims: &dyn Vims, step: &WorkspaceStep, exec: &Exec) -> Ran {
        let Some(id) = self.record.vims_id.clone() else {
            return Ran::Waiting;
        };
        let operation = match self.called(vims, step, |key| vims.exec(&id, exec, key)) {
            Called::Op(operation) => operation,
            Called::Refused(_) | Called::Waiting => return Ran::Waiting,
        };
        if self.running(step, &operation) {
            return Ran::Waiting;
        }
        let key = self.key(step);
        let (OpState::Finished, Some(code)) = (&operation.state, operation.exit_code) else {
            self.inflight.remove(&key);
            tracing::warn!(
                "relay: a step of manual workspace {} ended without an exit code: {}",
                self.record.workspace,
                self.relay.failure(&Self::ended_text(&operation))
            );
            self.bump(step);
            return Ran::Waiting;
        };
        match vims.operation_logs(&operation.id) {
            Ok(output) => {
                self.inflight.remove(&key);
                Ran::Exited {
                    code,
                    output: self.relay.failure(&output),
                }
            }
            Err(_) => {
                self.inflight.insert(key, Some(operation.id));
                Ran::Waiting
            }
        }
    }

    fn setup_failed(&mut self, step: &str, output: &str) {
        tracing::warn!(
            "relay: {step} of manual workspace {} failed: {output}",
            self.record.workspace
        );
        self.write(|record| record.setup_failed = true);
        self.stage = Stage::Launch;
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
            Ran::Exited { output, .. } => self.setup_failed("the fetch", &output),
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
            Ran::Exited { output, .. } => self.setup_failed("making the branch", &output),
            Ran::Waiting => {}
        }
    }

    fn read_config(&mut self, vims: &dyn Vims) -> Option<Result<Vec<String>, String>> {
        let id = self.record.vims_id.clone()?;
        let operation = match self.config_op.clone() {
            Some(op) => vims.operation(&op).ok()?,
            None => vims
                .run(
                    &id,
                    &self.exec_of("config", CONFIG_SCRIPT, Vec::new(), 60, false),
                )
                .ok()?,
        };
        if matches!(operation.state, OpState::Running | OpState::Other(_)) {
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
        let text = vims.operation_logs(&operation.id).ok()?;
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
                Some(Err(why)) => self.setup_failed("reading the configuration", &why),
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
            Ran::Exited { output, .. } => self.setup_failed("provision", &output),
            Ran::Waiting => {}
        }
    }

    fn launch(&mut self) {
        let Some(vims_id) = self.record.vims_id.clone() else {
            return;
        };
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
        self.done = true;
    }

    fn write(&mut self, change: impl FnOnce(&mut ManualWorkspace)) -> bool {
        let mut next = self.record.clone();
        change(&mut next);
        let me = self.relay.me;
        let stored = {
            let mut store = lock(&self.relay.store);
            store.own_next_factory_version().and_then(|version| {
                store.apply_factory(
                    &FactoryRecord {
                        owner: me,
                        version,
                        body: FactoryBody::ManualWorkspace(next.clone()),
                    },
                    me,
                )
            })
        };
        let written = matches!(stored, Ok(Applied::Stored));
        if !written {
            tracing::warn!(
                "relay: the record of manual workspace {} was not stored: {stored:?}",
                self.record.workspace
            );
        }
        self.record = next;
        self.unwritten = !written;
        written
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
mod tests;
