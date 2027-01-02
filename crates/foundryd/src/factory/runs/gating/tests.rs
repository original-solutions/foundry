use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{MachineHeld, SessionTurn};
use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{Record, Terminal, Workspace};
use foundry_proto::settings::{Limits as MachineLimits, Machine};
use foundry_proto::state::{SessionState, TerminalState};
use serde_json::{Value, json};

use super::super::StuckStop;
use super::super::testing::*;
use super::*;
use crate::factory::gate;
use crate::factory::github::{Hiding, OtherKind, TrackerError};
use crate::factory::ledger::events::{Event, ResumedFrom};
use crate::factory::lifecycle::State;
use crate::factory::messages::{
    self, CommandFailure, FailedCheck, GateFailure, SESSION_GONE, STOPPED_BY_HAND,
};
use crate::factory::runs::progress::UNREACHABLE_FOR;
use crate::factory::worker::{
    AlwaysHeld, Call, FleetViewBuilder, HostCall, Lost, StoreView, Target, WorkerError,
};
use crate::lock::lock;
use crate::sessions::factory::{BODY_PATH, FactoryStart, SendRefused};
use crate::workspaces::{Checkout, Setup};
use foundry_proto::hex::Hex;
use foundry_proto::units::Bytes;

const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
const WORKSPACE: &str = "00000000-0000-0000-0000-000000000a11";
pub(in crate::factory::runs) const BRANCH: &str = "fac/8-1";
const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
pub(in crate::factory::runs) const HEAD: &str = SHA;
const MOVED: &str = "89abcdef0123456789abcdef0123456789abcdef";
const GATE_READS: usize = 4;
pub(in crate::factory::runs) const BASE_TIP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DEFAULT_CONFIG: &str = "factory:\n  base: main\n  gate:\n    - cargo test\n";
const PASS_TAIL: &str = "$ cargo test\nrunning 3 tests\n";
const FAIL_OUTPUT: &str = "thread panicked: boom\n";
const FAIL_TAIL: &str =
    "$ cargo test\nthread panicked: boom\nsetup failed: cargo test exited 101\n";

#[derive(Default)]
struct Line(Mutex<Vec<Option<u64>>>);

impl Line {
    fn joined(&self) -> Vec<Option<u64>> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl placing::GateRoom for Line {
    fn wait(&self, wait: placing::GateWait<'_>) -> placing::InLine {
        self.0.lock().unwrap().push(wait.since);
        placing::Alone.wait(wait)
    }

    fn place(
        &self,
        view: &dyn crate::factory::worker::FleetView,
        settings: &SharedSettings,
        who: placing::For<'_>,
        need: placing::Need,
        run: &RunId,
        name: &str,
    ) -> Result<MachineId, placing::Refused> {
        placing::Alone.place(view, settings, who, need, run, name)
    }
}

fn session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e5))
}

fn workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa11))
}

pub(in crate::factory::runs) fn machine() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x2))
}

fn builder() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn gate_ws(k: u32) -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xb00 + u128::from(k)))
}

fn is_review_name(name: &str) -> bool {
    name.rsplit_once('-')
        .and_then(|(_, tail)| tail.strip_prefix('v'))
        .is_some_and(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_digit()))
}

fn gate_term(k: u32) -> TerminalId {
    TerminalId(uuid::Uuid::from_u128(0x7e0 + u128::from(k)))
}

#[derive(Clone)]
struct HubPull {
    state: &'static str,
    draft: bool,
    head_ref: String,
    base: String,
    head: String,
    mergeable: &'static str,
    cross_repository: bool,
}

#[derive(Clone)]
struct HubRun {
    name: String,
    status: String,
    conclusion: Option<String>,
    app: u64,
    url: Option<String>,
}

#[derive(Clone)]
struct HubWorkflowRun {
    id: u64,
    sha: String,
    status: String,
    conclusion: Option<String>,
    attempt: u64,
}

#[derive(Default)]
struct HubState {
    pulls: BTreeMap<u64, HubPull>,
    checks: BTreeMap<String, Vec<HubRun>>,
    tips: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
    changed: Vec<(String, Option<String>)>,
    head_after_files: Option<String>,
    base_after_files: Option<String>,
    head_after_checks: Option<String>,
    head_after_view: Option<String>,
    failures: Vec<(String, usize)>,
    unanswered: Vec<(String, usize)>,
    errors: Vec<(String, TrackerError)>,
    refusals: Vec<(String, String)>,
    reads: Vec<String>,
    answers: BTreeMap<String, String>,
    workflow_runs: Vec<HubWorkflowRun>,
}

struct Hub {
    sim: Arc<Sim>,
    state: Mutex<HubState>,
}

fn encode64(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl Hub {
    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        lock(&self.state)
    }

    fn set_pull(&self, number: u64, pull: HubPull) {
        self.lock().pulls.insert(number, pull);
    }

    fn edit(&self, number: u64, change: impl FnOnce(&mut HubPull)) {
        change(self.lock().pulls.get_mut(&number).expect("a pull request"));
    }

    fn set_head(&self, head: &str) {
        self.edit(12, |pull| pull.head = head.into());
    }

    fn set_state(&self, state: &'static str) {
        self.edit(12, |pull| pull.state = state);
    }

    fn set_draft(&self, draft: bool) {
        self.edit(12, |pull| pull.draft = draft);
    }

    fn set_mergeable(&self, mergeable: &'static str) {
        self.edit(12, |pull| pull.mergeable = mergeable);
    }

    fn remove_pull(&self) {
        self.lock().pulls.remove(&12);
    }

    fn set_checks(&self, sha: &str, runs: &[(&str, &str, Option<&str>)]) {
        self.lock().checks.insert(
            sha.into(),
            runs.iter()
                .map(|(name, status, conclusion)| HubRun {
                    name: (*name).into(),
                    status: (*status).into(),
                    conclusion: conclusion.map(Into::into),
                    app: crate::factory::github::read::ACTIONS_APP_ID,
                    url: None,
                })
                .collect(),
        );
    }

    fn set_runs(&self, sha: &str, runs: &[(&str, &str, Option<&str>, u64)]) {
        self.lock().checks.insert(
            sha.into(),
            runs.iter()
                .map(|(name, status, conclusion, app)| HubRun {
                    name: (*name).into(),
                    status: (*status).into(),
                    conclusion: conclusion.map(Into::into),
                    app: *app,
                    url: Some(run_url(name, *app)),
                })
                .collect(),
        );
    }

    fn set_run_pages(&self, sha: &str, runs: &[(&str, &str, Option<&str>, &str)]) {
        self.lock().checks.insert(
            sha.into(),
            runs.iter()
                .map(|(name, status, conclusion, url)| HubRun {
                    name: (*name).into(),
                    status: (*status).into(),
                    conclusion: conclusion.map(Into::into),
                    app: crate::factory::github::read::ACTIONS_APP_ID,
                    url: Some((*url).into()),
                })
                .collect(),
        );
    }

    fn answer(&self, path: &str, body: Value) {
        self.lock().answers.insert(path.into(), body.to_string());
    }

    fn set_changed(&self, files: &[(&str, Option<&str>)]) {
        self.lock().changed = files
            .iter()
            .map(|(path, before)| ((*path).into(), before.map(Into::into)))
            .collect();
    }

    fn set_head_after_files(&self, head: &str) {
        self.lock().head_after_files = Some(head.into());
    }

    fn set_head_after_view(&self, head: &str) {
        self.lock().head_after_view = Some(head.into());
    }

    fn set_head_after_checks(&self, head: &str) {
        self.lock().head_after_checks = Some(head.into());
    }

    fn set_base_after_files(&self, base: &str) {
        self.lock().base_after_files = Some(base.into());
    }

    fn set_file(&self, sha: &str, text: &str) {
        self.lock().files.insert(sha.into(), text.into());
    }

    fn set_tip(&self, branch: &str, sha: &str) {
        self.lock().tips.insert(branch.into(), sha.into());
    }

    fn fail(&self, needle: &str, times: usize) {
        self.lock().failures.push((needle.into(), times));
    }

    fn refuse_saying(&self, needle: &str, message: &str) {
        self.lock().refusals.push((needle.into(), message.into()));
    }

    fn leave_unanswered(&self, needle: &str, times: usize) {
        self.lock().unanswered.push((needle.into(), times));
    }

    fn answer_once_with(&self, needle: &str, error: TrackerError) {
        self.lock().errors.push((needle.into(), error));
    }

    fn reads(&self) -> Vec<String> {
        self.lock().reads.clone()
    }

    fn run_in_progress(&self, sha: &str, id: u64) {
        let page = |job: u64| format!("https://github.com/{REPO}/actions/runs/{id}/job/{job}");
        self.set_run_pages(
            sha,
            &[
                ("lint", "completed", Some("success"), &page(1)),
                ("test", "in_progress", None, &page(2)),
            ],
        );
        self.lock().workflow_runs.push(HubWorkflowRun {
            id,
            sha: sha.into(),
            status: "in_progress".into(),
            conclusion: None,
            attempt: 1,
        });
    }

    fn posted_to_runs(&self, verb: &str) -> Vec<String> {
        self.reads()
            .into_iter()
            .filter_map(|read| {
                let path = read.strip_prefix("api -X POST ")?;
                let run = path.strip_prefix(&format!("repos/{REPO}/actions/runs/"))?;
                run.strip_suffix(&format!("/{verb}")).map(Into::into)
            })
            .collect()
    }

    fn run_listings(&self) -> Vec<String> {
        self.reads()
            .into_iter()
            .filter_map(|read| {
                let rest = read.split_once("/actions/runs?head_sha=")?.1.to_owned();
                rest.split('&').next().map(Into::into)
            })
            .collect()
    }

    fn failed(args: &[String]) -> TrackerError {
        TrackerError::Other {
            kind: OtherKind::Failed,
            message: format!("`gh {}` failed: injected failure", args.join(" ")),
        }
    }

    fn not_found(args: &[String]) -> TrackerError {
        TrackerError::NotFound {
            command: format!("gh {}", args.join(" ")),
            status: 1,
            stderr: "HTTP 404: Not Found".into(),
        }
    }
}

impl crate::factory::github::Gh for Hub {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let joined = args.join(" ");
        let word = |at: usize| args.get(at).map(String::as_str);
        let intercepted = matches!(
            (word(0), word(1)),
            (Some("pr"), Some("view")) | (Some("api"), Some(_))
        ) && !joined.contains("graphql")
            && !joined.contains("/issues/");
        let mut state = self.lock();
        if intercepted {
            state.reads.push(joined.clone());
            if let Some(at) = state
                .failures
                .iter()
                .position(|(needle, times)| *times > 0 && joined.contains(needle.as_str()))
            {
                state.failures[at].1 -= 1;
                return Err(Self::failed(args));
            }
            if let Some((_, message)) = state
                .refusals
                .iter()
                .find(|(needle, _)| joined.contains(needle.as_str()))
            {
                return Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: message.clone(),
                });
            }
            if let Some(at) = state
                .errors
                .iter()
                .position(|(needle, _)| joined.contains(needle.as_str()))
            {
                return Err(state.errors.remove(at).1);
            }
            if let Some(at) = state
                .unanswered
                .iter()
                .position(|(needle, times)| *times > 0 && joined.contains(needle.as_str()))
            {
                state.unanswered[at].1 -= 1;
                return Err(TrackerError::Timeout {
                    command: format!("gh {joined}"),
                    seconds: 60,
                });
            }
        }
        match (word(0), word(1)) {
            (Some("pr"), Some("view")) => {
                let number: u64 = word(2).and_then(|n| n.parse().ok()).unwrap_or(0);
                drop(state);
                let Some(pull) = self.lock().pulls.get(&number).cloned() else {
                    return Err(TrackerError::Other {
                        kind: OtherKind::Failed,
                        message: "`gh pr view` failed: Could not resolve to a PullRequest".into(),
                    });
                };
                let moved = self.lock().head_after_view.take();
                if let Some(head) = moved
                    && let Some(pull) = self.lock().pulls.get_mut(&number)
                {
                    pull.head = head;
                }
                Ok(json!({
                    "number": number,
                    "isDraft": pull.draft,
                    "state": pull.state,
                    "headRefName": pull.head_ref,
                    "isCrossRepository": pull.cross_repository,
                    "baseRefName": pull.base,
                    "headRefOid": pull.head,
                    "mergeable": pull.mergeable,
                    "mergeStateStatus": "CLEAN",
                    "createdAt": LABELED_AT,
                    "title": "Make it faster",
                    "body": "Closes #8",
                })
                .to_string())
            }
            (Some("pr"), Some("ready")) => {
                drop(state);
                let result = self.sim.gh(args);
                let landed = result.is_ok()
                    || result
                        .as_ref()
                        .is_err_and(|error| error.to_string().contains("answer lost"));
                if landed {
                    let number: u64 = word(2).and_then(|n| n.parse().ok()).unwrap_or(0);
                    let undo = args.iter().any(|arg| arg == "--undo");
                    if let Some(pull) = self.lock().pulls.get_mut(&number) {
                        pull.draft = undo;
                    }
                }
                result
            }
            (Some("api"), Some(path)) if path.contains("/check-runs") => {
                let sha = path
                    .split("/commits/")
                    .nth(1)
                    .and_then(|rest| rest.split('/').next())
                    .unwrap_or_default();
                let app: Option<u64> = path
                    .split("app_id=")
                    .nth(1)
                    .and_then(|rest| rest.split('&').next())
                    .and_then(|id| id.parse().ok());
                let runs: Vec<Value> = state
                    .checks
                    .get(sha)
                    .map(|runs| {
                        runs.iter()
                            .filter(|run| app.is_none_or(|app| run.app == app))
                            .map(|run| {
                                json!({"name": run.name, "status": run.status,
                                        "conclusion": run.conclusion, "html_url": run.url,
                                        "app_id": run.app})
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(head) = state.head_after_checks.take()
                    && let Some(pull) = state.pulls.get_mut(&12)
                {
                    pull.head = head;
                }
                Ok(Value::Array(runs).to_string())
            }
            (Some("api"), Some(path)) if state.answers.contains_key(path) => {
                Ok(state.answers[path].clone())
            }
            (Some("api"), Some(path)) if path.contains("/actions/runs?head_sha=") => {
                let sha = path
                    .split("head_sha=")
                    .nth(1)
                    .and_then(|rest| rest.split('&').next())
                    .unwrap_or_default();
                let runs: Vec<Value> = state
                    .workflow_runs
                    .iter()
                    .filter(|run| run.sha == sha)
                    .map(|run| {
                        json!({"id": run.id, "workflow_id": 1, "status": run.status,
                                "conclusion": run.conclusion, "same_repo": true})
                    })
                    .collect();
                Ok(Value::Array(runs).to_string())
            }
            (Some("api"), Some("-X"))
                if word(3).is_some_and(|path| path.contains("/actions/runs/")) =>
            {
                let path = word(3).unwrap_or_default();
                let (id, verb) = path
                    .split("/actions/runs/")
                    .nth(1)
                    .and_then(|rest| rest.split_once('/'))
                    .expect("a workflow run and what to do to it");
                let state = &mut *state;
                let run = state
                    .workflow_runs
                    .iter_mut()
                    .find(|run| run.id.to_string() == id)
                    .ok_or_else(|| Self::not_found(args))?;
                if verb == "rerun" {
                    run.status = "queued".into();
                    run.conclusion = None;
                    run.attempt += 1;
                    return Ok(String::new());
                }
                assert_eq!(verb, "cancel");
                run.status = "completed".into();
                run.conclusion = Some("cancelled".into());
                let jobs = format!("/actions/runs/{id}/job/");
                for check in state.checks.get_mut(&run.sha).into_iter().flatten() {
                    if check.status != "completed"
                        && check.url.as_ref().is_some_and(|url| url.contains(&jobs))
                    {
                        check.status = "completed".into();
                        check.conclusion = Some("cancelled".into());
                    }
                }
                Ok(String::new())
            }
            (Some("api"), Some(path))
                if state
                    .workflow_runs
                    .iter()
                    .any(|run| path.ends_with(&format!("/actions/runs/{}", run.id))) =>
            {
                let run = state
                    .workflow_runs
                    .iter()
                    .find(|run| path.ends_with(&format!("/actions/runs/{}", run.id)))
                    .expect("a workflow run");
                Ok(json!({"status": run.status, "run_attempt": run.attempt}).to_string())
            }
            (Some("api"), Some(path))
                if path.contains("/actions/jobs/") && !state.workflow_runs.is_empty() =>
            {
                Ok(json!({"status": "completed", "run_attempt": 1}).to_string())
            }
            (Some("api"), Some(path)) if path.contains("/pulls/12/files") => {
                let files: Vec<Value> = state
                    .changed
                    .iter()
                    .map(|(path, before)| json!({"filename": path, "previous_filename": before}))
                    .collect();
                let (head, base) = (state.head_after_files.take(), state.base_after_files.take());
                if let Some(pull) = state.pulls.get_mut(&12) {
                    if let Some(head) = head {
                        pull.head = head;
                    }
                    if let Some(base) = base {
                        pull.base = base;
                    }
                }
                Ok(Value::Array(files).to_string())
            }
            (Some("api"), Some(path)) if path.contains("/git/ref/heads/") => {
                let branch = path.split("/git/ref/heads/").nth(1).unwrap_or_default();
                match state.tips.get(branch) {
                    Some(sha) => Ok(json!({"object": {"sha": sha, "type": "commit"}}).to_string()),
                    None => Err(Self::not_found(args)),
                }
            }
            (Some("api"), Some(path)) if path.contains("/contents/") => {
                let sha = path.split("?ref=").nth(1).unwrap_or_default();
                match state.files.get(sha) {
                    Some(text) => Ok(json!({
                        "type": "file",
                        "encoding": "base64",
                        "size": text.len(),
                        "content": encode64(text),
                    })
                    .to_string()),
                    None => Err(Self::not_found(args)),
                }
            }
            (Some("api"), Some(path)) if *path == format!("repos/{REPO}") => {
                Ok(json!({"default_branch": "main"}).to_string())
            }
            _ => {
                drop(state);
                self.sim.gh(args)
            }
        }
    }
}

fn run_url(name: &str, app: u64) -> String {
    format!("https://github.com/{REPO}/actions/runs/{app}/job/{name}")
}

fn draft_on(head: &str) -> HubPull {
    HubPull {
        state: "OPEN",
        draft: true,
        head_ref: BRANCH.into(),
        base: "main".into(),
        head: head.into(),
        mergeable: "MERGEABLE",
        cross_repository: false,
    }
}

#[derive(Clone, Copy)]
struct G {
    k: u32,
    state: TerminalState,
    code: Option<i32>,
}

fn running(k: u32) -> G {
    G {
        k,
        state: TerminalState::Running,
        code: None,
    }
}

fn exited(k: u32, code: i32) -> G {
    G {
        k,
        state: TerminalState::Exited,
        code: Some(code),
    }
}

fn gate_records(run: &RunId, gates: &[G]) -> Vec<(Record<Workspace>, Record<Terminal>)> {
    gates
        .iter()
        .map(|g| {
            let setup = gate_term(g.k);
            let workspace =
                workspace_record(machine(), gate_ws(g.k), &gate::name(run, g.k)).with(|w| {
                    w.branch = String::new();
                    w.setup = Some(setup);
                });
            let terminal = Record {
                owner: machine(),
                version: 1,
                deleted: false,
                body: Terminal {
                    id: setup,
                    workspace: gate_ws(g.k),
                    state: g.state,
                    exit_code: g.code,
                },
            };
            (workspace, terminal)
        })
        .collect()
}

fn gate_machine(view: FleetViewBuilder) -> FleetViewBuilder {
    view.online(machine())
        .online(builder())
        .sample(sample(machine(), 0))
        .held(
            machine(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                sandbox: Some(true),
                gateway: Some(foundry_proto::factory::GatewayKeys {
                    key: true,
                    management: false,
                    url: foundry_proto::factory::GatewayUrlSource::Stored,
                }),
                ..Default::default()
            },
        )
}

fn show(rig: &mut Rig, run: &RunId, state: SessionState, turn: u64, gates: &[G]) {
    show_prompts(rig, run, state, turn, turn, false, gates);
}

fn show_prompts(
    rig: &mut Rig,
    run: &RunId,
    state: SessionState,
    turn: u64,
    prompts: u64,
    question: bool,
    gates: &[G],
) {
    let mut view = gate_machine(StoreView::builder()).session(session_record(
        builder(),
        session(),
        workspace(),
        state,
    ));
    if turn > 0 {
        view = view.turn(SessionTurn {
            session: session(),
            workspace: workspace(),
            project: project_id(),
            turn,
            prompts,
            question,
        });
    }
    for (workspace, terminal) in gate_records(run, gates) {
        view = view.workspace(workspace).terminal(terminal);
    }
    rig.view = view.build();
}

fn show_gone(rig: &mut Rig, run: &RunId, turn: u64, gates: &[G], span: Duration) {
    show_gone_with(rig, run, SessionState::Idle, turn, gates, span);
}

fn show_gone_with(
    rig: &mut Rig,
    run: &RunId,
    state: SessionState,
    turn: u64,
    gates: &[G],
    span: Duration,
) {
    let mut view = StoreView::builder()
        .online(builder())
        .session(session_record(builder(), session(), workspace(), state))
        .turn(SessionTurn {
            session: session(),
            workspace: workspace(),
            project: project_id(),
            turn,
            prompts: turn,
            question: false,
        })
        .unreachable(machine(), span);
    for (workspace, terminal) in gate_records(run, gates) {
        view = view.workspace(workspace).terminal(terminal);
    }
    rig.view = view.build();
}

fn shared() -> foundry_proto::settings::SharedSettings {
    foundry_proto::settings::SharedSettings {
        machines: vec![Machine {
            id: machine(),
            name: "vps".into(),
            address: String::new(),
            key: Hex::default(),
        }],
        limits: BTreeMap::from([(
            machine(),
            MachineLimits {
                max_sessions: 4,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(10_000_000_000),
            },
        )]),
        ..foundry_proto::settings::SharedSettings::default()
    }
}

fn hub(rig: &Rig) -> Arc<Hub> {
    Arc::new(Hub {
        sim: rig.sim.clone(),
        state: Mutex::new(HubState::default()),
    })
}

fn install(rig: &mut Rig) -> Arc<Hub> {
    let hub = hub(rig);
    hub.set_pull(12, draft_on(HEAD));
    hub.set_tip("main", BASE_TIP);
    hub.set_file(BASE_TIP, DEFAULT_CONFIG);
    hub.set_file(HEAD, DEFAULT_CONFIG);
    rig.tracker = Hiding::new(hub.clone(), Arc::new(|text: &str| text.to_string()));
    hub
}

fn built() -> (Rig, RunId, Arc<Hub>) {
    built_on(Rig::new())
}

fn built_on(rig: Rig) -> (Rig, RunId, Arc<Hub>) {
    built_launch(rig, Some(BRANCH), None, Some("main"))
}

fn built_launch(
    rig: Rig,
    branch: Option<&str>,
    resumed: Option<&str>,
    base: Option<&str>,
) -> (Rig, RunId, Arc<Hub>) {
    built_claimed_at(rig, &machine().to_string(), branch, resumed, base)
}

fn built_claimed_at(
    rig: Rig,
    claimed: &str,
    branch: Option<&str>,
    resumed: Option<&str>,
    base: Option<&str>,
) -> (Rig, RunId, Arc<Hub>) {
    built_claimed_for(rig, run_id(1), claimed, branch, resumed, base)
}

fn built_attempt(attempt: u32) -> (Rig, RunId, Arc<Hub>) {
    built_claimed_for(
        Rig::new(),
        run_id(attempt),
        &machine().to_string(),
        Some(BRANCH),
        None,
        Some("main"),
    )
}

fn built_claimed_for(
    mut rig: Rig,
    run: RunId,
    claimed: &str,
    branch: Option<&str>,
    resumed: Option<&str>,
    base: Option<&str>,
) -> (Rig, RunId, Arc<Hub>) {
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: claimed.to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.step(&run, &format!("workspace-created {WORKSPACE}"));
    rig.step(&run, "approval-rechecked");
    rig.write(
        &run,
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(WORKSPACE.into()),
            branch: branch.map(str::to_owned),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: resumed.map(|branch| ResumedFrom {
                run: run_id(run.attempt().saturating_sub(1).max(1)).to_string(),
                branch: branch.into(),
            }),
            base: base.map(str::to_owned),
            title: Some("Make it faster".into()),
        },
    );
    rig.moved(&run, State::Triage, State::Building);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.step(&run, "turn-read 1");
    rig.sim.set_labels(&["factory:building"]);
    rig.sim.set_assignees(&[LOGIN]);
    let hub = install(&mut rig);
    rig.worker.on_start_session(Ok(session()));
    rig.ctx()
        .start_session(
            workspace(),
            FactoryStart {
                builder: String::new(),
                project: project_id(),
                login: LOGIN.into(),
                model: "opus".into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            },
            messages::reminder(),
        )
        .unwrap();
    show(&mut rig, &run, SessionState::Idle, 1, &[]);
    (rig, run, hub)
}

fn reported_again(rig: &mut Rig, run: &RunId, hub: &Hub, turn: u64) {
    rig.write(
        run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.step(run, &format!("turn-read {turn}"));
    hub.set_draft(true);
    show(rig, run, SessionState::Idle, turn, &[]);
}

fn open_slots() -> Slots {
    Slots {
        runs_free: 1,
        gates_free: 1,
    }
}

fn try_go(rig: &Rig, run: &RunId) -> Result<GateStep, RunError> {
    advance(
        &rig.ctx(),
        run,
        &shared(),
        &mut open_slots(),
        &crate::factory::placing::Alone,
    )
}

fn go(rig: &Rig, run: &RunId) -> GateStep {
    try_go(rig, run).unwrap()
}

fn place(rig: &mut Rig, run: &RunId, turn: u64, k: u32) {
    rig.worker.on_create(Ok(gate_ws(k)));
    assert_eq!(go(rig, run), GateStep::Running);
    show(rig, run, SessionState::Idle, turn, &[running(k)]);
}

fn ends(rig: &mut Rig, run: &RunId, turn: u64, k: u32, code: i32, tail: &str) -> GateStep {
    show(rig, run, SessionState::Idle, turn, &[exited(k, code)]);
    rig.worker.on_tail(Ok(tail.into()));
    go(rig, run)
}

fn gated(rig: &mut Rig, run: &RunId, code: i32, tail: &str) -> GateStep {
    place(rig, run, 1, 1);
    ends(rig, run, 1, 1, code, tail)
}

fn calls(rig: &Rig) -> Vec<Call> {
    rig.worker
        .calls()
        .into_iter()
        .filter(|call| !matches!(call, Call::StartSession { .. }))
        .collect()
}

fn archived(rig: &Rig) -> Vec<WorkspaceId> {
    calls(rig)
        .into_iter()
        .filter_map(|call| match call {
            Call::Archive { workspace } => Some(workspace),
            _ => None,
        })
        .collect()
}

fn creates(rig: &Rig) -> usize {
    calls(rig)
        .iter()
        .filter(|call| matches!(call, Call::Create { .. }))
        .count()
}

fn sends(rig: &Rig) -> Vec<Call> {
    calls(rig)
        .into_iter()
        .filter(|call| matches!(call, Call::Send { .. }))
        .collect()
}

fn host_calls(rig: &Rig) -> Vec<HostCall> {
    rig.worker
        .host_calls()
        .into_iter()
        .map(|(_, call)| call)
        .collect()
}

fn woke_before_the_send(rig: &Rig) {
    let woken: Vec<usize> = rig
        .worker
        .host_calls()
        .into_iter()
        .filter(|(_, call)| {
            *call
                == HostCall::Wake {
                    workspace: workspace(),
                }
        })
        .map(|(before, _)| before)
        .collect();
    let send = rig
        .worker
        .calls()
        .iter()
        .position(|call| matches!(call, Call::Send { .. }))
        .expect("a send");
    assert_eq!(woken.len(), 1, "{:?}", rig.worker.host_calls());
    assert!(
        woken[0] <= send,
        "woke after call {} but sent at {send}",
        woken[0]
    );
}

fn archive_of(workspace: WorkspaceId) -> Call {
    Call::Archive { workspace }
}

fn end_of_build() -> Call {
    Call::EndSessions {
        workspace: workspace(),
    }
}

fn no_writes(rig: &Rig) {
    assert_eq!(rig.sim.writes(), Vec::<String>::new());
}

fn event_count(rig: &Rig, run: &RunId, name: &str) -> usize {
    rig.events(run)
        .iter()
        .filter(|event| event.event == name)
        .count()
}

fn step_count(rig: &Rig, run: &RunId, prefix: &str) -> usize {
    rig.steps(run)
        .iter()
        .filter(|step| step.starts_with(prefix))
        .count()
}

fn step_reasons(rig: &Rig, run: &RunId, prefix: &str) -> Vec<String> {
    rig.events(run)
        .iter()
        .filter(|event| event.event == "step_changed")
        .filter(|event| {
            event.data["step"]
                .as_str()
                .is_some_and(|step| step.starts_with(prefix))
        })
        .map(|event| {
            event.cause.as_ref().unwrap()["reason"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn has_step(rig: &Rig, run: &RunId, prefix: &str) -> bool {
    step_count(rig, run, prefix) > 0
}

fn written_at(writes: &[String], needle: &str) -> usize {
    writes
        .iter()
        .position(|write| write.contains(needle))
        .unwrap_or_else(|| panic!("no write holding {needle:?} in {writes:?}"))
}

fn failure_of(command: &str, code: i32, output: &str) -> GateFailure {
    GateFailure::Command(CommandFailure {
        command: command.into(),
        ended: gate::ended(code),
        output: output.into(),
        truncated: false,
    })
}

fn failed_message(output: &str) -> messages::Message {
    messages::gate_failed(&failure_of("cargo test", 101, output), BODY_PATH)
}

fn sent(prompts: u64, message: messages::Message) -> Call {
    Call::Send {
        session: session(),
        message,
        only_if_prompts: Some(prompts),
    }
}

#[track_caller]
fn says_reason(rig: &Rig, public: &str) {
    let comment = rig
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .expect("a stuck comment");
    assert!(comment.contains(&format!("Reason: {public}")), "{comment}");
}

#[track_caller]
fn assert_stuck(rig: &Rig, run: &RunId, step: &GateStep, code: &str, public: &str) {
    assert_stuck_in(rig, run, step, code, public, false);
}

#[track_caller]
fn assert_stuck_in(
    rig: &Rig,
    run: &RunId,
    step: &GateStep,
    code: &str,
    public: &str,
    build_archived_before: bool,
) {
    let GateStep::Stuck { reason } = step else {
        panic!("expected a stuck run, got {step:?}");
    };
    says_reason(rig, public);
    let events = rig.events(run);
    let line = events
        .iter()
        .find(|event| event.event == "stuck")
        .expect("a stuck line");
    assert_eq!(line.data["reason"].as_str(), Some(reason.as_str()));
    let last = events.last().unwrap();
    assert_eq!(last.event, "finished");
    assert_eq!(last.data["outcome"], "stuck");
    assert_eq!(last.cause.as_ref().unwrap()["reason"], code);
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.sim.assignees().is_empty());
    assert!(calls(rig).contains(&end_of_build()));
    let archives_of_build = calls(rig)
        .iter()
        .filter(|call| **call == archive_of(workspace()))
        .count();
    assert_eq!(archives_of_build, usize::from(build_archived_before));
}

fn second_round(rig: &mut Rig, run: &RunId, hub: &Hub) {
    assert_eq!(gated(rig, run, 0, PASS_TAIL), GateStep::Passed { pr: 12 });
    rig.moved(run, State::PrOpen, State::Building);
    rig.sim.set_labels(&["factory:building"]);
    rig.worker.on_start_session(Ok(session()));
    rig.ctx()
        .start_session(
            workspace(),
            FactoryStart {
                builder: String::new(),
                project: project_id(),
                login: LOGIN.into(),
                model: "opus".into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            },
            messages::reminder(),
        )
        .unwrap();
    reported_again(rig, run, hub, 2);
}

mod base_merge;
mod built_in_review;
mod carried_reviews;
mod ci_checks;
mod codex_builds;
mod conflict_retries;
pub(in crate::factory::runs) mod council;
mod gate_local;
mod gate_sessions;
mod out_of_memory;
mod parallel_review_with_ci;
mod placement;
mod recorded_run;
mod recovery;
mod review_end;
mod review_sessions;
mod review_stages;
mod shadow;
mod the_pass_the_queue_reads;
mod what_the_queue_reads;
mod who_stays;

use gate_local::gate_a_failed_attempt_goes_back_into_the_session;
use gate_sessions::gate_session_in_ci;
use gate_sessions::gate_session_retries_writes_and_waits;
use gate_sessions::local_gate_session;
use recovery::a_failure_owed_to_a_session_that_has_ended;
use review_sessions::review_session;
use review_stages::review_stage;
use review_stages::review4_an_archive_is_only_what_a_call_answered;

mod moved_build_machine {
    use super::*;

    fn moved_workspace() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xf22))
    }

    #[test]
    fn build_machine_gone_checks_the_feedback_machine_when_no_session_record_is_shown() {
        let mut rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: machine().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.moved(&run, State::Triage, State::Building);
        rig.step(&run, &format!("feedback-machine 1 {}", builder()));
        rig.step(&run, &format!("feedback-workspace 1 {}", moved_workspace()));
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(moved_workspace().to_string()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
        );
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        rig.step(&run, &format!("gate-passed {HEAD} 1"));
        rig.step(&run, "gate-results-posted");
        rig.moved(&run, State::Building, State::PrOpen);
        rig.view = StoreView::builder()
            .online(machine())
            .unreachable(builder(), UNREACHABLE_FOR)
            .build();
        let mut slots = Slots {
            runs_free: 1,
            gates_free: 1,
        };
        let step = advance(
            &rig.ctx(),
            &run,
            &SharedSettings::default(),
            &mut slots,
            &placing::Alone,
        )
        .unwrap();
        assert_eq!(step, GateStep::Passed { pr: 12 });
        assert!(has_step(&rig, &run, "build-session-left"));
        assert!(has_step(&rig, &run, "build-left"));
        assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
    }
}
