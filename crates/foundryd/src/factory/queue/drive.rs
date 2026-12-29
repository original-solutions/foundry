use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{
    MergeQueue, QueueHold, QueueLine, QueuePress, QueueRecord, QueueStop, QueueStopWhy,
};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::MERGE_QUEUE_SINCE;
use foundry_proto::settings::SharedSettings;

use self::merge::Front;
use super::board::{self, Board};
use super::candidate::{self, Asked as Building};
use super::entry::{self, Answer, Asked, Candidate, Facts, Mode, Press, Project};
use super::history::{Made, Past};
use super::landed::{self, Landed};
use super::members::{self, FactsOf, Failing, Gathered, KeptFacts, Member};
use super::rules::{
    self, Action, BETWEEN_ASKS_MS, Fault, LANDING_MS, MINUTE_MS, Notice, Pauses, Place, Snapshot,
    StepOut, Stop, Stopped, Tip,
};
use crate::factory::github::read::CommitShape;
use crate::factory::github::{RefCheck, RefCheckState, TrackerError};
use crate::factory::ledger::events::CauseStep;
use crate::factory::ledger::steps::{
    QueueJoinedBy, QueueResult, QueueSentBack, QueueSteppedOut, Step,
};
use crate::factory::queue_records::{OUT_LABEL, QueueError, TAKEN_OUT};
use crate::factory::runs::{RunContext, RunError, feedback, merging};

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

mod merge;
mod ordering;

pub use self::ordering::Manager;

const TAKEN_OUT_WORDS: &str = "It was taken out of the queue.";
const TAKEN_OUT_WHY: &str = "it was taken out of the queue";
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

enum Landing {
    Known(Option<rules::Merged>),
    NotAllRead,
}

type Checks = BTreeMap<u64, Vec<RefCheck>>;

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
        let stopped = self.stop_ordering();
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
        let record = match records.adopt(self.ctx.project.id) {
            Ok(record) => record,
            Err(error) => {
                board.line = Some(board::says(NOT_FINISHED));
                return Err(refused(error));
            }
        };
        let done = self.turn(mode, board, record.as_ref());
        if let Err(error) = &done {
            board.line = Some(self.stands(record.as_ref(), error));
        }
        done
    }

    fn stands(&self, record: Option<&QueueRecord>, error: &RunError) -> QueueLine {
        self.stop_kept(record).unwrap_or_else(|| {
            board::says(match error {
                RunError::Tracker(_) => NOT_ANSWERED,
                _ => NOT_FINISHED,
            })
        })
    }

    fn stop_kept(&self, record: Option<&QueueRecord>) -> Option<QueueLine> {
        let stopped = still_stopped(record).next()?;
        board::line(&[stopped], &self.branch())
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
        } else {
            self.stop_ordering()
        };
        self.settled(ORDER, followed)?;
        let mut kept = record.cloned();
        if !ordering && let Some(kept) = &mut kept {
            kept.order.clear();
        }
        let record = kept.as_ref();
        self.show(board, &gathered.members, record);
        if !finished.answered {
            board.line = self
                .stop_kept(record)
                .or_else(|| Some(board::says(NOT_ANSWERED)));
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
                self.ctx.reads().queue.branch = Some(project.branch.clone());
                project
            }
            Err(stopped) => {
                let kept = stopped.fault.as_ref().and_then(|_| self.stop_kept(record));
                let told = stopped.fault.map_or(Ok(()), |fault| Err(fault.into()));
                self.settled("project", told)?;
                self.project_stopped(&gathered.members, &stopped.why);
                self.show(board, &gathered.members, record);
                board.line = kept.or_else(|| Some(board::says(stopped.why)));
                return Ok(());
            }
        };
        let commit = self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), &project.branch)?;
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
        let line = self.work(&project, commit, record, &mut gathered);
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
        let pulls = members::pulls(self.ctx, members, record, &Checks::new());
        let capped = members
            .iter()
            .filter(|member| {
                let press = member
                    .head
                    .as_deref()
                    .and_then(|head| pressed(record, member, head));
                board::sent_back_twice_unwaived(member, press.map_or(&[], |press| &press.waives))
            })
            .map(|member| member.run.clone())
            .collect();
        let shown = {
            let queue = &mut self.ctx.reads().queue;
            queue.capped = capped;
            queue.shown.clone()
        };
        let branch = self.branch();
        board.runs = board::runs(
            members,
            pulls,
            record,
            self.ctx.ledger.now_ms(),
            &shown,
            &branch,
        );
    }

    fn branch(&self) -> String {
        let branch = self.ctx.reads().queue.branch.clone();
        branch.unwrap_or_else(|| "the default branch".to_owned())
    }

    fn project_stopped(&self, members: &[Member], why: &str) {
        let branch = self.branch();
        for member in members.iter().filter(|member| !member.joined()) {
            if let Some(head) = &member.head
                && board::standing(member, head, &branch).is_empty()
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
        self.write(member, &Step::QueueLeft { head, why })?;
        self.ctx.reads().queue.failing.remove(&member.pull);
        Ok(())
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
        let tested = self.tested(member, &head)?;
        let answers = |facts: &Facts| {
            let answer = entry::judge(facts, mode, press.as_ref(), tested.as_candidate());
            self.with_put_aside(member, &head, &project.branch, press.as_ref(), answer)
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

    fn facts(
        &self,
        project: &Project,
        member: &Member,
        head: &str,
        reading: Reading,
    ) -> Result<(Facts, bool), RunError> {
        let repo = self.ctx.repo();
        let issue = member.run.issue();
        let issue_events = self.ctx.ledger.issue_events(repo, issue)?;
        let snapped = self.ctx.snapped(issue);
        let of = FactsOf {
            project: project.clone(),
            head: head.to_owned(),
            events: issue_events.len(),
            issue_updated: snapped.map(|issue| issue.updated_at.clone()),
        };
        let now_ms = self.ctx.ledger.now_ms();
        if reading == Reading::MayKeep && !member.windowed() {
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
                issue_events: &issue_events,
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
        branch: &str,
        press: Option<&Press>,
        answer: Answer,
    ) -> Answer {
        let mut asides: Vec<entry::Hold> = board::standing(member, head, branch)
            .iter()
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
        let pair = (on.clone(), content.commit.clone());
        let kept = self.ctx.reads().queue.compared.get(&pair).cloned();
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
                    .insert(pair, comparison.clone());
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
        let (checks, unread) = self.answers(project, &mut gathered.members)?;
        let records = self.ctx.ledger.queue_records();
        self.ctx.held()?;
        self.read_what_landed(&commit, gathered)?;
        let behind = self.behind_a_stop(&commit, record)?;
        let here = |pull: u64| gathered.members.iter().any(|member| member.pull == pull);
        let stops = records
            .stops(self.ctx.project.id, |stop| {
                stop.tip == commit
                    || behind.contains(&stop.tip)
                    || matches!(stop.why, QueueStopWhy::OtherContent { pull, .. }
                        if !stop.tried_again || here(pull))
            })
            .map_err(refused)?;
        let merged = match self.merged(&commit, gathered)? {
            Landing::Known(merged) => merged,
            Landing::NotAllRead => {
                let kept = self.stop_kept(record);
                return Ok(kept.or_else(|| Some(board::says(NOT_ANSWERED))));
            }
        };
        let mut pulls = members::pulls(self.ctx, &gathered.members, record, &checks);
        pulls
            .retain(|pull| !(matches!(pull.place, Place::Out(_)) && unread.contains(&pull.number)));
        let decision = rules::decide(&Snapshot {
            now_ms: self.ctx.ledger.now_ms(),
            checks_minutes: project.config.limits.checks_minutes,
            required: project.checks.clone(),
            merged,
            pulls,
            order: record.map(|record| members::named(&gathered.members, &record.order)),
            stops: stops.into_iter().filter_map(stop_held).collect(),
            pauses: Pauses::default(),
            tip: Tip {
                seen_ms: members::first_seen(self.ctx, &commit),
                checks: on_tip.iter().map(members::state_of).collect(),
                commit: commit.clone(),
            },
        });
        let mut notices = decision.notices;
        let (last, first): (Vec<Action>, Vec<Action>) =
            decision.actions.into_iter().partition(merges);
        for action in first.into_iter().chain(last) {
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
            let about = if merges(&action) && member.windowed() {
                merge::about(pull)
            } else {
                format!("#{pull}")
            };
            let acted = self.asked(self.act(project, member, action, &checks, &commit));
            if acted.is_ok() {
                self.settled(&merge::about(pull), Ok(()))?;
            }
            self.settled(&about, acted)?;
            member.read_again(self.ctx, self.ctx.config)?;
            if member.now.sending.is_some() {
                break;
            }
            if member.past.merged.is_some() {
                let read = self.asked(self.read_what_landed(&commit, gathered));
                self.settled(&format!("#{pull} landed"), read)?;
                notices.retain(|notice| !matches!(notice, Notice::TipRed { .. }));
                notices.extend(still_stopped(records.read(self.ctx.project.id)?.as_ref()));
            }
        }
        self.forget(&commit, &gathered.members);
        notices.extend(self.untested_behind(project, &commit)?);
        let line = board::line(&notices, &project.branch);
        let waits = !unread.is_empty() || self.unanswered.get();
        Ok(line.or_else(|| waits.then(|| board::says(NOT_ANSWERED))))
    }

    fn asked(&self, done: Result<(), RunError>) -> Result<(), RunError> {
        if matches!(done, Err(RunError::Tracker(_))) {
            self.unanswered.set(true);
        }
        done
    }

    fn act(
        &self,
        project: &Project,
        member: &mut Member,
        action: Action,
        checks: &Checks,
        tip: &str,
    ) -> Result<(), RunError> {
        let run = member.run.clone();
        let write = |step: &Step| candidate::write(self.ctx, &run, step);
        match action {
            Action::Build {
                entered,
                head,
                build,
                on,
                failed,
                misses,
                ..
            } => self.build(
                member,
                Building {
                    entered,
                    head: &head,
                    k: build,
                    on: &on,
                    tip,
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
            } => {
                let front = Front {
                    head: &head,
                    k: build,
                    tip: &tip,
                    waited_ms,
                };
                if !member.windowed() {
                    return self.ask_landing(project, member, &front);
                }
                self.merge(project, member, &front)
            }
            Action::StepOut { why, .. } => write(&Step::QueueSteppedOut {
                head: member.joined_under().unwrap_or_default().to_owned(),
                k: member.at(),
                why: match why {
                    StepOut::Failed { checks } => QueueSteppedOut::Failed { checks },
                    StepOut::Beside { pull } => QueueSteppedOut::Beside { pull },
                    StepOut::TipRed { checks } => QueueSteppedOut::TipRed { checks },
                    StepOut::Unanswered { .. } => QueueSteppedOut::Unanswered,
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
                self.ask_a_round(member)?;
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
            Action::Merge {
                head, build, tip, ..
            } => {
                let front = Front {
                    head: &head,
                    k: build,
                    tip: &tip,
                    waited_ms: 0,
                };
                self.merge(project, member, &front)
            }
            Action::Stop(_) => Ok(()),
        }
    }

    fn build(&self, member: &Member, asked: Building<'_>) -> Result<(), RunError> {
        let (head, k) = (asked.head.to_owned(), asked.k);
        let now_ms = self.ctx.ledger.now_ms();
        let failing = self
            .ctx
            .reads()
            .queue
            .failing
            .get(&member.pull)
            .filter(|failing| failing.head == head)
            .cloned();
        if let Some(failing) = &failing
            && failing.times > 1
            && now_ms.saturating_sub(failing.last_ms) < BETWEEN_ASKS_MS
        {
            self.unanswered.set(true);
            return Ok(());
        }
        let error = match candidate::build(self.ctx, member, asked) {
            Ok(()) => {
                self.ctx.reads().queue.failing.remove(&member.pull);
                return Ok(());
            }
            Err(error @ RunError::LeaseLost(_)) => return Err(error),
            Err(error) => error,
        };
        let failing = Failing {
            waited_ms: failing.as_ref().map_or(0, |failing| {
                let since = now_ms.saturating_sub(failing.last_ms);
                failing.waited_ms + since.min(BETWEEN_ASKS_MS)
            }),
            last_ms: now_ms,
            times: failing.as_ref().map_or(1, |failing| failing.times + 1),
            head: head.clone(),
        };
        if failing.waited_ms >= LANDING_MS || member.unanswered() {
            candidate::write(
                self.ctx,
                &member.run,
                &Step::QueueSteppedOut {
                    head,
                    k,
                    why: QueueSteppedOut::Unanswered,
                },
            )?;
            self.ctx.reads().queue.failing.remove(&member.pull);
            self.unanswered.set(true);
            tracing::warn!(
                project = %self.ctx.project.id,
                pull = member.pull,
                "factory: a build with no answer steps aside in the merge queue: {}",
                self.ctx.hide(&error.to_string())
            );
            return Ok(());
        }
        self.ctx.reads().queue.failing.insert(member.pull, failing);
        Err(error)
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

    fn checks_on_the_head(&self, head: &str, names: &[String]) -> Result<Vec<RefCheck>, RunError> {
        let checks = self
            .ctx
            .tracker()?
            .actions_checks(self.ctx.repo(), head, names)?;
        Ok(checks.into_iter().map(RefCheck::from).collect())
    }

    fn answers(
        &self,
        project: &Project,
        members: &mut [Member],
    ) -> Result<(Checks, BTreeSet<u64>), RunError> {
        let mut every = Checks::new();
        let mut unread = BTreeSet::new();
        for member in members {
            let Some((k, _, content)) = member.made() else {
                continue;
            };
            let commit = content.commit.clone();
            let branch = candidate::branch(member.pull, k);
            let read = if member.joined_under() == Some(commit.as_str()) {
                self.checks_on_the_head(&commit, &project.checks)
            } else {
                self.checks_on(&commit, &branch, &project.checks)
            };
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
                    unread.insert(member.pull);
                    every.insert(
                        member.pull,
                        project.checks.iter().map(|name| not_read(name)).collect(),
                    );
                }
            }
        }
        Ok((every, unread))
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

    fn merged(&self, tip: &str, gathered: &Gathered) -> Result<Landing, RunError> {
        let pasts = gathered.pasts();
        if pasts.iter().all(|(_, past)| past.passed.is_empty()) {
            return Ok(Landing::Known(None));
        }
        let shape = self.shape(tip)?;
        let mut found = members::merged(&pasts, tip, &shape, None);
        if found.is_none() {
            found = match landed::as_the_tip(self.ctx, gathered, &pasts, tip)? {
                Landed::By(pull, head) => members::merged(&pasts, tip, &shape, Some(&(pull, head))),
                Landed::Nobody => None,
                Landed::NotAllRead => return Ok(Landing::NotAllRead),
            };
        }
        let merged = found
            .map(|merged| self.as_built(&pasts, merged))
            .transpose()?;
        Ok(Landing::Known(merged))
    }

    fn as_built(
        &self,
        pasts: &[(u64, &Past)],
        mut merged: rules::Merged,
    ) -> Result<rules::Merged, RunError> {
        if merged.onto != merged.parent
            && let Some(tree) = members::tree_of(pasts, &merged.onto)
            && self.shape(&merged.parent)?.tree == tree
        {
            merged.onto.clone_from(&merged.parent);
        }
        Ok(merged)
    }

    fn behind_a_stop(
        &self,
        tip: &str,
        record: Option<&QueueRecord>,
    ) -> Result<Vec<String>, RunError> {
        let left = record.is_some_and(|record| {
            record.stops.iter().any(|stop| {
                stop.tip != tip && matches!(stop.why, QueueStopWhy::OtherContent { .. })
            })
        });
        if left {
            return Ok(self.shape(tip)?.parents);
        }
        Ok(Vec::new())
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
        let last: BTreeSet<(&str, &str)> = members
            .iter()
            .filter_map(|member| member.past.last_made(member.head.as_deref()?))
            .map(|made| (made.on.as_str(), made.content.commit.as_str()))
            .collect();
        for member in members {
            if member.unanswered() {
                commits.insert(member.aside_key());
            }
            if let Some((k, _, content)) = member.made() {
                commits.insert(content.commit.clone());
                built.insert((member.pull, k));
            }
        }
        let mut reads = self.ctx.reads();
        let queue = &mut reads.queue;
        let parents = queue.shapes.get(tip).map(|shape| shape.parents.clone());
        commits.extend(parents.into_iter().flatten());
        let sent = members.iter().filter_map(|member| {
            let (_, sha) = member.past.merged.as_ref()?;
            Some(sha.clone())
        });
        commits.extend(sent);
        commits.extend(queue.untested.iter().map(|(_, sha)| sha.clone()));
        queue.verified.retain(|sha| commits.contains(sha));
        queue.seen.retain(|commit, _| commits.contains(commit));
        queue.shapes.retain(|commit, _| commits.contains(commit));
        queue
            .compared
            .retain(|(on, commit), _| last.contains(&(on.as_str(), commit.as_str())));
        queue.passed.retain(|commit, _| commits.contains(commit));
        queue.landings.retain(|key, landing| {
            built.contains(key)
                || landing.tip == tip
                    && members
                        .iter()
                        .any(|member| member.asked_under(key.0, key.1))
        });
        queue
            .failing
            .retain(|pull, _| members.iter().any(|member| member.pull == *pull));
        queue
            .facts
            .retain(|run, _| members.iter().any(|member| member.run == *run));
        queue
            .shown
            .retain(|run, _| members.iter().any(|member| member.run == *run));
    }

    fn clean(&self, gathered: &mut Gathered) -> Result<bool, RunError> {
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

fn merges(action: &Action) -> bool {
    matches!(action, Action::Merge { .. } | Action::AskLanding { .. })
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
        | Action::Hold { pull, .. }
        | Action::Merge { pull, .. } => Some(*pull),
        Action::Stop(_) => None,
    }
}

fn stop_kept(stop: &Stop) -> QueueStopWhy {
    match stop.clone() {
        Stop::Check { check, candidates } => QueueStopWhy::Check { check, candidates },
        Stop::TipCheck { check, candidates } => QueueStopWhy::TipCheck { check, candidates },
        Stop::OtherContent { pull, commit } => QueueStopWhy::OtherContent { pull, commit },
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

fn still_stopped(record: Option<&QueueRecord>) -> impl Iterator<Item = Notice> + '_ {
    record
        .into_iter()
        .flat_map(|record| record.stops.iter().cloned())
        .filter(|stop| !stop.tried_again)
        .filter_map(stop_held)
        .map(|stopped| Notice::Stopped(stopped.why))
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
