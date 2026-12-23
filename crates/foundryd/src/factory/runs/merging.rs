use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{HostKind, RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use super::feedback::BeforeMerge;
use super::gating::{self, CouncilPass, UNSEEN_PASSES};
use super::progress::{read_progress, step_text};
use super::stop::PR_EVERY;
use super::{MergeLook, RunContext, RunError, feedback, ruling, shadow};
use crate::factory::config::{self, Autonomy, ProjectConfig};
use crate::factory::council::{
    self, Decision, MergeFacts, Mergeable, RequiredCheck, Ruleset, decide,
};
use crate::factory::github::read::{self, CheckState, CheckStatus, PullHead, PullToMerge};
use crate::factory::github::write::SquashMerge;
use crate::factory::github::{Tracker, TrackerError};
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
    let Some(pass) = gating::council_pass(events) else {
        return Ok(Next::Later(None));
    };
    let Some(pr) = read_progress(events).last_pr.map(|pull| pull.pr) else {
        return Ok(Next::Later(None));
    };
    let merging = Merging {
        ctx,
        run,
        events,
        settings,
        me,
        pass,
        pr,
    };
    match merging.step() {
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
                Step::MergeSent { head } if same(&head) => past.sent = true,
                Step::MergeRecorded { head, sha } if same(&head) => past.recorded = Some(sha),
                Step::MergeCommented { head } if same(&head) => past.commented = true,
                _ => {}
            }
        }
        past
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

impl Merging<'_> {
    fn step(&self) -> Result<Next, RunError> {
        let past = Past::read(self.events, &self.pass.head);
        if past.held || past.commented {
            return Ok(Next::Later(None));
        }
        if let Some(sha) = &past.recorded {
            return self.comment(sha);
        }
        if past.sent {
            return self.recover();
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
        let stored = shared.factory.as_ref().is_some_and(|fleet| fleet.paused);
        Ok(Pauses {
            factory: self.ctx.settings.fleet.paused || stored,
            switch_on: switch_on(&shared, self.ctx.project.id),
            machine: placing::paused(&shared).contains(&self.me),
        })
    }

    fn feedback(&self) -> Result<Option<Next>, RunError> {
        match feedback::before_a_merge(self.ctx, self.run, self.events, self.pr) {
            Ok(BeforeMerge::Clear) => Ok(None),
            Ok(BeforeMerge::Found | BeforeMerge::Closed | BeforeMerge::NotOpen) => {
                Ok(Some(self.leaves(None)))
            }
            Ok(BeforeMerge::Undelivered) => Ok(Some(self.fails(
                10,
                &format!("{}{}", council::NOT_MERGED, council::NOT_DELIVERED),
            )?)),
            Err(RunError::Tracker(error)) => Ok(Some(self.leaves(Some(format!(
                "error: the instructors' feedback could not be read, so nothing was merged: {error}"
            ))))),
            Err(error) => Err(error),
        }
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
        self.ctx.reads().keep_merge_look(self.run, None);
        self.send(&message)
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
        let words = self.one_line(words);
        self.held(MergeHeld::Condition { condition, words })?;
        self.ctx.reads().keep_merge_look(self.run, None);
        Ok(Next::Later(None))
    }

    fn wait(&self, past: &Past, wait: &str, facts: &MergeFacts) -> Result<(), RunError> {
        let wait = self.one_line(wait);
        let head = &self.pass.head;
        if past.waiting.as_ref() != Some(&wait) {
            self.write(&Step::MergeWaiting {
                head: head.clone(),
                wait,
            })?;
        }
        if matches!(facts.mergeable, Some(Mergeable::Unknown { .. })) {
            self.write(&Step::MergeUnknown { head: head.clone() })?;
        }
        Ok(())
    }

    fn send(&self, message: &str) -> Result<Next, RunError> {
        let head = &self.pass.head;
        let repo = self.ctx.repo();
        let tracker = self.ctx.tracker()?;
        self.write(&Step::MergeSent { head: head.clone() })?;
        match tracker.squash_merge(repo, self.pr, head, message) {
            Ok(SquashMerge::Merged { sha }) => {
                self.recorded(&sha)?;
                self.comment(&sha)
            }
            Ok(SquashMerge::Refused { message }) => {
                let message = self.one_line(&message);
                self.held(MergeHeld::Refused { message })?;
                Ok(Next::Later(None))
            }
            Err(error) => Ok(Next::Held(Some(format!(
                "error: the answer to the merge was lost: {error}"
            )))),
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
            && pull.head_sha.eq_ignore_ascii_case(&self.pass.head)
            && pull.merged_by.as_ref().is_some_and(|by| {
                self.ctx
                    .project
                    .identity()
                    .is_factory(&by.login, by.typename.as_deref())
            })
    }

    fn recorded(&self, sha: &str) -> Result<(), RunError> {
        self.write(&Step::MergeRecorded {
            head: self.pass.head.clone(),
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
                    head: self.pass.head.clone(),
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
            head: self.pass.head.clone(),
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
        let review = tracker.review_state(repo, self.pr).ok();
        let settled = self.settled()?;
        let machine = read_progress(self.events).machine;
        let pull = ctx.tracker()?.pull_to_merge(repo, self.pr).ok();
        let pull = pull.as_ref();
        let pauses = self.pauses()?;
        Ok(Some(MergeFacts {
            clean_pass: Some(pass.end.clean),
            seats: shadow::verdicts_given(&pass.end.seats),
            ci_attempt: Some(pass.in_ci),
            built_on_vims: Some(Target::claimed_host(machine.as_deref()) == Some(HostKind::Vims)),
            checks: proof.checks,
            settled_by_person_or_ruling: settled,
            diff_facts: config.as_ref().and_then(|_| self.diff_facts()),
            protected: protected(config.as_ref()),
            max_lines: config.as_ref().map_or(0, |config| config.merge.max_lines),
            own: pull.map(|pull| {
                pull.author.as_ref().is_some_and(|author| {
                    ctx.project
                        .identity()
                        .is_factory(&author.login, author.typename.as_deref())
                })
            }),
            open: pull.map(|pull| pull.open),
            draft: pull.map(|pull| pull.draft),
            same_repo: pull.map(|pull| {
                pull.head_repo
                    .as_deref()
                    .is_some_and(|head| head.eq_ignore_ascii_case(repo))
            }),
            targets_default: pull
                .zip(default.as_deref())
                .map(|(pull, branch)| pull.base_ref == branch),
            base_is_tip: tip.map(|tip| tip.eq_ignore_ascii_case(&pass.base)),
            rules_require_checks_and_up_to_date: proof.rules_require,
            rulesets: proof.rulesets,
            mergeable: pull.map(|pull| mergeable(pull.mergeable, passes)),
            unresolved_threads: review.as_ref().map(|review| review.unresolved_threads()),
            changes_requested: review.as_ref().map(|review| review.changes_requested()),
            factory_paused: Some(pauses.factory),
            factory_switch_on: Some(pauses.switch_on),
            coordinator_paused: Some(pauses.machine),
            head_moved: pull.is_some_and(|pull| !pull.head_sha.eq_ignore_ascii_case(&pass.head)),
        }))
    }

    fn diff_facts(&self) -> Option<Vec<u8>> {
        crate::join::unhex(self.pass.end.diff_facts.as_deref()?)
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

struct Pauses {
    factory: bool,
    switch_on: bool,
    machine: bool,
}

impl Pauses {
    fn wait(&self) -> Option<&'static str> {
        council::pause_wait(self.factory, self.switch_on, self.machine)
    }
}

pub(super) fn switch_on(shared: &SharedSettings, project: ProjectId) -> bool {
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
        here && events
            .iter()
            .any(|event| ruling::arbiter_settled(std::slice::from_ref(event), 0) > 0)
    })
}

#[derive(Debug, Default)]
pub(super) struct Evidence {
    pub(super) checks: Option<Vec<RequiredCheck>>,
    pub(super) rules_require: Option<bool>,
    pub(super) rulesets: Option<Vec<Ruleset>>,
    pub(super) fault: Option<TrackerError>,
}

pub(super) fn evidence<G: Tracker + ?Sized>(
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
    let mut told = BTreeSet::new();
    let names: Vec<String> = rules
        .checks
        .iter()
        .flat_map(|rule| &rule.contexts)
        .chain(required)
        .filter(|name| told.insert(name.as_str()))
        .cloned()
        .collect();
    let of = Of {
        repo,
        pr,
        head,
        branch,
        within,
    };
    let checks = if names.is_empty() {
        Some(Vec::new())
    } else {
        checks(tracker, &of, &names, &mut fault)
    };
    let rulesets = rules
        .rulesets
        .iter()
        .map(|id| {
            let view = read_or_fault(tracker.ruleset(repo, *id), &mut fault)?;
            Some(Ruleset {
                name: view.name,
                current_user_can_bypass: view.current_user_can_bypass,
            })
        })
        .collect();
    Evidence {
        checks,
        rules_require: Some(
            rules
                .checks
                .iter()
                .any(|rule| rule.strict && !rule.contexts.is_empty()),
        ),
        rulesets,
        fault,
    }
}

fn read_or_fault<T>(read: Result<T, TrackerError>, fault: &mut Option<TrackerError>) -> Option<T> {
    read.map_err(|error| {
        fault.get_or_insert(error);
    })
    .ok()
}

struct Of<'a> {
    repo: &'a str,
    pr: u64,
    head: &'a str,
    branch: &'a str,
    within: bool,
}

fn checks<G: Tracker + ?Sized>(
    tracker: &G,
    of: &Of<'_>,
    names: &[String],
    fault: &mut Option<TrackerError>,
) -> Option<Vec<RequiredCheck>> {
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

fn bound<G: Tracker + ?Sized>(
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
#[allow(clippy::module_inception)]
mod merging {
    use crate::factory::config::Review;
    use foundry_proto::factory::{CouncilSettleRecord, ProjectFactory};

    use super::*;
    use crate::factory::council::{MERGE_LOST, Risk};
    use crate::factory::github::fake::{Op, SQUASHED_AS};
    use crate::factory::github::read::{
        Activity, Actor, BodyEdit, BranchRules, ChecksRule, Comment, DropReason, Dropped, Feedback,
        FeedbackKind, Hidden, InlineComment, LatestReview, ReviewState, RulesetView, RunPull,
        WorkflowRun,
    };
    use crate::factory::github::{NoPoster, TrackerError};
    use crate::factory::ledger::events::{Event, ResumedFrom, names};
    use crate::factory::ledger::steps::{Ruled, Ruling};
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
    mod what_the_review_found {
        use super::*;

        const SOON: &str = "2999-01-01T00:00:00Z";

        fn on_the_pull_request(flow: &Flow) {
            let feedback = Feedback {
                id: "900".into(),
                author: "tom".into(),
                kind: FeedbackKind::PrComment,
                created_at: SOON.into(),
                body: "do not merge this".into(),
                inline: Vec::new(),
                inline_unread: 0,
            };
            flow.rig.fake.set_feedback(REPO, PR, vec![feedback]);
        }

        fn on_the_issue(flow: &Flow) {
            let comment = Comment {
                id: "901".into(),
                author: "tom".into(),
                created_at: SOON.into(),
                body: "do not merge this".into(),
            };
            let activity = Activity {
                comments: vec![comment],
                body_edit: None,
                dropped: Vec::new(),
                hidden: Vec::new(),
            };
            flow.rig.fake.set_activity(REPO, 8, activity);
        }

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
        fn feedback_nobody_has_acted_on_stops_the_merge() {
            for says in [on_the_pull_request, on_the_issue] {
                let flow = ready();
                says(&flow);
                assert_eq!(flow.step(), LATER);
                assert!(found(&flow), "{:?}", flow.steps());
                assert!(flow.merges().is_empty());
                assert!(flow.merge_steps().is_empty());

                waits(&flow);
                let before = calls(&flow);
                assert_eq!(flow.step(), LATER);
                assert_eq!(calls(&flow), before);
                assert!(flow.merges().is_empty());
            }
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
            for op in [Op::PrFeedback, Op::ActivitySince, Op::Issue] {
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
                message: "do not merge this".into(),
            };
            let owed = [
                Event::StepChanged {
                    step: Step::ConflictsAsked.to_string(),
                },
                relaunching,
            ];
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
            flow.rig.fake.fail(Op::PrFeedback, 1);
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

    mod feedback_no_session_was_given {
        use super::*;
        use crate::factory::lifecycle::State;

        const EARLY: &str = "1970-01-01T00:00:01Z";
        const WORDS: &str = "an instructor's comment or review has not reached a build session.";

        fn commented() -> FeedbackKind {
            FeedbackKind::Review {
                state: "COMMENTED".into(),
            }
        }

        fn written(kind: FeedbackKind, body: &str) -> Feedback {
            Feedback {
                id: "900".into(),
                author: "tom".into(),
                kind,
                created_at: EARLY.into(),
                body: body.into(),
                inline: Vec::new(),
                inline_unread: 0,
            }
        }

        fn on_the_pull_request(flow: &Flow, kind: FeedbackKind, body: &str) {
            let feedback = vec![written(kind, body)];
            flow.rig.fake.set_feedback(REPO, PR, feedback);
        }

        fn hidden_on_the_pull_request(flow: &Flow, feedback: Feedback) {
            flow.rig.fake.set_hidden_feedback(REPO, PR, vec![feedback]);
        }

        fn hidden_on_the_issue(hidden: Hidden) -> Activity {
            Activity {
                hidden: vec![hidden],
                ..nothing()
            }
        }

        fn nothing() -> Activity {
            Activity {
                comments: Vec::new(),
                body_edit: None,
                dropped: Vec::new(),
                hidden: Vec::new(),
            }
        }

        fn on_the_issue() -> Activity {
            let comment = Comment {
                id: "901".into(),
                author: "tom".into(),
                created_at: EARLY.into(),
                body: "do not merge this".into(),
            };
            Activity {
                comments: vec![comment],
                ..nothing()
            }
        }

        fn unread() -> Activity {
            let dropped = Dropped {
                id: "901".into(),
                reason: DropReason::EditedByOther,
            };
            Activity {
                dropped: vec![dropped],
                ..nothing()
            }
        }

        fn edited() -> Activity {
            let edit = BodyEdit {
                edited_at: EARLY.into(),
                editor: "tom".into(),
                body: "do not merge this".into(),
            };
            Activity {
                body_edit: Some(edit),
                ..nothing()
            }
        }

        fn owed() -> Event {
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["900".into()],
                message: "do not merge this".into(),
            }
        }

        fn launched(from: Option<u32>) -> Event {
            Event::SessionLaunched {
                thread_id: "11111111-2222-3333-4444-555555555555".into(),
                worktree: None,
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: from.map(|attempt| ResumedFrom {
                    run: run_id(attempt).to_string(),
                    branch: BRANCH.into(),
                }),
                base: None,
                title: None,
            }
        }

        fn turn() -> Event {
            step(&Step::TurnRead { n: 1 })
        }

        fn forwarded() -> Event {
            Event::CommentForwarded {
                comment_id: "901".into(),
            }
        }

        fn after(events: &[Event]) -> Flow {
            let flow = begin(Review::Council);
            for event in events {
                flow.rig.write(&flow.run, event.clone());
            }
            let mut flow = flow.second_run(HEAD);
            assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
            allowed(flow)
        }

        fn after_a_round() -> Flow {
            after(&[owed(), launched(None), turn()])
        }

        fn step(step: &Step) -> Event {
            Event::StepChanged {
                step: step.to_string(),
            }
        }

        fn holds(flow: &Flow) {
            held_for(10, flow, WORDS);
            assert!(!flow.has("feedback-read "), "{:?}", flow.steps());
        }

        fn merges(flow: &Flow) {
            assert_eq!(flow.step(), LATER);
            assert_eq!(flow.merges().len(), 1, "{:?}", flow.steps());
        }

        #[test]
        fn a_pull_request_comment_or_review_written_before_the_pass_holds_the_head() {
            for kind in [FeedbackKind::PrComment, commented()] {
                let flow = ready();
                on_the_pull_request(&flow, kind.clone(), "do not merge this");
                holds(&flow);

                let flow = after_a_round();
                on_the_pull_request(&flow, kind, "do not merge this");
                merges(&flow);
            }
        }

        #[test]
        fn a_post_of_review_gate_holds_nothing() {
            let flow = ready();
            let body = format!("{} 5/5", crate::factory::review::POSTED_MARKER);
            on_the_pull_request(&flow, FeedbackKind::PrComment, &body);
            merges(&flow);
        }

        #[test]
        fn an_issue_comment_no_session_was_given_holds_the_head() {
            let dropped = Step::CommentDropped { id: "901".into() };
            for (activity, event) in [
                (on_the_issue(), None),
                (unread(), None),
                (on_the_issue(), Some(step(&dropped))),
                (nothing(), Some(step(&dropped))),
            ] {
                let flow = ready();
                flow.rig.fake.set_activity(REPO, 8, activity.clone());
                if let Some(event) = event {
                    flow.rig.write(&flow.run, event);
                }
                holds(&flow);
            }
            for activity in [on_the_issue(), unread()] {
                let flow = ready();
                flow.rig.fake.set_activity(REPO, 8, activity);
                flow.rig.write(&flow.run, forwarded());
                merges(&flow);
            }
        }

        #[test]
        fn the_issue_is_read_from_the_runs_comment_floor_and_not_from_its_pull_request() {
            let flow = ready();
            let at = "2026-01-01T00:00:00Z";
            flow.rig
                .write(&flow.run, Event::CommentFloor { at: at.into() });
            let mark = flow.rig.fake.feedback_reads().len();
            merges(&flow);
            let reads = flow.rig.fake.feedback_reads().split_off(mark);
            let issue: Vec<_> = reads
                .iter()
                .filter(|(op, _)| *op == Op::ActivitySince)
                .map(|(_, line)| line.as_str())
                .collect();
            assert_eq!(issue, [format!("8 {at} tom")]);
        }

        const LATE: &str = "2999-01-01T00:00:00Z";

        fn resumed(events: &[Event], times: u32) -> (Flow, String) {
            let mut flow = begin(Review::Council);
            for event in events {
                flow.rig.write(&flow.run, event.clone());
            }
            let first = flow.rig.ledger.read(&flow.run).unwrap()[0].ms;
            let start = crate::factory::ledger::format_ts(first)[..19].to_string() + "Z";
            for _ in 0..times {
                flow = flow.resumed_run(HEAD, LATE);
            }
            assert_eq!(flow.run, run_id(times + 1));
            assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
            (allowed(flow), start)
        }

        fn send(step_of: fn(String) -> Step, key: &str) -> Event {
            step(&step_of(key.to_owned()))
        }

        fn intent(key: &str) -> Event {
            send(|key| Step::SendIntent { key, count: 1 }, key)
        }

        fn sends(key: &str) -> [(Vec<Event>, bool); 5] {
            let refused = send(|key| Step::SendRefused { key }, key);
            let typed = send(|key| Step::SendTyped { key }, key);
            [
                (vec![intent(key)], false),
                (vec![intent(key), refused.clone()], false),
                (vec![intent(key), intent(key), refused.clone()], false),
                (vec![intent(key), typed.clone()], true),
                (vec![intent(key), refused, intent(key), typed], true),
            ]
        }

        #[test]
        fn a_send_that_only_may_have_reached_the_session_holds_the_head() {
            let edit = format!("forward-body-edit body-edit-forwarded {EARLY}");
            let gone = hidden_on_the_issue(Hidden::Comment { id: "901".into() });
            for (activity, key) in [
                (on_the_issue(), "forward-comment 901"),
                (gone, "forward-comment 901"),
                (edited(), edit.as_str()),
            ] {
                for (events, delivered) in sends(key) {
                    let (earlier, _) = resumed(&events, 1);
                    let own = ready();
                    for event in &events {
                        own.rig.write(&own.run, event.clone());
                    }
                    for flow in [earlier, own] {
                        flow.rig.fake.set_activity(REPO, 8, activity.clone());
                        if delivered {
                            merges(&flow);
                        } else {
                            holds(&flow);
                        }
                    }
                }
            }
        }

        #[test]
        fn a_comment_that_resumed_a_run_counts_once_its_session_finished_a_turn() {
            let moved = |from, to| Event::StateChanged { from, to };
            let stuck = moved(State::Building, State::Stuck);
            for (ending, delivered) in [
                (vec![], false),
                (vec![stuck.clone()], false),
                (vec![stuck.clone(), turn()], false),
                (vec![turn()], true),
                (vec![turn(), stuck], true),
            ] {
                let mut flow = begin(Review::Council);
                flow.run = run_id(2);
                let floor = Event::CommentFloor { at: LATE.into() };
                let started = moved(State::Stuck, State::Building);
                let start = [forwarded(), launched(Some(1)), floor, started];
                for event in start.into_iter().chain(ending) {
                    flow.rig.write(&flow.run, event);
                }
                let mut flow = flow.resumed_run(HEAD, LATE);
                assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
                let flow = allowed(flow);
                flow.rig.fake.set_activity(REPO, 8, on_the_issue());
                if delivered {
                    merges(&flow);
                } else {
                    holds(&flow);
                }
            }
        }

        #[test]
        fn a_run_resumed_twice_answers_for_the_first_run() {
            for (events, delivered) in [(vec![], false), (vec![forwarded()], true)] {
                let (flow, start) = resumed(&events, 2);
                flow.rig.fake.set_activity(REPO, 8, on_the_issue());
                let mark = flow.rig.fake.feedback_reads().len();
                if delivered {
                    merges(&flow);
                } else {
                    holds(&flow);
                }
                let reads = flow.rig.fake.feedback_reads().split_off(mark);
                let issue = reads.iter().find(|(op, _)| *op == Op::ActivitySince);
                let read = issue.map(|(_, line)| line.clone());
                assert_eq!(read, Some(format!("8 {start} tom")));
            }
        }

        #[test]
        fn a_resumed_run_answers_for_what_the_run_it_continues_was_not_given() {
            let forwarded = forwarded();
            let dropped = step(&Step::CommentDropped { id: "901".into() });
            let given = step(&Step::BodyEditForwarded {
                edited_at: EARLY.into(),
            });
            let refused = step(&Step::BodyEditDropped {
                edited_at: EARLY.into(),
            });
            let gone = hidden_on_the_issue(Hidden::Comment { id: "901".into() });
            let covered = hidden_on_the_issue(Hidden::BodyEdit {
                edited_at: EARLY.into(),
            });
            for (activity, events, delivered) in [
                (on_the_issue(), vec![], false),
                (on_the_issue(), vec![dropped.clone()], false),
                (nothing(), vec![dropped], false),
                (gone.clone(), vec![], false),
                (edited(), vec![], false),
                (edited(), vec![refused.clone()], false),
                (covered.clone(), vec![refused], false),
                (on_the_issue(), vec![forwarded.clone()], true),
                (gone, vec![forwarded], true),
                (edited(), vec![given.clone()], true),
                (covered, vec![given], true),
            ] {
                let said = format!("{activity:?} {events:?}");
                let (flow, start) = resumed(&events, 1);
                flow.rig.fake.set_activity(REPO, 8, activity);
                let mark = flow.rig.fake.feedback_reads().len();
                if delivered {
                    merges(&flow);
                } else {
                    holds(&flow);
                }
                let reads = flow.rig.fake.feedback_reads().split_off(mark);
                let issue = reads.iter().find(|(op, _)| *op == Op::ActivitySince);
                let read = issue.map(|(_, line)| line.clone());
                assert_eq!(read, Some(format!("8 {start} tom")), "{said}");
            }
        }

        #[test]
        fn a_fresh_run_does_not_answer_for_the_issue_comments_its_session_read_at_its_start() {
            let flow = begin(Review::Council);
            let first = flow.rig.ledger.read(&flow.run).unwrap()[0].ms;
            let mut flow = flow.second_run(HEAD);
            assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
            let flow = allowed(flow);
            let second = flow.rig.ledger.read(&flow.run).unwrap()[0].ms;
            let at = |ms| crate::factory::ledger::format_ts(ms)[..19].to_string() + "Z";
            assert_ne!(at(first), at(second));
            let mark = flow.rig.fake.feedback_reads().len();
            merges(&flow);
            let reads = flow.rig.fake.feedback_reads().split_off(mark);
            let issue = reads.iter().find(|(op, _)| *op == Op::ActivitySince);
            let read = issue.map(|(_, line)| line.clone());
            assert_eq!(read, Some(format!("8 {} tom", at(second))));
        }

        #[test]
        fn a_body_edit_no_session_was_given_holds_the_head() {
            let refused = Step::BodyEditDropped {
                edited_at: EARLY.into(),
            };
            for event in [None, Some(step(&refused))] {
                let flow = ready();
                flow.rig.fake.set_activity(REPO, 8, edited());
                if let Some(event) = event {
                    flow.rig.write(&flow.run, event);
                }
                holds(&flow);
            }
            let flow = ready();
            flow.rig.fake.set_activity(REPO, 8, edited());
            flow.wrote(&Step::BodyEditForwarded {
                edited_at: EARLY.into(),
            });
            merges(&flow);
        }

        #[test]
        fn a_comment_or_review_someone_else_edited_holds_the_head_until_a_session_had_it() {
            for kind in [FeedbackKind::PrComment, commented()] {
                let flow = ready();
                hidden_on_the_pull_request(&flow, written(kind.clone(), "looks good"));
                holds(&flow);

                let flow = after_a_round();
                hidden_on_the_pull_request(&flow, written(kind, "looks good"));
                merges(&flow);
            }
        }

        #[test]
        fn a_post_of_review_gate_someone_else_edited_holds_the_head_unless_its_id_is_recorded() {
            let body = format!("{} 5/5", crate::factory::review::POSTED_MARKER);
            let mut finding = written(commented(), "");
            finding.inline = vec![InlineComment {
                path: "src/a.rs".into(),
                line: Some(1),
                body: "<!-- review-gate-v2:finding f1 -->".into(),
            }];
            let mut post = written(FeedbackKind::PrComment, &body);
            post.id = "pr-comment:900".into();
            for hidden in [post.clone(), finding] {
                let flow = ready();
                hidden_on_the_pull_request(&flow, hidden);
                holds(&flow);
            }
            let flow = ready();
            hidden_on_the_pull_request(&flow, post);
            flow.wrote(&Step::ReviewSaved {
                k: 1,
                status: "clean".into(),
                round: 1,
                score: "5/5".into(),
                head: HEAD.into(),
                blockers: 0,
                actions: 0,
                settled: 0,
                ids: Vec::new(),
                comment: format!("https://github.com/{REPO}/pull/{PR}#issuecomment-900"),
            });
            merges(&flow);
        }

        #[test]
        fn an_issue_comment_that_cannot_be_read_back_holds_the_head_until_a_session_had_it() {
            let gone = hidden_on_the_issue(Hidden::Comment { id: "901".into() });
            let flow = ready();
            flow.rig.fake.set_activity(REPO, 8, gone.clone());
            holds(&flow);

            let flow = ready();
            flow.rig.fake.set_activity(REPO, 8, gone);
            flow.rig.write(&flow.run, forwarded());
            merges(&flow);
        }

        #[test]
        fn a_body_edit_a_later_edit_hides_holds_the_head_until_a_session_had_it() {
            let hidden = hidden_on_the_issue(Hidden::BodyEdit {
                edited_at: EARLY.into(),
            });
            let refused = Step::BodyEditDropped {
                edited_at: EARLY.into(),
            };
            for event in [None, Some(step(&refused))] {
                let flow = ready();
                flow.rig.fake.set_activity(REPO, 8, hidden.clone());
                if let Some(event) = event {
                    flow.rig.write(&flow.run, event);
                }
                holds(&flow);
            }
            let flow = ready();
            flow.rig.fake.set_activity(REPO, 8, hidden);
            flow.wrote(&Step::BodyEditForwarded {
                edited_at: EARLY.into(),
            });
            merges(&flow);
        }

        #[test]
        fn what_an_earlier_run_sent_is_counted_and_what_it_only_meant_to_send_is_not() {
            let (owed, launched) = (owed(), launched(None));
            let moved = |from, to| Event::StateChanged { from, to };
            let started = moved(State::PrOpen, State::Building);
            let stuck = moved(State::Building, State::Stuck);
            let again = moved(State::Stuck, State::Building);
            let turn = turn();
            let failed = Event::Stuck {
                reason: "session-failed-at-launch".into(),
                branch: None,
                commits_ahead: None,
            };
            let regate = Event::RegateRelaunching {
                attempt: 2,
                branch: BRANCH.into(),
                message: "the gate failed".into(),
            };
            let legacy = Event::FeedbackForwarding {
                n: 1,
                run_ordinal: None,
                items: vec!["900".into()],
                message: "do not merge this".into(),
            };
            for (events, delivered) in [
                (vec![legacy], false),
                (vec![owed.clone()], false),
                (vec![owed.clone(), stuck.clone()], false),
                (vec![owed.clone(), started.clone(), stuck.clone()], false),
                (
                    vec![
                        owed.clone(),
                        stuck.clone(),
                        again.clone(),
                        launched.clone(),
                        turn.clone(),
                    ],
                    false,
                ),
                (
                    vec![owed.clone(), regate, launched.clone(), turn.clone()],
                    false,
                ),
                (vec![owed.clone(), launched.clone(), stuck.clone()], false),
                (
                    vec![owed.clone(), launched.clone(), stuck.clone(), turn.clone()],
                    false,
                ),
                (
                    vec![
                        owed.clone(),
                        started.clone(),
                        launched.clone(),
                        failed.clone(),
                        stuck.clone(),
                    ],
                    false,
                ),
                (
                    vec![
                        owed.clone(),
                        started.clone(),
                        launched.clone(),
                        launched.clone(),
                        turn.clone(),
                    ],
                    false,
                ),
                (
                    vec![
                        owed.clone(),
                        started.clone(),
                        launched.clone(),
                        failed,
                        stuck.clone(),
                        again,
                        launched.clone(),
                        turn.clone(),
                    ],
                    false,
                ),
                (vec![owed.clone(), launched.clone(), turn.clone()], true),
                (
                    vec![
                        owed.clone(),
                        started.clone(),
                        launched.clone(),
                        turn.clone(),
                        stuck.clone(),
                    ],
                    true,
                ),
                (vec![owed, launched, started, turn], true),
            ] {
                let flow = after(&events);
                on_the_pull_request(&flow, FeedbackKind::PrComment, "do not merge this");
                if delivered {
                    merges(&flow);
                } else {
                    holds(&flow);
                }
            }
        }
    }
}
