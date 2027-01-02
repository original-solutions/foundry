use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{MergeQueue, QueueHold, QueueLine, QueuePress, QueueRecord, RunQueue};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::MERGE_QUEUE_SINCE;
use foundry_proto::settings::SharedSettings;

use super::board::{self, Board};
use super::candidate;
use super::entry::{self, Answer, Asked, Facts, Mode, Press, Project};
use super::history::Past;
use super::members::{self, FactsOf, Gathered, KeptFacts, Member};
use super::rules::{self, BETWEEN_ASKS_MS, Pauses, Snapshot};
use crate::factory::github::read::Mergeable;
use crate::factory::github::{RefCheck, RefCheckState, TrackerError};
use crate::factory::ledger::events::CauseStep;
use crate::factory::ledger::steps::{QueueHeldKind, QueueJoinedBy, QueueSentBack, Step};
use crate::factory::queue_records::{OUT_LABEL, QueueError, TAKEN_OUT};
use crate::factory::runs::faults::Faults;
use crate::factory::runs::{RunContext, RunError, feedback, merging};

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

mod merge;
mod ordering;
mod repair;

pub use self::ordering::Manager;

const TAKEN_OUT_WORDS: &str = "It was taken out of the queue.";
const TAKEN_OUT_WHY: &str = "it was taken out of the queue";
const QUEUE_OFF: &str = "the merge queue of this project is off";
const RELEASE_MANAGER_OFF: &str = "the Release Manager is off for this project";
const NOTE_WAITED: &str =
    "The Release Manager could not be asked within 8 minutes, so the note was not passed on.";
const TURNED_OFF_WHY: &str = "the queue was turned off";
const NOT_ANSWERED: &str = "Waiting for GitHub to answer";
const ORDER: &str = "the order";
const NOT_FINISHED: &str = "Waiting: the last pass could not finish";

pub fn drive(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    me: MachineId,
    newest: merging::Settings<'_>,
    manager: &dyn Manager,
) -> Result<Board, RunError> {
    let driver = Driver {
        ctx,
        shared,
        me,
        newest,
        manager,
        unanswered: Cell::new(false),
    };
    let mut board = Board::default();
    let done = match ctx.settings.project.merge_queue {
        MergeQueue::Press => driver.go(Mode::Press, &mut board),
        MergeQueue::Auto => driver.go(Mode::Auto, &mut board),
        MergeQueue::Off => driver.close(),
    };
    driver.settled("queue", done)?;
    Ok(board)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    MayKeep,
    Afresh,
    Live,
}

struct Driver<'a, 'b> {
    ctx: &'a RunContext<'b>,
    shared: &'a SharedSettings,
    me: MachineId,
    newest: merging::Settings<'a>,
    manager: &'a dyn Manager,
    unanswered: Cell<bool>,
}

impl Driver<'_, '_> {
    fn close(&self) -> Result<(), RunError> {
        self.ctx.held()?;
        let generation = Some(self.ctx.ledger.generation());
        if self.ctx.reads().queue.closed == generation {
            return Ok(());
        }
        let runs = self
            .ctx
            .ledger
            .lock()
            .runs_that_joined_a_queue(self.ctx.repo())?;
        let stopped = self.stop_ordering(QUEUE_OFF);
        let mut done = stopped.is_ok();
        self.settled(ORDER, stopped)?;
        if !runs.is_empty() {
            let blocks = BTreeMap::new();
            let mut gathered = members::gather(self.ctx, self.ctx.config, &blocks, Some(&runs))?;
            done &= self.finish_sent(&mut gathered)?.over;
            for member in &mut gathered.members {
                if member.now.sending.is_some() && member.past.merged.is_none() {
                    continue;
                }
                let left = self.leave(member, TURNED_OFF_WHY);
                done &= left.is_ok();
                self.settled(&format!("#{} left", member.pull), left)?;
            }
            done &= self.clean(&mut gathered)?;
        }
        if done {
            self.ctx.reads().queue.closed = generation;
        }
        Ok(())
    }

    fn go(&self, mode: Mode, board: &mut Board) -> Result<(), RunError> {
        self.ctx.held()?;
        {
            let queue = &mut self.ctx.reads().queue;
            queue.closed = None;
            queue.judge_under(self.ctx.ledger.generation());
        }
        let records = self.ctx.ledger.queue_records();
        let project = self.ctx.project.id;
        let record = match records
            .take_try_again(project)
            .and_then(|_| records.adopt(project))
        {
            Ok(record) => record,
            Err(error) => {
                board.line = Some(board::says(NOT_FINISHED));
                return Err(refused(error));
            }
        };
        let done = self.turn(mode, board, record.as_ref());
        if let Err(error) = &done {
            board.line = Some(board::says(match error {
                RunError::Tracker(_) => NOT_ANSWERED,
                _ => NOT_FINISHED,
            }));
        }
        done
    }

    fn turn(
        &self,
        mode: Mode,
        board: &mut Board,
        record: Option<&QueueRecord>,
    ) -> Result<(), RunError> {
        let blocks = members::blocked(self.ctx);
        let mut gathered = members::gather(self.ctx, self.ctx.config, &blocks, None)?;
        let finished = self.finish_sent(&mut gathered)?;
        let ordering = self.ctx.settings.project.release_manager;
        let followed = if ordering {
            self.follow_the_order()
                .and_then(|()| self.refuse_a_late_note())
        } else {
            self.stop_ordering(RELEASE_MANAGER_OFF)
        };
        self.settled(ORDER, followed)?;
        let mut kept = record.cloned();
        if !ordering && let Some(kept) = &mut kept {
            kept.order.clear();
        }
        let record = kept.as_ref();
        self.show(board, &gathered.members, record);
        if !finished.answered {
            board.line = Some(board::says(NOT_ANSWERED));
            return Ok(());
        }
        if let Some(why) = self.behind(self.shared)? {
            board.line = Some(board::says(why));
            return Ok(());
        }
        let pauses = self.pauses(self.shared);
        if pauses != Pauses::default() {
            board.line = Some(board::paused());
            return Ok(());
        }
        let project = match entry::project(self.ctx.tracker()?, self.ctx.repo()) {
            Ok(project) => {
                self.settled("project", Ok(()))?;
                project.with_gate(self.shared.council_gate(self.ctx.project.id))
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
        for member in &mut gathered.members {
            if member.past.merged.is_some() {
                continue;
            }
            let judged = self.asked(self.judge(&project, record, mode, member, Reading::MayKeep));
            self.settled(&format!("#{} judged", member.pull), judged)?;
        }
        if ordering {
            let applied = self.apply_the_order(&mut gathered.members, &mut kept);
            self.settled("the Release Manager's order", applied)?;
        }
        let record = kept.as_ref();
        self.show(board, &gathered.members, record);
        let line = self.work(&project, record, &mut gathered);
        self.show(board, &gathered.members, record);
        board.line = line?;
        if ordering {
            let asked = self.ask_for_an_order(&gathered.members, record);
            self.settled("the Release Manager's question", asked)?;
        }
        let cleaned = self.clean(&mut gathered).map(drop);
        self.settled("branches", cleaned)
    }

    fn pauses(&self, shared: &SharedSettings) -> Pauses {
        let pauses = merging::pauses(self.ctx, shared, self.me);
        Pauses {
            factory: pauses.factory,
            project: !pauses.switch_on,
            machine: pauses.machine,
        }
    }

    fn behind(&self, shared: &SharedSettings) -> Result<Option<String>, RunError> {
        let links = self.ctx.ledger.lock().last_links()?;
        let behind = shared.names_behind(self.me, &links, MERGE_QUEUE_SINCE);
        Ok(entry::waits_for(&behind))
    }

    fn ask_a_round(&self, member: &Member) -> Result<(), RunError> {
        feedback::ask_to_resolve_conflicts(
            self.ctx.ledger,
            self.ctx.calls.guard(),
            &member.run,
            CauseStep::Pass,
        )
        .map(drop)
    }

    fn show(&self, board: &mut Board, members: &[Member], record: Option<&QueueRecord>) {
        let shown = self.ctx.reads().queue.shown.clone();
        board.runs = board::runs(
            members,
            members::pulls(members, record),
            record,
            self.ctx.ledger.now_ms(),
            &shown,
        );
    }

    fn project_stopped(&self, members: &[Member], why: &str) {
        for member in members.iter().filter(|member| !member.joined()) {
            if let Some(head) = &member.head
                && board::standing(member, head).is_none()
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

    fn shows(&self, member: &Member, card: RunQueue) {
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
        mode: Mode,
        member: &mut Member,
        reading: Reading,
    ) -> Result<(), RunError> {
        if feedback::sent_back_unasked(&member.events) {
            self.ask_a_round(member)?;
            member.read_again(self.ctx, self.ctx.config)?;
        }
        let Some(head) = member.head.clone() else {
            return self.leave(member, entry::NOT_AT_PR_OPEN);
        };
        if feedback::waiting(&member.events) {
            self.leave(member, entry::ROUND_WAITING)?;
            self.shows(member, board::out(&head, entry::ROUND_WAITING.to_owned()));
            return Ok(());
        }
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
        let press = pressed(record, member, &head).map(|press| Press {
            head: press.head.clone(),
            waives: press.waives.clone(),
        });
        let answers = |facts: &Facts| {
            let answer = entry::judge(facts, mode, press.as_ref());
            self.with_put_aside(member, &head, press.as_ref(), answer)
        };
        let (mut facts, kept) = self.facts(project, member, &head, reading)?;
        let mut answer = answers(&facts);
        if kept && answer == Answer::In && member.joined_under() != Some(head.as_str()) {
            (facts, _) = self.facts(project, member, &head, Reading::Afresh)?;
            answer = answers(&facts);
        }
        if let Some(fault) = facts.fault()
            && member.joined()
            && passing(fault)
        {
            return Err(fault.clone().into());
        }
        let failed = entry::checks_failed(&facts);
        match answer {
            Answer::In => {
                if member.joined_under() != Some(head.as_str()) {
                    let by = match press {
                        Some(_) => QueueJoinedBy::Press,
                        None => QueueJoinedBy::Itself,
                    };
                    self.write(member, &Step::QueueJoined { head, by })?;
                }
                self.ctx.reads().queue.shown.remove(&member.run);
            }
            Answer::Out { why } => {
                self.leave(member, &why)?;
                let card = RunQueue {
                    checks_failed: failed,
                    ..board::out(&head, why)
                };
                self.shows(member, card);
                if failed && mode == Mode::Auto {
                    self.repair_checks(project, member, &head)?;
                }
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

    fn facts(
        &self,
        project: &Project,
        member: &Member,
        head: &str,
        reading: Reading,
    ) -> Result<(Facts, bool), RunError> {
        let repo = self.ctx.repo();
        let issue = member.run.issue();
        let events = self.ctx.ledger.read(&member.run)?;
        let snapped = self.ctx.snapped(issue);
        let of = FactsOf {
            project: project.clone(),
            head: head.to_owned(),
            events: events.len(),
            issue_updated: snapped.map(|issue| issue.updated_at.clone()),
        };
        let now_ms = self.ctx.ledger.now_ms();
        if reading == Reading::MayKeep {
            let reads = self.ctx.reads();
            let kept = reads.queue.facts.get(&member.run).filter(|kept| {
                kept.of == of && now_ms.saturating_sub(kept.read_ms) < BETWEEN_ASKS_MS
            });
            if let Some(kept) = kept {
                return Ok((kept.facts.clone(), true));
            }
        }
        let facts = entry::read(
            self.ctx.tracker()?,
            project,
            &Asked {
                identity: &self.ctx.project.identity(),
                repo,
                pr: member.pull,
                run: &member.run,
                events: &events,
                issue_open: snapped.is_some() && reading != Reading::Live,
            },
        );
        let mut reads = self.ctx.reads();
        if facts.fault().is_some() {
            reads.queue.facts.remove(&member.run);
        } else {
            let kept = KeptFacts {
                of,
                read_ms: now_ms,
                facts: facts.clone(),
            };
            reads.queue.facts.insert(member.run.clone(), kept);
        }
        drop(reads);
        Ok((facts, false))
    }

    fn with_put_aside(
        &self,
        member: &Member,
        head: &str,
        press: Option<&Press>,
        answer: Answer,
    ) -> Answer {
        let mut asides: Vec<entry::Hold> = board::standing(member, head)
            .into_iter()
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

    fn work(
        &self,
        project: &Project,
        record: Option<&QueueRecord>,
        gathered: &mut Gathered,
    ) -> Result<Option<QueueLine>, RunError> {
        self.ctx.held()?;
        for member in &mut gathered.members {
            if let Some(head) = member.now.lost.clone() {
                let held = Step::QueueHeld {
                    head,
                    k: member.past.next(),
                    kind: QueueHeldKind::AnswerLost,
                    words: board::ANSWER_LOST.to_owned(),
                };
                self.write(member, &held)?;
            }
        }
        let line = rules::line(&Snapshot {
            now_ms: self.ctx.ledger.now_ms(),
            pulls: members::pulls(&gathered.members, record),
            order: record.map(|record| members::named(&gathered.members, &record.order)),
        });
        for pull in line {
            let Some(member) = gathered
                .members
                .iter_mut()
                .find(|member| member.pull == pull && member.past.merged.is_none())
            else {
                continue;
            };
            let taken = self.asked(self.take(project, member));
            self.settled(&merge::about(pull), taken)?;
            member.read_again(self.ctx, self.ctx.config)?;
            if member.now.sending.is_some() {
                break;
            }
        }
        let mut red = Vec::new();
        let read = self.asked(self.tip(project, &gathered.members, &mut red));
        self.settled("the tip", read)?;
        if !red.is_empty() {
            return Ok(Some(board::red(&red, &project.branch)));
        }
        Ok(self.unanswered.get().then(|| board::says(NOT_ANSWERED)))
    }

    fn take(&self, project: &Project, member: &mut Member) -> Result<(), RunError> {
        let Some(head) = member.joined_under().map(str::to_owned) else {
            return Ok(());
        };
        let pull = self
            .ctx
            .tracker()?
            .pull_to_merge(self.ctx.repo(), member.pull)?;
        match pull.mergeable {
            Mergeable::Unknown => Ok(()),
            Mergeable::Mergeable => self.merge(project, member, &head),
            Mergeable::Conflicting if pull.head_sha == head => {
                if !self.still_stands(project, member, &head)? {
                    return Ok(());
                }
                let why = QueueSentBack::Conflict;
                let sent_back = Step::QueueSentBack {
                    head: head.clone(),
                    why,
                };
                self.write(member, &sent_back)?;
                self.ask_a_round(member)?;
                self.shows(member, board::out(&head, entry::ROUND_WAITING));
                Ok(())
            }
            Mergeable::Conflicting => Ok(()),
        }
    }

    fn tip(
        &self,
        project: &Project,
        members: &[Member],
        red: &mut Vec<String>,
    ) -> Result<(), RunError> {
        let tip = self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), &project.branch)?;
        self.forget(&tip, members);
        let checks = self.checks_on(&tip, &project.branch, &project.checks)?;
        red.extend(
            checks
                .into_iter()
                .filter(|check| check.state == RefCheckState::Failed)
                .map(|check| check.name),
        );
        Ok(())
    }

    fn asked(&self, done: Result<(), RunError>) -> Result<(), RunError> {
        if matches!(done, Err(RunError::Tracker(_))) {
            self.unanswered.set(true);
        }
        done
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

    fn forget(&self, tip: &str, members: &[Member]) {
        let here: BTreeSet<_> = members.iter().map(|member| &member.run).collect();
        let queue = &mut self.ctx.reads().queue;
        queue.passed.retain(|commit, _| commit == tip);
        queue.facts.retain(|run, _| here.contains(run));
        queue.shown.retain(|run, _| here.contains(run));
    }

    fn clean(&self, gathered: &mut Gathered) -> Result<bool, RunError> {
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
                .filter(|(k, _)| !cleared.contains(k))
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
            return Ok(true);
        }
        let mut done = true;
        let there: BTreeSet<String> = self
            .ctx
            .tracker()?
            .queue_refs(self.ctx.repo())?
            .into_iter()
            .collect();
        for (member, left) in gathered.members.iter_mut().zip(live) {
            for (k, head) in left {
                let gone = self
                    .delete(&there, member.pull, k)
                    .and_then(|()| self.write(member, &Step::QueueCleared { head, k }));
                done &= gone.is_ok();
                self.settled(&candidate::branch(member.pull, k), gone)?;
            }
        }
        for (pull, left) in over {
            for (k, _) in left {
                let gone = self.delete(&there, pull, k);
                done &= gone.is_ok();
                if gone.is_ok() {
                    self.ctx
                        .reads()
                        .queue
                        .cleared
                        .entry(pull)
                        .or_default()
                        .insert(k);
                }
                self.settled(&candidate::branch(pull, k), gone)?;
            }
        }
        Ok(done)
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
        Faults::settle(
            self.ctx,
            |reads| &mut reads.queue.faults,
            about,
            done,
            |error| {
                tracing::warn!(
                    project = %self.ctx.project.id,
                    queue = about,
                    "factory: the merge queue waits for a later pass: {error}"
                );
            },
        )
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

fn pressed<'a>(
    record: Option<&'a QueueRecord>,
    member: &Member,
    head: &str,
) -> Option<&'a QueuePress> {
    record?
        .presses
        .iter()
        .find(|press| press.run == member.run && press.head == head)
}
