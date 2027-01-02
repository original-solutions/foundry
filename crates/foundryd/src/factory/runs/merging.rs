use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{HostKind, RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use super::gating::{self, CouncilPass, UNSEEN_PASSES};
use super::progress::{read_progress, step_text};
use super::stop::PR_EVERY;
use super::{MergeLook, RunContext, RunError, feedback, ruling, shadow};
use crate::factory::config::{self, Autonomy, ProjectConfig};
use crate::factory::council::{
    self, Decision, MergeFacts, Mergeable, RequiredCheck, Ruleset, Standing, decide,
};
use crate::factory::github::read::{
    self, BranchRules, CheckState, CheckStatus, FactoryIdentity, PullHead, PullToMerge,
};
use crate::factory::github::write::SquashMerge;
use crate::factory::github::{CodeHost, InstructorWords, TrackerError};
use crate::factory::ledger::LedgerError;
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::ledger::steps::{CouncilKind, MergeHeld, Step};
use crate::factory::placing;
use crate::factory::worker::Target;

const COMMENT: &str = "the merge comment";
const MINUTE_MS: u64 = 60_000;

pub type Settings<'a> = &'a dyn Fn() -> Result<Arc<SharedSettings>, RunError>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    Later(Option<String>),
    Held(Option<String>),
}

pub fn advance(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    settings: Settings<'_>,
    me: MachineId,
) -> Result<Next, RunError> {
    if ctx.config.autonomy != Autonomy::Merge {
        return Ok(Next::Later(None));
    }
    let Some(merging) = Merging::of(ctx, run, events, settings, me) else {
        return Ok(Next::Later(None));
    };
    if merging.queued()? {
        return Ok(Next::Later(None));
    }
    unless_finished(merging.step())
}

pub fn next_step(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    settings: Settings<'_>,
    me: MachineId,
) -> Result<Next, RunError> {
    let before = ctx.reads().merge_comment_tries(run);
    let next = sent_or_next(ctx, run, events, settings, me);
    let mut reads = ctx.reads();
    let tried = reads.merge_comment_tries(run) > before;
    reads.keep_merge_comment_tried(run, tried);
    next
}

fn sent_or_next(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    settings: Settings<'_>,
    me: MachineId,
) -> Result<Next, RunError> {
    if !queued(&*settings()?, ctx.project.id) && !queue_left_unfinished(events) {
        return advance(ctx, run, events, settings, me);
    }
    finish(ctx, run, events)
}

pub(in crate::factory) fn waits_for_the_next_pass(ctx: &RunContext<'_>, run: &RunId) -> bool {
    let mut reads = ctx.reads();
    reads.take_merge_comment_tried(run) && reads.merge_comment_tries(run) < UNSEEN_PASSES
}

fn queue_left_unfinished(events: &[RunEvent]) -> bool {
    last_sent(events).is_some_and(|sent| {
        let past = Past::read(events, &sent.head);
        sent.from_queue && !past.held && !past.commented
    })
}

struct LastSent {
    head: String,
    from_queue: bool,
}

fn last_sent(events: &[RunEvent]) -> Option<LastSent> {
    let (mut last, mut from_queue) = (None, false);
    for text in events.iter().filter_map(step_text) {
        match Step::parse(&text) {
            Step::QueueJoined { .. } => from_queue = true,
            Step::QueueLeft { .. } => from_queue = false,
            Step::MergeSent { head } => last = Some(LastSent { head, from_queue }),
            _ => {}
        }
    }
    last
}

pub(in crate::factory) fn finish(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Next, RunError> {
    let (Some(LastSent { head, .. }), Some(opened)) =
        (last_sent(events), read_progress(events).last_pr)
    else {
        return Ok(Next::Later(None));
    };
    let sending = Sending {
        ctx,
        run,
        pr: opened.pr,
        head: &head,
    };
    unless_finished(sending.finish(&Past::read(events, &head)))
}

fn unless_finished(next: Result<Next, RunError>) -> Result<Next, RunError> {
    match next {
        Err(RunError::Ledger(LedgerError::AlreadyFinished { .. })) => Ok(Next::Later(None)),
        other => other,
    }
}

#[derive(Debug, Default)]
struct Past {
    waiting: Option<String>,
    unknown: u32,
    held: bool,
    sent: bool,
    recorded: Option<String>,
    commented: bool,
}

impl Past {
    fn read(events: &[RunEvent], of: &str) -> Past {
        let mut past = Past::default();
        let same = |head: &str| head.eq_ignore_ascii_case(of);
        for text in events.iter().filter_map(step_text) {
            match Step::parse(&text) {
                Step::MergeWaiting { head, wait } if same(&head) => past.waiting = Some(wait),
                Step::MergeUnknown { head } if same(&head) => past.unknown += 1,
                Step::MergeHeld { head, .. } if same(&head) => past.held = true,
                Step::MergeSent { head } if same(&head) => {
                    past.sent = true;
                    past.held = false;
                }
                Step::QueueRefused { head, .. } if same(&head) => past.held = true,
                Step::MergeRecorded { head, sha } if same(&head) => past.recorded = Some(sha),
                Step::MergeCommented { head } if same(&head) => past.commented = true,
                _ => {}
            }
        }
        past
    }
}

pub(in crate::factory) enum Answered {
    Merged(Next),
    Refused(String),
    Lost(String),
}

pub(in crate::factory) struct Sending<'a> {
    pub(in crate::factory) ctx: &'a RunContext<'a>,
    pub(in crate::factory) run: &'a RunId,
    pub(in crate::factory) pr: u64,
    pub(in crate::factory) head: &'a str,
}

impl Sending<'_> {
    fn finish(&self, past: &Past) -> Result<Next, RunError> {
        if past.held || past.commented {
            return Ok(Next::Later(None));
        }
        if let Some(sha) = &past.recorded {
            return self.comment(sha);
        }
        if past.sent {
            return self.recover();
        }
        Ok(Next::Later(None))
    }

    pub(in crate::factory) fn ask(&self, message: &str) -> Result<Answered, RunError> {
        let tracker = self.ctx.tracker()?;
        self.write(&Step::MergeSent {
            head: self.head.to_owned(),
        })?;
        match tracker.squash_merge(self.ctx.repo(), self.pr, self.head, message) {
            Ok(SquashMerge::Merged { sha }) => {
                self.recorded(&sha)?;
                Ok(Answered::Merged(self.comment(&sha)?))
            }
            Ok(SquashMerge::Refused { message }) => Ok(Answered::Refused(self.one_line(&message))),
            Err(error) => Ok(Answered::Lost(format!(
                "error: the answer to the merge was lost: {error}"
            ))),
        }
    }

    fn send(&self, message: &str) -> Result<Next, RunError> {
        match self.ask(message)? {
            Answered::Merged(next) => Ok(next),
            Answered::Refused(message) => {
                self.held(MergeHeld::Refused { message })?;
                Ok(Next::Later(None))
            }
            Answered::Lost(why) => Ok(Next::Held(Some(why))),
        }
    }

    fn recover(&self) -> Result<Next, RunError> {
        let pull = match self.ctx.tracker()?.pull_to_merge(self.ctx.repo(), self.pr) {
            Ok(pull) => pull,
            Err(error) => {
                return Ok(Next::Held(Some(format!(
                    "error: the pull request could not be read after its merge was sent: {error}"
                ))));
            }
        };
        if pull.open {
            self.held(MergeHeld::Lost)?;
            return Ok(Next::Held(None));
        }
        match pull.merge_commit_sha.as_deref() {
            Some(sha) if self.merged_by_the_factory(&pull) => {
                self.recorded(sha)?;
                Ok(Next::Held(None))
            }
            _ => Ok(Next::Later(None)),
        }
    }

    fn merged_by_the_factory(&self, pull: &PullToMerge) -> bool {
        pull.merged
            && pull.head_sha.eq_ignore_ascii_case(self.head)
            && pull.merged_by.as_ref().is_some_and(|by| {
                self.ctx
                    .project
                    .identity()
                    .is_factory(&by.login, by.typename.as_deref())
            })
    }

    fn recorded(&self, sha: &str) -> Result<(), RunError> {
        self.write(&Step::MergeRecorded {
            head: self.head.to_owned(),
            sha: sha.to_owned(),
        })?;
        self.ctx.reads().forget_pull_request(self.run);
        Ok(())
    }

    fn comment(&self, sha: &str) -> Result<Next, RunError> {
        if self.ctx.reads().merge_comment_tries(self.run) >= UNSEEN_PASSES {
            return Ok(Next::Later(None));
        }
        let why = match self.posted(sha) {
            Ok(Ok(())) => {
                self.write(&Step::MergeCommented {
                    head: self.head.to_owned(),
                })?;
                return Ok(Next::Later(None));
            }
            Ok(Err(why)) => why,
            Err(error @ (RunError::LeaseLost(_) | RunError::Ledger(_) | RunError::Store(_))) => {
                return Err(error);
            }
            Err(error) => error.to_string(),
        };
        let note = Some(format!("error: the merge comment was not posted: {why}"));
        if self.ctx.reads().keep_merge_comment_try(self.run) >= UNSEEN_PASSES {
            return Ok(Next::Later(note));
        }
        Ok(Next::Held(note))
    }

    fn posted(&self, sha: &str) -> Result<Result<(), String>, RunError> {
        let poster = match self.ctx.council_poster()? {
            Ok(poster) => poster,
            Err(why) => return Ok(Err(why)),
        };
        let marker = council::merged_marker(self.run, sha);
        let repo = self.ctx.repo();
        if poster.marked(repo, self.pr, &marker)?.is_none() {
            let text = self.ctx.hidden(&council::merged_text(sha), COMMENT)?;
            poster.post(repo, self.pr, &text, &marker)?;
        }
        Ok(Ok(()))
    }

    fn held(&self, held: MergeHeld) -> Result<(), RunError> {
        self.write(&Step::MergeHeld {
            head: self.head.to_owned(),
            held,
        })
    }

    fn write(&self, step: &Step) -> Result<(), RunError> {
        let cause = Cause::new(CauseStep::Gate, "merge");
        self.ctx.write_step(self.run, step, &cause)
    }

    fn one_line(&self, text: &str) -> String {
        let hidden = self.ctx.hide(text);
        hidden.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

struct Merging<'a> {
    ctx: &'a RunContext<'a>,
    run: &'a RunId,
    events: &'a [RunEvent],
    settings: Settings<'a>,
    me: MachineId,
    pass: CouncilPass,
    pr: u64,
}

impl<'a> Merging<'a> {
    fn of(
        ctx: &'a RunContext<'a>,
        run: &'a RunId,
        events: &'a [RunEvent],
        settings: Settings<'a>,
        me: MachineId,
    ) -> Option<Self> {
        Some(Self {
            ctx,
            run,
            events,
            settings,
            me,
            pass: gating::council_pass(events)?,
            pr: read_progress(events).last_pr?.pr,
        })
    }

    fn queued(&self) -> Result<bool, RunError> {
        Ok(queued(&*(self.settings)()?, self.ctx.project.id))
    }

    fn step(&self) -> Result<Next, RunError> {
        let past = Past::read(self.events, &self.pass.head);
        if past.held || past.commented || past.recorded.is_some() || past.sent {
            return self.sending().finish(&past);
        }
        if feedback::waiting(self.events) {
            self.look(true, None);
            return Ok(Next::Later(None));
        }
        if self.rests(&past)? {
            return Ok(Next::Later(None));
        }
        self.decide(&past)
    }

    fn sending(&self) -> Sending<'_> {
        Sending {
            ctx: self.ctx,
            run: self.run,
            pr: self.pr,
            head: &self.pass.head,
        }
    }

    fn look(&self, left: bool, at: Option<Duration>) {
        let head = self.pass.head.clone();
        let look = Some(MergeLook { head, left, at });
        self.ctx.reads().keep_merge_look(self.run, look);
    }

    fn leaves(&self, note: Option<String>) -> Next {
        self.look(true, Some(self.ctx.clock.now()));
        Next::Later(note)
    }

    fn rests(&self, past: &Past) -> Result<bool, RunError> {
        let Some(look) = self.ctx.reads().merge_look(self.run) else {
            return Ok(false);
        };
        let now = self.ctx.clock.now();
        let recent = look.at.is_some_and(|at| now.saturating_sub(at) < PR_EVERY);
        if !recent || !look.head.eq_ignore_ascii_case(&self.pass.head) {
            return Ok(false);
        }
        if look.left {
            return Ok(true);
        }
        let Some(wait) = past.waiting.as_deref() else {
            return Ok(false);
        };
        if self.pauses()?.wait() == Some(wait) {
            return Ok(true);
        }
        let Some(name) = council::check_waited(wait).filter(|_| self.within()) else {
            return Ok(false);
        };
        let names = [name.to_owned()];
        let read = self
            .ctx
            .tracker()?
            .actions_checks(self.ctx.repo(), &self.pass.head, &names);
        Ok(read.map_or(true, |found| {
            found
                .iter()
                .any(|check| check.name == name && check.state == CheckState::Pending)
        }))
    }

    fn within(&self) -> bool {
        let waited = self.ctx.ledger.now_ms().saturating_sub(self.pass.posted_ms);
        let minutes = self.ctx.config.limits.checks_minutes;
        waited < minutes.saturating_mul(MINUTE_MS)
    }

    fn pauses(&self) -> Result<Pauses, RunError> {
        let shared = (self.settings)()?;
        Ok(pauses(self.ctx, &shared, self.me))
    }

    fn feedback(&self) -> Result<Option<Next>, RunError> {
        match self.written() {
            Ok(Written::Nothing) => Ok(None),
            Ok(Written::Closed) => Ok(Some(self.leaves(None))),
            Ok(Written::ByAnInstructor) => self.to_a_person(council::INSTRUCTOR_WROTE).map(Some),
            Ok(Written::SinceUnknown) => self.to_a_person(council::READY_NOT_SHOWN).map(Some),
            Err(RunError::Tracker(error)) => Ok(Some(self.leaves(Some(format!(
                "error: the instructors' feedback could not be read, so nothing was merged: {error}"
            ))))),
            Err(error) => Err(error),
        }
    }

    fn to_a_person(&self, why: &str) -> Result<Next, RunError> {
        self.fails(10, &format!("{}{why}", council::NOT_MERGED))
    }

    fn written(&self) -> Result<Written, RunError> {
        let ctx = self.ctx;
        let (repo, issue) = (ctx.repo(), self.run.issue());
        let tracker = ctx.tracker()?;
        if tracker.issue(repo, issue)?.closed {
            return Ok(Written::Closed);
        }
        let instructors = &ctx.config.instructors;
        Ok(
            match tracker.instructor_wrote(repo, issue, self.pr, instructors)? {
                InstructorWords::Nothing => Written::Nothing,
                InstructorWords::Written => Written::ByAnInstructor,
                InstructorWords::ReadyNotShown => Written::SinceUnknown,
            },
        )
    }

    fn decide(&self, past: &Past) -> Result<Next, RunError> {
        if let Some(next) = self.stops(past)? {
            return Ok(next);
        }
        let message = match self.ctx.tracker()?.squash_message(self.ctx.repo(), self.pr) {
            Ok(message) => message,
            Err(error) => {
                return Ok(self.leaves(Some(format!(
                    "error: the squash message could not be read, so nothing was merged: {error}"
                ))));
            }
        };
        if let Some(next) = self.feedback()? {
            return Ok(next);
        }
        if let Some(next) = self.stops(past)? {
            return Ok(next);
        }
        if self.queued()? {
            return Ok(Next::Later(None));
        }
        self.ctx.reads().keep_merge_look(self.run, None);
        self.sending().send(&message)
    }

    fn stops(&self, past: &Past) -> Result<Option<Next>, RunError> {
        let Some(facts) = self.facts(past.unknown)? else {
            return Ok(Some(self.leaves(None)));
        };
        Ok(match decide(&facts) {
            Decision::GateGone => Some(self.leaves(None)),
            Decision::Waits { wait } => {
                self.wait(past, &wait, &facts)?;
                self.look(false, Some(self.ctx.clock.now()));
                Some(Next::Later(None))
            }
            Decision::Fails { condition, words } => Some(self.fails(condition, &words)?),
            Decision::Merge => None,
        })
    }

    fn fails(&self, condition: usize, words: &str) -> Result<Next, RunError> {
        let words = self.sending().one_line(words);
        self.sending()
            .held(MergeHeld::Condition { condition, words })?;
        self.ctx.reads().keep_merge_look(self.run, None);
        Ok(Next::Later(None))
    }

    fn wait(&self, past: &Past, wait: &str, facts: &MergeFacts) -> Result<(), RunError> {
        let wait = self.sending().one_line(wait);
        let head = &self.pass.head;
        if past.waiting.as_ref() != Some(&wait) {
            self.sending().write(&Step::MergeWaiting {
                head: head.clone(),
                wait,
            })?;
        }
        if matches!(facts.mergeable, Some(Mergeable::Unknown { .. })) {
            self.sending()
                .write(&Step::MergeUnknown { head: head.clone() })?;
        }
        Ok(())
    }

    fn facts(&self, passes: u32) -> Result<Option<MergeFacts>, RunError> {
        let ctx = self.ctx;
        let repo = ctx.repo();
        let pass = &self.pass;
        let tracker = ctx.tracker()?;
        let default = tracker.default_branch(repo).ok();
        let tip = default
            .as_deref()
            .and_then(|branch| tracker.branch_tip(repo, branch).ok());
        let config = default
            .as_deref()
            .zip(tip.as_deref())
            .and_then(|(branch, tip)| config::read_at(tracker, repo, branch, tip).ok()?.ok());
        if config
            .as_ref()
            .is_some_and(|config| config.autonomy != Autonomy::Merge)
        {
            return Ok(None);
        }
        let proof = evidence(
            tracker,
            repo,
            self.pr,
            &pass.head,
            default.as_deref(),
            &ctx.config.required_checks,
            self.within(),
        );
        let review = tracker
            .review_state(repo, self.pr, &ctx.project.identity().bots)
            .ok();
        let settled = self.settled()?;
        let machine = read_progress(self.events).machine;
        let pull = ctx.tracker()?.pull_to_merge(repo, self.pr).ok();
        let pull = pull.as_ref();
        let stands = pull.map_or_else(Standing::default, |pull| {
            standing(pull, repo, default.as_deref(), &ctx.project.identity())
        });
        let pauses = self.pauses()?;
        Ok(Some(MergeFacts {
            clean_pass: Some(pass.end.clean),
            seats: shadow::verdicts_given(&pass.end.seats),
            every_seat_ran: pass.every_seat_ran,
            ci_attempt: Some(pass.in_ci),
            built_on_vims: Some(Target::claimed_host(machine.as_deref()) == Some(HostKind::Vims)),
            checks: proof.checks,
            settled_by_person_or_ruling: settled,
            diff_facts: config.as_ref().and_then(|_| self.diff_facts()),
            protected: protected(config.as_ref()),
            max_lines: config.as_ref().map_or(0, |config| config.merge.max_lines),
            own: stands.own,
            open: stands.open,
            draft: stands.draft,
            same_repo: stands.same_repo,
            targets_default: stands.targets_default,
            base_is_tip: tip.map(|tip| tip.eq_ignore_ascii_case(&pass.base)),
            rules_require_checks_and_up_to_date: proof.rules_require,
            rulesets: proof.rulesets,
            mergeable: pull.map(|pull| mergeable(pull.mergeable, passes)),
            unresolved_threads: review.as_ref().map(|review| review.unresolved_threads()),
            changes_requested: review.as_ref().map(|review| review.changes_requested()),
            factory_paused: Some(pauses.factory),
            factory_switch_on: Some(pauses.switch_on),
            coordinator_paused: Some(pauses.machine),
            needs_person: pass.needs_person,
            head_moved: pull.is_some_and(|pull| !pull.head_sha.eq_ignore_ascii_case(&pass.head)),
        }))
    }

    fn diff_facts(&self) -> Option<Vec<u8>> {
        foundry_proto::hex::decode(self.pass.end.diff_facts.as_deref()?)
    }

    fn settled(&self) -> Result<Option<bool>, RunError> {
        let issue = self.run.issue();
        let events = self.ctx.ledger.issue_events(self.ctx.repo(), issue)?;
        if ruled(&events, self.pr) {
            return Ok(Some(true));
        }
        match self.ctx.council_record(issue, self.pr, CouncilKind::Review) {
            Ok(record) => Ok(Some(record.any_settled())),
            Err(RunError::Tracker(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

enum Written {
    Nothing,
    ByAnInstructor,
    SinceUnknown,
    Closed,
}

pub(in crate::factory) struct Pauses {
    pub(in crate::factory) factory: bool,
    pub(in crate::factory) switch_on: bool,
    pub(in crate::factory) machine: bool,
}

pub(in crate::factory) fn pauses(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    me: MachineId,
) -> Pauses {
    let stored = stored_pauses(shared, ctx.project.id, me);
    Pauses {
        factory: ctx.settings.fleet.paused || stored.factory,
        ..stored
    }
}

fn stored_pauses(shared: &SharedSettings, project: ProjectId, me: MachineId) -> Pauses {
    Pauses {
        factory: shared.factory.as_ref().is_some_and(|fleet| fleet.paused),
        switch_on: switch_on(shared, project),
        machine: placing::paused(shared).contains(&me),
    }
}

impl Pauses {
    fn wait(&self) -> Option<&'static str> {
        council::pause_wait(self.factory, self.switch_on, self.machine)
    }
}

pub(crate) fn paused_why(
    shared: &SharedSettings,
    project: ProjectId,
    me: MachineId,
) -> Option<&'static str> {
    let pauses = stored_pauses(shared, project, me);
    if pauses.factory {
        Some("the factory is paused")
    } else if !pauses.switch_on {
        Some("the factory is off or paused for this project")
    } else if pauses.machine {
        Some("the machine that runs this project's queue is paused")
    } else {
        None
    }
}

pub(crate) fn queued(shared: &SharedSettings, project: ProjectId) -> bool {
    shared
        .project_factory
        .get(&project)
        .is_some_and(|factory| !factory.merge_queue.is_off())
}

pub(in crate::factory) fn switch_on(shared: &SharedSettings, project: ProjectId) -> bool {
    shared
        .project_factory
        .get(&project)
        .is_some_and(|factory| factory.on && !factory.paused)
}

fn protected(config: Option<&ProjectConfig>) -> Vec<String> {
    config.map_or_else(Vec::new, |config| config.merge.protected.clone())
}

pub(super) fn mergeable(read: read::Mergeable, passes: u32) -> Mergeable {
    match read {
        read::Mergeable::Mergeable => Mergeable::Clean,
        read::Mergeable::Conflicting => Mergeable::Conflicting,
        read::Mergeable::Unknown => Mergeable::Unknown { passes },
    }
}

fn ruled(events: &[RunEvent], pr: u64) -> bool {
    let mut runs: BTreeMap<&RunId, Vec<RunEvent>> = BTreeMap::new();
    for event in events {
        runs.entry(&event.run).or_default().push(event.clone());
    }
    runs.values().any(|events| {
        let seen = read_progress(events);
        let here =
            seen.last_pr.as_ref().is_some_and(|pull| pull.pr == pr) || seen.opened.contains(&pr);
        here && events.iter().any(ruling::settles_a_finding)
    })
}

#[derive(Debug, Default)]
pub(super) struct Evidence {
    pub(super) checks: Option<Vec<RequiredCheck>>,
    pub(super) rules_require: Option<bool>,
    pub(super) rulesets: Option<Vec<Ruleset>>,
    pub(super) fault: Option<TrackerError>,
}

pub(super) fn evidence<G: CodeHost + ?Sized>(
    tracker: &G,
    repo: &str,
    pr: u64,
    head: &str,
    default: Option<&str>,
    required: &[String],
    within: bool,
) -> Evidence {
    let Some(branch) = default else {
        return Evidence::default();
    };
    let mut fault = None;
    let Some(rules) = read_or_fault(tracker.branch_rules(repo, branch), &mut fault) else {
        return Evidence {
            fault,
            ..Evidence::default()
        };
    };
    let names = required_names(&rules, required);
    let of = Of {
        repo,
        pr,
        head,
        branch,
        within,
    };
    let checks = checks(tracker, &of, &names, &mut fault);
    let rulesets = rulesets(tracker, repo, &rules, &mut fault);
    Evidence {
        checks,
        rules_require: Some(require_up_to_date(&rules)),
        rulesets,
        fault,
    }
}

pub(in crate::factory) fn required_names(rules: &BranchRules, required: &[String]) -> Vec<String> {
    let mut told = BTreeSet::new();
    rules
        .checks
        .iter()
        .flat_map(|rule| &rule.contexts)
        .chain(required)
        .filter(|name| told.insert(name.as_str()))
        .cloned()
        .collect()
}

pub(in crate::factory) fn require_up_to_date(rules: &BranchRules) -> bool {
    rules
        .checks
        .iter()
        .any(|rule| rule.strict && !rule.contexts.is_empty())
}

pub(in crate::factory) fn rulesets<G: CodeHost + ?Sized>(
    tracker: &G,
    repo: &str,
    rules: &BranchRules,
    fault: &mut Option<TrackerError>,
) -> Option<Vec<Ruleset>> {
    rules
        .rulesets
        .iter()
        .map(|id| {
            let view = read_or_fault(tracker.ruleset(repo, *id), fault)?;
            Some(Ruleset {
                name: view.name,
                current_user_can_bypass: view.current_user_can_bypass,
            })
        })
        .collect()
}

pub(in crate::factory) fn standing(
    pull: &PullToMerge,
    repo: &str,
    default: Option<&str>,
    identity: &FactoryIdentity,
) -> Standing {
    let own = pull
        .author
        .as_ref()
        .is_some_and(|author| identity.is_factory(&author.login, author.typename.as_deref()));
    let same_repo = pull
        .head_repo
        .as_deref()
        .is_some_and(|head| head.eq_ignore_ascii_case(repo));
    Standing {
        own: Some(own),
        open: Some(pull.open),
        draft: Some(pull.draft),
        same_repo: Some(same_repo),
        targets_default: default.map(|branch| pull.base_ref == branch),
    }
}

pub(in crate::factory) fn read_or_fault<T>(
    read: Result<T, TrackerError>,
    fault: &mut Option<TrackerError>,
) -> Option<T> {
    read.map_err(|error| {
        fault.get_or_insert(error);
    })
    .ok()
}

pub(in crate::factory) struct Of<'a> {
    pub(in crate::factory) repo: &'a str,
    pub(in crate::factory) pr: u64,
    pub(in crate::factory) head: &'a str,
    pub(in crate::factory) branch: &'a str,
    pub(in crate::factory) within: bool,
}

pub(in crate::factory) fn checks<G: CodeHost + ?Sized>(
    tracker: &G,
    of: &Of<'_>,
    names: &[String],
    fault: &mut Option<TrackerError>,
) -> Option<Vec<RequiredCheck>> {
    if names.is_empty() {
        return Some(Vec::new());
    }
    let found = read_or_fault(tracker.actions_checks(of.repo, of.head, names), fault)?;
    let from = read_or_fault(tracker.pull_head(of.repo, of.pr), fault);
    let red = found.iter().any(|check| check.state == CheckState::Failed);
    if from.is_none() && !red {
        return None;
    }
    let mut checks = Vec::new();
    for check in found {
        checks.push(bound(tracker, of, from.as_ref(), check, fault));
    }
    Some(checks)
}

fn bound<G: CodeHost + ?Sized>(
    tracker: &G,
    of: &Of<'_>,
    from: Option<&PullHead>,
    check: CheckStatus,
    fault: &mut Option<TrackerError>,
) -> RequiredCheck {
    let state = match check.state {
        CheckState::Passed => Some(council::CheckState::Green),
        CheckState::Failed => Some(council::CheckState::Red),
        CheckState::Pending => Some(council::CheckState::Pending {
            within_checks_minutes: of.within,
        }),
        CheckState::Missing => None,
    };
    let run = check
        .url
        .as_deref()
        .map(|url| tracker.workflow_run(of.repo, url));
    let (state, bound) = match run {
        None => (state, false),
        Some(Err(_)) if state == Some(council::CheckState::Red) => (state, false),
        Some(Err(error)) => {
            fault.get_or_insert(error);
            (None, false)
        }
        Some(Ok(run)) => (state, from.is_some_and(|from| of.ran(&run, from))),
    };
    RequiredCheck {
        name: check.name,
        state,
        bound,
        branch_gone: from.is_some_and(|from| from.gone),
    }
}

impl Of<'_> {
    fn ran(&self, run: &read::WorkflowRun, from: &PullHead) -> bool {
        run.event == "pull_request"
            && run.head_sha.eq_ignore_ascii_case(self.head)
            && !from.retargeted
            && !from.shared
            && !from.gone
            && run.head_branch.as_deref() == Some(from.branch.as_str())
            && run
                .head_repo
                .as_deref()
                .is_some_and(|repo| repo.eq_ignore_ascii_case(self.repo))
            && run
                .pulls
                .iter()
                .any(|pull| pull.number == self.pr && pull.base_ref == self.branch)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[allow(clippy::module_inception)]
mod merging {
    use crate::factory::config::Review;
    use foundry_proto::factory::{CouncilSettleRecord, ProjectFactory};

    use super::*;
    use crate::factory::council::{MERGE_LOST, Risk};
    use crate::factory::github::fake::{Op, SQUASHED_AS};
    use crate::factory::github::read::{
        Actor, BranchRules, ChecksRule, LatestReview, ReviewState, RulesetView, RunPull,
        WorkflowRun,
    };
    use crate::factory::github::{NoPoster, TrackerError};
    use crate::factory::ledger::events::{Event, names};
    use crate::factory::ledger::steps::{QueueJoinedBy, ReadResult, Ruled, Ruling};
    use crate::factory::runs::activity::merge_note;
    use crate::factory::runs::gating::GateStep;
    use crate::factory::runs::gating::tests::council::{
        BOT, Flow, NEXT, begin, done_with, passed, poster, tracker, verdict,
    };
    use crate::factory::runs::gating::tests::{BASE_TIP, BRANCH, HEAD, machine};
    use crate::factory::runs::testing::{LOGIN, REPO, project_id, run_id};
    use foundry_proto::settings::SharedSettings;

    const PR: u64 = 12;
    const RULESET: u64 = 7;
    const LINT: &str = "https://github.com/rawphp/softfac/actions/runs/1/job/1";
    const TEST: &str = "https://github.com/rawphp/softfac/actions/runs/2/job/2";
    const CONFIG: &str = "factory:\n  instructors: [foundry-director]\n  base: main\n  provision: []\n  gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  gate_in_ci: true\n  required_checks: [lint, test]\n  review: council\n  autonomy: merge\n";
    const COMMENT: &str = "The factory merged this pull request as 5151515151515151515151515151515151515151. To undo it, run `git revert 5151515151515151515151515151515151515151`.";
    const LATER: Next = Next::Later(None);

    trait AtReady {
        fn step(&self) -> Next;
        fn merges(&self) -> Vec<String>;
        fn merge_steps(&self) -> Vec<String>;
        fn note(&self) -> Option<String>;
        fn undo_comments(&self) -> Vec<String>;
        fn on_file(&self, text: &str);
        fn checks(&self, states: [(&str, CheckState, Option<&str>); 2]);
        fn bypass(&self, says: Option<&str>);
        fn mergeable(&self, says: read::Mergeable);
        fn wrote(&self, step: &Step);
        fn sent(&self);
    }

    impl AtReady for Flow {
        fn step(&self) -> Next {
            advance(
                &self.rig.ctx(),
                &self.run,
                &self.rig.events(&self.run),
                &|| Ok(Arc::new(self.settings.clone())),
                machine(),
            )
            .unwrap()
        }

        fn merges(&self) -> Vec<String> {
            self.rig
                .fake
                .calls()
                .into_iter()
                .filter(|(op, _)| *op == Op::SquashMerge)
                .map(|(_, what)| what)
                .collect()
        }

        fn merge_steps(&self) -> Vec<String> {
            self.steps()
                .into_iter()
                .filter(|step| step.starts_with("merge-"))
                .collect()
        }

        fn note(&self) -> Option<String> {
            merge_note(&self.rig.events(&self.run))
        }

        fn undo_comments(&self) -> Vec<String> {
            self.rig
                .fake
                .comments_on(REPO, PR)
                .into_iter()
                .map(|comment| comment.body)
                .filter(|body| body.contains("foundry-merged"))
                .collect()
        }

        fn on_file(&self, text: &str) {
            self.rig
                .fake
                .put_file(REPO, ".dw/config.yml", BASE_TIP, text);
        }

        fn checks(&self, states: [(&str, CheckState, Option<&str>); 2]) {
            let checks = states
                .into_iter()
                .map(|(name, state, url)| CheckStatus {
                    name: name.into(),
                    state,
                    conclusion: String::new(),
                    url: url.map(str::to_owned),
                })
                .collect();
            self.rig.fake.put_actions_checks(REPO, HEAD, checks);
        }

        fn bypass(&self, says: Option<&str>) {
            self.rig.fake.put_ruleset(
                REPO,
                RULESET,
                RulesetView {
                    name: "main".into(),
                    current_user_can_bypass: says.map(str::to_owned),
                },
            );
        }

        fn mergeable(&self, says: read::Mergeable) {
            let mut pull = self
                .rig
                .fake
                .pull_request(REPO, PR)
                .unwrap()
                .expect("the pull request is there");
            pull.mergeable = says;
            self.rig.fake.set_pull(REPO, pull);
        }

        fn wrote(&self, step: &Step) {
            self.rig.step(&self.run, &step.to_string());
        }

        fn sent(&self) {
            self.wrote(&Step::MergeSent { head: HEAD.into() });
        }
    }

    fn ours() -> WorkflowRun {
        WorkflowRun {
            event: "pull_request".into(),
            head_sha: HEAD.into(),
            pulls: vec![RunPull {
                number: PR,
                base_ref: "main".into(),
            }],
            head_branch: Some(BRANCH.into()),
            head_repo: Some(REPO.into()),
        }
    }

    fn allowed(mut flow: Flow) -> Flow {
        flow.rig.config.autonomy = Autonomy::Merge;
        flow.on_file(CONFIG);
        flow.rig.fake.put_branch_rules(
            REPO,
            "main",
            BranchRules {
                rulesets: vec![RULESET],
                checks: vec![ChecksRule {
                    ruleset: RULESET,
                    contexts: vec!["test".into()],
                    strict: true,
                }],
            },
        );
        flow.bypass(Some("never"));
        flow.rig.fake.put_workflow_run(REPO, LINT, ours());
        flow.rig.fake.put_workflow_run(REPO, TEST, ours());
        flow.checks([
            ("lint", CheckState::Passed, Some(LINT)),
            ("test", CheckState::Passed, Some(TEST)),
        ]);
        flow.settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                on: true,
                ..ProjectFactory::default()
            },
        );
        flow
    }

    fn ready() -> Flow {
        let mut flow = begin(Review::Council);
        assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
        allowed(flow)
    }

    fn each(run: impl Fn(Flow)) {
        for paused in [false, true] {
            let mut flow = ready();
            flow.rig.settings.director.paused = paused;
            run(flow);
        }
    }

    fn held_for(condition: usize, flow: &Flow, words: &str) {
        let said = format!("Not merged by the factory: {words}");
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.merge_steps(),
            [format!("merge-held {HEAD} {condition} {said}")]
        );
        assert_eq!(flow.note(), Some(said));
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merge_steps().len(), 1);
        assert!(flow.merges().is_empty());
    }

    fn factory() -> Actor {
        Actor {
            typename: Some("User".into()),
            login: LOGIN.into(),
        }
    }

    #[test]
    fn a_clean_pass_sends_one_squash_merge_of_the_head() {
        each(|flow| {
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges(), [format!("{PR} {HEAD} * Make it faster")]);
            assert_eq!(
                flow.merge_steps(),
                [
                    format!("merge-sent {HEAD}"),
                    format!("merge-recorded {HEAD} {SQUASHED_AS}"),
                    format!("merge-commented {HEAD}"),
                ]
            );
            assert_eq!(flow.note(), None);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges().len(), 1);
            assert_eq!(flow.undo_comments().len(), 1);
        });
    }

    #[test]
    fn the_review_threads_are_read_with_the_projects_own_app() {
        for bot in [None, Some(BOT.to_owned())] {
            let mut flow = ready();
            flow.rig.project.bot.clone_from(&bot);
            assert_eq!(flow.step(), LATER);
            let read = flow.rig.fake.review_bots();
            let own: Vec<String> = bot.into_iter().collect();
            assert!(!read.is_empty());
            assert!(read.iter().all(|bots| *bots == own), "{read:?}");
        }
    }

    #[test]
    fn a_pass_on_the_second_turn_is_left_to_a_person() {
        for paused in [false, true] {
            let mut flow = begin(Review::Council);
            flow.sent_back(&["c1"]);
            flow.pushes(NEXT);
            let clean = done_with(
                std::array::from_fn(|_| verdict(true, Vec::new(), &[])),
                false,
            );
            assert_eq!(flow.reviewed(clean), GateStep::Passed { pr: PR });
            let mut flow = allowed(flow);
            flow.rig.settings.director.paused = paused;
            assert_eq!(flow.step(), LATER);
            assert_eq!(
                flow.note().as_deref(),
                Some(
                    "Not merged by the factory: the council passed on its second turn, not its first."
                )
            );
            assert!(flow.merges().is_empty());
            assert_eq!(flow.count("merge-held "), 1);
        }
    }

    #[test]
    fn a_protected_path_is_left_to_a_person() {
        each(|flow| {
            flow.on_file(&format!("{CONFIG}  merge:\n    protected: [\"src\"]\n"));
            held_for(
                5,
                &flow,
                "the change touches the protected path src/lib.rs.",
            );
        });
    }

    #[test]
    fn a_ruleset_the_login_can_bypass_is_left_to_a_person() {
        each(|flow| {
            flow.bypass(Some("always"));
            held_for(
                8,
                &flow,
                "the ruleset main can be bypassed by the merging login.",
            );
        });
    }

    #[test]
    fn a_restart_after_the_send_never_sends_again() {
        each(|flow| {
            flow.sent();
            assert_eq!(flow.step(), Next::Held(None));
            assert_eq!(
                flow.merge_steps(),
                [
                    format!("merge-sent {HEAD}"),
                    format!("merge-held {HEAD} lost")
                ]
            );
            assert_eq!(flow.note().as_deref(), Some(MERGE_LOST));
            assert_eq!(flow.step(), LATER);
            assert!(flow.merges().is_empty());
        });
        each(|flow| {
            flow.sent();
            flow.rig.fake.merged_by(REPO, PR, factory(), SQUASHED_AS);
            assert_eq!(flow.step(), Next::Held(None));
            assert_eq!(
                flow.merge_steps(),
                [
                    format!("merge-sent {HEAD}"),
                    format!("merge-recorded {HEAD} {SQUASHED_AS}")
                ]
            );
            assert!(flow.undo_comments().is_empty());
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.undo_comments().len(), 1);
            assert!(flow.merges().is_empty());
        });
    }

    #[test]
    fn a_merge_by_a_person_after_the_send_is_theirs() {
        let flow = ready();
        flow.sent();
        let person = Actor {
            typename: Some("User".into()),
            login: "tom".into(),
        };
        flow.rig.fake.merged_by(REPO, PR, person, SQUASHED_AS);
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merge_steps(), [format!("merge-sent {HEAD}")]);
        assert!(flow.undo_comments().is_empty());
    }

    #[test]
    fn a_merge_of_another_head_after_the_send_is_not_recorded() {
        let flow = ready();
        flow.sent();
        let mut pull = flow.rig.fake.pull_request(REPO, PR).unwrap().unwrap();
        pull.head_sha = NEXT.into();
        flow.rig.fake.set_pull(REPO, pull);
        flow.rig.fake.merged_by(REPO, PR, factory(), SQUASHED_AS);
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merge_steps(), [format!("merge-sent {HEAD}")]);
    }

    #[test]
    fn a_pull_request_that_cannot_be_read_after_the_send_is_read_again() {
        let flow = ready();
        flow.sent();
        flow.rig.fake.fail(Op::PullToMerge, 1);
        let Next::Held(Some(said)) = flow.step() else {
            panic!("the run went on to the feedback step");
        };
        assert!(
            said.starts_with(
                "error: the pull request could not be read after its merge was sent: "
            ),
            "{said}"
        );
        assert_eq!(flow.merge_steps().len(), 1);
        assert_eq!(flow.step(), Next::Held(None));
        assert_eq!(flow.count("merge-held "), 1);
        assert!(flow.merges().is_empty());
    }

    #[test]
    fn an_answer_that_is_lost_is_looked_up_on_the_next_pass() {
        let flow = ready();
        flow.rig.fake.lose(Op::SquashMerge, 1);
        let Next::Held(Some(said)) = flow.step() else {
            panic!("the run went on to the feedback step");
        };
        assert!(
            said.starts_with("error: the answer to the merge was lost: "),
            "{said}"
        );
        assert_eq!(flow.merge_steps(), [format!("merge-sent {HEAD}")]);
        assert_eq!(flow.step(), Next::Held(None));
        assert!(flow.has(&format!("merge-recorded {HEAD} {SQUASHED_AS}")));
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.undo_comments().len(), 1);
        assert_eq!(flow.merges().len(), 1);
    }

    #[test]
    fn a_send_that_never_arrived_is_not_sent_again() {
        let flow = ready();
        flow.rig.fake.fail(Op::SquashMerge, 1);
        assert!(matches!(flow.step(), Next::Held(Some(_))));
        assert_eq!(flow.step(), Next::Held(None));
        assert!(flow.has(&format!("merge-held {HEAD} lost")));
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merges().len(), 1);
    }

    #[test]
    fn a_refusal_holds_the_head_with_what_github_said() {
        let flow = ready();
        flow.rig
            .fake
            .refuse_merge(REPO, PR, "Required status check \"test\" is expected.");
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.merge_steps()[1..],
            [format!(
                "merge-held {HEAD} refused Required status check \"test\" is expected."
            )]
        );
        assert_eq!(
            flow.note().as_deref(),
            Some(
                "Not merged by the factory: GitHub refused the merge: Required status check \"test\" is expected."
            )
        );
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merges().len(), 1);
    }

    #[test]
    fn a_squash_message_that_cannot_be_read_sends_nothing_and_is_read_again() {
        let flow = ready();
        flow.rig.fake.fail(Op::SquashMessage, 1);
        let Next::Later(Some(said)) = flow.step() else {
            panic!("the failure was not noted");
        };
        assert!(
            said.starts_with(
                "error: the squash message could not be read, so nothing was merged: "
            ),
            "{said}"
        );
        assert!(flow.merge_steps().is_empty());
        assert!(flow.merges().is_empty());
        flow.rig.clock.advance(PR_EVERY);
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merges().len(), 1);
    }

    #[test]
    fn it_writes_nothing_before_ready_for_merge_or_without_the_merge_setting() {
        let mut flow = begin(Review::Council);
        flow.started();
        let flow = allowed(flow);
        let before = flow.rig.fake.calls().len();
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.rig.fake.calls().len(), before);
        assert!(flow.merge_steps().is_empty());

        let mut flow = ready();
        flow.rig.config.autonomy = Autonomy::Pr;
        let before = flow.rig.fake.calls().len();
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.rig.fake.calls().len(), before);
        assert!(flow.merge_steps().is_empty());
        assert_eq!(flow.note(), None);
    }

    #[test]
    fn a_gate_review_pass_is_never_merged() {
        let flow = begin(Review::Off);
        assert_eq!(flow.go(), GateStep::Passed { pr: PR });
        let flow = allowed(flow);
        assert_eq!(flow.step(), LATER);
        assert!(flow.merge_steps().is_empty());
        assert!(flow.merges().is_empty());
    }

    #[test]
    fn a_default_branch_that_no_longer_says_merge_is_left_alone() {
        let flow = ready();
        flow.on_file(&CONFIG.replace("autonomy: merge", "autonomy: pr"));
        assert_eq!(flow.step(), LATER);
        assert!(flow.merge_steps().is_empty());
        assert!(flow.merges().is_empty());
    }

    #[test]
    fn a_moved_head_or_a_red_check_is_left_to_the_gate() {
        let flow = ready();
        let mut pull = flow.rig.fake.pull_request(REPO, PR).unwrap().unwrap();
        pull.head_sha = NEXT.into();
        flow.rig.fake.set_pull(REPO, pull);
        assert_eq!(flow.step(), LATER);
        assert!(flow.merge_steps().is_empty());

        for url in [None, Some(LINT), Some("https://github.com/gone")] {
            let flow = ready();
            flow.checks([
                ("lint", CheckState::Failed, url),
                ("test", CheckState::Passed, Some(TEST)),
            ]);
            assert_eq!(flow.step(), LATER);
            assert!(flow.merge_steps().is_empty(), "{url:?}");
            assert!(flow.merges().is_empty());
        }
    }

    #[test]
    fn a_wait_is_written_once_and_again_when_it_changes() {
        let mut flow = ready();
        flow.rig.settings.fleet.paused = true;
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.merge_steps(),
            [format!("merge-waiting {HEAD} the factory pause")]
        );
        assert_eq!(
            flow.note().as_deref(),
            Some("The factory will merge this once the factory pause clears.")
        );
        flow.rig.settings.fleet.paused = false;
        flow.settings
            .project_factory
            .get_mut(&project_id())
            .unwrap()
            .on = false;
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.note().as_deref(),
            Some("The factory will merge this once the project's Factory switch clears.")
        );
        flow.settings.project_factory.clear();
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.count("merge-waiting "), 2);
        flow.settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                on: true,
                ..ProjectFactory::default()
            },
        );
        flow.settings.paused.insert(machine());
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.note().as_deref(),
            Some("The factory will merge this once the pause on this machine clears.")
        );
        assert!(flow.merges().is_empty());
        flow.settings.paused.clear();
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merges().len(), 1);
        assert_eq!(flow.count("merge-waiting "), 3);
    }

    #[test]
    fn a_pending_check_waits_while_its_minutes_last() {
        let mut flow = ready();
        flow.checks([
            ("lint", CheckState::Passed, Some(LINT)),
            ("test", CheckState::Pending, Some(TEST)),
        ]);
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.note().as_deref(),
            Some("The factory will merge this once the required check test clears.")
        );
        flow.rig.config.limits.checks_minutes = 0;
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.note().as_deref(),
            Some("Not merged by the factory: the required check test did not finish in time.")
        );
        assert!(flow.merges().is_empty());
    }

    #[test]
    fn a_mergeability_github_does_not_know_is_read_three_times() {
        let flow = ready();
        flow.mergeable(read::Mergeable::Unknown);
        for _ in 0..3 {
            assert_eq!(flow.step(), LATER);
            assert_eq!(
                flow.note().as_deref(),
                Some("The factory will merge this once GitHub's mergeability check clears.")
            );
        }
        let unknown = format!("merge-unknown {HEAD}");
        assert_eq!(
            flow.merge_steps(),
            [
                format!("merge-waiting {HEAD} GitHub's mergeability check"),
                unknown.clone(),
                unknown.clone(),
                unknown,
            ]
        );
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.note().as_deref(),
            Some(
                "Not merged by the factory: GitHub did not say the pull request is mergeable after three reads."
            )
        );
        flow.mergeable(read::Mergeable::Mergeable);
        assert_eq!(flow.step(), LATER);
        assert!(flow.merges().is_empty());
    }

    #[test]
    fn every_other_condition_that_fails_holds_the_head() {
        type Change = Box<dyn Fn(&mut Flow)>;
        let run = |change: fn(&mut WorkflowRun)| -> Change {
            Box::new(move |flow| {
                let mut run = ours();
                change(&mut run);
                flow.rig.fake.put_workflow_run(REPO, LINT, run);
            })
        };
        let rules = |change: fn(&mut BranchRules)| -> Change {
            Box::new(move |flow| {
                let mut rules = BranchRules {
                    rulesets: vec![RULESET],
                    checks: vec![ChecksRule {
                        ruleset: RULESET,
                        contexts: vec!["test".into()],
                        strict: true,
                    }],
                };
                change(&mut rules);
                flow.rig.fake.put_branch_rules(REPO, "main", rules);
            })
        };
        let review = |state: ReviewState| -> Change {
            Box::new(move |flow| flow.rig.fake.put_review_state(REPO, PR, state.clone()))
        };
        let fails = |op: Op| -> Change { Box::new(move |flow| flow.rig.fake.fail(op, 1)) };
        let from = |retargeted: bool, shared: bool, gone: bool| -> Change {
            Box::new(move |flow| {
                let head = PullHead {
                    branch: BRANCH.into(),
                    retargeted,
                    shared,
                    gone,
                };
                flow.rig.fake.put_pull_head(REPO, PR, head);
            })
        };
        let pull = |change: fn(&mut read::PullRequest)| -> Change {
            Box::new(move |flow| {
                let mut pull = flow.rig.fake.pull_request(REPO, PR).unwrap().unwrap();
                change(&mut pull);
                flow.rig.fake.set_pull(REPO, pull);
            })
        };
        const UNBOUND: &str =
            "the required check lint is not from a workflow run of this pull request.";
        const ALL_UNBOUND: &str =
            "the required check test is not from a workflow run of this pull request.";
        const NO_RULES: &str =
            "the default branch has no ruleset requiring checks and up-to-date branches.";
        let cases: Vec<(usize, &str, Change)> = vec![
            (3, UNBOUND, run(|run| run.event = "push".into())),
            (3, UNBOUND, run(|run| run.head_sha = NEXT.into())),
            (3, UNBOUND, run(|run| run.pulls[0].number = 13)),
            (3, UNBOUND, run(|run| run.pulls[0].base_ref = "next".into())),
            (3, UNBOUND, run(|run| run.pulls.clear())),
            (
                3,
                UNBOUND,
                run(|run| run.head_branch = Some("other".into())),
            ),
            (3, UNBOUND, run(|run| run.head_branch = None)),
            (
                3,
                UNBOUND,
                run(|run| run.head_repo = Some("other/repo".into())),
            ),
            (3, UNBOUND, run(|run| run.head_repo = None)),
            (3, ALL_UNBOUND, from(true, false, false)),
            (3, ALL_UNBOUND, from(false, true, false)),
            (
                3,
                "the pull request's branch was deleted, so GitHub can no longer show that the \
                 required check test ran on it.",
                from(false, false, true),
            ),
            (
                3,
                "the required checks could not be read.",
                fails(Op::PullHead),
            ),
            (
                3,
                UNBOUND,
                Box::new(|flow| {
                    flow.checks([
                        ("lint", CheckState::Passed, None),
                        ("test", CheckState::Passed, Some(TEST)),
                    ]);
                }),
            ),
            (
                3,
                "the required check lint could not be read.",
                Box::new(|flow| {
                    flow.checks([
                        ("lint", CheckState::Passed, Some("https://github.com/gone")),
                        ("test", CheckState::Passed, Some(TEST)),
                    ]);
                }),
            ),
            (
                3,
                "the required check lint could not be read.",
                Box::new(|flow| {
                    flow.checks([
                        ("lint", CheckState::Missing, None),
                        ("test", CheckState::Passed, Some(TEST)),
                    ]);
                }),
            ),
            (
                3,
                "the required checks could not be read.",
                fails(Op::ActionsChecks),
            ),
            (
                4,
                "the pull request's findings could not be read.",
                fails(Op::TypedComments),
            ),
            (
                3,
                "no required check is set for the default branch.",
                Box::new(|flow| {
                    flow.rig.config.required_checks.clear();
                    flow.rig
                        .fake
                        .put_branch_rules(REPO, "main", BranchRules::default());
                }),
            ),
            (
                5,
                "the change's file list could not be read.",
                fails(Op::FileAt),
            ),
            (
                6,
                "the change is 4 lines, over the limit of 3.",
                Box::new(|flow| flow.on_file(&format!("{CONFIG}  merge:\n    max_lines: 3\n"))),
            ),
            (
                7,
                "the pull request is not the factory's own.",
                Box::new(|flow| {
                    flow.rig.fake.set_pull_author(
                        REPO,
                        PR,
                        Actor {
                            typename: Some("User".into()),
                            login: "tom".into(),
                        },
                    );
                }),
            ),
            (
                7,
                "the pull request is closed.",
                pull(|pull| pull.open = false),
            ),
            (
                7,
                "the pull request is a draft.",
                pull(|pull| pull.is_draft = true),
            ),
            (
                7,
                "the pull request comes from another repository.",
                pull(|pull| pull.cross_repository = true),
            ),
            (
                7,
                "the pull request does not target the default branch.",
                pull(|pull| pull.base_ref = "next".into()),
            ),
            (
                7,
                "the pull request could not be read.",
                fails(Op::PullToMerge),
            ),
            (
                8,
                "the default branch moved after the review.",
                Box::new(|flow| {
                    flow.rig.fake.set_tip(REPO, "main", NEXT);
                    flow.rig.fake.put_file(REPO, ".dw/config.yml", NEXT, CONFIG);
                }),
            ),
            (8, NO_RULES, rules(|rules| rules.checks[0].strict = false)),
            (8, NO_RULES, rules(|rules| rules.checks[0].contexts.clear())),
            (
                8,
                "the ruleset main does not say whether the merging login can bypass it.",
                Box::new(|flow| flow.bypass(None)),
            ),
            (
                8,
                "the rulesets could not be read.",
                rules(|rules| rules.rulesets.push(99)),
            ),
            (
                9,
                "GitHub reports a merge conflict.",
                pull(|pull| pull.mergeable = read::Mergeable::Conflicting),
            ),
            (
                10,
                "the pull request has an unresolved review thread.",
                review(ReviewState {
                    threads: vec![true, false],
                    reviews: Vec::new(),
                }),
            ),
            (
                10,
                "a review requests changes.",
                review(ReviewState {
                    threads: vec![true],
                    reviews: vec![LatestReview {
                        reviewer: Some("tom".into()),
                        state: "CHANGES_REQUESTED".into(),
                    }],
                }),
            ),
            (
                10,
                "the pull request's review threads could not be read.",
                fails(Op::ReviewState),
            ),
        ];
        for (condition, words, change) in cases {
            let mut flow = ready();
            change(&mut flow);
            held_for(condition, &flow, words);
        }
    }

    #[test]
    fn a_failed_read_of_the_default_branch_or_its_rules_holds_the_head() {
        for op in [Op::DefaultBranch, Op::BranchTip, Op::BranchRules] {
            let flow = ready();
            flow.rig.fake.fail(op, 1);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.count("merge-held "), 1, "{op:?}");
            assert!(flow.merges().is_empty(), "{op:?}");
        }
    }

    #[test]
    fn the_facts_are_read_again_just_before_the_send() {
        let flow = ready();
        let seeded = flow.rig.fake.calls().len();
        assert_eq!(flow.step(), LATER);
        let reads = |op: Op| {
            flow.rig.fake.calls()[seeded..]
                .iter()
                .filter(|(seen, _)| *seen == op)
                .count()
        };
        for op in [Op::ReviewState, Op::BranchRules, Op::DefaultBranch] {
            assert_eq!(reads(op), 2, "{op:?}");
        }
        assert_eq!(reads(Op::Ruleset), 2);

        let calls = flow.rig.fake.calls();
        let mut threads = (seeded..calls.len()).filter(|at| calls[*at].0 == Op::ReviewState);
        let second = threads.nth(1).unwrap();
        let flow = ready();
        assert_eq!(flow.rig.fake.calls().len(), seeded);
        flow.rig.fake.fail_at(second, false);
        assert_eq!(flow.step(), LATER);
        assert_eq!(
            flow.note().as_deref(),
            Some("Not merged by the factory: the pull request's review threads could not be read.")
        );
        assert_eq!(flow.count("merge-held "), 1);
        assert!(flow.merges().is_empty());
    }

    #[test]
    fn a_finding_a_person_or_a_ruling_settled_is_left_to_a_person() {
        const SETTLED: &str = "Not merged by the factory: a finding on this pull request was settled by a person or a ruling.";
        let flow = ready();
        flow.wrote(&Step::RulingSaved {
            k: 1,
            comment: Some("1".into()),
            rulings: vec![Ruling {
                id: "c1".into(),
                ruling: Ruled::Wrong,
                reason: "not a bug".into(),
            }],
        });
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.note().as_deref(), Some(SETTLED));
        assert!(flow.merges().is_empty());

        let flow = ready();
        flow.wrote(&Step::RulingSaved {
            k: 1,
            comment: Some("1".into()),
            rulings: vec![Ruling {
                id: "c1".into(),
                ruling: Ruled::Stands,
                reason: "a bug".into(),
            }],
        });
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.merges().len(), 1);

        let mut flow = begin(Review::Council);
        flow.sent_back(&["c1"]);
        let at = flow.after_now();
        flow.says("tom", "User", at, "settle c1: that is intended");
        assert_eq!(settled_after_the_next_pass(flow), Some(true));

        let mut flow = begin(Review::Council);
        flow.sent_back(&["c1"]);
        let settle = CouncilSettleRecord {
            run: flow.run.clone(),
            repo: REPO.into(),
            pr: PR,
            finding: "c1".into(),
            reason: "that is intended".into(),
            ms: 0,
        };
        assert_eq!(flow.rig.ledger.settle_council(&[settle]).unwrap(), 1);
        assert_eq!(settled_after_the_next_pass(flow), Some(true));

        let mut flow = begin(Review::Council);
        flow.sent_back(&["c1"]);
        assert_eq!(settled_after_the_next_pass(flow), Some(false));
    }

    fn settled_after_the_next_pass(mut flow: Flow) -> Option<bool> {
        flow.pushes(NEXT);
        assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
        let flow = allowed(flow);
        let events = flow.rig.events(&flow.run);
        let ctx = flow.rig.ctx();
        let settings = || Ok(Arc::new(flow.settings.clone()));
        let merging = Merging {
            ctx: &ctx,
            run: &flow.run,
            events: &events,
            settings: &settings,
            me: machine(),
            pass: gating::council_pass(&events).unwrap(),
            pr: PR,
        };
        merging.settled().unwrap()
    }

    #[test]
    fn the_comment_says_how_to_undo_the_merge_and_ends_with_its_marker() {
        let flow = ready();
        flow.step();
        let comments = flow.undo_comments();
        assert_eq!(comments.len(), 1);
        let (text, marker) = comments[0].rsplit_once('\n').unwrap();
        assert_eq!(text.trim_end(), COMMENT);
        assert_eq!(marker, format!("<!-- foundry-merged 8-1 {SQUASHED_AS} -->"));
        let by = &flow.rig.fake.comments_on(REPO, PR);
        assert!(
            by.iter()
                .any(|comment| comment.body.contains("foundry-merged")
                    && comment.author.as_deref() == Some(BOT))
        );
    }

    #[test]
    fn a_comment_already_there_is_not_posted_twice() {
        let flow = ready();
        flow.rig.fake.lose(Op::CouncilPost, 1);
        assert!(matches!(flow.step(), Next::Held(Some(_))));
        assert_eq!(flow.undo_comments().len(), 1);
        assert_eq!(flow.step(), LATER);
        assert_eq!(flow.undo_comments().len(), 1);
        assert!(flow.has(&format!("merge-commented {HEAD}")));
        assert_eq!(flow.merges().len(), 1);
    }

    #[test]
    fn a_comment_that_cannot_be_posted_is_given_up_after_the_unseen_passes() {
        let mut flow = ready();
        flow.rig.tracker = tracker(
            &flow.rig.fake,
            std::sync::Arc::new(|| {
                Err(NoPoster::Later(TrackerError::Timeout {
                    command: "gh".into(),
                    seconds: 30,
                }))
            }),
        );
        for _ in 1..UNSEEN_PASSES {
            let Next::Held(Some(said)) = flow.step() else {
                panic!("the run ended before its comment was tried again");
            };
            assert!(
                said.starts_with("error: the merge comment was not posted: "),
                "{said}"
            );
        }
        assert!(matches!(flow.step(), Next::Later(Some(_))));
        assert_eq!(flow.step(), LATER);
        assert!(!flow.has("merge-commented "));
        assert_eq!(flow.merges().len(), 1);
        flow.rig.tracker = tracker(&flow.rig.fake, poster());
        assert_eq!(flow.step(), LATER);
        assert!(flow.undo_comments().is_empty());
    }

    #[test]
    fn a_comment_that_fails_once_is_posted_on_the_next_pass() {
        for op in [Op::CouncilPost, Op::CouncilMarked] {
            let flow = ready();
            flow.rig.fake.fail(op, 1);
            assert!(matches!(flow.step(), Next::Held(Some(_))), "{op:?}");
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.undo_comments().len(), 1, "{op:?}");
            assert_eq!(flow.merges().len(), 1);
        }
    }

    #[test]
    fn the_note_is_the_newest_step_of_the_pass_head() {
        let flow = ready();
        let other = Step::MergeHeld {
            head: NEXT.into(),
            held: MergeHeld::Lost,
        };
        flow.wrote(&other);
        assert_eq!(flow.note(), None);
        flow.wrote(&Step::MergeWaiting {
            head: HEAD.into(),
            wait: "the factory pause".into(),
        });
        flow.wrote(&Step::MergeUnknown { head: HEAD.into() });
        flow.wrote(&other);
        assert_eq!(
            flow.note().as_deref(),
            Some("The factory will merge this once the factory pause clears.")
        );
        flow.sent();
        assert_eq!(flow.note(), None);
    }

    #[test]
    fn the_built_on_vims_and_ci_facts_come_from_the_run() {
        assert!(BRANCH.starts_with("fac/"));
        let flow = ready();
        let events = flow.rig.events(&flow.run);
        let pass = gating::council_pass(&events).unwrap();
        assert!(pass.in_ci);
        assert_eq!(pass.head, HEAD);
        assert_eq!(pass.base, BASE_TIP);
        assert!(pass.end.clean);
    }
    mod criteria_that_need_a_person {
        use super::*;
        use crate::factory::lifecycle::State;
        use crate::factory::receipt::NeedsPerson;

        const ONE: &str = "1 acceptance criterion needs a person.";
        const UNREAD: &str = "the criteria that need a person could not be read.";

        fn listed(flow: &Flow, k: u32, criteria: &[&str]) {
            flow.wrote(&Step::GateReceiptNeedsPerson {
                k,
                items: criteria
                    .iter()
                    .map(|criterion| NeedsPerson {
                        criterion: (*criterion).into(),
                        what: "a person opens the page".into(),
                    })
                    .collect(),
            });
        }

        fn merges(flow: &Flow) {
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges(), [format!("{PR} {HEAD} * Make it faster")]);
        }

        #[test]
        fn a_head_with_one_is_held_and_no_merge_is_sent() {
            let flow = ready();
            listed(&flow, 1, &["It works."]);
            held_for(12, &flow, ONE);
        }

        #[test]
        fn a_head_with_several_says_how_many() {
            let flow = ready();
            listed(&flow, 1, &["It works.", "It is quick."]);
            held_for(12, &flow, "2 acceptance criteria need a person.");
        }

        #[test]
        fn a_passing_receipt_that_lists_none_merges() {
            let flow = ready();
            let steps = flow.steps();
            assert!(steps.iter().any(|step| step == "gate-receipt-passed 1"));
            assert!(!steps.iter().any(|step| step.contains("needs-person")));
            merges(&flow);
        }

        #[test]
        fn a_held_run_stays_at_ready_for_merge_and_a_person_merges_it() {
            let flow = ready();
            listed(&flow, 1, &["It works."]);
            held_for(12, &flow, ONE);
            let events = flow.rig.events(&flow.run);
            assert_eq!(read_progress(&events).state, Some(State::PrOpen));
            assert!(!read_progress(&events).finished);
            let person = Actor {
                typename: Some("User".into()),
                login: "tom".into(),
            };
            flow.rig.fake.merged_by(REPO, PR, person, SQUASHED_AS);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merge_steps().len(), 1);
            assert!(flow.merges().is_empty());
            assert!(flow.undo_comments().is_empty());
        }

        #[test]
        fn a_list_that_cannot_be_read_is_held() {
            for line in [
                "gate-receipt-needs-person 1 []",
                "gate-receipt-needs-person 1 [{\"criterion\":",
                "gate-receipt-needs-person",
            ] {
                let flow = ready();
                flow.rig.step(&flow.run, line);
                held_for(12, &flow, UNREAD);
            }
        }

        #[test]
        fn a_new_head_is_judged_on_its_own_receipt() {
            let mut flow = begin(Review::Council);
            flow.sent_back(&["c1"]);
            listed(&flow, 1, &["It works."]);
            flow.pushes(NEXT);
            assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
            let flow = allowed(flow);
            let events = flow.rig.events(&flow.run);
            let pass = gating::council_pass(&events).unwrap();
            assert_eq!(pass.head, NEXT);
            assert_eq!(pass.needs_person, Some(0));

            let k = flow
                .steps()
                .iter()
                .filter(|step| step.starts_with("gate-receipt-passed "))
                .filter_map(|step| step.rsplit(' ').next()?.parse().ok())
                .next_back()
                .unwrap();
            listed(&flow, k, &["It works.", "It is quick."]);
            let events = flow.rig.events(&flow.run);
            let pass = gating::council_pass(&events).unwrap();
            assert_eq!(pass.needs_person, Some(2));
        }
    }

    mod what_the_review_found {
        use super::*;

        fn calls(flow: &Flow) -> usize {
            flow.rig.fake.calls().len()
        }

        fn waits(flow: &Flow) {
            flow.rig.clock.advance(PR_EVERY);
        }

        fn found(flow: &Flow) -> bool {
            flow.steps()
                .iter()
                .any(|step| step.starts_with("feedback-read ") && step.ends_with(" found"))
        }

        fn left(flow: &Flow) -> bool {
            flow.rig.ctx().reads().merge_left(&flow.run)
        }

        #[test]
        fn a_closed_issue_stops_the_merge() {
            let flow = ready();
            flow.rig.fake.set_closed(REPO, 8, true);
            assert_eq!(flow.step(), LATER);
            assert!(flow.merges().is_empty());
            assert!(flow.merge_steps().is_empty());
            assert!(!found(&flow));
        }

        #[test]
        fn feedback_that_cannot_be_read_stops_the_merge_and_is_said() {
            for op in [Op::InstructorWrote, Op::Issue] {
                let flow = ready();
                flow.rig.fake.fail(op, 1);
                let Next::Later(Some(note)) = flow.step() else {
                    panic!("{op:?} was not said");
                };
                assert!(
                    note.starts_with(
                        "error: the instructors' feedback could not be read, so nothing was merged: "
                    ),
                    "{note}"
                );
                assert!(flow.merges().is_empty());
                assert!(flow.merge_steps().is_empty());

                waits(&flow);
                assert_eq!(flow.step(), LATER);
                assert_eq!(flow.merges().len(), 1);
            }
        }

        #[test]
        fn work_still_owed_to_the_builder_stops_the_merge() {
            let relaunching = Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["900".into()],
                left: vec![],
                message: "do not merge this".into(),
            };
            let step = |step: Step| Event::StepChanged {
                step: step.to_string(),
            };
            let found = Step::FeedbackRead {
                generation: 1,
                ms: 0,
                result: Some(ReadResult::Found),
            };
            let owed = [step(Step::ConflictsAsked), step(found), relaunching];
            for event in owed {
                let flow = ready();
                flow.rig.write(&flow.run, event);
                let before = calls(&flow);
                assert_eq!(flow.step(), LATER);
                assert_eq!(calls(&flow), before);
                assert!(flow.merges().is_empty());
                assert!(flow.merge_steps().is_empty());
                assert!(left(&flow));
            }
        }

        #[test]
        fn a_project_switched_off_with_its_record_kept_waits() {
            let mut flow = ready();
            let off = ProjectFactory {
                on: true,
                paused: true,
                ..ProjectFactory::default()
            };
            flow.settings.project_factory.insert(project_id(), off);
            assert_eq!(flow.step(), LATER);
            assert_eq!(
                flow.merge_steps(),
                [format!("merge-waiting {HEAD} the project's Factory switch")]
            );
            assert!(flow.merges().is_empty());
        }

        #[test]
        fn a_pause_set_while_the_step_reads_stops_the_send() {
            type Pause = fn(&mut SharedSettings);
            let pauses: [(Pause, &str); 3] = [
                (
                    |shared| shared.factory.get_or_insert_default().paused = true,
                    "the factory pause",
                ),
                (
                    |shared| {
                        for project in shared.project_factory.values_mut() {
                            project.paused = true;
                        }
                    },
                    "the project's Factory switch",
                ),
                (
                    |shared| {
                        shared.paused.insert(machine());
                    },
                    "the pause on this machine",
                ),
            ];
            for (pause, wait) in pauses {
                let flow = ready();
                let reads = std::cell::Cell::new(0);
                let settings = || {
                    reads.set(reads.get() + 1);
                    let mut shared = flow.settings.clone();
                    if reads.get() > 1 {
                        pause(&mut shared);
                    }
                    Ok(Arc::new(shared))
                };
                let events = flow.rig.events(&flow.run);
                let next = advance(&flow.rig.ctx(), &flow.run, &events, &settings, machine());
                assert_eq!(next.unwrap(), LATER);
                assert_eq!(flow.merge_steps(), [format!("merge-waiting {HEAD} {wait}")]);
                assert!(flow.merges().is_empty());
            }
        }

        #[test]
        fn a_pause_set_while_the_squash_message_is_read_stops_the_send() {
            let flow = ready();
            let asked = |op: Op| {
                flow.rig
                    .fake
                    .calls()
                    .iter()
                    .any(|(called, _)| *called == op)
            };
            let settings = || {
                let mut shared = flow.settings.clone();
                if asked(Op::SquashMessage) {
                    shared.factory.get_or_insert_default().paused = true;
                }
                Ok(Arc::new(shared))
            };
            let events = flow.rig.events(&flow.run);
            let next = advance(&flow.rig.ctx(), &flow.run, &events, &settings, machine());
            assert_eq!(next.unwrap(), LATER);
            assert!(asked(Op::SquashMessage));
            assert_eq!(
                flow.merge_steps(),
                [format!("merge-waiting {HEAD} the factory pause")]
            );
            assert!(flow.merges().is_empty());
        }

        #[test]
        fn a_squash_message_that_cannot_be_read_rests_the_merge_and_ends_the_wait() {
            let mut flow = ready();
            flow.rig.settings.fleet.paused = true;
            assert_eq!(flow.step(), LATER);
            assert!(!left(&flow));
            flow.rig.settings.fleet.paused = false;
            waits(&flow);
            flow.rig.fake.fail(Op::SquashMessage, 1);
            let Next::Later(Some(note)) = flow.step() else {
                panic!("the failed read was not said");
            };
            assert!(
                note.starts_with(
                    "error: the squash message could not be read, so nothing was merged: "
                ),
                "{note}"
            );
            assert!(left(&flow));
            let before = calls(&flow);
            assert_eq!(flow.step(), LATER);
            assert_eq!(calls(&flow), before);
            assert!(flow.merges().is_empty());

            waits(&flow);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges().len(), 1);
        }

        #[test]
        fn a_head_left_alone_then_held_shows_why_it_was_held() {
            let flow = ready();
            flow.rig.fake.fail(Op::InstructorWrote, 1);
            assert!(matches!(flow.step(), Next::Later(Some(_))));
            assert!(left(&flow));

            flow.rig.fake.fail(Op::ReviewState, 1);
            waits(&flow);
            assert_eq!(flow.step(), LATER);
            assert!(flow.has(&format!("merge-held {HEAD} 10 ")));
            assert!(!left(&flow));
        }

        #[test]
        fn a_pause_that_lasts_asks_github_nothing_until_the_next_look() {
            let mut flow = ready();
            flow.rig.settings.fleet.paused = true;
            assert_eq!(flow.step(), LATER);
            let before = calls(&flow);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.step(), LATER);
            assert_eq!(calls(&flow), before);
            waits(&flow);
            assert_eq!(flow.step(), LATER);
            assert!(calls(&flow) > before);
            assert_eq!(flow.merge_steps().len(), 1);
        }

        #[test]
        fn a_pending_check_is_the_only_thing_read_until_it_ends() {
            let flow = ready();
            flow.checks([
                ("lint", CheckState::Passed, Some(LINT)),
                ("test", CheckState::Pending, Some(TEST)),
            ]);
            assert_eq!(flow.step(), LATER);
            let before = calls(&flow);
            assert_eq!(flow.step(), LATER);
            let since: Vec<Op> = flow.rig.fake.calls()[before..]
                .iter()
                .map(|(op, _)| *op)
                .collect();
            assert_eq!(since, [Op::ActionsChecks]);
            flow.checks([
                ("lint", CheckState::Passed, Some(LINT)),
                ("test", CheckState::Passed, Some(TEST)),
            ]);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges().len(), 1);
        }

        #[test]
        fn a_head_that_moved_is_looked_at_again_only_after_a_while() {
            let flow = ready();
            let pull = flow.rig.fake.pull_request(REPO, PR).unwrap().unwrap();
            let mut moved = pull.clone();
            moved.head_sha = NEXT.into();
            flow.rig.fake.set_pull(REPO, moved);
            assert_eq!(flow.step(), LATER);
            flow.rig.fake.set_pull(REPO, pull);
            let before = calls(&flow);
            assert_eq!(flow.step(), LATER);
            assert_eq!(calls(&flow), before);
            assert!(flow.merges().is_empty());
            waits(&flow);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges().len(), 1);
        }

        #[test]
        fn a_wait_that_ended_without_a_merge_is_left() {
            type Change = fn(&Flow);
            let changes: [Change; 2] = [
                |flow| {
                    flow.checks([
                        ("lint", CheckState::Failed, Some(LINT)),
                        ("test", CheckState::Passed, Some(TEST)),
                    ]);
                },
                |flow| {
                    flow.on_file(&CONFIG.replace("autonomy: merge", "autonomy: pr"));
                },
            ];
            for change in changes {
                let mut flow = ready();
                flow.rig.settings.fleet.paused = true;
                assert_eq!(flow.step(), LATER);
                assert!(!left(&flow));
                change(&flow);
                waits(&flow);
                assert_eq!(flow.step(), LATER);
                assert!(left(&flow));
                assert_eq!(flow.merge_steps().len(), 1);
            }
        }

        #[test]
        fn a_medium_risk_from_a_seat_holds_the_head() {
            let mut flow = begin(Review::Council);
            let mut seats = std::array::from_fn(|_| verdict(true, Vec::new(), &[]));
            seats[1].risk = Some(Risk::Medium);
            let passed = flow.reviewed(done_with(seats, true));
            assert_eq!(passed, GateStep::Passed { pr: PR });
            held_for(2, &allowed(flow), "a seat rated the risk medium.");
        }

        #[test]
        fn a_run_built_on_vims_holds_the_head() {
            let flow = ready();
            let mut events = flow.rig.events(&flow.run);
            for event in &mut events {
                if event.event == names::CLAIMED {
                    event.data["machine"] = Target::Host(HostKind::Vims).to_string().into();
                }
            }
            held_with(3, &flow, &events, "the run was built on Vims.");
        }

        #[test]
        fn a_head_not_gated_in_ci_is_held() {
            let flow = ready();
            let mut events = flow.rig.events(&flow.run);
            events.retain(|event| {
                !step_text(event).is_some_and(|text| text.starts_with("ci-waiting "))
            });
            held_with(3, &flow, &events, "the run was not gated in CI.");
        }

        fn held_with(condition: usize, flow: &Flow, events: &[RunEvent], words: &str) {
            let settings = || Ok(Arc::new(flow.settings.clone()));
            let next = advance(&flow.rig.ctx(), &flow.run, events, &settings, machine());
            assert_eq!(next.unwrap(), LATER);
            let held = format!("merge-held {HEAD} {condition} Not merged by the factory: {words}");
            assert_eq!(flow.merge_steps(), [held]);
            assert!(flow.merges().is_empty());
        }

        #[test]
        fn a_ruling_in_an_earlier_run_on_the_pull_request_holds_the_head() {
            let flow = begin(Review::Council);
            flow.wrote(&Step::RulingSaved {
                k: 1,
                comment: Some("1".into()),
                rulings: vec![Ruling {
                    id: "c1".into(),
                    ruling: Ruled::Wrong,
                    reason: "not a bug".into(),
                }],
            });
            let mut flow = flow.second_run(HEAD);
            assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
            let flow = allowed(flow);
            assert!(!flow.has("ruling-saved "));
            let issue = flow
                .rig
                .ledger
                .issue_events(REPO, flow.run.issue())
                .unwrap();
            assert!(ruled(&issue, PR));
            assert!(!ruled(&issue, PR + 1));
            held_for(
                4,
                &flow,
                "a finding on this pull request was settled by a person or a ruling.",
            );
        }
    }

    mod while_the_queue_is_on {
        use super::*;
        use foundry_proto::factory::MergeQueue;

        fn queued(shared: &mut SharedSettings, mode: MergeQueue) {
            shared
                .project_factory
                .get_mut(&project_id())
                .unwrap()
                .merge_queue = mode;
        }

        fn does_nothing(flow: &Flow) {
            let (steps, calls) = (flow.steps(), flow.rig.fake.calls().len());
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.steps(), steps);
            assert_eq!(flow.rig.fake.calls().len(), calls, "GitHub is not asked");
        }

        #[test]
        fn a_clean_pass_is_left_whatever_the_autonomy() {
            for mode in [MergeQueue::Press, MergeQueue::Auto] {
                for autonomy in [Autonomy::Merge, Autonomy::Pr] {
                    let mut flow = ready();
                    flow.rig.config.autonomy = autonomy;
                    queued(&mut flow.settings, mode);
                    does_nothing(&flow);
                }
            }
        }

        #[test]
        fn a_merge_already_sent_or_recorded_is_left() {
            let mut sent = ready();
            sent.sent();
            queued(&mut sent.settings, MergeQueue::Auto);
            does_nothing(&sent);

            let mut recorded = ready();
            recorded.wrote(&Step::MergeRecorded {
                head: HEAD.into(),
                sha: SQUASHED_AS.into(),
            });
            queued(&mut recorded.settings, MergeQueue::Press);
            does_nothing(&recorded);
        }

        fn finishes(flow: &Flow) -> Next {
            next_step(
                &flow.rig.ctx(),
                &flow.run,
                &flow.rig.events(&flow.run),
                &|| Ok(Arc::new(flow.settings.clone())),
                machine(),
            )
            .unwrap()
        }

        fn each_with_the_queue_on(check: fn(Flow)) {
            for mode in [MergeQueue::Press, MergeQueue::Auto] {
                for autonomy in [Autonomy::Merge, Autonomy::Pr] {
                    let mut flow = ready();
                    flow.rig.config.autonomy = autonomy;
                    queued(&mut flow.settings, mode);
                    check(flow);
                }
            }
        }

        #[test]
        fn a_merge_sent_before_the_queue_was_on_is_still_recorded_and_commented_once() {
            each_with_the_queue_on(|flow| {
                flow.sent();
                flow.rig.fake.merged_by(REPO, PR, factory(), SQUASHED_AS);
                assert_eq!(finishes(&flow), Next::Held(None));
                assert_eq!(
                    flow.merge_steps(),
                    [
                        format!("merge-sent {HEAD}"),
                        format!("merge-recorded {HEAD} {SQUASHED_AS}")
                    ]
                );
                assert_eq!(finishes(&flow), LATER);
                assert_eq!(finishes(&flow), LATER);
                assert_eq!(flow.undo_comments().len(), 1);
                assert!(flow.merges().is_empty());
            });
        }

        fn joined() -> Step {
            Step::QueueJoined {
                head: HEAD.into(),
                by: QueueJoinedBy::Press,
            }
        }

        fn left() -> Step {
            Step::QueueLeft {
                head: HEAD.into(),
                why: "the queue is off".into(),
            }
        }

        #[test]
        fn a_merge_sent_after_the_queue_was_left_is_not_the_queues_to_finish() {
            let mut flow = ready();
            flow.rig.config.autonomy = Autonomy::Pr;
            flow.wrote(&joined());
            flow.wrote(&left());
            flow.sent();
            flow.rig.fake.merged_by(REPO, PR, factory(), SQUASHED_AS);
            assert_eq!(finishes(&flow), LATER);
            assert_eq!(flow.count("merge-recorded "), 0);
        }

        #[test]
        fn a_merge_the_queue_sent_is_recorded_and_commented_once_after_it_is_turned_off() {
            for autonomy in [Autonomy::Merge, Autonomy::Pr] {
                let mut flow = ready();
                flow.rig.config.autonomy = autonomy;
                flow.wrote(&joined());
                flow.sent();
                flow.wrote(&left());
                flow.rig.fake.merged_by(REPO, PR, factory(), SQUASHED_AS);
                assert_eq!(finishes(&flow), Next::Held(None));
                assert_eq!(finishes(&flow), LATER);
                assert_eq!(finishes(&flow), LATER);
                assert_eq!(flow.count("merge-recorded "), 1);
                assert_eq!(flow.undo_comments().len(), 1);
                assert!(flow.merges().is_empty());
            }
        }

        #[test]
        fn a_merge_github_lost_before_the_queue_was_on_is_held_and_never_sent_again() {
            each_with_the_queue_on(|flow| {
                flow.sent();
                assert_eq!(finishes(&flow), Next::Held(None));
                assert_eq!(flow.note().as_deref(), Some(MERGE_LOST));
                assert_eq!(finishes(&flow), LATER);
                assert_eq!(flow.count("merge-held "), 1);
                assert!(flow.merges().is_empty());
            });
        }

        #[test]
        fn a_merge_the_queue_was_refused_is_no_lost_answer_and_is_never_sent_again_without_it() {
            let flow = ready();
            flow.sent();
            flow.wrote(&Step::QueueRefused {
                head: HEAD.into(),
                k: 1,
                tip: SQUASHED_AS.into(),
                words: "Base branch was modified.".into(),
            });
            let steps = flow.steps();
            assert_eq!(finishes(&flow), LATER);
            assert_eq!(flow.steps(), steps);
            assert!(flow.merges().is_empty());
        }

        #[test]
        fn a_clean_pass_with_no_merge_sent_is_left_for_the_queue() {
            each_with_the_queue_on(|flow| {
                let (steps, calls) = (flow.steps(), flow.rig.fake.calls().len());
                assert_eq!(finishes(&flow), LATER);
                assert_eq!(flow.steps(), steps);
                assert_eq!(flow.rig.fake.calls().len(), calls, "GitHub is not asked");
            });
        }

        #[test]
        fn a_project_whose_queue_is_off_takes_the_merge_step_of_today() {
            let flow = ready();
            assert_eq!(finishes(&flow), LATER);
            assert_eq!(flow.merges().len(), 1);
        }

        #[test]
        fn a_queue_turned_on_while_the_squash_message_is_read_stops_the_send() {
            let flow = ready();
            let settings = || {
                let mut shared = flow.settings.clone();
                let read = flow.rig.fake.calls();
                if read.iter().any(|(op, _)| *op == Op::SquashMessage) {
                    queued(&mut shared, MergeQueue::Press);
                }
                Ok(Arc::new(shared))
            };
            let events = flow.rig.events(&flow.run);
            let next = advance(&flow.rig.ctx(), &flow.run, &events, &settings, machine());
            assert_eq!(next.unwrap(), LATER);
            assert!(flow.merge_steps().is_empty(), "{:?}", flow.merge_steps());
            assert!(flow.merges().is_empty());
        }
    }

    mod what_an_instructor_wrote {
        use super::*;

        const WORDS: &str = "an instructor has written on this pull request, or on its issue since it was first set to factory:ready.";
        const NOT_SHOWN: &str = "GitHub does not show when the issue was first set to factory:ready, so the factory cannot tell what an instructor wrote since.";

        fn asked(flow: &Flow) -> Vec<String> {
            let calls = flow.rig.fake.calls().into_iter();
            let asked = calls.filter(|(op, _)| *op == Op::InstructorWrote);
            asked.map(|(_, line)| line).collect()
        }

        fn asks_without_the_ledger(flow: &Flow) {
            assert_eq!(flow.step(), LATER);
            assert_eq!(asked(flow), [format!("8 {PR} tom")]);
            assert_eq!(flow.merges().len(), 1);
        }

        fn resumed() -> Flow {
            let mut flow = begin(Review::Council).resumed_run(HEAD, "2999-01-01T00:00:00Z");
            assert_eq!(flow.run, run_id(2));
            assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
            allowed(flow)
        }

        fn forget_the_first_run(flow: &Flow) {
            let path = flow.rig._dir.path().join("foundry.db");
            let gone = rusqlite::Connection::open(path)
                .unwrap()
                .execute(
                    "DELETE FROM factory_records WHERE kind = 'run_event' AND id LIKE ?1 || '/%'",
                    [run_id(1).to_string()],
                )
                .unwrap();
            assert!(gone > 0);
            assert!(flow.rig.ledger.read(&run_id(1)).unwrap().is_empty());
        }

        #[test]
        fn what_an_instructor_wrote_holds_the_head_for_a_person() {
            each(|flow| {
                flow.rig
                    .fake
                    .set_instructor_wrote(REPO, PR, InstructorWords::Written);
                held_for(10, &flow, WORDS);
                assert!(!flow.has("feedback-read "), "{:?}", flow.steps());
            });
        }

        #[test]
        fn an_issue_whose_first_ready_github_does_not_show_is_held_for_a_person() {
            let flow = ready();
            let not_shown = InstructorWords::ReadyNotShown;
            flow.rig.fake.set_instructor_wrote(REPO, PR, not_shown);
            held_for(10, &flow, NOT_SHOWN);
        }

        #[test]
        fn a_pull_request_and_an_issue_no_instructor_wrote_on_are_merged_once() {
            let flow = ready();
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges().len(), 1, "{:?}", flow.steps());
            assert_eq!(asked(&flow).len(), 1);
        }

        #[test]
        fn it_is_asked_after_the_squash_message_and_before_the_facts_are_read_again() {
            let flow = ready();
            assert_eq!(flow.step(), LATER);
            let ops: Vec<Op> = flow.rig.fake.calls().iter().map(|(op, _)| *op).collect();
            let at = |op: Op| ops.iter().rposition(|known| *known == op).unwrap();
            let asked = at(Op::InstructorWrote);
            assert!(at(Op::SquashMessage) < asked, "{ops:?}");
            assert!(asked < at(Op::ReviewState), "{ops:?}");
            assert!(at(Op::ReviewState) < at(Op::SquashMerge), "{ops:?}");
        }

        #[test]
        fn no_history_of_attempts_changes_what_is_asked() {
            asks_without_the_ledger(&ready());
            asks_without_the_ledger(&resumed());
            let flow = resumed();
            forget_the_first_run(&flow);
            asks_without_the_ledger(&flow);
        }

        #[test]
        fn a_read_that_fails_merges_nothing_and_is_made_again() {
            let flow = ready();
            flow.rig.fake.fail(Op::InstructorWrote, 1);
            assert!(matches!(flow.step(), Next::Later(Some(_))));
            assert!(flow.merges().is_empty());
            flow.rig
                .fake
                .set_instructor_wrote(REPO, PR, InstructorWords::Written);
            flow.rig.clock.advance(PR_EVERY);
            held_for(10, &flow, WORDS);
        }
    }
}
