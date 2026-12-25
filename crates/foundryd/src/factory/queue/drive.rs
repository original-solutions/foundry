use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{
    MergeQueue, QueueHold, QueueLine, QueueRecord, QueueStop, QueueStopWhy,
};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::SharedSettings;

use super::board::{self, Board};
use super::candidate::{self, Asked as Building, Landings};
use super::entry::{self, Answer, Asked, Candidate, Mode, Press, Project};
use super::history::{Made, Past};
use super::members::{self, Gathered, Member};
use super::rules::{self, Action, Fault, Notice, Pauses, Snapshot, StepOut, Stop, Stopped, Tip};
use crate::factory::github::read::CommitShape;
use crate::factory::github::{RefCheck, RefCheckState, TrackerError};
use crate::factory::ledger::steps::{
    QueueJoinedBy, QueueResult, QueueSentBack, QueueSteppedOut, Step,
};
use crate::factory::placing;
use crate::factory::queue_records::{OUT_LABEL, QueueError, TAKEN_OUT};
use crate::factory::runs::{RunContext, RunError, feedback, merging};

#[cfg(test)]
mod tests;

const TAKEN_OUT_WORDS: &str = "It was taken out of the queue.";
const TAKEN_OUT_WHY: &str = "it was taken out of the queue";
const MINUTE_MS: u64 = 60_000;

pub fn drive(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    me: MachineId,
) -> Result<Board, RunError> {
    let mode = match ctx.settings.project.merge_queue {
        MergeQueue::Press => Mode::Press,
        MergeQueue::Auto => Mode::Auto,
        MergeQueue::Off => return Ok(Board::default()),
    };
    let driver = Driver {
        ctx,
        shared,
        me,
        mode,
    };
    let mut board = Board::default();
    let done = driver.go(&mut board);
    driver.settled("queue", done)?;
    Ok(board)
}

struct Driver<'a, 'b> {
    ctx: &'a RunContext<'b>,
    shared: &'a SharedSettings,
    me: MachineId,
    mode: Mode,
}

type Checks = BTreeMap<u64, Vec<RefCheck>>;

impl Driver<'_, '_> {
    fn go(&self, board: &mut Board) -> Result<(), RunError> {
        self.ctx.held()?;
        let records = self.ctx.ledger.queue_records();
        let record = records.adopt(self.ctx.project.id).map_err(refused)?;
        let record = record.as_ref();
        let mut gathered = members::gather(self.ctx, self.ctx.config)?;
        self.show(board, &gathered.members, record);
        let pauses = self.pauses();
        if pauses != Pauses::default() {
            board.line = Some(board::paused());
            return Ok(());
        }
        let project = match entry::project(self.ctx.tracker()?, self.ctx.repo()) {
            Ok(project) => {
                self.settled("project", Ok(()))?;
                project
            }
            Err(stopped) => {
                let told = stopped.fault.map_or(Ok(()), |fault| Err(fault.into()));
                self.settled("project", told)?;
                self.project_stopped(&gathered.members, &stopped.why);
                self.show(board, &gathered.members, record);
                board.line = Some(board::says(stopped.why));
                return Ok(());
            }
        };
        let commit = self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), &project.branch)?;
        for member in &mut gathered.members {
            let judged = self.judge(&project, record, member);
            self.settled(&format!("#{} judged", member.pull), judged)?;
        }
        self.show(board, &gathered.members, record);
        let line = self.work(&project, commit, record, &mut gathered);
        self.show(board, &gathered.members, record);
        board.line = line?;
        let cleaned = self.clean(&mut gathered);
        self.settled("branches", cleaned)
    }

    fn pauses(&self) -> Pauses {
        let stored = self
            .shared
            .factory
            .as_ref()
            .is_some_and(|fleet| fleet.paused);
        Pauses {
            factory: self.ctx.settings.fleet.paused || stored,
            project: !merging::switch_on(self.shared, self.ctx.project.id),
            machine: placing::paused(self.shared).contains(&self.me),
        }
    }

    fn show(&self, board: &mut Board, members: &[Member], record: Option<&QueueRecord>) {
        let pulls = members::pulls(self.ctx, members, record, &Checks::new());
        let shown = self.ctx.reads().queue.shown.clone();
        board.runs = board::runs(members, pulls, record, &shown);
    }

    fn project_stopped(&self, members: &[Member], why: &str) {
        for member in members.iter().filter(|member| !member.joined()) {
            if let Some(head) = &member.head
                && member.past.standing(head).next().is_none()
            {
                self.ctx
                    .reads()
                    .queue
                    .shown
                    .insert(member.run.clone(), board::out(head, why));
            }
        }
    }

    fn write(&self, member: &mut Member, step: &Step) -> Result<(), RunError> {
        candidate::write(self.ctx, &member.run, step)?;
        member.read_again(self.ctx, self.ctx.config)
    }

    fn leave(&self, member: &mut Member, why: &str) -> Result<(), RunError> {
        let Some(head) = member.joined_under().map(str::to_owned) else {
            return Ok(());
        };
        let why = candidate::said(self.ctx, why);
        self.write(member, &Step::QueueLeft { head, why })
    }

    fn shows(&self, member: &Member, card: foundry_proto::factory::RunQueue) {
        self.ctx
            .reads()
            .queue
            .shown
            .insert(member.run.clone(), card);
    }

    fn judge(
        &self,
        project: &Project,
        record: Option<&QueueRecord>,
        member: &mut Member,
    ) -> Result<(), RunError> {
        if feedback::sent_back_unasked(&member.events) {
            feedback::ask_to_resolve_conflicts(
                self.ctx.ledger,
                self.ctx.calls.guard(),
                &member.run,
            )?;
            member.read_again(self.ctx, self.ctx.config)?;
        }
        let Some(head) = member.head.clone() else {
            return self.leave(member, entry::NOT_AT_PR_OPEN);
        };
        let repo = self.ctx.repo();
        if self
            .ctx
            .tracker()?
            .has_pull_label(repo, member.pull, OUT_LABEL)?
        {
            self.leave(member, TAKEN_OUT_WHY)?;
            let hold = QueueHold {
                key: TAKEN_OUT.to_owned(),
                text: TAKEN_OUT_WORDS.to_owned(),
            };
            self.shows(member, board::waits(&head, vec![hold]));
            return Ok(());
        }
        let press = record
            .and_then(|record| {
                record
                    .presses
                    .iter()
                    .find(|press| press.run == member.run && press.head == head)
            })
            .map(|press| Press {
                head: press.head.clone(),
                waives: press.waives.clone(),
            });
        let issue_events = self.ctx.ledger.issue_events(repo, member.run.issue())?;
        let facts = entry::read(
            self.ctx.tracker()?,
            project,
            &Asked {
                identity: &self.ctx.project.identity(),
                repo,
                pr: member.pull,
                run: &member.run,
                issue_events: &issue_events,
            },
        );
        if let Some(fault) = facts.fault()
            && member.joined()
            && passing(fault)
        {
            return Err(fault.clone().into());
        }
        let tested = self.tested(member, &head)?;
        let answer = entry::judge(&facts, self.mode, press.as_ref(), tested.as_candidate());
        match self.with_put_aside(member, &head, press.as_ref(), answer) {
            Answer::In => {
                if member.joined_under() != Some(head.as_str()) {
                    let by = match press {
                        Some(_) => QueueJoinedBy::Press,
                        None => QueueJoinedBy::Itself,
                    };
                    self.write(member, &Step::QueueJoined { head, by })?;
                    self.ctx.reads().queue.shown.remove(&member.run);
                }
            }
            Answer::Out { why } => {
                self.leave(member, &why)?;
                self.shows(member, board::out(&head, why));
            }
            Answer::Held { holds } => {
                let why = holds
                    .iter()
                    .map(|hold| hold.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                self.leave(member, &why)?;
                let holds = holds
                    .into_iter()
                    .map(|hold| QueueHold {
                        key: hold.key,
                        text: hold.text,
                    })
                    .collect();
                self.shows(member, board::waits(&head, holds));
            }
        }
        Ok(())
    }

    fn with_put_aside(
        &self,
        member: &Member,
        head: &str,
        press: Option<&Press>,
        answer: Answer,
    ) -> Answer {
        let mut asides: Vec<entry::Hold> = member
            .past
            .standing(head)
            .filter(|aside| !press.is_some_and(|press| press.waives.contains(&aside.key())))
            .map(board::hold)
            .map(|aside| entry::Hold {
                key: aside.key,
                text: aside.text,
            })
            .collect();
        match answer {
            Answer::Out { why } => Answer::Out { why },
            Answer::In if asides.is_empty() => Answer::In,
            Answer::In => Answer::Held { holds: asides },
            Answer::Held { holds } => {
                asides.extend(holds);
                Answer::Held { holds: asides }
            }
        }
    }

    fn tested(&self, member: &Member, head: &str) -> Result<Tested, RunError> {
        let Some(Made { on, content, .. }) = member.past.last_made(head) else {
            return Ok(Tested::None);
        };
        let kept = self
            .ctx
            .reads()
            .queue
            .compared
            .get(&content.commit)
            .cloned();
        if let Some(kept) = kept {
            return Ok(Tested::Read(kept));
        }
        match self
            .ctx
            .tracker()?
            .compare_commits(self.ctx.repo(), on, &content.commit)
        {
            Ok(comparison) => {
                self.ctx
                    .reads()
                    .queue
                    .compared
                    .insert(content.commit.clone(), comparison.clone());
                Ok(Tested::Read(comparison))
            }
            Err(fault) if passing(&fault) => Err(fault.into()),
            Err(_) => Ok(Tested::Unread),
        }
    }

    fn work(
        &self,
        project: &Project,
        commit: String,
        record: Option<&QueueRecord>,
        gathered: &mut Gathered,
    ) -> Result<Option<QueueLine>, RunError> {
        let on_tip = self.checks_on(&commit, &project.branch, &project.checks)?;
        let checks = self.answers(project, &mut gathered.members)?;
        let records = self.ctx.ledger.queue_records();
        self.ctx.held()?;
        let stops = records
            .stops(self.ctx.project.id, |stop| {
                stop.tip == commit
                    || (!stop.tried_again && matches!(stop.why, QueueStopWhy::OtherContent { .. }))
            })
            .map_err(refused)?;
        let decision = rules::decide(&Snapshot {
            now_ms: self.ctx.ledger.now_ms(),
            checks_minutes: project.config.limits.checks_minutes,
            required: project.checks.clone(),
            merged: self.merged(&commit, gathered)?,
            pulls: members::pulls(self.ctx, &gathered.members, record, &checks),
            order: None,
            stops: stops.into_iter().filter_map(stop_held).collect(),
            pauses: Pauses::default(),
            tip: Tip {
                seen_ms: members::first_seen(self.ctx, &commit),
                checks: on_tip.iter().map(members::state_of).collect(),
                commit: commit.clone(),
            },
        });
        let mut notices = decision.notices;
        for action in decision.actions {
            if let Action::Stop(stop) = action {
                self.ctx.held()?;
                records
                    .stop(
                        self.ctx.project.id,
                        QueueStop {
                            why: stop_kept(&stop),
                            tip: commit.clone(),
                            tried_again: false,
                        },
                    )
                    .map_err(refused)?;
                notices.push(Notice::Stopped(stop));
                continue;
            }
            let Some(pull) = pull_of(&action) else {
                continue;
            };
            let Some(member) = gathered
                .members
                .iter_mut()
                .find(|member| member.pull == pull && member.joined())
            else {
                continue;
            };
            let acted = self.act(project, member, action, &checks);
            self.settled(&format!("#{pull}"), acted)?;
            member.read_again(self.ctx, self.ctx.config)?;
        }
        self.forget(&commit, &gathered.members);
        Ok(board::line(&notices, &project.branch))
    }

    fn act(
        &self,
        project: &Project,
        member: &Member,
        action: Action,
        checks: &Checks,
    ) -> Result<(), RunError> {
        let write = |step: &Step| candidate::write(self.ctx, &member.run, step);
        match action {
            Action::Build {
                entered,
                head,
                build,
                on,
                failed,
                misses,
                ..
            } => candidate::build(
                self.ctx,
                member,
                Building {
                    entered,
                    head: &head,
                    k: build,
                    on: &on,
                    failed,
                    misses,
                },
            ),
            Action::AskLanding {
                head,
                build,
                tip,
                waited_ms,
                ..
            } => candidate::ask_landing(
                self.ctx,
                member,
                &Landings {
                    head: &head,
                    k: build,
                    tip: &tip,
                    waited_ms,
                },
            ),
            Action::StepOut { why, .. } => write(&Step::QueueSteppedOut {
                head: member.joined_under().unwrap_or_default().to_owned(),
                k: member.at(),
                why: match why {
                    StepOut::Failed { checks } => QueueSteppedOut::Failed { checks },
                    StepOut::Beside { pull } => QueueSteppedOut::Beside { pull },
                    StepOut::TipRed { checks } => QueueSteppedOut::TipRed { checks },
                },
            }),
            Action::SendBack { head, why, .. } => {
                let why = match why {
                    Fault::Conflict => QueueSentBack::Conflict,
                    Fault::Checks(names) => QueueSentBack::Checks {
                        run: checks
                            .get(&member.pull)
                            .and_then(|checks| failing_run(checks, &names)),
                        names: names.join(", "),
                    },
                };
                write(&Step::QueueSentBack {
                    head: head.clone(),
                    why,
                })?;
                feedback::ask_to_resolve_conflicts(
                    self.ctx.ledger,
                    self.ctx.calls.guard(),
                    &member.run,
                )?;
                self.shows(member, board::out(&head, entry::ROUND_WAITING));
                Ok(())
            }
            Action::Hold { head, why, .. } => {
                let (kind, words) = board::held(&why, &project.branch);
                write(&Step::QueueHeld {
                    head,
                    k: member.at(),
                    kind,
                    words,
                })
            }
            Action::Merge { .. } | Action::Stop(_) => Ok(()),
        }
    }

    fn checks_on(
        &self,
        commit: &str,
        branch: &str,
        names: &[String],
    ) -> Result<Vec<RefCheck>, RunError> {
        let kept = self.ctx.reads().queue.passed.get(commit).cloned();
        if let Some(kept) = kept
            && names
                .iter()
                .all(|name| kept.iter().any(|check| check.name == *name))
        {
            return Ok(kept);
        }
        let checks =
            self.ctx
                .tracker()?
                .ref_checks(self.ctx.repo(), commit, "push", branch, names)?;
        if checks
            .iter()
            .all(|check| check.state == RefCheckState::Passed)
        {
            self.ctx
                .reads()
                .queue
                .passed
                .insert(commit.to_owned(), checks.clone());
        }
        Ok(checks)
    }

    fn answers(&self, project: &Project, members: &mut [Member]) -> Result<Checks, RunError> {
        let mut every = Checks::new();
        for member in members {
            let Some((k, _, content)) = member.made() else {
                continue;
            };
            let commit = content.commit.clone();
            let branch = candidate::branch(member.pull, k);
            let read = self.checks_on(&commit, &branch, &project.checks);
            let about = format!("#{} checks", member.pull);
            match read {
                Ok(checks) => {
                    self.settled(&about, Ok(()))?;
                    let written = self.write_result(project, member, k, &commit, &checks);
                    self.settled(&format!("#{} result", member.pull), written)?;
                    every.insert(member.pull, checks);
                }
                Err(error) => {
                    self.settled(&about, Err(error))?;
                    every.insert(
                        member.pull,
                        project.checks.iter().map(|name| not_read(name)).collect(),
                    );
                }
            }
        }
        Ok(every)
    }

    fn write_result(
        &self,
        project: &Project,
        member: &mut Member,
        k: u32,
        commit: &str,
        checks: &[RefCheck],
    ) -> Result<(), RunError> {
        let overdue = self
            .ctx
            .ledger
            .now_ms()
            .saturating_sub(members::built_ms(self.ctx, member, commit))
            >= project
                .config
                .limits
                .checks_minutes
                .saturating_mul(MINUTE_MS);
        let result = match result_of(checks, overdue) {
            Some(QueueResult::Passed) if member.past.passed.contains(&k) => return Ok(()),
            Some(QueueResult::Passed) => QueueResult::Passed,
            Some(result) if !member.now.answered.contains(&k) => result,
            _ => return Ok(()),
        };
        let head = member.joined_under().unwrap_or_default().to_owned();
        self.write(member, &Step::QueueResult { head, k, result })
    }

    fn merged(&self, tip: &str, gathered: &Gathered) -> Result<Option<rules::Merged>, RunError> {
        let pasts: Vec<(u64, &Past)> = gathered
            .ended
            .iter()
            .map(|(pull, past)| (*pull, past))
            .chain(
                gathered
                    .members
                    .iter()
                    .map(|member| (member.pull, &member.past)),
            )
            .filter(|(_, past)| !past.passed.is_empty())
            .collect();
        if pasts.is_empty() {
            return Ok(None);
        }
        let shape = self.shape(tip)?;
        Ok(members::merged(pasts.into_iter(), tip, &shape))
    }

    fn shape(&self, commit: &str) -> Result<CommitShape, RunError> {
        let kept = self.ctx.reads().queue.shapes.get(commit).cloned();
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let shape = self.ctx.tracker()?.commit_shape(self.ctx.repo(), commit)?;
        self.ctx
            .reads()
            .queue
            .shapes
            .insert(commit.to_owned(), shape.clone());
        Ok(shape)
    }

    fn forget(&self, tip: &str, members: &[Member]) {
        let mut commits = BTreeSet::from([tip.to_owned()]);
        let mut built = BTreeSet::new();
        let last: BTreeSet<&str> = members
            .iter()
            .filter_map(|member| member.past.last_made(member.head.as_deref()?))
            .map(|made| made.content.commit.as_str())
            .collect();
        for member in members {
            if let Some((k, _, content)) = member.made() {
                commits.insert(content.commit.clone());
                built.insert((member.pull, k));
            }
        }
        let mut reads = self.ctx.reads();
        let queue = &mut reads.queue;
        queue.seen.retain(|commit, _| commits.contains(commit));
        queue.shapes.retain(|commit, _| commits.contains(commit));
        queue
            .compared
            .retain(|commit, _| last.contains(commit.as_str()));
        queue.passed.retain(|commit, _| commits.contains(commit));
        queue.landings.retain(|key, _| built.contains(key));
        queue
            .shown
            .retain(|run, _| members.iter().any(|member| member.run == *run));
    }

    fn clean(&self, gathered: &mut Gathered) -> Result<(), RunError> {
        let window: BTreeSet<(u64, u32)> = gathered
            .members
            .iter()
            .filter(|member| member.windowed())
            .map(|member| (member.pull, member.at()))
            .collect();
        let bases: BTreeSet<String> = gathered
            .members
            .iter()
            .filter(|member| member.windowed())
            .filter_map(|member| Some(member.now.candidate.as_ref()?.on.clone()))
            .collect();
        let left = |pull: u64, past: &Past| -> Vec<(u32, String)> {
            let cleared = self
                .ctx
                .reads()
                .queue
                .cleared
                .get(&pull)
                .cloned()
                .unwrap_or_default();
            past.left_over()
                .filter(|(k, _)| !cleared.contains(k) && !window.contains(&(pull, *k)))
                .filter(|(k, _)| {
                    !past
                        .made
                        .iter()
                        .any(|made| made.k == *k && bases.contains(&made.content.commit))
                })
                .map(|(k, head)| (k, head.to_owned()))
                .collect()
        };
        let live: Vec<_> = gathered
            .members
            .iter()
            .map(|member| left(member.pull, &member.past))
            .collect();
        let over: Vec<_> = gathered
            .ended
            .iter()
            .map(|(pull, past)| (*pull, left(*pull, past)))
            .collect();
        if live.iter().all(Vec::is_empty) && over.iter().all(|(_, left)| left.is_empty()) {
            return Ok(());
        }
        let there: BTreeSet<String> = self
            .ctx
            .tracker()?
            .queue_refs(self.ctx.repo())?
            .into_iter()
            .collect();
        for (member, left) in gathered.members.iter_mut().zip(live) {
            for (k, head) in left {
                self.delete(&there, member.pull, k)?;
                self.write(member, &Step::QueueCleared { head, k })?;
            }
        }
        for (pull, left) in over {
            for (k, _) in left {
                self.delete(&there, pull, k)?;
                self.ctx
                    .reads()
                    .queue
                    .cleared
                    .entry(pull)
                    .or_default()
                    .insert(k);
            }
        }
        Ok(())
    }

    fn delete(&self, there: &BTreeSet<String>, pull: u64, k: u32) -> Result<(), RunError> {
        for branch in [
            candidate::branch(pull, k),
            candidate::build_branch(pull, k),
            candidate::landing_branch(pull, k),
        ] {
            if there.contains(&branch) {
                candidate::delete(self.ctx, &branch)?;
            }
        }
        Ok(())
    }

    fn settled(&self, about: &str, done: Result<(), RunError>) -> Result<(), RunError> {
        let error = match done {
            Ok(()) => {
                self.ctx.reads().queue.faults.remove(about);
                return Ok(());
            }
            Err(error @ RunError::LeaseLost(_)) => return Err(error),
            Err(error) => self.ctx.hide(&error.to_string()),
        };
        let mut reads = self.ctx.reads();
        if reads.queue.faults.get(about) != Some(&error) {
            tracing::warn!(
                project = %self.ctx.project.id,
                queue = about,
                "factory: the merge queue waits for a later pass: {error}"
            );
            reads.queue.faults.insert(about.to_owned(), error);
        }
        Ok(())
    }
}

enum Tested {
    None,
    Unread,
    Read(crate::factory::github::read::Comparison),
}

impl Tested {
    fn as_candidate(&self) -> Candidate<'_> {
        match self {
            Tested::None => Candidate::None,
            Tested::Unread => Candidate::Unread,
            Tested::Read(comparison) => Candidate::Read(comparison),
        }
    }
}

fn passing(fault: &TrackerError) -> bool {
    !matches!(
        fault,
        TrackerError::NotFound { .. } | TrackerError::Auth { .. }
    )
}

fn refused(error: QueueError) -> RunError {
    match error {
        QueueError::Store(error) => error.into(),
        error => RunError::Invalid(error.to_string()),
    }
}

fn not_read(name: &str) -> RefCheck {
    RefCheck {
        name: name.to_owned(),
        state: RefCheckState::Pending,
        conclusion: String::new(),
        run: None,
    }
}

fn result_of(checks: &[RefCheck], overdue: bool) -> Option<QueueResult> {
    let named = |wanted: &dyn Fn(&RefCheck) -> bool| {
        let names: Vec<&str> = checks
            .iter()
            .filter(|check| wanted(check))
            .map(|check| check.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    if checks
        .iter()
        .all(|check| check.state == RefCheckState::Passed)
    {
        return Some(QueueResult::Passed);
    }
    if let Some(checks) = named(&|check| check.state == RefCheckState::Failed) {
        return Some(QueueResult::Failed { checks });
    }
    named(&|check| match check.state {
        RefCheckState::Interrupted | RefCheckState::Missing => true,
        RefCheckState::NoRun => overdue,
        _ => false,
    })
    .map(|what| QueueResult::NoResult { what })
}

fn failing_run(checks: &[RefCheck], names: &[String]) -> Option<String> {
    checks
        .iter()
        .filter(|check| check.state == RefCheckState::Failed && names.contains(&check.name))
        .find_map(|check| check.run.clone())
}

fn pull_of(action: &Action) -> Option<u64> {
    match action {
        Action::Build { pull, .. }
        | Action::AskLanding { pull, .. }
        | Action::StepOut { pull, .. }
        | Action::SendBack { pull, .. }
        | Action::Hold { pull, .. } => Some(*pull),
        Action::Merge { .. } | Action::Stop(_) => None,
    }
}

fn stop_kept(stop: &Stop) -> QueueStopWhy {
    match stop.clone() {
        Stop::Check { check, candidates } => QueueStopWhy::Check { check, candidates },
        Stop::TipCheck { check, candidates } => QueueStopWhy::TipCheck { check, candidates },
        Stop::OtherContent { pull, commit } => QueueStopWhy::OtherContent { pull, commit },
    }
}

fn stop_held(stop: QueueStop) -> Option<Stopped> {
    let why = match stop.why {
        QueueStopWhy::Check { check, candidates } => Stop::Check { check, candidates },
        QueueStopWhy::TipCheck { check, candidates } => Stop::TipCheck { check, candidates },
        QueueStopWhy::OtherContent { pull, commit } => Stop::OtherContent { pull, commit },
        QueueStopWhy::Unknown => return None,
    };
    Some(Stopped {
        why,
        tip: stop.tip,
        tried_again: stop.tried_again,
    })
}
