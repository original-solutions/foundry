use foundry_proto::factory::{Provider, RunEvent, RunId};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::messages::FACTORY_RUN_SINCE;
use foundry_proto::record::{Record, Workspace};
use foundry_proto::state::{SessionState, TerminalState};
use serde_json::Value;

use super::base_merge::{self, Needed};
use super::building::{SANDBOX_WAIT, sandbox_waiting_since};
use super::progress::{Seen, is_lost, step_text, text_stop};
use super::start::{FIRST_PROMPT_COUNT, SETUP_FAILED};
use super::{Progress, RunContext, RunError, Stop, StuckCode, StuckEnd, session_id, stuck};
use crate::factory::ledger::events::{
    Cause, CauseStep, Event, ModelOption, OptionValue, ResumedFrom,
};
use crate::factory::ledger::steps::{RoundKind, Step};
use crate::factory::lifecycle::State;
use crate::factory::messages::{self, LAUNCH_FAILED, Message, prepare_output_tail};
use crate::factory::text;
use crate::factory::worker::{CreateWorkspace, Target, WorkerError, fleet_machine};
use crate::sandbox::{CREDENTIALS_REASON, LISTING_REASON, SANDBOX_REASON};
use crate::sessions::factory::{FactoryStart, SendRefused};
use crate::workspaces::{Checkout, FactoryTag, Setup};

pub(super) fn unreachable_long(ctx: &RunContext<'_>, machine: MachineId) -> bool {
    is_lost(ctx.view.unreachable_for(Target::Machine(machine)))
}

pub(super) fn decision_detail(events: &[RunEvent], code: &str) -> Option<String> {
    let stop = events.iter().rposition(|event| {
        step_text(event).is_some_and(|step| matches!(Step::parse(&step), Step::StuckStop { .. }))
    })?;
    let before = events.get(stop.checked_sub(1)?)?;
    let same_cause = before
        .cause
        .as_ref()
        .and_then(|cause| cause.get("reason"))
        .and_then(Value::as_str)
        == Some(code);
    if !same_cause {
        return None;
    }
    match Step::parse(&step_text(before)?) {
        Step::StuckDetail { detail } => Some(detail),
        _ => None,
    }
}

pub(super) fn run_base(ctx: &RunContext<'_>, seen: &Seen) -> String {
    seen.base
        .clone()
        .or_else(|| seen.launch_base.clone())
        .unwrap_or_else(|| ctx.config.base.clone())
}

pub(crate) fn agent_of(seen: &Seen) -> Provider {
    seen.launch_provider
        .as_ref()
        .map_or(Provider::Claude, |on| on.provider)
}

pub(super) fn model_of(ctx: &RunContext<'_>, seen: &Seen) -> String {
    if let Some(on) = &seen.launch_provider {
        return on.model.clone();
    }
    seen.launch_model
        .clone()
        .unwrap_or_else(|| ctx.settings.fleet.model.clone())
}

pub(super) fn effort_of(ctx: &RunContext<'_>, seen: &Seen) -> String {
    seen.launch_provider
        .as_ref()
        .map_or_else(|| ctx.settings.fleet.effort.clone(), |on| on.effort.clone())
}

pub(super) fn note_step(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    step: &Step,
    reason: &str,
) -> Result<(), RunError> {
    ctx.held()?;
    ctx.write_step(run, step, &Cause::new(kind.cause_step(), reason))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Records {
    Both,
    Asked,
    Nothing,
}

pub(super) fn archive_old(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    old: Option<WorkspaceId>,
    k: u32,
    records: Records,
) -> Result<(), RunError> {
    if records == Records::Both {
        let named = old.map_or_else(|| "none".to_owned(), |id| id.to_string());
        note_step(
            ctx,
            run,
            kind,
            &Step::RoundArchiving {
                kind,
                k,
                workspace: Some(named),
            },
            kind.archiving().trim_end(),
        )?;
    }
    if let Some(old) = old {
        archive_if_reached(ctx, old)?;
    }
    if records != Records::Nothing {
        note_step(
            ctx,
            run,
            kind,
            &Step::RoundArchiveAsked { kind, k },
            kind.archive_asked().trim_end(),
        )?;
    }
    Ok(())
}

fn archive_if_reached(ctx: &RunContext<'_>, workspace: WorkspaceId) -> Result<(), RunError> {
    match ctx.archive(workspace) {
        Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
            ctx.reads().owe_an_archive();
            Ok(())
        }
        Err(RunError::Worker(WorkerError::Gone(_))) => Ok(()),
        done => done,
    }
}

pub(super) fn stuck_step<S>(end: StuckEnd, stuck: S, abandoned: S, ended: S) -> S {
    match end {
        StuckEnd::Stuck => stuck,
        StuckEnd::Abandoned => abandoned,
        StuckEnd::Ended => ended,
    }
}

const fn label(kind: RoundKind) -> &'static str {
    match kind {
        RoundKind::Resume => "resume",
        RoundKind::Feedback => "feedback",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoApproval {
    Invalid,
    Stuck,
}

pub(super) struct RoundLaunch<'a> {
    pub(super) kind: RoundKind,
    pub(super) k: u32,
    pub(super) name: String,
    pub(super) target: Target,
    pub(super) requested: bool,
    pub(super) workspace: Option<WorkspaceId>,
    pub(super) sending: bool,
    pub(super) branch: Option<&'a str>,
    pub(super) title: Option<String>,
    pub(super) no_approval: NoApproval,
    pub(super) with_launch: Option<(Event, Cause)>,
}

const WORKSPACE_TRIES: usize = 3;

fn give_up(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    k: u32,
    target: Target,
) -> Result<RoundStep, RunError> {
    note_step(
        ctx,
        run,
        kind,
        &Step::RoundMachineGivenUp {
            kind,
            k,
            machine: Some(target.to_string()),
        },
        kind.machine_given_up().trim_end(),
    )?;
    Ok(RoundStep::GivenUp)
}

fn give_up_archived(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    kind: RoundKind,
    k: u32,
    target: Target,
    id: WorkspaceId,
) -> Result<RoundStep, RunError> {
    let tries = events
        .iter()
        .filter_map(step_text)
        .filter(|step| {
            matches!(Step::parse(step), Step::RoundWorkspace { kind: of, k: round, .. } if of == kind && round == k)
        })
        .count();
    if tries >= WORKSPACE_TRIES {
        return Ok(RoundStep::Stuck {
            code: stuck::launch_failed(kind),
            stop: Stop {
                reason: LAUNCH_FAILED.into(),
                detail: Some(format!(
                    "workspace {id} was archived before the round started"
                )),
                ..Stop::default()
            },
        });
    }
    give_up(ctx, run, kind, k, target)
}

#[derive(Debug)]
pub(super) enum RoundStep {
    GivenUp,
    AwaitingWorkspace,
    AwaitingSetup,
    Started { session: SessionId },
    Resent { session: SessionId },
    Taken,
    Stuck { code: StuckCode, stop: Stop },
}

#[allow(clippy::too_many_arguments)]
pub(super) fn carry_on(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    at: &mut Progress,
    round: RoundLaunch<'_>,
    needed: impl FnOnce() -> Result<Option<Needed>, RunError>,
    first: impl FnOnce(Option<&str>) -> Result<Message, RunError>,
) -> Result<RoundStep, RunError> {
    let RoundLaunch {
        kind,
        k,
        name,
        target,
        requested,
        workspace,
        sending,
        branch,
        title,
        no_approval,
        with_launch,
    } = round;
    let own_host = matches!(target, Target::Host(host) if Target::claimed_host(seen.machine.as_deref()) == Some(host));
    if kind == RoundKind::Feedback && !own_host {
        fleet_machine(target)?;
    }
    if let Target::Machine(machine) = target
        && unreachable_long(ctx, machine)
    {
        return give_up(ctx, run, kind, k, target);
    }
    let named = ctx.view.workspaces_named(ctx.project.id, &name);
    let record = match workspace {
        Some(id) => match named.iter().find(|record| record.body.id == id) {
            Some(record) => (*record).clone(),
            None if ctx.view.archived(id) => {
                return give_up_archived(ctx, run, events, kind, k, target, id);
            }
            None => return Ok(RoundStep::AwaitingWorkspace),
        },
        None => {
            if !requested {
                note_step(
                    ctx,
                    run,
                    kind,
                    &Step::RoundRequested {
                        kind,
                        k,
                        name: Some(name.clone()),
                    },
                    kind.requested().trim_end(),
                )?;
            }
            let id = match named.iter().find(|record| {
                (matches!(target, Target::Host(_)) || Target::Machine(record.owner) == target)
                    && record.body.setup.is_some()
            }) {
                Some(record) => record.body.id,
                None => {
                    let checkout = match branch {
                        Some(branch) => Checkout::Branch {
                            name: branch.to_owned(),
                        },
                        None => Checkout::NewBranch {
                            base: run_base(ctx, seen),
                            branch: Some(name.clone()),
                        },
                    };
                    create_workspace(ctx, run, events, target, &name, checkout)?
                }
            };
            note_step(
                ctx,
                run,
                kind,
                &Step::RoundWorkspace {
                    kind,
                    k,
                    workspace: Some(id.to_string()),
                },
                kind.workspace().trim_end(),
            )?;
            return Ok(RoundStep::AwaitingWorkspace);
        }
    };
    let workspace = record.body.id;
    at.worktree = Some(workspace.to_string());
    match setup_end(ctx, &record)? {
        SetupEnd::Passed => {}
        SetupEnd::Running => return Ok(RoundStep::AwaitingSetup),
        SetupEnd::Failed { stop, .. } => {
            return Ok(RoundStep::Stuck {
                code: stuck::setup_failed(kind),
                stop,
            });
        }
    }
    let launched = Launched {
        run,
        seen,
        record: &record,
        target,
        kind,
        branch,
        title,
        with_launch,
    };
    if let Some(session) = factory_session(ctx, workspace) {
        return launched.record(ctx, at, session);
    }
    if no_approval == NoApproval::Invalid && seen.approved_at.is_none() {
        return Err(RunError::Invalid(format!("run {run} records no approval")));
    }
    if let Some((code, reason)) = text_stop(ctx, run.issue(), seen)? {
        return Ok(RoundStep::Stuck {
            code,
            stop: Stop::new(reason),
        });
    }
    if !sending && ctx.not_heard(target).is_some() {
        archive_if_reached(ctx, workspace)?;
        return give_up(ctx, run, kind, k, target);
    }
    let needed = needed()?;
    ctx.held()?;
    if sending {
        let noted = events
            .iter()
            .rev()
            .find_map(step_text)
            .is_some_and(|step| Step::parse(&step) == Step::RoundEndingSessions { kind, k });
        if !noted {
            note_step(
                ctx,
                run,
                kind,
                &Step::RoundEndingSessions { kind, k },
                kind.ending_sessions().trim_end(),
            )?;
        }
        ctx.end_sessions(workspace)?;
    }
    let merged = match base_merge::merge(ctx, workspace, needed.as_ref())? {
        Ok(merged) => merged,
        Err(stop) => {
            return Ok(RoundStep::Stuck {
                code: StuckCode::SessionStuck,
                stop,
            });
        }
    };
    let first = first(merged.as_deref())?;
    ctx.held()?;
    if !sending {
        note_step(
            ctx,
            run,
            kind,
            &Step::RoundSending { kind, k },
            kind.sending().trim_end(),
        )?;
    }
    let may_exist = sending.then(|| format!("foundry:{run}:{}-{k}", label(kind)));
    match start_first(
        ctx,
        seen,
        (run, target),
        workspace,
        first,
        may_exist.as_deref(),
        kind.cause_step(),
    )? {
        Ok(session) => launched.record(ctx, at, session),
        Err(stop) => Ok(RoundStep::Stuck {
            code: stuck::launch_failed(kind),
            stop,
        }),
    }
}

struct Launched<'a> {
    run: &'a RunId,
    seen: &'a Seen,
    record: &'a Record<Workspace>,
    target: Target,
    kind: RoundKind,
    branch: Option<&'a str>,
    title: Option<String>,
    with_launch: Option<(Event, Cause)>,
}

impl Launched<'_> {
    fn record(
        self,
        ctx: &RunContext<'_>,
        at: &mut Progress,
        session: SessionId,
    ) -> Result<RoundStep, RunError> {
        let model = model_of(ctx, self.seen);
        ctx.held()?;
        ctx.record(
            self.run,
            Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: Some(self.record.body.id.to_string()),
                branch: Some(
                    self.branch
                        .map_or_else(|| self.record.body.branch.clone(), str::to_owned),
                ),
                model_instance: None,
                model: Some(model),
                model_options: Some(vec![ModelOption {
                    id: "effort".into(),
                    value: OptionValue::Text(effort_of(ctx, self.seen)),
                }]),
                resumed_from: self.branch.map(|branch| ResumedFrom {
                    run: self.run.to_string(),
                    branch: branch.to_owned(),
                }),
                base: Some(run_base(ctx, self.seen)),
                title: self.title,
            },
            &Cause::new(
                self.kind.cause_step(),
                if self.branch.is_some() {
                    "resumed-from-branch"
                } else {
                    "session-launched"
                },
            ),
        )?;
        if let Some((event, cause)) = self.with_launch {
            ctx.held()?;
            ctx.record(self.run, event, &cause)?;
        }
        at.thread_id = Some(session.to_string());
        ctx.upsert_status(
            self.run.issue(),
            &messages::status(
                State::Building,
                &ctx.target_name(self.target),
                Some(&session.to_string()),
                at.pr,
            ),
        )?;
        Ok(RoundStep::Started { session })
    }
}

pub(super) fn resend(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    k: u32,
    (thread, workspace): (&str, Option<WorkspaceId>),
    needed: impl FnOnce() -> Result<Option<Needed>, RunError>,
    first: impl FnOnce(Option<&str>) -> Result<Message, RunError>,
) -> Result<RoundStep, RunError> {
    let session = session_id(thread)?;
    if !untouched(ctx, session) {
        return Ok(RoundStep::Taken);
    }
    let merged = match workspace {
        Some(workspace) => match base_merge::merge(ctx, workspace, needed()?.as_ref())? {
            Ok(merged) => merged,
            Err(stop) => {
                return Ok(RoundStep::Stuck {
                    code: StuckCode::SessionStuck,
                    stop,
                });
            }
        },
        None => None,
    };
    let message = first(merged.as_deref())?;
    note_step(
        ctx,
        run,
        kind,
        &Step::RoundResending {
            kind,
            k,
            count: FIRST_PROMPT_COUNT,
        },
        &format!("{}-resend", label(kind)),
    )?;
    match send_first(ctx, session, message)? {
        FirstSend::Sent => Ok(RoundStep::Resent { session }),
        FirstSend::CountRose { .. } | FirstSend::NotIdle => Ok(RoundStep::Taken),
    }
}

pub(super) fn create_workspace(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    target: Target,
    name: &str,
    checkout: Checkout,
) -> Result<WorkspaceId, RunError> {
    ctx.create(
        target,
        CreateWorkspace {
            project: ctx.project.id,
            name: name.to_owned(),
            checkout,
            setup: Setup::Own,
            tag: FactoryTag {
                project: ctx.project.id,
                run: run.to_string(),
            },
            turn_mode: super::turn_mode(events),
            login: None,
        },
    )
}

#[derive(Debug)]
pub(super) enum SetupEnd {
    Passed,
    Running,
    Failed {
        stop: Stop,
        tail: Option<String>,
        code: Option<i32>,
    },
}

pub(super) fn setup_end(
    ctx: &RunContext<'_>,
    record: &Record<Workspace>,
) -> Result<SetupEnd, RunError> {
    let Some(terminal) = record.body.setup else {
        return Ok(SetupEnd::Passed);
    };
    match ctx.view.terminal(terminal) {
        Some((TerminalState::Exited, Some(0))) => Ok(SetupEnd::Passed),
        Some((TerminalState::Exited, code)) => match ctx.tail(terminal) {
            Ok(tail) => Ok(SetupEnd::Failed {
                stop: Stop {
                    reason: SETUP_FAILED.into(),
                    session_text: Some(prepare_output_tail(&tail)),
                    recorded_text: Some(text::sanitize(&tail, true)),
                    ..Stop::default()
                },
                tail: Some(tail),
                code,
            }),
            Err(RunError::Worker(WorkerError::Failed(_))) => Ok(SetupEnd::Failed {
                stop: Stop::new(SETUP_FAILED),
                tail: None,
                code,
            }),
            Err(error) => Err(error),
        },
        _ => {
            ctx.advance(record.body.id)?;
            Ok(SetupEnd::Running)
        }
    }
}

pub(super) fn factory_session(ctx: &RunContext<'_>, workspace: WorkspaceId) -> Option<SessionId> {
    ctx.view
        .session_of(workspace)
        .map(|session| session.body.id)
        .filter(|id| ctx.view.session_turn(*id).is_some())
}

pub(super) fn start_first(
    ctx: &RunContext<'_>,
    seen: &Seen,
    (run, target): (&RunId, Target),
    workspace: WorkspaceId,
    message: Message,
    may_exist: Option<&str>,
    cause: CauseStep,
) -> Result<Result<SessionId, Stop>, RunError> {
    let start = FactoryStart {
        project: ctx.project.id,
        login: ctx.acting_login(seen).to_owned(),
        model: model_of(ctx, seen),
        effort: effort_of(ctx, seen),
        provider: agent_of(seen),
        run: ctx
            .view
            .protocol(target)
            .is_some_and(|since| since >= FACTORY_RUN_SINCE)
            .then(|| run.clone()),
        suite_elsewhere: ctx.suite_elsewhere(target),
    };
    match ctx.start_session(workspace, start, message) {
        Ok(session) => Ok(Ok(session)),
        Err(RunError::Worker(WorkerError::Failed(what))) => {
            let note = match may_exist {
                Some(id) => messages::session_may_exist_note(&what, id),
                None => what,
            };
            Ok(Err(Stop {
                reason: LAUNCH_FAILED.into(),
                detail: Some(note),
                ..Stop::default()
            }))
        }
        Err(RunError::Worker(WorkerError::Held(what))) => {
            match sandbox_waiting_since(&ctx.ledger.read(run)?) {
                None => {
                    ctx.held()?;
                    ctx.write_step(
                        run,
                        &Step::SandboxWaiting,
                        &Cause::new(cause, "sandbox-waiting"),
                    )?;
                }
                Some(since)
                    if u128::from(ctx.ledger.now_ms().saturating_sub(since))
                        >= SANDBOX_WAIT.as_millis() =>
                {
                    let reason = [CREDENTIALS_REASON, LISTING_REASON]
                        .into_iter()
                        .find(|reason| what.starts_with(reason))
                        .unwrap_or(SANDBOX_REASON);
                    return Ok(Err(Stop {
                        reason: reason.into(),
                        detail: Some(what),
                        sandbox: true,
                        ..Stop::default()
                    }));
                }
                Some(_) => {}
            }
            Err(RunError::Worker(WorkerError::Held(what)))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn untouched(ctx: &RunContext<'_>, session: SessionId) -> bool {
    ctx.view.session_state(session) == Some(SessionState::Idle)
        && ctx
            .view
            .session_turn(session)
            .is_none_or(|turn| turn.turn == 0 && turn.prompts == FIRST_PROMPT_COUNT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FirstSend {
    Sent,
    CountRose { now: u64 },
    NotIdle,
}

pub(super) fn send_first(
    ctx: &RunContext<'_>,
    session: SessionId,
    message: Message,
) -> Result<FirstSend, RunError> {
    match ctx.send(session, message, Some(FIRST_PROMPT_COUNT)) {
        Ok(_) => Ok(FirstSend::Sent),
        Err(RunError::Send(SendRefused::CountRose { now })) => Ok(FirstSend::CountRose { now }),
        Err(RunError::Send(SendRefused::NotIdle)) => Ok(FirstSend::NotIdle),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::factory::{RunEvent, RunId};
    use serde_json::json;

    use super::decision_detail;
    use crate::factory::ledger::events::names;

    const DECISION: &str = r#"{"code":"session-stuck","stop":{"reason":"said so"}}"#;

    fn step(text: &str, code: &str) -> RunEvent {
        RunEvent {
            run: RunId::new("rawphp/softfac", 10, 1).unwrap(),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: names::STEP_CHANGED.into(),
            data: json!({ "step": text }),
            cause: Some(json!({ "step": "advance", "reason": code })),
        }
    }

    #[test]
    fn a_decision_detail_is_the_detail_step_right_before_the_newest_decision_under_its_code() {
        let events = [
            step("stuck-detail the old words", "session-stuck"),
            step(&format!("stuck-stop {DECISION}"), "session-stuck"),
            step("workspace-created abc", "session-started"),
            step("stuck-detail the new words", "session-stuck"),
            step(&format!("stuck-stop {DECISION}"), "session-stuck"),
        ];
        assert_eq!(
            decision_detail(&events, "session-stuck").as_deref(),
            Some("the new words")
        );
    }

    #[test]
    fn a_decision_detail_under_another_code_is_none() {
        let events = [
            step("stuck-detail the words", "setup-failed"),
            step(&format!("stuck-stop {DECISION}"), "setup-failed"),
        ];
        assert_eq!(decision_detail(&events, "session-stuck"), None);
    }

    #[test]
    fn a_decision_with_no_detail_step_right_before_it_has_none() {
        let events = [
            step("stuck-detail the old words", "session-stuck"),
            step(&format!("stuck-stop {DECISION}"), "session-stuck"),
            step("workspace-created abc", "session-stuck"),
            step(&format!("stuck-stop {DECISION}"), "session-stuck"),
        ];
        assert_eq!(decision_detail(&events, "session-stuck"), None);
        assert_eq!(
            decision_detail(
                &[step(&format!("stuck-stop {DECISION}"), "session-stuck")],
                "session-stuck"
            ),
            None
        );
        assert_eq!(decision_detail(&[], "session-stuck"), None);
    }

    mod archiving_the_old_workspace {
        use foundry_proto::factory::RunId;
        use foundry_proto::ids::WorkspaceId;
        use serde_json::{Value, json};

        use super::super::{Records, archive_old};
        use crate::factory::ledger::steps::RoundKind;
        use crate::factory::runs::RunError;
        use crate::factory::runs::testing::{Rig, run_id};
        use crate::factory::worker::{Call, WorkerError};

        const KINDS: [(RoundKind, &str, &str); 2] = [
            (RoundKind::Resume, "resume", "advance"),
            (RoundKind::Feedback, "feedback", "forward"),
        ];

        fn old() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xa11))
        }

        fn written(rig: &Rig, run: &RunId) -> Vec<(String, Value)> {
            rig.events(run)
                .into_iter()
                .filter(|event| event.event == "step_changed")
                .map(|event| {
                    let step = event.data["step"].as_str().unwrap_or_default().to_owned();
                    (step, event.cause.unwrap_or(Value::Null))
                })
                .collect()
        }

        fn archives(rig: &Rig) -> Vec<WorkspaceId> {
            rig.worker
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Archive { workspace } => Some(workspace),
                    _ => None,
                })
                .collect()
        }

        fn both(name: &str, cause: &str, k: u32, named: &str) -> Vec<(String, Value)> {
            vec![
                (
                    format!("{name}-archiving {k} {named}"),
                    json!({ "step": cause, "reason": format!("{name}-archiving") }),
                ),
                (
                    format!("{name}-archive-asked {k}"),
                    json!({ "step": cause, "reason": format!("{name}-archive-asked") }),
                ),
            ]
        }

        #[test]
        fn both_records_name_the_workspace_then_the_ask_under_the_rounds_cause() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, Some(old()), 2, Records::Both).unwrap();
                assert_eq!(
                    written(&rig, &run),
                    both(name, cause, 2, &old().to_string())
                );
                assert_eq!(archives(&rig), vec![old()]);
            }
        }

        #[test]
        fn both_records_with_no_old_workspace_name_none_and_ask_nothing() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, None, 2, Records::Both).unwrap();
                assert_eq!(written(&rig, &run), both(name, cause, 2, "none"));
                assert_eq!(archives(&rig), Vec::new());
            }
        }

        #[test]
        fn asked_records_only_the_ask() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, Some(old()), 1, Records::Asked).unwrap();
                let mut expected = both(name, cause, 1, &old().to_string());
                expected.remove(0);
                assert_eq!(written(&rig, &run), expected);
                assert_eq!(archives(&rig), vec![old()]);
            }
        }

        #[test]
        fn nothing_records_nothing_and_asks_again() {
            for (kind, _, _) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, Some(old()), 1, Records::Nothing).unwrap();
                assert_eq!(written(&rig, &run), Vec::new());
                assert_eq!(archives(&rig), vec![old()]);
            }
        }

        #[test]
        fn an_unreachable_machine_is_no_error() {
            for records in [Records::Both, Records::Asked, Records::Nothing] {
                for (kind, name, cause) in KINDS {
                    let rig = Rig::new();
                    let run = run_id(1);
                    rig.worker
                        .on_archive(Err(WorkerError::Unreachable("gone".into())));
                    archive_old(&rig.ctx(), &run, kind, Some(old()), 1, records).unwrap();
                    let mut expected = both(name, cause, 1, &old().to_string());
                    match records {
                        Records::Both => {}
                        Records::Asked => {
                            expected.remove(0);
                        }
                        Records::Nothing => expected.clear(),
                    }
                    assert_eq!(written(&rig, &run), expected);
                    assert_eq!(archives(&rig), vec![old()]);
                }
            }
        }

        mod gone_and_not_routed {
            use super::*;

            #[test]
            fn an_archive_whose_owner_is_not_known_yet_is_no_error() {
                for records in [Records::Both, Records::Asked, Records::Nothing] {
                    for (kind, name, cause) in KINDS {
                        let rig = Rig::new();
                        let run = run_id(1);
                        rig.worker.on_archive(Err(WorkerError::NotRouted(
                            "its owner has not reached this machine yet".into(),
                        )));
                        archive_old(&rig.ctx(), &run, kind, Some(old()), 1, records).unwrap();
                        let mut expected = both(name, cause, 1, &old().to_string());
                        match records {
                            Records::Both => {}
                            Records::Asked => {
                                expected.remove(0);
                            }
                            Records::Nothing => expected.clear(),
                        }
                        assert_eq!(written(&rig, &run), expected);
                        assert_eq!(archives(&rig), vec![old()]);
                    }
                }
            }
        }

        #[test]
        fn any_other_failure_is_an_error_after_the_named_step_and_before_the_ask() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                rig.worker
                    .on_archive(Err(WorkerError::Failed("disk full".into())));
                let answer = archive_old(&rig.ctx(), &run, kind, Some(old()), 1, Records::Both);
                assert!(
                    matches!(answer, Err(RunError::Worker(WorkerError::Failed(_)))),
                    "{answer:?}"
                );
                let mut expected = both(name, cause, 1, &old().to_string());
                expected.truncate(1);
                assert_eq!(written(&rig, &run), expected);
            }
        }
    }

    mod round_recovery_gaps {
        use foundry_proto::ids::WorkspaceId;

        use super::super::{Records, archive_old};
        use crate::factory::ledger::steps::RoundKind;
        use crate::factory::runs::testing::{Rig, run_id};
        use crate::factory::worker::{Call, WorkerError};

        #[test]
        fn a_workspace_the_machine_no_longer_holds_counts_as_archived() {
            let old = WorkspaceId(uuid::Uuid::from_u128(0xa11));
            for kind in [RoundKind::Resume, RoundKind::Feedback] {
                for records in [Records::Both, Records::Asked, Records::Nothing] {
                    let rig = Rig::new();
                    let run = run_id(1);
                    rig.worker.on_archive(Err(WorkerError::Gone(format!(
                        "workspace {old} is not a live workspace of this machine"
                    ))));
                    archive_old(&rig.ctx(), &run, kind, Some(old), 1, records).unwrap();
                    assert!(
                        rig.worker
                            .calls()
                            .contains(&Call::Archive { workspace: old })
                    );
                }
            }
        }

        #[test]
        fn an_archive_that_fails_for_another_reason_is_an_error() {
            let old = WorkspaceId(uuid::Uuid::from_u128(0xa11));
            let rig = Rig::new();
            rig.worker
                .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
            assert!(
                archive_old(
                    &rig.ctx(),
                    &run_id(1),
                    RoundKind::Feedback,
                    Some(old),
                    1,
                    Records::Asked
                )
                .is_err()
            );
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod owner {
    use std::fs;
    use std::path::PathBuf;

    fn source(name: &str) -> String {
        let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        path.push("src/factory/runs");
        path.push(name);
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"))
    }

    fn defines(file: &str, name: &str) -> bool {
        source(file).lines().any(|line| {
            let line = line.trim_start();
            let rest = line
                .trim_start_matches("pub(super) ")
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ");
            rest.starts_with(&format!("fn {name}(")) || rest.starts_with(&format!("fn {name}<"))
        })
    }

    #[test]
    fn the_round_note_and_archive_are_defined_once() {
        for name in ["note_step", "archive_old"] {
            assert!(defines("round.rs", name), "{name} is not in round.rs");
            for old in ["resume.rs", "feedback.rs"] {
                assert!(!defines(old, name), "{old} still defines {name}");
            }
        }
        let declares_records = |file: &str| {
            source(file).lines().any(|line| {
                let line = line.trim_start();
                line.trim_start_matches("pub(super) ")
                    .trim_start_matches("pub(crate) ")
                    .trim_start_matches("pub ")
                    .starts_with("enum Records ")
            })
        };
        assert!(declares_records("round.rs"), "Records is not in round.rs");
        for old in ["resume.rs", "feedback.rs"] {
            assert!(!declares_records(old), "{old} still declares Records");
        }
    }

    #[test]
    fn shared_round_helpers_are_defined_once() {
        for name in ["unreachable_long", "decision_detail", "model_of"] {
            assert!(defines("round.rs", name), "{name} is not in round.rs");
            for old in ["resume.rs", "feedback.rs", "start.rs", "building.rs"] {
                assert!(!defines(old, name), "{old} still defines {name}");
            }
        }
        assert!(
            defines("round.rs", "run_base"),
            "run_base is not in round.rs"
        );
        assert!(
            !defines("resume.rs", "run_base"),
            "resume.rs still defines run_base"
        );
        assert!(
            !defines("feedback.rs", "run_base"),
            "feedback.rs still defines run_base"
        );
        assert!(
            !defines("start.rs", "run_base"),
            "start.rs still defines run_base"
        );
        assert!(
            defines("start.rs", "issue_base"),
            "start.rs does not define issue_base"
        );
        assert!(
            defines("round.rs", "stuck_step"),
            "stuck_step is not in round.rs"
        );
        for old in [
            "resume.rs",
            "feedback.rs",
            "start.rs",
            "building.rs",
            "gating.rs",
        ] {
            assert!(
                !defines(old, "stuck_step"),
                "{old} still defines stuck_step"
            );
        }
        assert!(
            !defines("building.rs", "limit_step"),
            "building.rs still defines limit_step"
        );
    }

    mod one_carry_on {
        use super::{defines, source};

        #[test]
        fn carry_on_and_resend_are_defined_in_round_only() {
            for name in ["carry_on", "resend"] {
                assert!(defines("round.rs", name), "{name} is not in round.rs");
                for old in ["resume.rs", "feedback.rs"] {
                    assert!(!defines(old, name), "{old} still defines {name}");
                }
            }
        }

        #[test]
        fn the_turn_mode_of_a_round_workspace_is_asked_for_once() {
            let asks = |file: &str| {
                let text = source(file);
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                code.matches("turn_mode: super::turn_mode(events)").count()
            };
            assert_eq!(asks("round.rs"), 1, "round.rs");
            assert_eq!(asks("feedback.rs"), 0, "feedback.rs");
            assert_eq!(
                asks("resume.rs"),
                1,
                "resume.rs keeps only the claim move's"
            );
        }
    }

    mod first_launch {
        use super::{defines, source};

        const SHARED: [&str; 6] = [
            "create_workspace",
            "setup_end",
            "factory_session",
            "start_first",
            "untouched",
            "send_first",
        ];

        fn count(file: &str, text: &str) -> usize {
            let whole = source(file);
            let code = whole.split("#[cfg(test)]").next().unwrap_or_default();
            code.matches(text).count()
        }

        #[test]
        fn the_shared_launch_parts_are_defined_in_round_only() {
            for name in SHARED {
                assert!(defines("round.rs", name), "{name} is not in round.rs");
                assert!(!defines("start.rs", name), "start.rs still defines {name}");
            }
        }

        #[test]
        fn the_first_launch_creates_starts_and_resends_through_round() {
            for text in [
                "ctx.create(",
                "ctx.start_session(",
                "ctx.send(",
                ".session_of(",
                "turn.prompts == FIRST_PROMPT_COUNT",
                "turn_mode: super::turn_mode(events)",
            ] {
                assert_eq!(count("start.rs", text), 0, "start.rs has {text}");
                assert_eq!(count("round.rs", text), 1, "round.rs has {text}");
            }
        }

        #[test]
        fn the_setup_tail_is_read_in_round_and_again_only_for_a_recorded_decision() {
            assert_eq!(count("start.rs", "ctx.tail("), 1, "start.rs");
            assert_eq!(count("round.rs", "ctx.tail("), 1, "round.rs");
        }

        #[test]
        fn the_launch_model_is_chosen_by_model_of_alone() {
            for text in ["seen.launch_model", ".launch_model\n"] {
                assert_eq!(count("start.rs", text), 0, "start.rs has {text:?}");
            }
            assert_eq!(count("round.rs", "seen.launch_model"), 1, "round.rs");
        }
    }

    mod typed_launch_step {
        use foundry_proto::factory::{RunEvent, RunId};
        use serde_json::json;

        use super::super::decision_detail;
        use crate::factory::ledger::events::names;
        use crate::factory::ledger::steps::launch_forms::{ACCEPTED, LENIENT, REJECTED};

        const CODE: &str = "session-stuck";

        fn step(text: &str) -> RunEvent {
            RunEvent {
                run: RunId::new("rawphp/softfac", 10, 1).unwrap(),
                generation: 1,
                ts: String::new(),
                ms: 0,
                event: names::STEP_CHANGED.into(),
                data: json!({ "step": text }),
                cause: Some(json!({ "step": "advance", "reason": CODE })),
            }
        }

        fn forms(
            rows: &'static [(&'static str, &'static str)],
            name: &'static str,
        ) -> impl Iterator<Item = &'static str> {
            rows.iter()
                .filter(move |(tag, _)| *tag == name)
                .map(|(_, text)| *text)
        }

        fn accepted(name: &'static str) -> Vec<&'static str> {
            forms(ACCEPTED, name).chain(forms(LENIENT, name)).collect()
        }

        #[test]
        fn an_accepted_detail_right_before_an_accepted_decision_is_its_detail() {
            let (details, stops) = (accepted("StuckDetail"), accepted("StuckStop"));
            assert!(!details.is_empty() && !stops.is_empty());
            for detail in &details {
                for stop in &stops {
                    let words = detail.split_once(' ').map(|(_, rest)| rest.to_owned());
                    assert_eq!(
                        decision_detail(&[step(detail), step(stop)], CODE),
                        words,
                        "{detail:?} {stop:?}"
                    );
                }
            }
        }

        #[test]
        fn a_rejected_detail_or_decision_is_no_detail() {
            let detail = accepted("StuckDetail")[0];
            let stop = accepted("StuckStop")[0];
            let mut read = 0;
            for text in forms(REJECTED, "StuckDetail") {
                assert_eq!(
                    decision_detail(&[step(text), step(stop)], CODE),
                    None,
                    "{text:?}"
                );
                read += 1;
            }
            for text in forms(REJECTED, "StuckStop") {
                assert_eq!(
                    decision_detail(&[step(detail), step(text)], CODE),
                    None,
                    "{text:?}"
                );
                read += 1;
            }
            assert!(read > 0);
        }
    }
}
