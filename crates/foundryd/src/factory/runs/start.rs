//! The claim and the launch of a run.
//!
//! Ported from the runner's `src/runner/start.ts`, `src/runner/launchTarget.ts` and
//! `src/claims.ts`. [`claim`] takes a `ready` issue to `factory:triage` in the order the spec
//! gives: Foundry's claim comment first, then the label, the assignee and the status comment,
//! with the run's `approved` and `claimed` lines written before any of it. [`advance`] is one
//! pass of what follows: it asks for the build workspace, looks at its setup terminal on later
//! passes, checks the text since the approval, starts the session with the launch message,
//! moves the label to `building` and asks for the launch again by count when the session is
//! idle a pass later. No pass waits on a worker: a step records what it is about to do, does
//! it, and a pass that finds more to wait for says so ([`StartStep::Waiting`]) and returns.
//!
//! Where it differs from the runner:
//!
//! - The runner launches in one call and checks the issue text after it. Foundry decides what
//!   the launch continues from and the base before the workspace is asked for (it is made on
//!   that branch), asks for the workspace, waits for its setup, checks the text since the
//!   approval the run recorded and only then starts the session: a text changed since means no
//!   session was started. Who applied the label is not read again: the claim holds the approval,
//!   and its own removal of `factory:ready` is no approval taken back.
//! - The claim is Foundry's comment first (F13): a claim cut short after the comment leaves the
//!   issue `ready` and the next claim's comment is the newest. The runner's `claim` call, its
//!   claim winner among machines and its give-way after five minutes are not ported: one
//!   coordinator holds the project's lease and claims, so no two machines race, and the lease
//!   guard stands where the runner's give-way did. [`claim`] does not skip an issue because an
//!   older claim comment is on it (a cut-short claim or the runner's own is not the newest
//!   claim of a `ready` issue that matters); [`advance`] reads the claim comment of a run that
//!   has no events, which is the takeover the spec names.
//! - [`claim`] also reads the live body's `## Depends on` and skips an issue that names an open
//!   issue, so an edit made after the pass's snapshot is not claimed past.
//! - Claims paused is a setting, not a file in a data directory (`claims.ts`).
//! - There is no T3 project to look up, no host or cloud launch message and no cooldown
//!   fallback of the model: the session starts on the fleet's model and effort. A gate lock
//!   file is a gate workspace that is running: a `gate_checkout` with no `gate_finished`.

use super::building::open_machine_wait;
use super::directing::{self, stop_label};
use super::progress::{
    Seen, build_name, kept_workspace, read_progress, resumed_in_place, step_text,
};
use super::question::{self, Hold};
pub(crate) use super::round::agent_of;
use super::round::{
    FirstSend, SetupEnd, create_workspace, effort_of, factory_session, model_of, send_first,
    setup_end, start_first, stuck_step, untouched,
};
use super::stuck::StuckCode;
use super::{
    Closing, Progress, RunContext, RunError, RunSettings, Stop, abandon, as_posted, end_own_merge,
    finish_building, finish_decision, finish_reason, go_stuck, machine_gone, moved_on_by_closing,
    newest_own, orphaned, progress_from, record_left_by_stop, session_id, stop_session,
    stopped_for_sandbox, wind_up_orphaned, workspace_id,
};
use crate::factory::director::Sent;
use crate::factory::director_records::{DirectorRecordError, Move as DirectorMove};
use crate::factory::director_thread::Happened;
use crate::factory::github::read::{
    is_app_bot, is_branch_path, is_instructor, is_plain_ref_name, is_safe_branch_name,
    is_utc_second,
};
use crate::factory::github::{
    Blocker, Claim, Commenting, FactoryIdentity, IssueDetail, OpenPullRequest, OtherKind,
    TrackerError, newest_claim,
};
use crate::factory::ledger::events::{
    Cause, CauseStep, Event, ModelOption, OptionValue, Outcome, ResumedFrom, cause_reason, names,
};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::approval::{Approval, Refusal, TextCheck, refusal_reason};
use crate::factory::lifecycle::base;
use crate::factory::lifecycle::{
    Action, Event as LifecycleEvent, InvalidTransition, State, transition,
};
use crate::factory::merged_hold::{self, Judged};
use crate::factory::messages::{self, CUT_SHORT_COMMENT, Message, ResumeFrom};
use crate::factory::pass::{FROM_TEXT, POSTPONED_WAIT, blocked_by, postponed};
use crate::factory::placing;
use crate::factory::run_issue::keeps_claimed_text;
use crate::factory::text;
use crate::factory::worker::Target;
use crate::sessions::factory::BODY_PATH;
use crate::workspaces::Checkout;
use foundry_proto::director_thread::DirectorEventKind;
use foundry_proto::factory::{
    AgentModel, DirectorDecision, DirectorDraft, DirectorRecord, DirectorState, DirectorStateName,
    DirectorStop, IssueKey, Provider, RunEvent, RunId, TurnMode,
};
use foundry_proto::ids::{SessionId, WorkspaceId};
use foundry_proto::record::{Record, Workspace};
use foundry_proto::settings::{SharedSettings, machine_name};

/// What the setup of a build workspace that failed says as its reason. The terminal's tail is
/// quoted below it.
pub const SETUP_FAILED: &str = "the build workspace's setup failed";

/// The count of prompts a session has had before its launch is typed: none.
pub const FIRST_PROMPT_COUNT: u64 = 0;

/// Who holds claims back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimPause {
    /// The fleet's setting: no project claims.
    Fleet,
    /// The project's setting.
    Project,
}

impl ClaimPause {
    /// What the pass says of a claim it did not make.
    pub fn reason(self) -> &'static str {
        match self {
            ClaimPause::Fleet => "claims are paused for the fleet",
            ClaimPause::Project => "claims are paused for this project",
        }
    }
}

/// Whether claims are paused, by the fleet or by the project. The fleet's pause is named first
/// when both are set. Runs already going carry on: this holds back claims only.
pub fn claims_paused(settings: &super::RunSettings) -> Option<ClaimPause> {
    if settings.fleet.paused {
        Some(ClaimPause::Fleet)
    } else if settings.project.paused {
        Some(ClaimPause::Project)
    } else {
        None
    }
}

/// What [`claim`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// The issue is claimed and is `factory:triage`: [`advance`] launches it.
    Claimed { run: RunId },
    /// The issue was not ours to take. Nothing was written anywhere.
    Skipped { reason: String },
    Blocked {
        reason: String,
        blockers: Vec<Blocker>,
    },
    /// The issue was `ready` but not approved, so it went back to `factory:proposed` with one
    /// fixed comment, and no run was made.
    Refused { reason: String },
    /// The issue is closed and a person closed it: its unfinished runs are finished and their
    /// sessions ended. `may_have_session` names runs that sent a launch the ledger never got a
    /// session for. `error` is why a later run could not be ended after earlier ones were; the
    /// next call tries again.
    Abandoned {
        may_have_session: Vec<RunId>,
        error: Option<String>,
    },
}

/// Claims `issue`, to be built at `target`. See the module's words for the order.
pub fn claim(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    issue: IssueKey,
    target: Target,
) -> Result<ClaimOutcome, RunError> {
    let repo = ctx.repo();
    let tracker = ctx.tracker()?;
    let detail = tracker.issue(repo, issue)?;
    // A closed issue is never claimed, whatever its label says: its unfinished runs are ended.
    if detail.closed {
        return abandon_closed(ctx, issue);
    }
    if let Some(pause) = claims_paused(ctx.settings) {
        return Ok(ClaimOutcome::Skipped {
            reason: pause.reason().into(),
        });
    }
    if detail.state != Some(State::Ready) {
        return Ok(ClaimOutcome::Skipped {
            reason: format!("issue {issue:#} is not factory:ready"),
        });
    }
    if let Some(held) = held_for_a_merge(ctx, tracker, issue)? {
        return Ok(held);
    }
    if let Some(refusal) = claim_refusal(ctx, &detail)? {
        return Ok(refusal);
    }
    // Before the claim: nothing is written for an issue that is not approved except the
    // explanation.
    let approval = ctx.tracker()?.approval(
        repo,
        issue,
        &ctx.config.instructors,
        ctx.project.bot.as_slice(),
    )?;
    if let Some(record) = refused_before(ctx, issue, label_time(&approval))? {
        let why = record.reason.as_deref().unwrap_or_default();
        return put_back(ctx, issue, &record, why);
    }
    let (labeled_at, labeled_by, readied_by, directed) =
        match director_label(ctx, issue, &approval)? {
            Some(label) => match director_approval(ctx, &detail, label, label_time(&approval))? {
                Err(outcome) => return Ok(outcome),
                Ok(DirectorLabel {
                    by,
                    stopped,
                    record,
                    ..
                }) => (record.approved_at, record.approved_by, by, Some(stopped)),
            },
            None => match approval {
                Approval::Refused(refusal) => return refuse_start(ctx, issue, &refusal),
                Approval::Approved {
                    labeled_at,
                    labeled_by,
                } => (labeled_at, labeled_by.clone(), labeled_by, None),
            },
        };
    let applied_by = (!labeled_by.is_empty()).then_some(labeled_by.as_str());
    let answered = match question::hold(ctx, shared, issue)? {
        Hold::Free => None,
        Hold::Waits(outcome) => return Ok(outcome),
        Hold::Answered(step) => Some(step),
    };
    ctx.held()?;
    let run = RunId::new(repo, issue, ctx.ledger.next_attempt(repo, issue)?)
        .map_err(RunError::Invalid)?;
    // Before the claim, so a crash after it cannot leave an older run stranded in front of the
    // new one. An instructor (or the project's App bot) applied the label again, which is what
    // began this attempt.
    finish_older_runs(
        ctx,
        issue,
        run.attempt(),
        (!readied_by.is_empty()).then_some(readied_by.as_str()),
    )?;
    let cause = Cause::new(CauseStep::Start, "claimed");
    let mode = match target {
        Target::Host(_) => ctx.settings.claim_mode,
        Target::Machine(_) => TurnMode::Headless,
    };
    record_turn_mode(ctx, &run, mode, &cause)?;
    // Recorded before anything is written on GitHub: a claim done again carries on.
    record_approval(ctx, &run, &labeled_at, applied_by, CauseStep::Start)?;
    if let Some(stopped) = directed {
        ctx.write_step(
            &run,
            &Step::DirectorAccepted { run: stopped },
            &Cause::new(CauseStep::Start, "director-accepted"),
        )?;
    }
    if let Some(answered) = &answered {
        ctx.write_step(
            &run,
            answered,
            &Cause::new(CauseStep::Start, "director-answered"),
        )?;
    }
    if !ctx.settings.project.builder.is_empty() {
        ctx.write_step(
            &run,
            &Step::Builder {
                skill: ctx.settings.project.builder.clone(),
            },
            &Cause::new(CauseStep::Start, "builder"),
        )?;
    }
    ctx.record(
        &run,
        Event::Claimed {
            machine: target.to_string(),
            github_user: ctx.claiming_login(&target).to_owned(),
        },
        &cause,
    )?;
    // Foundry's comment first (F13), then the label and the assignee. A claim cut short after
    // the comment leaves the issue `ready`, and the next claim's comment is the newest.
    let applied = ctx
        .tracker()
        .and_then(|tracker| {
            tracker
                .post_claim(repo, issue, &run, &target, mode)
                .map_err(RunError::from)
        })
        .and_then(|()| ctx.set_state(issue, State::Triage))
        .and_then(|()| ctx.assign(issue, ctx.claiming_login(&target)));
    if let Err(error) = applied {
        // The edit may have landed all the same. See `repair_claim`.
        repair_claim(ctx, issue, &run, ctx.claiming_login(&target), error)?;
    }
    ctx.record(
        &run,
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        &cause,
    )?;
    ctx.upsert_status(
        issue,
        &messages::status(State::Triage, &ctx.target_name(target), None, None),
    )?;
    Ok(ClaimOutcome::Claimed { run })
}

struct DirectorLabel {
    by: String,
    bots: Vec<String>,
    stopped: RunId,
    record: DirectorRecord,
}

fn director_label(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    approval: &Approval,
) -> Result<Option<DirectorLabel>, RunError> {
    let next = ctx.ledger.next_attempt(ctx.repo(), issue)?;
    let Some((stopped, record)) = readied_record(ctx, issue, next)? else {
        return Ok(None);
    };
    let identity = director_identity(ctx, &record);
    let as_recorded = if identity.bots == ctx.project.bot.as_slice() {
        None
    } else {
        Some(
            ctx.tracker()?
                .approval(ctx.repo(), issue, &ctx.config.instructors, &identity.bots)?,
        )
    };
    let by = match as_recorded.as_ref().unwrap_or(approval) {
        Approval::Approved { labeled_by: by, .. }
        | Approval::Refused(Refusal::LabeledByNonInstructor { by: Some(by), .. }) => {
            Some(by.clone()).filter(|by| identity.is_factory(by, None))
        }
        Approval::Refused(
            Refusal::EditedAfterLabel { .. }
            | Refusal::EditHistoryIncomplete { .. }
            | Refusal::TimelineShortOfLabel { .. },
        ) => project_labeller(ctx, issue, identity.clone())?,
        Approval::Refused(_) => None,
    };
    Ok(by.map(|by| DirectorLabel {
        by,
        bots: identity.bots,
        stopped,
        record,
    }))
}

fn director_identity(ctx: &RunContext<'_>, record: &DirectorRecord) -> FactoryIdentity {
    directing::authors_of(
        directing::authors(ctx.project.identity(), &ctx.settings.project.director),
        record,
    )
}

pub(super) fn known_apps(ctx: &RunContext<'_>, seen: &Seen) -> Result<Vec<String>, RunError> {
    Ok(directing::known_apps(
        &ctx.director,
        seen.director_accepted.as_ref(),
        ctx.project.bot.clone(),
    )?)
}

fn readied_record(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    next: u32,
) -> Result<Option<(RunId, DirectorRecord)>, RunError> {
    let Some(stopped) = stopped_run(ctx, issue, next)? else {
        return Ok(None);
    };
    Ok(ctx
        .director
        .read(&stopped)?
        .map(|stored| stored.record)
        .filter(|record| readied_for(record, stopped.attempt(), next))
        .map(|record| (stopped, record)))
}

fn project_labeller(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    identity: FactoryIdentity,
) -> Result<Option<String>, RunError> {
    let others: Vec<String> = ctx
        .config
        .instructors
        .iter()
        .filter(|login| !identity.is_own_login(login))
        .cloned()
        .collect();
    Ok(
        match ctx.tracker()?.approval(ctx.repo(), issue, &others, &[])? {
            Approval::Refused(Refusal::LabeledByNonInstructor { by: Some(by), .. }) => {
                if identity.is_own_login(&by) {
                    Some(by)
                } else {
                    identity
                        .bots
                        .into_iter()
                        .find(|bot| is_app_bot(&by, Some("Bot"), bot))
                }
            }
            _ => None,
        },
    )
}

fn director_approval(
    ctx: &RunContext<'_>,
    detail: &IssueDetail,
    label: DirectorLabel,
    labeled_at: Option<&str>,
) -> Result<Result<DirectorLabel, ClaimOutcome>, RunError> {
    let issue = detail.number;
    let Some(why) = director_check(ctx, detail, &label.record, &label.bots)? else {
        return Ok(Ok(label));
    };
    refuse_readied(ctx, issue, &label.stopped, &why, labeled_at)?;
    put_back(ctx, issue, &label.record, &why).map(Err)
}

fn refuse_readied(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    stopped: &RunId,
    why: &str,
    refused_label: Option<&str>,
) -> Result<(), RunError> {
    ctx.held()?;
    let refused = Happened {
        project: Some(ctx.project.id),
        issue: Some(issue),
        run: Some(stopped.clone()),
        event: DirectorEventKind::DraftRefused,
        text: why.to_owned(),
        work: None,
    };
    ctx.director
        .move_telling(
            stopped,
            DirectorStateName::Readied,
            DirectorMove {
                reason: Some(why.to_owned()),
                refused_label: refused_label.map(str::to_owned),
                ..DirectorMove::to(DirectorState::Refused)
            },
            |_| Some(refused.clone()),
        )
        .map_err(director_error)?;
    Ok(())
}

fn refused_before(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    labeled_at: Option<&str>,
) -> Result<Option<DirectorRecord>, RunError> {
    let next = ctx.ledger.next_attempt(ctx.repo(), issue)?;
    let Some(stopped) = stopped_run(ctx, issue, next)? else {
        return Ok(None);
    };
    Ok(ctx
        .director
        .read(&stopped)?
        .map(|stored| stored.record)
        .filter(|record| {
            record.state == DirectorState::Refused
                && record.refused_label.is_some()
                && record.refused_label.as_deref() == labeled_at
        }))
}

fn label_time(approval: &Approval) -> Option<&str> {
    match approval {
        Approval::Approved { labeled_at, .. }
        | Approval::Refused(
            Refusal::LabeledByNonInstructor { labeled_at, .. }
            | Refusal::EditedAfterLabel { labeled_at }
            | Refusal::EditHistoryIncomplete { labeled_at }
            | Refusal::TimelineShortOfLabel { labeled_at },
        ) => Some(labeled_at),
        Approval::Refused(Refusal::LabelNotFound | Refusal::LabelHistoryIncomplete) => None,
    }
}

fn put_back(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    record: &DirectorRecord,
    why: &str,
) -> Result<ClaimOutcome, RunError> {
    ctx.held()?;
    ctx.set_state(issue, stop_label(&record.stop))?;
    Ok(ClaimOutcome::Refused {
        reason: format!("issue {issue:#} was not approved: {why}"),
    })
}

pub(super) fn stopped_run(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    next: u32,
) -> Result<Option<RunId>, RunError> {
    for attempt in (1..next).rev() {
        let run = RunId::new(ctx.repo(), issue, attempt).map_err(RunError::Invalid)?;
        if read_progress(&ctx.ledger.read(&run)?).state.is_some() {
            return Ok(Some(run));
        }
    }
    Ok(None)
}

fn director_error(error: DirectorRecordError) -> RunError {
    match error {
        DirectorRecordError::Store(error) => RunError::Store(error),
        error @ DirectorRecordError::Superseded { .. } => {
            RunError::LeaseLost(crate::factory::worker::LeaseLost {
                reason: error.to_string(),
            })
        }
        error => RunError::Invalid(error.to_string()),
    }
}

fn readied_for(record: &DirectorRecord, stopped: u32, next: u32) -> bool {
    matches!(record.state, DirectorState::Readied { attempt } if stopped < attempt && attempt <= next)
        && match record.stop {
            DirectorStop::NeedsInfo { .. } => matches!(
                record.decision,
                Some(DirectorDecision::Sent { .. } | DirectorDecision::SentEdited { .. })
            ),
            DirectorStop::StuckRetry { .. } => true,
        }
}

fn director_check(
    ctx: &RunContext<'_>,
    detail: &IssueDetail,
    record: &DirectorRecord,
    bots: &[String],
) -> Result<Option<String>, RunError> {
    let approves = crate::secrets::lists_login(bots, &record.approved_by)
        || is_instructor(Some(&record.approved_by), &ctx.config.instructors);
    if !approves {
        return Ok(Some(format!(
            "{} approved the attempt the director answered and is no longer an instructor",
            record.approved_by
        )));
    }
    if text::sha256(&detail.title) != record.title_digest
        || text::sha256(&detail.body) != record.body_digest
    {
        return Ok(Some(
            "the issue text is not the text the earlier attempt stopped on".into(),
        ));
    }
    Ok(
        match ctx.tracker()?.text_check(
            ctx.repo(),
            detail.number,
            &record.approved_at,
            &ctx.config.instructors,
            bots,
        )? {
            TextCheck::Unchanged => None,
            TextCheck::Changed => Some(
                refusal_reason(&Refusal::EditedAfterLabel {
                    labeled_at: record.approved_at.clone(),
                })
                .into(),
            ),
            TextCheck::Unjudged => Some(
                refusal_reason(&Refusal::EditHistoryIncomplete {
                    labeled_at: record.approved_at.clone(),
                })
                .into(),
            ),
        },
    )
}

/// The first line of an attempt's ledger, the `approved <labeled_at>` step: what the attempt was
/// approved on, for the text checks that come later, with the instructor whose label it was, or
/// the project's App bot as `<slug>[bot]` (`actor` on the cause), when the approval names one.
pub fn record_approval(
    ctx: &RunContext<'_>,
    run: &RunId,
    labeled_at: &str,
    labeled_by: Option<&str>,
    step: CauseStep,
) -> Result<(), RunError> {
    let (event, cause) = approval(labeled_at, labeled_by, step);
    ctx.record(run, event, &cause)
}

pub fn approval(labeled_at: &str, labeled_by: Option<&str>, step: CauseStep) -> (Event, Cause) {
    let mut cause = Cause::new(step, "approved");
    if let Some(by) = labeled_by {
        cause = cause.actor(by);
    }
    let step = Step::Approved {
        at: labeled_at.to_owned(),
    };
    (
        Event::StepChanged {
            step: step.to_string(),
        },
        cause,
    )
}

/// Whether the issue's newest factory comment already says `text` for the label it was judged
/// on: same words, and newer than the label event (an older comment was about an earlier
/// refusal). A refusal that names no label time is matched on the words alone: Foundry orders
/// nothing by the wall clock, so it has no hour to count.
fn already_said(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    refusal: &Refusal,
    said: &str,
) -> Result<bool, RunError> {
    let Some(newest) = newest_own(ctx, issue)? else {
        return Ok(false);
    };
    if newest.body != as_posted(ctx, said) {
        return Ok(false);
    }
    let created_at = newest.created_at;
    let labeled_at = match refusal {
        Refusal::LabeledByNonInstructor { labeled_at, .. }
        | Refusal::EditedAfterLabel { labeled_at }
        | Refusal::EditHistoryIncomplete { labeled_at }
        | Refusal::TimelineShortOfLabel { labeled_at } => Some(labeled_at),
        Refusal::LabelNotFound | Refusal::LabelHistoryIncomplete => None,
    };
    Ok(match labeled_at {
        // A comment whose time is not GitHub's form never counts.
        Some(label) => is_utc_second(&created_at) && created_at.as_str() > label.as_str(),
        None => true,
    })
}

fn retire_readied(ctx: &RunContext<'_>, issue: IssueKey, why: &str) -> Result<(), RunError> {
    let next = ctx.ledger.next_attempt(ctx.repo(), issue)?;
    let Some((stopped, _)) = readied_record(ctx, issue, next)? else {
        return Ok(());
    };
    refuse_readied(ctx, issue, &stopped, why, None)
}

fn held_for_a_merge(
    ctx: &RunContext<'_>,
    tracker: &dyn Commenting,
    issue: IssueKey,
) -> Result<Option<ClaimOutcome>, RunError> {
    let repo = ctx.repo();
    let judged = merged_hold::judge(ctx.ledger, tracker, repo, issue, &ctx.config.instructors)?;
    let pr = match judged {
        Judged::Clear => return Ok(None),
        Judged::Waits(reason) => return Ok(Some(ClaimOutcome::Skipped { reason })),
        Judged::Held(pull) => pull.number,
    };
    let reason = merged_hold::reason(issue, pr);
    retire_readied(ctx, issue, &reason)?;
    ctx.held()?;
    let identity = ctx.project.identity();
    Ok(Some(
        match merged_hold::put_back(tracker, repo, issue, &identity, pr) {
            Ok(()) => ClaimOutcome::Refused { reason },
            Err(reason) => ClaimOutcome::Skipped { reason },
        },
    ))
}

/// Takes a refused `ready` issue back to `proposed`: the comment first, then the label. There is
/// no run, so nothing is written to a ledger. A label call that fails leaves the issue `ready`
/// and the next pass tries it again. The comment is not posted again while it is still the
/// issue's newest factory comment.
fn refuse_start(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    refusal: &Refusal,
) -> Result<ClaimOutcome, RunError> {
    let reason = refusal_reason(refusal);
    let (_, actions) = transition(
        State::Ready,
        &LifecycleEvent::Unapproved {
            refusal: refusal.clone(),
        },
    )?;
    for action in actions {
        match action {
            Action::PostUnapproved { refusal } => {
                let said = messages::unapproved(&refusal);
                if !already_said(ctx, issue, &refusal, &said)? {
                    ctx.post_comment(issue, &said)?;
                }
            }
            Action::SetLabel { state } => ctx.set_state(issue, state)?,
            _ => {
                return Err(InvalidTransition {
                    state: State::Ready,
                    event: "unapproved",
                }
                .into());
            }
        }
    }
    Ok(ClaimOutcome::Refused {
        reason: format!("issue {issue:#} was not approved: {reason}"),
    })
}

fn checkout_running(events: &[foundry_proto::factory::RunEvent]) -> bool {
    events
        .iter()
        .rev()
        .find(|event| {
            matches!(
                event.event.as_str(),
                names::GATE_CHECKOUT | names::GATE_FINISHED
            )
        })
        .is_some_and(|event| event.event == names::GATE_CHECKOUT)
}

/// The unfinished runs of the issue before attempt `below` that `wanted` keeps, oldest first.
/// While the gate of any run it keeps is running, none of them is touched
/// ([`RunError::GateRunning`]).
fn unfinished_runs(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    below: u32,
    wanted: impl Fn(&Seen) -> bool,
) -> Result<Vec<(RunId, Seen)>, RunError> {
    let mut ids: Vec<RunId> = ctx
        .ledger
        .issue_runs(ctx.repo(), issue)?
        .into_iter()
        .map(|info| info.id)
        .filter(|id| id.attempt() < below)
        .collect();
    ids.sort_by_key(RunId::attempt);
    let mut runs = Vec::new();
    for id in ids {
        let events = ctx.ledger.read(&id)?;
        let seen = read_progress(&events);
        if seen.finished || !wanted(&seen) {
            continue;
        }
        if checkout_running(&events) || super::gating::gate_running(&events) {
            return Err(RunError::GateRunning { run: id });
        }
        runs.push((id, seen));
    }
    Ok(runs)
}

/// How a run left in `state` is ended when a new attempt or a close takes its place.
fn outcome_of(state: Option<State>) -> Outcome {
    match state {
        Some(State::NeedsInfo) => Outcome::NeedsInfo,
        Some(State::PrOpen) => Outcome::PrOpen,
        _ => Outcome::Stuck,
    }
}

/// Finishes every unfinished run of the issue before attempt `below`, by its last state, so it
/// is not polled again and cannot write to an issue a newer attempt now owns. While the gate of
/// any of them is running, none of them is finished. Nothing is ended or drafted. A pull request
/// a stop left is recorded first (`pr_left`); a lookup that fails fails the claim.
fn finish_older_runs(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    below: u32,
    applied_by: Option<&str>,
) -> Result<(), RunError> {
    for (id, seen) in unfinished_runs(ctx, issue, below, |_| true)? {
        let mut cause = Cause::new(CauseStep::Start, "new-attempt-started");
        if let Some(by) = applied_by {
            cause = cause.actor(by).label(State::Ready.label());
        }
        record_left_by_stop(ctx, &id, CauseStep::Start)?;
        ctx.ledger
            .finish(&id, outcome_of(seen.state), None, None, &cause, None)?;
    }
    Ok(())
}

/// What `claim` does with a closed issue: every unfinished run that a person's closing ended is
/// abandoned (see [`abandon`]), oldest first, and nothing is claimed or written on GitHub. A
/// run in `pr-open` or `stuck`, or one whose own merged pull request closed the issue, is left
/// alone. While any such run's gate is running none is touched.
fn abandon_closed(ctx: &RunContext<'_>, issue: IssueKey) -> Result<ClaimOutcome, RunError> {
    let next = ctx.ledger.next_attempt(ctx.repo(), issue)?;
    let unfinished = unfinished_runs(ctx, issue, next, |seen| {
        !matches!(seen.state, Some(State::PrOpen | State::Stuck))
    })?;
    let mut abandoned = false;
    let mut may_have_session = Vec::new();
    for (id, seen) in unfinished {
        let ended = moved_on_by_closing(ctx, &seen, true).and_then(|closing| {
            if closing == Closing::PersonsMove {
                abandon(ctx, &id, &seen, CauseStep::Start).map(Some)
            } else {
                Ok(None)
            }
        });
        match ended {
            Err(error) if abandoned => {
                return Ok(ClaimOutcome::Abandoned {
                    may_have_session,
                    error: Some(error.to_string()),
                });
            }
            Err(error) => return Err(error),
            Ok(None) => {}
            Ok(Some(may_exist)) => {
                if may_exist {
                    may_have_session.push(id);
                }
                abandoned = true;
            }
        }
    }
    Ok(if abandoned {
        ClaimOutcome::Abandoned {
            may_have_session,
            error: None,
        }
    } else {
        ClaimOutcome::Skipped {
            reason: format!("issue {issue:#} is closed"),
        }
    })
}

/// What to do about a failed call of the claim: GitHub can apply an edit and still answer with an
/// error. The issue is read again; a lost lease there is the error, and the run is left for the
/// next claim, which finishes it and takes its slot. A whole claim, or one only missing the
/// assignee, is finished (`Ok`). One where nothing was applied ends the run, which holds no slot,
/// and the error (`error`, what the call said) stands: the issue is `ready`. Otherwise the issue
/// loses our assignee before it goes to `factory:proposed`, so it is never `proposed` and assigned.
fn repair_claim(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    run: &RunId,
    login: &str,
    error: RunError,
) -> Result<(), RunError> {
    let end_run = |why: &str| {
        // A run that holds no claim holds no slot. A ledger that cannot be written is not
        // worth failing the repair for: the next claim ends the run.
        let _ = ctx.ledger.finish(
            run,
            Outcome::Stuck,
            None,
            None,
            &Cause::new(CauseStep::Start, why),
            None,
        );
    };
    let Ok(seen) = ctx.tracker()?.issue(ctx.repo(), issue) else {
        return Err(error);
    };
    let ours = seen.assignees.len() == 1 && ctx.project.identity().is_own_login(&seen.assignees[0]);
    let nobody = seen.assignees.is_empty();
    let swapped = matches!(seen.state, Some(State::Triage | State::Ready) | None);
    // Still `factory:ready` with no assignee: nothing was applied.
    if seen.state == Some(State::Ready) && nobody {
        end_run("claim-cut-short");
        return Err(error);
    }
    if seen.closed || !swapped || !(ours || nobody) {
        return Err(error);
    }
    let assigned = !nobody || ctx.assign(issue, login).is_ok();
    let labelled = assigned
        && (seen.state == Some(State::Triage) || ctx.set_state(issue, State::Triage).is_ok());
    if assigned && labelled {
        let _ = ctx.write_step(
            run,
            &Step::ClaimRepairedFinished,
            &Cause::new(CauseStep::Start, "claim-repaired"),
        );
        return Ok(());
    }
    // Both are tried, so a label that will not move does not leave our assignee on the issue.
    let off = ctx.unassign(issue).is_ok();
    let moved = ctx.set_state(issue, State::Proposed).is_ok();
    if off && moved {
        let _ = ctx.post_comment(issue, CUT_SHORT_COMMENT);
        let _ = ctx.write_step(
            run,
            &Step::ClaimRepairedReleased,
            &Cause::new(CauseStep::Start, "claim-repaired"),
        );
        end_run("claim-cut-short");
    }
    Err(error)
}

pub fn is_own_pull(author: Option<&str>, identity: &FactoryIdentity) -> bool {
    author.is_some_and(|author| identity.is_factory(author, None))
}

/// Whether a session can be launched onto a pull request and told to push to its branch: it is
/// in this repo, merges into `base`, and its head is a name a command can be handed.
pub fn is_resumable_pull(
    cross_repository: bool,
    base_ref: &str,
    head_ref: &str,
    base: &str,
) -> bool {
    !cross_repository && base_ref == base && is_safe_branch_name(head_ref)
}

/// What one pass of [`advance`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartStep {
    /// Something is not there yet: look again next pass.
    Waiting(Wait),
    /// The session runs and the issue is `factory:building`.
    Started {
        session: SessionId,
    },
    /// The session was idle a pass after the launch and the launch was asked for again by count.
    Resent {
        session: SessionId,
    },
    /// The run went stuck.
    Stuck {
        reason: String,
    },
    /// A withdraw the ledger shows begun was finished: the run ended as the runner refuses an
    /// unapproved issue.
    Unapproved {
        reason: String,
    },
    /// The run is not this step's: nothing was written.
    Skipped {
        reason: String,
    },
    /// The issue was closed by a person: the run is ended.
    Abandoned,
    /// The run's own merged pull request closed the issue: the run is ended.
    Ended,
    Released {
        reason: String,
    },
    NeedsMachine {
        reason: String,
    },
}

/// What a pass that returned waiting is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// The worker answered the create, and the record of the workspace is not here yet.
    Workspace,
    /// The setup terminal is still running, or its exit is not known.
    Setup,
}

/// One pass of the start of `run`. See the module's words for what a pass does; it never waits
/// on a worker.
pub fn advance(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
) -> Result<StartStep, RunError> {
    let issue = run.issue();
    let repo = ctx.repo();
    let mut events = ctx.ledger.read(run)?;
    let skipped = |reason: String| Ok(StartStep::Skipped { reason });
    if events.is_empty() {
        // A claim comment names a run no event records: a coordinator took over from one that
        // claimed and died before it wrote the run's first line.
        match takeover(ctx, run)? {
            None => {}
            Some(step) => return Ok(step),
        }
        events = ctx.ledger.read(run)?;
    }
    let mut seen = ctx.seen(run)?;
    if seen.finished {
        return skipped(format!("run {run} is finished"));
    }
    if matches!(
        seen.state,
        Some(State::PrOpen | State::NeedsInfo | State::Stuck)
    ) {
        return skipped(super::not_this_steps_state(run, seen.state));
    }
    let detail = ctx.tracker()?.issue(repo, issue)?;
    if detail.closed {
        return match moved_on_by_closing(ctx, &seen, true)? {
            Closing::OwnMerge(pull) => {
                end_own_merge(ctx, run, &seen, CauseStep::Start, &pull)?;
                Ok(StartStep::Ended)
            }
            _ => {
                abandon(ctx, run, &seen, CauseStep::Start)?;
                Ok(StartStep::Abandoned)
            }
        };
    }
    if detail.state != Some(State::Building) && resumed_in_place(run, &seen).is_some() {
        return skipped(format!(
            "run {run} was resumed and issue {issue:#} is not building yet"
        ));
    }
    if detail.state == Some(State::Ready) {
        let begun = seen.stuck.is_some()
            || seen.withdrawn
            || super::recorded_decision(run, &seen)?.is_some();
        if !begun
            && (claims_paused(ctx.settings).is_some()
                || claim_refusal(ctx, &detail).is_ok_and(|refusal| refusal.is_some()))
            && let Some(code) = orphaned(ctx, &detail)
        {
            return released_orphan(ctx, run, &seen, code, &detail);
        }
        return skipped(format!("issue {issue:#} is ready again"));
    }
    // A path the ledger shows begun is finished whatever the issue's label and assignee now
    // are: the label and the assignee move before the ledger's own state line does, so a path
    // cut short leaves the issue where this pass would otherwise skip it.
    if let Some(step) = finish_begun_path(ctx, run, &seen)? {
        return Ok(step);
    }
    let claimed_label = matches!(detail.state, Some(State::Triage | State::Building));
    let ours =
        detail.assignees.len() == 1 && ctx.project.identity().is_own_login(&detail.assignees[0]);
    if (seen.state == Some(State::Triage) || claimed_label)
        && let Some(code) = orphaned(ctx, &detail)
    {
        return released_orphan(ctx, run, &seen, code, &detail);
    }
    if !claimed_label {
        if seen.state.is_none() && !holds_claim_label(&detail.labels) {
            return release_cut_short_claim(ctx, run, detail.state);
        }
        return skipped(format!("issue {issue:#} is not in triage or building"));
    }
    // A claim cut short after its label and before its assignee: the login is assigned now, the
    // step recorded first.
    let unassigned_claim = seen.claimed
        && seen.state.is_none()
        && detail.state == Some(State::Triage)
        && detail.assignees.is_empty();
    if unassigned_claim {
        ctx.held()?;
        ctx.write_step(
            run,
            &Step::ClaimAssigning,
            &Cause::new(CauseStep::Start, "claim-resumed"),
        )?;
        ctx.assign(issue, ctx.acting_login(&seen))?;
    } else if !ours {
        return skipped(format!(
            "issue {issue:#} is not assigned to {} alone",
            ctx.acting_login(&seen)
        ));
    }
    let cause = Cause::new(CauseStep::Start, "claimed");
    if seen.state.is_none() {
        ctx.record(
            run,
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            &cause,
        )?;
        seen = ctx.seen(run)?;
    }
    let mut at = progress_from(run, CauseStep::Start, &seen, State::Triage);
    // The record is written before any launch: a run with no record of what approved it fails
    // closed, and a session it has is ended by the stuck path.
    if seen.approved_at.is_none() {
        let end = go_stuck(
            ctx,
            issue,
            &mut at,
            StuckCode::ApprovalUnconfirmed,
            Stop::new(messages::CANNOT_CONFIRM),
            None,
        )?;
        return Ok(stuck_step(
            end,
            StartStep::Stuck {
                reason: messages::CANNOT_CONFIRM.into(),
            },
            StartStep::Abandoned,
            StartStep::Ended,
        ));
    }
    if seen.thread_id.is_some() {
        return launched(ctx, run, &seen, &events, &mut at);
    }
    let detail = ctx.with_claimed_text(detail)?;
    build(ctx, run, shared, &seen, &detail, &events, &mut at)
}

fn claim_refusal(
    ctx: &RunContext<'_>,
    detail: &IssueDetail,
) -> Result<Option<ClaimOutcome>, RunError> {
    let repo = ctx.repo();
    let issue = detail.number;
    // Judged on the live fetch, not the pass's listing, which can be older.
    if postponed(&detail.labels) {
        return Ok(Some(ClaimOutcome::Skipped {
            reason: POSTPONED_WAIT.into(),
        }));
    }
    if !detail.assignees.is_empty() {
        return Ok(Some(ClaimOutcome::Skipped {
            reason: format!(
                "issue {issue:#} is already assigned to {}",
                detail.assignees.join(", ")
            ),
        }));
    }
    let newest = ctx.ledger.next_attempt(repo, issue)?.saturating_sub(1);
    if let Ok(newest) = RunId::new(repo, issue, newest)
        && ctx.ledger.resume_starting(&newest)?
    {
        return Ok(Some(ClaimOutcome::Skipped {
            reason: format!("run {newest} is being resumed"),
        }));
    }
    // The live body's `## Depends on`, not the pass's snapshot's, which can be older: an edit
    // that added a blocker since is not claimed past. No extra call is made for the body.
    let blockers = ctx.tracker()?.text_blockers(repo, issue, &detail.body)?;
    if !blockers.is_empty() {
        return Ok(Some(ClaimOutcome::Blocked {
            reason: blocked_by(repo, &blockers, FROM_TEXT),
            blockers,
        }));
    }
    Ok(None)
}

fn holds_claim_label(labels: &[String]) -> bool {
    labels.iter().any(|label| {
        matches!(
            State::from_label(label),
            Some(State::Ready | State::Triage | State::Building)
        )
    })
}

fn release_cut_short_claim(
    ctx: &RunContext<'_>,
    run: &RunId,
    label: Option<State>,
) -> Result<StartStep, RunError> {
    ctx.held()?;
    let mut cause = Cause::new(CauseStep::Start, "claim-cut-short");
    if let Some(state) = label {
        cause = cause.label(state.label());
    }
    ctx.ledger
        .finish(run, outcome_of(None), None, None, &cause, None)?;
    Ok(StartStep::Released {
        reason: format!(
            "issue {:#} holds none of factory:ready, factory:triage or factory:building, and run {run} never completed its claim",
            run.issue()
        ),
    })
}

fn released_orphan(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    code: StuckCode,
    detail: &IssueDetail,
) -> Result<StartStep, RunError> {
    wind_up_orphaned(ctx, run, seen, CauseStep::Start, &code, detail)?;
    Ok(StartStep::Released {
        reason: format!(
            "issue {:#} is no longer held by the factory ({code}), so run {run} is wound up",
            run.issue()
        ),
    })
}

/// Finishes the stuck path or the withdraw the run's ledger shows begun, if it does. `None`
/// when the run has begun neither. A decision to give up that is in the ledger stands.
fn finish_begun_path(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<Option<StartStep>, RunError> {
    let issue = run.issue();
    let mut at = progress_from(run, CauseStep::Start, seen, State::Triage);
    if let Some(reason) = seen.stuck.clone() {
        let end = finish_reason(ctx, issue, &mut at, &reason)?;
        return Ok(Some(stuck_step(
            end,
            StartStep::Stuck { reason },
            StartStep::Abandoned,
            StartStep::Ended,
        )));
    }
    // The decision to give up is in the ledger and its comment may be on the issue: the path
    // goes on with the words it recorded, so the comment is found, not posted twice.
    if let Some(mut decision) = super::recorded_decision(run, seen)? {
        let reason = decision.stop.reason.clone();
        let mut session_text = None;
        // The decision holds no setup output; the workspace is kept, so the tail is read again
        // as the first pass read it. A failed read posts the reason alone.
        if decision.code == StuckCode::SetupFailed
            && let Some(target) = seen
                .machine
                .as_deref()
                .and_then(|machine| machine.parse::<Target>().ok())
            && let Some(record) = find_build(ctx, run, seen, target)?
            && let Some(terminal) = record.body.setup
            && let Ok(tail) = ctx.tail(terminal)
        {
            session_text = Some(messages::prepare_output_tail(&tail));
            decision.stop.recorded_text = Some(text::sanitize(&tail, true));
        }
        let (_, end) = finish_decision(
            ctx,
            issue,
            &mut at,
            decision,
            seen.stuck_detail.clone(),
            session_text,
        )?;
        return Ok(Some(stuck_step(
            end,
            StartStep::Stuck { reason },
            StartStep::Abandoned,
            StartStep::Ended,
        )));
    }
    if seen.withdrawn {
        let workspace = seen
            .workspace
            .as_deref()
            .map(workspace_id)
            .transpose()?
            .ok_or_else(|| RunError::Invalid(format!("run {run} withdrew with no workspace")))?;
        // What the approval says now: the explanation is posted once, and only when it still
        // holds.
        let refusal = match ctx.tracker()?.approval(
            ctx.repo(),
            issue,
            &ctx.config.instructors,
            ctx.project.bot.as_slice(),
        )? {
            Approval::Refused(refusal) => Some(refusal),
            Approval::Approved { .. } => None,
        };
        return withdraw(ctx, run, &at, refusal.as_ref(), workspace).map(Some);
    }
    Ok(None)
}

/// What a run with no events learns from the claim comment that names it: the machine the
/// build is asked of, and the approval, recorded before anything is done. `None` goes on with
/// the run; a step is a pass that is over.
fn takeover(ctx: &RunContext<'_>, run: &RunId) -> Result<Option<StartStep>, RunError> {
    let issue = run.issue();
    let repo = ctx.repo();
    let skipped = |reason: String| Ok(Some(StartStep::Skipped { reason }));
    let detail = ctx.tracker()?.issue(repo, issue)?;
    if detail.closed {
        return skipped(format!(
            "issue {issue:#} is closed and run {run} has no events"
        ));
    }
    if detail.state == Some(State::Ready) {
        // A claim cut short before its label: the claim step takes the issue again.
        return skipped(format!("issue {issue:#} is ready: the claim was cut short"));
    }
    let comments = ctx.tracker()?.issue_comments(repo, issue)?;
    let (target, mode) = match newest_claim(&comments, &ctx.project.identity()) {
        // A claim at a host is the project's own when it is on that kind of host, and another
        // factory's otherwise, as the pass reads it (`found_claim`). Its own claim at a machine
        // is a fleet run from before the host was turned on (#555 refuses that turn-on while
        // one has not ended), carried on at that machine.
        Some(Claim::Foreign { .. }) => {
            return skipped("the issue's newest claim is another factory's".into());
        }
        Some(Claim::Foundry {
            target: Target::Host(kind),
            run: named,
            ..
        }) if !ctx.project.owns_host_claim(kind, &named) => {
            return skipped("the issue's newest claim is another factory's".into());
        }
        Some(Claim::Foundry {
            run: named,
            target,
            mode,
        }) if named == *run => (target, mode),
        Some(Claim::Foundry { run: named, .. }) => {
            return skipped(format!(
                "the issue's newest claim names run {named}, not {run}"
            ));
        }
        None => return skipped(format!("no claim comment names run {run}")),
    };
    let approval = ctx.tracker()?.claimed_approval(
        repo,
        issue,
        &ctx.project.identity(),
        &ctx.config.instructors,
    )?;
    let cause = Cause::new(CauseStep::Start, "claim-found");
    record_turn_mode(ctx, run, mode, &cause)?;
    if let Approval::Approved {
        labeled_at,
        labeled_by,
    } = approval
        && !readied_record(ctx, issue, run.attempt())?.is_some_and(|(_, record)| {
            director_identity(ctx, &record).is_factory(&labeled_by, None)
        })
    {
        record_approval(ctx, run, &labeled_at, Some(&labeled_by), CauseStep::Start)?;
    }
    ctx.record(
        run,
        Event::Claimed {
            machine: target.to_string(),
            github_user: ctx.claiming_login(&target).to_owned(),
        },
        &cause,
    )?;
    Ok(None)
}

fn record_turn_mode(
    ctx: &RunContext<'_>,
    run: &RunId,
    mode: TurnMode,
    cause: &Cause,
) -> Result<(), RunError> {
    match mode {
        TurnMode::Relay => ctx.write_step(run, &Step::TurnModeRelay, cause),
        TurnMode::Headless => Ok(()),
    }
}

/// What a launch continues from.
#[derive(Clone, Debug)]
enum Resumed {
    /// The branch of an earlier attempt that [`continuation`] says is continued.
    Earlier {
        run: RunId,
        branch: String,
        after: After,
    },
    /// The open pull request an earlier attempt left, on its branch.
    ExistingPr {
        run: RunId,
        branch: String,
        pr_url: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    TimeLimit,
    Interrupted,
    ApiError,
    Sandbox,
    EndedBadly,
}

impl Resumed {
    fn branch(&self) -> &str {
        match self {
            Resumed::Earlier { branch, .. } | Resumed::ExistingPr { branch, .. } => branch,
        }
    }

    fn pr_url(&self) -> Option<&str> {
        match self {
            Resumed::Earlier { .. } => None,
            Resumed::ExistingPr { pr_url, .. } => Some(pr_url),
        }
    }

    /// The run a `session_launched` line names as `resumed_from`.
    fn run(&self) -> &RunId {
        match self {
            Resumed::Earlier { run, .. } | Resumed::ExistingPr { run, .. } => run,
        }
    }

    fn resume_from(&self) -> ResumeFrom {
        match self {
            Resumed::Earlier {
                run,
                branch,
                after: After::TimeLimit,
            } => ResumeFrom::TimeLimit {
                run: run.clone(),
                branch: branch.clone(),
            },
            Resumed::Earlier {
                run,
                branch,
                after: After::Interrupted,
            } => ResumeFrom::Interrupted {
                run: run.clone(),
                branch: branch.clone(),
            },
            Resumed::Earlier {
                run,
                branch,
                after: After::ApiError,
            } => ResumeFrom::ApiError {
                run: run.clone(),
                branch: branch.clone(),
            },
            Resumed::Earlier {
                run,
                branch,
                after: After::Sandbox,
            } => ResumeFrom::Sandbox {
                run: run.clone(),
                branch: branch.clone(),
            },
            Resumed::Earlier {
                run,
                branch,
                after: After::EndedBadly,
            } => ResumeFrom::EndedBadly {
                run: run.clone(),
                branch: branch.clone(),
            },
            Resumed::ExistingPr { branch, pr_url, .. } => ResumeFrom::ExistingPr {
                branch: branch.clone(),
                pr_url: pr_url.clone(),
            },
        }
    }
}

/// The launch message of a run on `base`, continuing `resumed` when it does.
fn launch_message(
    ctx: &RunContext<'_>,
    run: &RunId,
    base: &str,
    resumed: Option<&Resumed>,
    login: &str,
) -> Result<Message, RunError> {
    let named = (base != ctx.config.base).then_some(base);
    let events = ctx.ledger.read(run)?;
    let from = resumed.map(Resumed::resume_from);
    let first = messages::directed_launch(
        ctx.repo(),
        run.issue(),
        login,
        from.as_ref(),
        paragraphs(ctx, run, &events)?.as_deref(),
        named,
        BODY_PATH,
    );
    let first = messages::built_by(first, &read_progress(&events).builder);
    let first = messages::reviewed(first, ctx.config.review_gate);
    Ok(match ctx.issue_section(run.issue())? {
        Some(section) => section.added_to(first),
        None => first,
    })
}

pub(super) fn paragraphs(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Option<String>, RunError> {
    let told: Vec<String> = director_paragraph(ctx, events)?
        .into_iter()
        .chain(question::answered_paragraph(ctx, run)?)
        .collect();
    Ok((!told.is_empty()).then(|| told.join("\n\n")))
}

fn director_paragraph(
    ctx: &RunContext<'_>,
    events: &[RunEvent],
) -> Result<Option<String>, RunError> {
    let Some(stopped) = events
        .iter()
        .filter(|event| !super::resumed::copied(event))
        .filter_map(step_text)
        .find_map(|step| match Step::parse(&step) {
            Step::DirectorAccepted { run } => Some(run),
            _ => None,
        })
    else {
        return Ok(None);
    };
    let Some(record) = ctx.director.read(&stopped)?.map(|stored| stored.record) else {
        return Ok(None);
    };
    if !matches!(record.stop, DirectorStop::NeedsInfo { .. }) {
        return Ok(None);
    }
    let draft = match &record.draft {
        Some(DirectorDraft::Answer { text, .. }) => Some(text.as_str()),
        _ => None,
    };
    let (edited, machine, text) = match &record.decision {
        Some(DirectorDecision::Sent { machine }) => (false, *machine, draft),
        Some(DirectorDecision::SentEdited { machine, text }) => {
            (true, *machine, Some(text.as_str()))
        }
        _ => return Ok(None),
    };
    let Some(text) = text else {
        return Ok(None);
    };
    let machine = machine_name(&ctx.settings.machines, machine);
    let sent = if edited {
        Sent::EditedByPerson { machine: &machine }
    } else {
        Sent::Person { machine: &machine }
    };
    Ok(Some(messages::director_paragraph(&stopped, &sent, text)))
}

/// What the ledger recorded a launch was decided on: the base, and what it continues from.
fn recorded_decision(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<(String, Option<Resumed>), RunError> {
    let base = seen
        .base
        .clone()
        .or_else(|| seen.launch_base.clone())
        .unwrap_or_else(|| ctx.config.base.clone());
    let resumed = match &seen.launch_resumed_from {
        Some(branch) => Some(recorded_resume(
            ctx,
            run,
            branch,
            seen.launch_resumed_pr.as_deref(),
        )?),
        None => None,
    };
    Ok((base, resumed))
}

/// The resume a `launch-resuming <branch>` step decided, for a launch asked for again. The words
/// of the first message are the same as the first's: what the earlier attempt ended with is in
/// its ledger, which does not change, and a pull request decided with the branch is in the
/// `launch-pull-request` step before it.
fn recorded_resume(
    ctx: &RunContext<'_>,
    run: &RunId,
    branch: &str,
    pr_url: Option<&str>,
) -> Result<Resumed, RunError> {
    if let Some(pr_url) = pr_url {
        return Ok(Resumed::ExistingPr {
            run: run.clone(),
            branch: branch.into(),
            pr_url: pr_url.into(),
        });
    }
    let previous = previous_run(ctx, run)?;
    let after = previous
        .as_ref()
        .and_then(|(_, events)| continuation(events))
        .map_or(After::TimeLimit, |found| found.after);
    let earlier = match previous {
        Some((id, _)) => id,
        None => RunId::new(
            run.repo(),
            run.issue(),
            run.attempt().saturating_sub(1).max(1),
        )
        .map_err(RunError::Invalid)?,
    };
    Ok(Resumed::Earlier {
        run: earlier,
        branch: branch.into(),
        after,
    })
}

/// The run before `run` and its events; `None` for a first attempt or an earlier run with no
/// ledger.
fn previous_run(
    ctx: &RunContext<'_>,
    run: &RunId,
) -> Result<Option<(RunId, Vec<RunEvent>)>, RunError> {
    if run.attempt() < 2 {
        return Ok(None);
    }
    let id = RunId::new(run.repo(), run.issue(), run.attempt() - 1).map_err(RunError::Invalid)?;
    let events = ctx.ledger.read(&id)?;
    Ok((!events.is_empty()).then_some((id, events)))
}

/// The runs of the issue before `run` that have a ledger, oldest first, with their events.
fn earlier_runs(
    ctx: &RunContext<'_>,
    run: &RunId,
) -> Result<Vec<(RunId, Vec<RunEvent>)>, RunError> {
    let mut runs = Vec::new();
    for attempt in 1..run.attempt() {
        let id = RunId::new(run.repo(), run.issue(), attempt).map_err(RunError::Invalid)?;
        let events = ctx.ledger.read(&id)?;
        if !events.is_empty() {
            runs.push((id, events));
        }
    }
    Ok(runs)
}

/// What the attempt before the new one left to continue from.
struct Continuation {
    branches: Vec<String>,
    after: After,
}

fn resumed_from_on(event: &RunEvent) -> Option<String> {
    if event.event != names::SESSION_LAUNCHED {
        return None;
    }
    match Event::from_parts(&event.event, &event.data)? {
        Event::SessionLaunched { resumed_from, .. } => resumed_from.map(|from| from.branch),
        _ => None,
    }
}

fn continuation(events: &[RunEvent]) -> Option<Continuation> {
    let needs_info = events.iter().any(|event| {
        event.event == names::FINISHED
            && matches!(
                Event::from_parts(&event.event, &event.data),
                Some(Event::Finished {
                    outcome: Outcome::NeedsInfo,
                    ..
                })
            )
    });
    if needs_info {
        return None;
    }
    let seen = read_progress(events);
    let in_order = |found: Vec<String>, after: After| {
        let mut branches: Vec<String> = Vec::new();
        for branch in found {
            if !branches.contains(&branch) {
                branches.push(branch);
            }
        }
        (!branches.is_empty()).then_some(Continuation { branches, after })
    };
    let with_resumed = |branch: Option<String>, after: After| {
        let found = [branch, seen.resumed_from.clone()];
        in_order(found.into_iter().flatten().collect(), after)
    };
    let branch_on = |name: &str, event: &RunEvent| -> Option<String> {
        if event.event != name {
            return None;
        }
        match Event::from_parts(&event.event, &event.data)? {
            Event::SessionLaunched { branch, .. } | Event::Stuck { branch, .. } => branch,
            _ => None,
        }
    };
    let stuck_under = |code: &str| {
        events
            .iter()
            .any(|event| event.event == names::STUCK && cause_reason(event) == Some(code))
    };
    let stuck_after = if stuck_under(StuckCode::TimeLimit.as_str()) {
        Some(After::TimeLimit)
    } else if stuck_under(StuckCode::SessionApiError.as_str()) {
        Some(After::ApiError)
    } else {
        None
    };
    if let Some(after) = stuck_after {
        let launched = events
            .iter()
            .find_map(|event| branch_on(names::SESSION_LAUNCHED, event));
        let recorded = events
            .iter()
            .rev()
            .find_map(|event| branch_on(names::STUCK, event));
        return with_resumed(launched.or(recorded), after);
    }
    if stuck_under(StuckCode::SessionEndedBadly.as_str()) {
        let newest_first = |name: &'static str| {
            events
                .iter()
                .rev()
                .filter_map(move |event| branch_on(name, event))
        };
        let mut found: Vec<String> = newest_first(names::SESSION_LAUNCHED).collect();
        if found.is_empty() {
            found.extend(newest_first(names::STUCK).next());
        }
        found.extend(events.iter().rev().filter_map(resumed_from_on));
        return in_order(found, After::EndedBadly);
    }
    let launch_failed = stuck_under(StuckCode::LaunchFailed.as_str())
        || stuck_under(StuckCode::ResumeLaunchFailed.as_str());
    if launch_failed && stopped_for_sandbox(&seen) {
        let branch = seen
            .last_branch
            .clone()
            .or(seen.launch_resumed_from.clone());
        return with_resumed(branch, After::Sandbox);
    }
    let relaunch = seen.interruption.as_ref()?;
    if !relaunch.relaunch {
        return None;
    }
    with_resumed(relaunch.branch.clone(), After::Interrupted)
}

fn resume_from(ctx: &RunContext<'_>, run: &RunId, base: &str) -> Result<Option<Resumed>, RunError> {
    let issue = run.issue();
    let earlier = earlier_runs(ctx, run)?;
    if let Some((branch, pr_url)) = existing_pull_request(ctx, &earlier, issue, base)? {
        return Ok(Some(Resumed::ExistingPr {
            run: run.clone(),
            branch,
            pr_url,
        }));
    }
    let Some((previous, events)) = earlier
        .iter()
        .find(|(id, _)| id.attempt() + 1 == run.attempt())
    else {
        return Ok(None);
    };
    let Some(found) = continuation(events) else {
        return Ok(None);
    };
    // The branch goes to GitHub's ref path, to git as a ref, and into the `git push` the
    // launch message tells the session to run: only a plain branch name is resumed from.
    let branches: Vec<&String> = found
        .branches
        .iter()
        .filter(|branch| is_safe_branch_name(branch))
        .collect();
    if branches.is_empty() {
        return Ok(None);
    }
    let Some(approved_at) = read_progress(events).approved_at else {
        return Ok(None);
    };
    if ctx
        .tracker()?
        .text_edited_since(ctx.repo(), issue, &approved_at)?
    {
        return Ok(None);
    }
    for branch in branches {
        match ctx.tracker()?.branch_tip(ctx.repo(), branch) {
            Ok(_) => {
                return Ok(Some(Resumed::Earlier {
                    run: previous.clone(),
                    branch: branch.clone(),
                    after: found.after,
                }));
            }
            Err(TrackerError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

/// The open pull request an earlier attempt of the issue left, if any, and its branch. The
/// ledger first (newest `pr_opened`, then `pr_left`, of each earlier run) when GitHub still has
/// it open in this repo onto `base` on a branch a session can push to ([`is_resumable_pull`]).
/// Then the newest open one by the factory ([`is_own_pull`])
/// that closes the issue, which GitHub links only onto the default.
fn existing_pull_request(
    ctx: &RunContext<'_>,
    earlier: &[(RunId, Vec<RunEvent>)],
    issue: IssueKey,
    base: &str,
) -> Result<Option<(String, String)>, RunError> {
    for (_, events) in earlier.iter().rev() {
        let seen = read_progress(events);
        // The one the session reported first, then the one a stop found it had left.
        for recorded in [seen.last_pr.as_ref(), seen.left.last()]
            .into_iter()
            .flatten()
        {
            if let Some(pull) = ctx.tracker()?.pull_request(ctx.repo(), recorded.pr)?
                && pull.open
                && is_resumable_pull(pull.cross_repository, &pull.base_ref, &pull.head_ref, base)
            {
                return Ok(Some((pull.head_ref, recorded.url.clone())));
            }
        }
    }
    if keeps_claimed_text(issue) {
        return Ok(None);
    }
    let pulls = ctx
        .tracker()?
        .open_pull_requests_closing(ctx.repo(), issue)?;
    let newest = newest_resumable_own_pull(ctx, pulls, base);
    Ok(newest.map(|pull| (pull.head_ref, pull.url)))
}

pub(super) fn newest_resumable_own_pull(
    ctx: &RunContext<'_>,
    pulls: Vec<OpenPullRequest>,
    base: &str,
) -> Option<OpenPullRequest> {
    let identity = ctx.project.identity();
    pulls
        .into_iter()
        .filter(|pull| {
            is_own_pull(pull.author.as_deref(), &identity)
                && is_resumable_pull(pull.cross_repository, &pull.base_ref, &pull.head_ref, base)
        })
        .max_by_key(|pull| pull.number)
}

/// The branch the run lands on: the issue's `## Base`, else `factory.base`. A named branch must
/// be a plain ref name and be on `origin` (`branch_tip`); either failing is a refusal with its
/// public reason. A lookup that fails in any other way is an error, and the next pass asks
/// again.
fn issue_base(
    ctx: &RunContext<'_>,
    detail: &IssueDetail,
) -> Result<Result<String, String>, RunError> {
    let Some(named) = base::of(&detail.body) else {
        return Ok(Ok(ctx.config.base.clone()));
    };
    if named == ctx.config.base {
        return Ok(Ok(named));
    }
    if !is_plain_ref_name(&named) || !is_branch_path(&named) {
        return Ok(Err(messages::base_not_a_branch(&named)));
    }
    match ctx.tracker()?.branch_tip(ctx.repo(), &named) {
        Ok(_) => Ok(Ok(named)),
        // A name the tracker refuses is not a branch name either, whatever rule refused it.
        Err(TrackerError::Other {
            kind: OtherKind::InvalidArgument,
            ..
        }) => Ok(Err(messages::base_not_a_branch(&named))),
        Err(TrackerError::NotFound { .. }) => Ok(Err(messages::base_not_on_origin(&named))),
        Err(error) => Err(error.into()),
    }
}

/// The workspace record of the run's build, as the fleet shows it: `id` when the worker
/// answered, else the one named so, at `target` first.
fn find_workspace(
    ctx: &RunContext<'_>,
    name: &str,
    target: Target,
    id: Option<WorkspaceId>,
) -> Option<Record<Workspace>> {
    let named = ctx.view.workspaces_named(ctx.project.id, name);
    match id {
        Some(id) => named.into_iter().find(|record| record.body.id == id),
        None => named
            .iter()
            .find(|record| Target::Machine(record.owner) == target)
            .or(named.first())
            .copied(),
    }
    .cloned()
}

fn find_build(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    target: Target,
) -> Result<Option<Record<Workspace>>, RunError> {
    if let Some(kept) = kept_workspace(run, seen) {
        return Ok(ctx.view.workspace(kept).cloned());
    }
    let wanted = seen.workspace.as_deref().map(workspace_id).transpose()?;
    Ok(find_workspace(ctx, &build_name(run), target, wanted))
}

fn build_target(seen: &Seen) -> Option<Target> {
    seen.machine.as_deref()?.parse().ok()
}

pub(crate) fn start_waits_for_its_machine(
    ctx: &RunContext<'_>,
    seen: &Seen,
    shared: &SharedSettings,
) -> bool {
    build_target(seen).is_some_and(|target| {
        (seen.workspace.is_some() && ctx.not_heard(target).is_some())
            || cannot_start(ctx, seen, shared, target).is_some()
    })
}

fn new_build_choice(settings: &RunSettings) -> Option<(Provider, &AgentModel)> {
    let codex = settings.fleet.codex.as_ref()?;
    Some((Provider::Codex, codex))
}

pub(crate) fn new_build_agent(settings: &RunSettings) -> Provider {
    new_build_choice(settings).map_or(Provider::Claude, |(on, _)| on)
}

fn cannot_start(
    ctx: &RunContext<'_>,
    seen: &Seen,
    shared: &SharedSettings,
    target: Target,
) -> Option<String> {
    let Target::Machine(machine) = target else {
        return None;
    };
    if seen.workspace.is_some() || super::round::unreachable_long(ctx, machine) {
        return None;
    }
    let on = match seen.workspace_requested {
        Some(_) => agent_of(seen),
        None => new_build_agent(ctx.settings),
    };
    if on.is_claude() {
        return placing::cannot_run_claude_code(ctx.view, shared, machine);
    }
    let who = placing::For::project(&ctx.project.fleet_login, shared, ctx.project.id)
        .run_on(shared, on)
        .built_by(&seen.builder);
    placing::cannot_run(ctx.view, shared, &who, machine)
}

/// Where the run's build stands until its session starts: asks for the workspace, waits for its
/// record and its setup, checks the text since the approval the run recorded, and starts the
/// session.
fn build(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    seen: &Seen,
    detail: &IssueDetail,
    events: &[RunEvent],
    at: &mut Progress,
) -> Result<StartStep, RunError> {
    let issue = run.issue();
    let target = build_target(seen).ok_or_else(|| {
        RunError::Invalid(format!("run {run} has no machine its build is asked of"))
    })?;
    let name = build_name(run);
    let found = find_build(ctx, run, seen, target)?;
    if let Some(reason) = cannot_start(ctx, seen, shared, target) {
        open_machine_wait(ctx, run, CauseStep::Start)?;
        return Ok(StartStep::NeedsMachine { reason });
    }
    let cause = Cause::new(CauseStep::Start, "launch-decided");
    // What the launch is decided on, once, and recorded before the workspace is asked for.
    let (base, resumed) = if seen.workspace_requested.is_some() {
        recorded_decision(ctx, run, seen)?
    } else if let Some(record) = &found {
        // A workspace of the run's name that no step records: it was made by a coordinator
        // that died, as a plain start from its own base.
        let base = record.body.base.clone();
        at.seen = record_decision(ctx, run, target, &base, None, &name, &cause)?;
        (base, None)
    } else {
        let base = match issue_base(ctx, detail)? {
            Ok(base) => base,
            Err(reason) => {
                let end = go_stuck(
                    ctx,
                    issue,
                    at,
                    StuckCode::LaunchFailed,
                    Stop::new(reason.clone()),
                    None,
                )?;
                return Ok(stuck_step(
                    end,
                    StartStep::Stuck { reason },
                    StartStep::Abandoned,
                    StartStep::Ended,
                ));
            }
        };
        let resumed = resume_from(ctx, run, &base)?;
        at.seen = record_decision(ctx, run, target, &base, resumed.as_ref(), &name, &cause)?;
        (base, resumed)
    };
    let record = match (&seen.workspace, found) {
        (Some(_), Some(record)) => record,
        // The worker answered, and the fleet does not show the record yet: wait, never ask again.
        (Some(_), None) => return Ok(StartStep::Waiting(Wait::Workspace)),
        (None, Some(record)) if record.body.setup.is_some() => {
            ctx.write_step(
                run,
                &Step::WorkspaceCreated {
                    workspace: record.body.id.to_string(),
                },
                &Cause::new(CauseStep::Start, "workspace-found"),
            )?;
            record
        }
        // A record with no setup terminal is no proof there is no setup: the worker writes the
        // record first and starts the setup after, and a create cut short between leaves one
        // with none. The create is asked again: it answers with the first and starts a setup
        // that is due. The record is taken as having no setup once it has answered.
        (None, found) => {
            let checkout = match &resumed {
                Some(resumed) => Checkout::Branch {
                    name: resumed.branch().to_owned(),
                },
                None => Checkout::NewBranch {
                    base: base.clone(),
                    branch: Some(name.clone()),
                },
            };
            let cause = if found.is_some() {
                "workspace-found"
            } else {
                "workspace-created"
            };
            // A create that fails with no answer is asked again next pass, and the worker's
            // create answers with the first by tag and name.
            let id = create_workspace(ctx, run, events, target, &name, checkout)?;
            ctx.write_step(
                run,
                &Step::WorkspaceCreated {
                    workspace: id.to_string(),
                },
                &Cause::new(CauseStep::Start, cause),
            )?;
            return Ok(StartStep::Waiting(Wait::Workspace));
        }
    };
    let workspace = record.body.id;
    at.worktree = Some(workspace.to_string());
    // Its setup terminal: waited for while it runs, the run's end when it failed.
    match setup_end(ctx, &record)? {
        SetupEnd::Passed => {}
        SetupEnd::Running => return Ok(StartStep::Waiting(Wait::Setup)),
        SetupEnd::Failed {
            mut stop,
            tail,
            code,
        } => {
            // On a host, a setup that exited with no code is an outcome that stays
            // unknown: its reason is that outcome itself, the first line of the tail,
            // through the one helper that lets output into a reason.
            if matches!(target, Target::Host(_))
                && code.is_none()
                && let Some(tail) = &tail
            {
                stop.reason = messages::output_reason(SETUP_FAILED, tail);
            }
            let reason = stop.reason.clone();
            let end = go_stuck(ctx, issue, at, StuckCode::SetupFailed, stop, None)?;
            return Ok(stuck_step(
                end,
                StartStep::Stuck { reason },
                StartStep::Abandoned,
                StartStep::Ended,
            ));
        }
    }
    // A factory session the fleet already shows in the workspace (one with a turn record: a
    // person's session there is no launch of ours) for a launch that may have gone out:
    // adopted, never started twice.
    if let Some(session) = factory_session(ctx, workspace) {
        record_launched(
            ctx,
            run,
            detail,
            &record,
            session,
            &base,
            resumed.as_ref(),
            &at.seen,
        )?;
        at.thread_id = Some(session.to_string());
        finish_building(ctx, issue, at)?;
        return Ok(StartStep::Started { session });
    }
    // Before the session starts, on every pass that is about to start it: the text since the
    // approval the run recorded, as the runner checks it. The claim holds the approval, and the
    // claim's own removal of `factory:ready` is no approval taken back, so who holds the label
    // is not read again here (issue #164, answer 2). A start retried a pass later is checked
    // again.
    let Some(approved_at) = &seen.approved_at else {
        return Err(RunError::Invalid(format!("run {run} records no approval")));
    };
    let check = ctx.tracker()?.text_check(
        ctx.repo(),
        issue,
        approved_at,
        &ctx.config.instructors,
        &known_apps(ctx, seen)?,
    )?;
    // A history that cannot be judged counts as changed.
    if check != TextCheck::Unchanged {
        let end = go_stuck(
            ctx,
            issue,
            at,
            StuckCode::TextChangedBeforeStart,
            Stop::new(messages::TEXT_CHANGED),
            None,
        )?;
        return Ok(stuck_step(
            end,
            StartStep::Stuck {
                reason: messages::TEXT_CHANGED.into(),
            },
            StartStep::Abandoned,
            StartStep::Ended,
        ));
    }
    if let Some(reason) = ctx.not_heard(target) {
        open_machine_wait(ctx, run, CauseStep::Start)?;
        return Ok(StartStep::NeedsMachine { reason });
    }
    // `approval-rechecked` is the runner's name for its check of the text since the approval.
    // Foundry records it here, before the session starts; the runner records it after the launch.
    if !seen.rechecked {
        ctx.write_step(
            run,
            &Step::ApprovalRechecked,
            &Cause::new(CauseStep::Start, "approval-rechecked"),
        )?;
    }
    start_session(
        ctx,
        run,
        target,
        detail,
        at,
        &record,
        &base,
        resumed.as_ref(),
    )
}

/// Records what a launch was decided on, in the order the runner's launch steps are read, and
/// then that the workspace is asked for: the model, a base that is not the repo's, a pull
/// request it continues, the branch it resumes from.
fn record_decision(
    ctx: &RunContext<'_>,
    run: &RunId,
    target: Target,
    base: &str,
    resumed: Option<&Resumed>,
    name: &str,
    cause: &Cause,
) -> Result<Seen, RunError> {
    ctx.write_step(
        run,
        &Step::LaunchModel {
            model: ctx.settings.fleet.model.clone(),
        },
        cause,
    )?;
    let choice = match target {
        Target::Machine(_) => new_build_choice(ctx.settings),
        Target::Host(_) => None,
    };
    if let Some((provider, choice)) = choice {
        ctx.write_step(
            run,
            &Step::LaunchProvider {
                provider,
                model: choice.model.clone(),
                effort: choice.effort.clone(),
            },
            cause,
        )?;
    }
    if base != ctx.config.base {
        ctx.write_step(
            run,
            &Step::LaunchBase {
                branch: base.to_owned(),
            },
            cause,
        )?;
    }
    if let Some(resumed) = resumed {
        if let Some(pr_url) = resumed.pr_url() {
            ctx.write_step(
                run,
                &Step::LaunchPullRequest {
                    branch: resumed.branch().to_owned(),
                    url: Some(pr_url.to_owned()),
                },
                cause,
            )?;
        }
        ctx.write_step(
            run,
            &Step::LaunchResuming {
                branch: resumed.branch().to_owned(),
            },
            cause,
        )?;
    }
    ctx.write_step(
        run,
        &Step::WorkspaceRequested {
            name: name.to_owned(),
        },
        cause,
    )?;
    ctx.seen(run)
}

/// The run ends as the runner refuses an unapproved issue, finishing a withdraw the ledger
/// shows begun (no pass begins one now). The refusal is explained once, the issue goes back to
/// `factory:proposed` without our assignee, the build workspace is archived by force and the run
/// is finished.
fn withdraw(
    ctx: &RunContext<'_>,
    run: &RunId,
    at: &Progress,
    refusal: Option<&Refusal>,
    workspace: WorkspaceId,
) -> Result<StartStep, RunError> {
    let issue = run.issue();
    let cause = Cause::new(CauseStep::Start, "approval-withdrawn");
    let reason = refusal.map_or("the approval was taken back", refusal_reason);
    // A refusal is explained once; a resumed withdraw whose approval reads as given again has
    // nothing to explain.
    if let Some(refusal) = refusal {
        let said = messages::unapproved(refusal);
        if !already_said(ctx, issue, refusal, &said)? {
            ctx.post_comment(issue, &said)?;
        }
    }
    // A start that was sent may have made a session: it ends with the run.
    stop_session(ctx, at)?;
    ctx.unassign(issue)?;
    ctx.set_state(issue, State::Proposed)?;
    if !machine_gone(ctx, workspace, at.machine.as_deref()) {
        ctx.archive(workspace)?;
    }
    ctx.ledger
        .finish(run, Outcome::Stuck, None, None, &cause, None)?;
    Ok(StartStep::Unapproved {
        reason: reason.to_owned(),
    })
}

/// Starts the session with the launch message, records it, and moves the issue to `building`.
#[allow(clippy::too_many_arguments)]
fn start_session(
    ctx: &RunContext<'_>,
    run: &RunId,
    target: Target,
    detail: &IssueDetail,
    at: &mut Progress,
    record: &Record<Workspace>,
    base: &str,
    resumed: Option<&Resumed>,
) -> Result<StartStep, RunError> {
    let issue = run.issue();
    let workspace = record.body.id;
    let login = ctx.acting_login(&at.seen);
    let message = launch_message(ctx, run, base, resumed, login)?;
    // Written once per run before the first call, so a start that fails on our side is known to
    // have been sent.
    ctx.held()?;
    // A start that was sent and has no session recorded may have been taken whose answer was
    // lost, and the worker's start is not idempotent: the sessions of the workspace are ended,
    // recorded before they are, and only then is it started again.
    let earlier_sent = at.seen.launch_sent;
    if earlier_sent {
        let ending_newest = ctx
            .ledger
            .read(run)?
            .iter()
            .rev()
            .find_map(step_text)
            .is_some_and(|step| matches!(Step::parse(&step), Step::LaunchEndingSessions));
        if !ending_newest {
            ctx.write_step(
                run,
                &Step::LaunchEndingSessions,
                &Cause::new(CauseStep::Start, "launch-ending-sessions"),
            )?;
        }
        ctx.end_sessions(workspace)?;
    }
    if !at.seen.launch_sent {
        let step = match resumed {
            None => Step::LaunchSending,
            Some(resumed) => Step::LaunchSendingResumed {
                branch: resumed.branch().to_owned(),
            },
        };
        ctx.write_step(run, &step, &Cause::new(CauseStep::Start, "launch-sending"))?;
        at.seen.launch_sent = true;
        at.launch_sent = true;
    }
    // A first start the worker refused made no session; one after a start that may have been
    // taken may have left one.
    let may_exist = earlier_sent.then(|| format!("foundry:{run}:launch"));
    let session = match start_first(
        ctx,
        &at.seen,
        (run, target),
        workspace,
        message,
        may_exist.as_deref(),
        CauseStep::Start,
    )? {
        Ok(session) => session,
        // The worker refused: stuck, with the detail in the ledger only. A machine that cannot
        // be reached is no refusal: the next pass starts again.
        Err(stop) => {
            let reason = stop.reason.clone();
            let end = go_stuck(ctx, issue, at, StuckCode::LaunchFailed, stop, None)?;
            return Ok(stuck_step(
                end,
                StartStep::Stuck { reason },
                StartStep::Abandoned,
                StartStep::Ended,
            ));
        }
    };
    record_launched(ctx, run, detail, record, session, base, resumed, &at.seen)?;
    at.thread_id = Some(session.to_string());
    finish_building(ctx, issue, at)?;
    Ok(StartStep::Started { session })
}

/// The `session_launched` line.
#[allow(clippy::too_many_arguments)]
fn record_launched(
    ctx: &RunContext<'_>,
    run: &RunId,
    detail: &IssueDetail,
    record: &Record<Workspace>,
    session: SessionId,
    base: &str,
    resumed: Option<&Resumed>,
    seen: &Seen,
) -> Result<(), RunError> {
    ctx.record(
        run,
        Event::SessionLaunched {
            thread_id: session.to_string(),
            worktree: Some(record.body.id.to_string()),
            branch: Some(
                resumed.map_or_else(|| record.body.branch.clone(), |r| r.branch().to_owned()),
            ),
            model_instance: None,
            model: Some(model_of(ctx, seen)),
            model_options: Some(vec![ModelOption {
                id: "effort".into(),
                value: OptionValue::Text(effort_of(ctx, seen)),
            }]),
            resumed_from: resumed.map(|resumed| ResumedFrom {
                run: resumed.run().to_string(),
                branch: resumed.branch().to_owned(),
            }),
            base: Some(base.to_owned()),
            title: Some(detail.title.clone()),
        },
        &Cause::new(
            CauseStep::Start,
            if resumed.is_none() {
                "session-launched"
            } else {
                "resumed-from-branch"
            },
        ),
    )
}

pub(super) fn launched(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
    events: &[RunEvent],
    at: &mut Progress,
) -> Result<StartStep, RunError> {
    let Some(thread) = &seen.thread_id else {
        return Err(RunError::Invalid(format!("run {run} has no session")));
    };
    let session = session_id(thread)?;
    if at.state != State::Building {
        finish_building(ctx, run.issue(), at)?;
    }
    // A launch the worker took again, or refused because the count rose, was typed.
    if !untouched(ctx, session) || launch_typed(events) {
        return Ok(StartStep::Started { session });
    }
    let message = match super::resumed::from(run, events) {
        Some(from) => super::resumed::first_message(ctx, &from, events)?,
        None => {
            let (base, resumed) = recorded_decision(ctx, run, seen)?;
            launch_message(ctx, run, &base, resumed.as_ref(), ctx.acting_login(seen))?
        }
    };
    // One line for asks in a row that typed nothing: when the ledger's newest step is this one,
    // the ask before it was refused as busy or its send failed, and nothing has happened since,
    // so a view that stays behind the worker's does not grow the ledger by a line a pass.
    let resending = Step::LaunchResending {
        count: FIRST_PROMPT_COUNT,
    };
    if events
        .iter()
        .rev()
        .find_map(step_text)
        .as_deref()
        .map(Step::parse)
        != Some(resending.clone())
    {
        ctx.write_step(
            run,
            &resending,
            &Cause::new(CauseStep::Start, "launch-resend"),
        )?;
    }
    match send_first(ctx, session, message)? {
        FirstSend::Sent => {
            ctx.write_step(
                run,
                &Step::LaunchResent {
                    count: FIRST_PROMPT_COUNT.to_string(),
                },
                &Cause::new(CauseStep::Start, "launch-resent"),
            )?;
            Ok(StartStep::Resent { session })
        }
        // The worker decides: its count rose, so the message was typed, and the ledger says so
        // that no later pass asks again while the session's turn record is late.
        FirstSend::CountRose { now } => {
            ctx.write_step(
                run,
                &Step::LaunchTaken {
                    count: now.to_string(),
                },
                &Cause::new(CauseStep::Start, "launch-taken"),
            )?;
            Ok(StartStep::Started { session })
        }
        // The session is not idle yet: the next pass looks again.
        FirstSend::NotIdle => Ok(StartStep::Started { session }),
    }
}

fn launch_typed(events: &[RunEvent]) -> bool {
    events.iter().filter_map(step_text).any(|step| {
        matches!(
            Step::parse(&step),
            Step::LaunchTaken { .. } | Step::LaunchResent { .. }
        )
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
