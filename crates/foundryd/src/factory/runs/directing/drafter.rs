use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use foundry_proto::director_thread::{CouncilAsked, DirectorEventKind, DirectorWork};
use foundry_proto::factory::{
    DirectorCitation, DirectorDraft, DirectorQuestion, DirectorRecord, DirectorState, DirectorStop,
    HeldAnswer, HeldCitation, HeldDraft, HeldDraftKind, HeldLearning, HeldRetry, IssueKey, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::messages::COUNCIL_FIRST_SINCE;
use foundry_proto::settings::SharedSettings;

use super::super::RunProject;
use super::super::gating::UNSEEN_PASSES;
use super::super::progress::Seen;
use super::{
    BUSY, CANNOT_BE_TOLD, Council, LEFT_DRAFTING, MACHINES_PAUSED, NEWER, NO_ANSWER, NO_MACHINE,
    NO_SLOT, TIMED_OUT, WAITS_FOR_THE_COUNCIL, WROTE,
};
use crate::factory::director_records::{DirectorRecordError, DirectorRecords, Move};
use crate::factory::director_thread::Happened;
use crate::factory::gate;
use crate::factory::github::Commenting;
use crate::factory::github::read::is_factory_comment;
use crate::factory::job_failure::JobFailure;
use crate::factory::placing::{self, Floor};
use crate::factory::receipt;
use crate::factory::text::sha256;
use crate::factory::worker::{
    DirectorCitation as Cited, DirectorComment, DirectorCouncil, DirectorPullRequest,
    DirectorRequest, DirectorResult, DirectorStart, DirectorState as Reading, FleetView, Guard,
    LeaseLost, Target, Worker, WorkerError,
};
use crate::lock::lock;
use crate::store::factory::StoredDirector;

pub trait Room {
    fn take(&self, run: &RunId) -> bool;

    fn give(&self);

    fn place(
        &self,
        view: &dyn FleetView,
        shared: &SharedSettings,
        login: &str,
        run: &RunId,
        name: &str,
        floor: Floor,
    ) -> Result<MachineId, placing::Refused>;
}

enum Launched {
    Started(WorkspaceId, (String, String)),
    CannotBeTold(String),
    Later,
    Failed,
}

pub struct Drafter<'a> {
    pub project: &'a RunProject,
    pub guard: &'a dyn Guard,
    pub me: MachineId,
    pub tracker: &'a dyn Commenting,
    pub worker: &'a dyn Worker,
    pub view: &'a dyn FleetView,
    pub shared: &'a SharedSettings,
    pub effort: String,
    pub instructors: &'a [String],
    pub room: &'a dyn Room,
    pub unseen: &'a Mutex<BTreeMap<RunId, u32>>,
    pub resent: &'a Mutex<BTreeSet<RunId>>,
    pub director: DirectorRecords,
    pub drafts: &'a RefCell<Vec<StoredDirector>>,
    pub council: &'a Council,
}

impl Drafter<'_> {
    pub fn drafting(&self) -> Vec<DirectorRecord> {
        self.drafts
            .borrow()
            .iter()
            .map(|held| held.record.clone())
            .filter(|record| {
                matches!(record.state, DirectorState::Drafting { .. })
                    && matches!(record.stop, DirectorStop::NeedsInfo { .. })
            })
            .collect()
    }

    pub fn draft(&self, run: &RunId, seen: &Seen, ready: bool) -> Result<(), LeaseLost> {
        let read = self.director.read(run);
        let record = match read {
            Ok(Some(held)) if matches!(held.record.stop, DirectorStop::NeedsInfo { .. }) => {
                held.record
            }
            Ok(_) => return Ok(()),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stop's director record could not be read, so it is not drafted this pass: {error}"
                );
                return Ok(());
            }
        };
        match record.state.clone() {
            DirectorState::Waiting if ready => self.start(run, seen, &record),
            DirectorState::Drafting { machine, workspace } => {
                self.follow(run, seen, &record, machine, workspace)
            }
            _ => {
                self.finished(run);
                Ok(())
            }
        }
    }

    pub fn unvisited(&self, visited: &BTreeSet<RunId>) -> Result<Vec<RunId>, LeaseLost> {
        let mut ended = Vec::new();
        for record in self.drafting() {
            if !visited.contains(&record.run) {
                self.guard.check()?;
                if self.unread_ended(&record.run, &record.state)? {
                    ended.push(record.run);
                }
            }
        }
        Ok(ended)
    }

    pub fn sweep(
        &self,
        drafting: &[DirectorRecord],
        labelled: &BTreeSet<IssueKey>,
        newest: &BTreeMap<IssueKey, &RunId>,
    ) -> Result<(), LeaseLost> {
        for record in drafting {
            let issue = record.run.issue();
            let reason = if !labelled.contains(&issue) {
                LEFT_DRAFTING
            } else if newest
                .get(&issue)
                .is_some_and(|run| run.attempt() > record.run.attempt())
            {
                NEWER
            } else {
                continue;
            };
            self.write(
                &record.run,
                &record.state,
                DirectorState::Dead,
                Some(reason.into()),
                None,
            )?;
        }
        Ok(())
    }

    pub fn cleanup(&self) -> Result<(), LeaseLost> {
        let records = self.drafts.borrow().clone();
        for held in &records {
            let keep = match &held.record.state {
                DirectorState::Drafting { workspace, .. } => Some(*workspace),
                _ => None,
            };
            self.retire(&held.record.run, keep)?;
        }
        Ok(())
    }

    fn upsert(&self, owner: MachineId, version: u64, record: DirectorRecord) {
        let mut drafts = self.drafts.borrow_mut();
        let stored = StoredDirector {
            owner,
            version,
            record,
        };
        match drafts
            .iter_mut()
            .find(|held| held.record.run == stored.record.run)
        {
            Some(held) => *held = stored,
            None => drafts.push(stored),
        }
    }

    fn retire(&self, run: &RunId, keep: Option<WorkspaceId>) -> Result<(), LeaseLost> {
        let name = gate::director_name(run);
        let ids: Vec<WorkspaceId> = self
            .view
            .workspaces_named(self.project.id, &name)
            .into_iter()
            .map(|record| record.body.id)
            .filter(|id| Some(*id) != keep)
            .collect();
        for id in ids {
            self.guard.check()?;
            if let Err(error) = self.worker.end_sessions(id) {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: a director session was not ended: {error}"
                );
            }
            if let Err(error) = self.worker.archive(id) {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: a director workspace was not archived: {error}"
                );
            }
        }
        Ok(())
    }

    fn finished(&self, run: &RunId) {
        self.forget(run);
        lock(self.resent).remove(run);
    }

    fn forget(&self, run: &RunId) {
        lock(self.unseen).remove(run);
    }

    fn write(
        &self,
        run: &RunId,
        from: &DirectorState,
        to: DirectorState,
        reason: Option<String>,
        draft: Option<DirectorDraft>,
    ) -> Result<bool, LeaseLost> {
        let to = Move {
            reason,
            draft,
            ..Move::to(to)
        };
        self.write_text(run, from, to, None)
    }

    fn write_text(
        &self,
        run: &RunId,
        from: &DirectorState,
        to: Move,
        tell: Option<Happened>,
    ) -> Result<bool, LeaseLost> {
        self.guard.check()?;
        let to = Move {
            reason: to.reason.map(|reason| self.tracker.hide(&reason)),
            ..to
        };
        let held = match self.director.read(run) {
            Ok(Some(held)) => held,
            Ok(None) => return Ok(false),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stop's director record was not read: {error}"
                );
                return Ok(false);
            }
        };
        let unchanged = held.owner == self.me
            && held.record.generation == self.director.generation()
            && held.record.state == to.to
            && held.record.reason == to.reason
            && to.draft.is_none()
            && to.council.is_none()
            && to.digests.as_ref().is_none_or(|(title, body)| {
                *title == held.record.title_digest && *body == held.record.body_digest
            });
        if held.record.state != *from || unchanged {
            return Ok(false);
        }
        let moved = self
            .director
            .move_telling(run, from.named(), to, |_| tell.clone());
        match moved {
            Ok(record) => {
                self.upsert(self.me, held.version, record);
                Ok(true)
            }
            Err(
                DirectorRecordError::Superseded { .. }
                | DirectorRecordError::NotIn { .. }
                | DirectorRecordError::Missing { .. },
            ) => Ok(false),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stop's director record was not written: {error}"
                );
                Ok(false)
            }
        }
    }

    fn start(&self, run: &RunId, seen: &Seen, record: &DirectorRecord) -> Result<(), LeaseLost> {
        self.guard.check()?;
        let waiting = DirectorState::Waiting;
        if !self.room.take(run) {
            self.write(run, &waiting, waiting.clone(), Some(NO_SLOT.into()), None)?;
            return Ok(());
        }
        let name = gate::director_name(run);
        let place = |floor| {
            let login = &self.project.fleet_login;
            self.room
                .place(self.view, self.shared, login, run, &name, floor)
        };
        let placed = if self.must_be_told(record) {
            match place(Floor::CouncilFirst) {
                Err(refused) if !refused.waits() => place(Floor::Any),
                placed => placed,
            }
        } else {
            place(Floor::Any)
        };
        let machine = match placed {
            Ok(machine) => machine,
            Err(refused) => {
                self.room.give();
                if refused.waits() {
                    let head = if refused.paused {
                        MACHINES_PAUSED
                    } else {
                        BUSY
                    };
                    let reason = format!("{head}{}", refused.reasons.join("; "));
                    self.write(run, &waiting, waiting.clone(), Some(reason), None)?;
                } else {
                    self.write(
                        run,
                        &waiting,
                        DirectorState::LeftForPerson,
                        Some(NO_MACHINE.into()),
                        None,
                    )?;
                }
                return Ok(());
            }
        };
        match self.launch(record, seen, machine, &name)? {
            Launched::Started(workspace, digests) => {
                let drafting = DirectorState::Drafting { machine, workspace };
                let drafting = Move {
                    digests: Some(digests),
                    ..Move::to(drafting)
                };
                if !self.write_text(run, &waiting, drafting, None)? {
                    self.room.give();
                }
            }
            Launched::CannotBeTold(reason) => {
                self.room.give();
                self.write(run, &waiting, waiting.clone(), Some(reason), None)?;
            }
            Launched::Later => self.room.give(),
            Launched::Failed => {
                self.room.give();
                self.write(
                    run,
                    &waiting,
                    DirectorState::LeftForPerson,
                    Some(NO_MACHINE.into()),
                    None,
                )?;
            }
        }
        Ok(())
    }

    fn launch(
        &self,
        record: &DirectorRecord,
        seen: &Seen,
        machine: MachineId,
        name: &str,
    ) -> Result<Launched, LeaseLost> {
        let run = &record.run;
        let council = match self.council(record, machine) {
            Ok(council) => council,
            Err(reason) => return Ok(Launched::CannotBeTold(reason)),
        };
        let Some(commit) = self.commit(run, seen) else {
            return Ok(Launched::Later);
        };
        let Some(request) = self.request(run, seen, council) else {
            return Ok(Launched::Later);
        };
        let target = Target::Machine(machine);
        self.retire(run, None)?;
        self.guard.check()?;
        let created = self.worker.create(
            target,
            self.project.read_only_workspace(
                self.view,
                target,
                name.to_owned(),
                &commit,
                run.to_string(),
            ),
        );
        let workspace = match created {
            Ok(workspace) => workspace,
            Err(WorkerError::Unreachable(_)) => return Ok(Launched::Later),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the director workspace was not created: {error}"
                );
                return Ok(Launched::Failed);
            }
        };
        self.guard.check()?;
        let digests = (sha256(&request.title), sha256(&request.issue_body));
        match self.send(workspace, record, commit, request) {
            Ok(()) => Ok(Launched::Started(workspace, digests)),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the director session was not started: {error}"
                );
                Ok(Launched::Failed)
            }
        }
    }

    fn send(
        &self,
        workspace: WorkspaceId,
        record: &DirectorRecord,
        head: String,
        request: DirectorRequest,
    ) -> Result<(), WorkerError> {
        let sent = self.worker.start_director(
            workspace,
            DirectorStart {
                run: session_run(record),
                project: self.project.id,
                effort: self.effort.clone(),
                head,
                request,
            },
        );
        match sent {
            Err(WorkerError::Unreachable(_)) => Ok(()),
            other => other,
        }
    }

    fn commit(&self, run: &RunId, seen: &Seen) -> Option<String> {
        let repo = &self.project.repo;
        if let Some(branch) = seen
            .last_branch
            .as_deref()
            .filter(|branch| !branch.is_empty())
        {
            match self.tracker.branch_tip(repo, branch) {
                Ok(tip) => return Some(tip),
                Err(crate::factory::github::TrackerError::NotFound { .. }) => {}
                Err(error) => {
                    tracing::warn!(
                        project = %self.project.id,
                        run = %run,
                        "factory: the tip of the stop's branch could not be read, so the stop is not drafted this pass: {error}"
                    );
                    return None;
                }
            }
        }
        let read = self
            .tracker
            .default_branch(repo)
            .and_then(|branch| self.tracker.branch_tip(repo, &branch));
        match read {
            Ok(commit) => Some(commit),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the commit the director reads could not be found, so the stop is not drafted this pass: {error}"
                );
                None
            }
        }
    }

    fn must_be_told(&self, record: &DirectorRecord) -> bool {
        match record.council.as_ref() {
            Some(asked) => asked.chosen().is_some(),
            None => self.council.first,
        }
    }

    fn council(
        &self,
        record: &DirectorRecord,
        machine: MachineId,
    ) -> Result<Option<DirectorCouncil>, String> {
        let speaks = self.view.protocol(Target::Machine(machine));
        let knows = speaks.is_some_and(|speaks| speaks >= COUNCIL_FIRST_SINCE);
        let wanted = match record.council.as_ref() {
            Some(asked) => asked.chosen().map(|choice| DirectorCouncil::Decided {
                question: asked.question.clone(),
                choice: choice.to_owned(),
            }),
            None if self.council.first => Some(DirectorCouncil::First),
            None if self.council.cannot.is_none() && knows => Some(DirectorCouncil::Unranked),
            None => None,
        };
        if wanted.is_some() && !knows {
            let name = self.shared.machine_name(machine);
            let why = if speaks.is_some() {
                "runs a Foundry too old to ask the council; update it"
            } else {
                "has not said which Foundry it runs"
            };
            return Err(format!("{CANNOT_BE_TOLD}{name} {why}"));
        }
        Ok(wanted)
    }

    fn request(
        &self,
        run: &RunId,
        seen: &Seen,
        council: Option<DirectorCouncil>,
    ) -> Option<DirectorRequest> {
        let repo = &self.project.repo;
        let issue = run.issue();
        let read = (|| {
            let detail = self.tracker.issue(repo, issue)?;
            let comments = self.tracker.issue_comments(repo, issue)?;
            let pull_request = match seen.last_pr.as_ref() {
                Some(pr) => match self.tracker.pull_request(repo, pr.pr)? {
                    Some(found) if found.open => {
                        let (title, body) = self.tracker.pull_request_text(repo, pr.pr)?;
                        let files = self.tracker.pull_request_files(repo, pr.pr)?;
                        let mut paths: Vec<String> = Vec::new();
                        for file in files.files {
                            for path in std::iter::once(file.filename).chain(file.previous_filename)
                            {
                                if !paths.contains(&path) {
                                    paths.push(path);
                                }
                            }
                        }
                        Some(DirectorPullRequest { title, body, paths })
                    }
                    _ => None,
                },
                None => None,
            };
            Ok::<_, crate::factory::github::TrackerError>((detail, comments, pull_request))
        })();
        let (detail, comments, pull_request) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: what the director reads of the issue could not be read, so the stop is not drafted this pass: {error}"
                );
                return None;
            }
        };
        let instructor_comments = comments
            .into_iter()
            .filter(|comment| !is_factory_comment(&comment.body))
            .map(|comment| DirectorComment {
                author: comment.author.unwrap_or_default(),
                body: comment.body,
            })
            .filter(|comment| crate::secrets::lists_login(self.instructors, &comment.author))
            .collect();
        Some(DirectorRequest {
            issue,
            title: detail.title,
            issue_body: detail.body,
            instructor_comments,
            other_comments: Vec::new(),
            pull_request,
            question: seen.questions.clone().unwrap_or_default(),
            council,
            learnings: self
                .shared
                .learnings
                .get(&self.project.id)
                .into_iter()
                .flatten()
                .map(
                    |(number, learning)| foundry_proto::factory::DirectorLearning {
                        number: *number,
                        text: learning.text.clone(),
                    },
                )
                .collect(),
        })
    }

    fn gone(&self, machine: MachineId) -> bool {
        gate::is_gone(self.view.unreachable_for(Target::Machine(machine)))
    }

    fn follow(
        &self,
        run: &RunId,
        seen: &Seen,
        record: &DirectorRecord,
        machine: MachineId,
        workspace: WorkspaceId,
    ) -> Result<(), LeaseLost> {
        let from = &record.state;
        let name = gate::director_name(run);
        let found = self
            .view
            .workspaces_named(self.project.id, &name)
            .into_iter()
            .find(|found| found.body.id == workspace)
            .map(|found| found.body.base.clone());
        let Some(commit) = found else {
            return self.unanswered(run, from, machine, true);
        };
        self.guard.check()?;
        let read = match self
            .worker
            .director_state(workspace, &session_run(record), &commit)
        {
            Ok(read) => read,
            Err(WorkerError::Unreachable(_)) => return self.unanswered(run, from, machine, false),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the director session's state could not be read: {error}"
                );
                return self.unread(run, from);
            }
        };
        if matches!(
            read.state,
            Reading::Unknown
                | Reading::Done {
                    result: DirectorResult::Unknown
                }
        ) {
            return self.unread(run, from);
        }
        self.forget(run);
        if matches!(read.state, Reading::Running | Reading::Done { .. })
            && receipt::read_only_job_wrote(&commit, &read.head, &read.status)
        {
            self.write(
                run,
                from,
                DirectorState::LeftForPerson,
                Some(WROTE.into()),
                None,
            )?;
            return Ok(());
        }
        match read.state {
            Reading::Running | Reading::Unknown => Ok(()),
            Reading::Lost => {
                let resent = lock(self.resent).contains(run);
                if resent {
                    self.write(
                        run,
                        from,
                        DirectorState::LeftForPerson,
                        Some(NO_ANSWER.into()),
                        None,
                    )?;
                    return Ok(());
                }
                let council = match self.council(record, machine) {
                    Ok(council) => council,
                    Err(reason) => {
                        lock(self.resent).insert(run.clone());
                        self.write(run, from, DirectorState::Waiting, Some(reason), None)?;
                        return Ok(());
                    }
                };
                let Some(request) = self.request(run, seen, council) else {
                    return Ok(());
                };
                self.guard.check()?;
                let digests = (sha256(&request.title), sha256(&request.issue_body));
                if let Err(error) = self.send(workspace, record, commit, request) {
                    tracing::warn!(
                        project = %self.project.id,
                        run = %run,
                        "factory: the director session was not started again: {error}"
                    );
                    self.write(
                        run,
                        from,
                        DirectorState::LeftForPerson,
                        Some(NO_ANSWER.into()),
                        None,
                    )?;
                } else {
                    lock(self.resent).insert(run.clone());
                    let again = Move {
                        digests: Some(digests),
                        ..Move::to(from.clone())
                    };
                    self.write_text(run, from, again, None)?;
                }
                Ok(())
            }
            Reading::Done { result } => {
                let (to, reason, draft, transcript) = match result {
                    DirectorResult::Council { .. } if record.council.is_some() => (
                        DirectorState::LeftForPerson,
                        Some(ASKED_TWICE.into()),
                        None,
                        None,
                    ),
                    DirectorResult::Council {
                        question,
                        choices,
                        leaning,
                        why,
                    } => {
                        let asked = Move {
                            reason: Some(WAITS_FOR_THE_COUNCIL.into()),
                            council: Some(DirectorQuestion {
                                question: self.tracker.hide(&question),
                                choices: choices
                                    .iter()
                                    .map(|choice| self.tracker.hide(choice))
                                    .collect(),
                                leaning,
                                why: self.tracker.hide(&why),
                                asked: CouncilAsked::default(),
                                reason: None,
                            }),
                            ..Move::to(DirectorState::Waiting)
                        };
                        if self.write_text(run, from, asked, None)? {
                            self.finished(run);
                        }
                        return Ok(());
                    }
                    DirectorResult::Answer {
                        text,
                        citations,
                        learnings,
                        transcript,
                    } => (
                        DirectorState::Drafted,
                        None,
                        Some(DirectorDraft::Answer {
                            text: self.tracker.hide(&text),
                            citations: citations.iter().filter_map(cited).collect(),
                            learnings: learnings
                                .into_iter()
                                .map(|learning| foundry_proto::factory::DirectorLearning {
                                    text: self.tracker.hide(&learning.text),
                                    ..learning
                                })
                                .collect(),
                        }),
                        transcript,
                    ),
                    DirectorResult::Person { reason } => (
                        DirectorState::LeftForPerson,
                        Some(
                            Some(reason)
                                .filter(|reason| !reason.is_empty())
                                .unwrap_or_else(|| NO_ANSWER.into()),
                        ),
                        None,
                        None,
                    ),
                    DirectorResult::Failed { code } => (
                        DirectorState::LeftForPerson,
                        Some(
                            if JobFailure::read(&code) == Some(JobFailure::TimedOut) {
                                TIMED_OUT
                            } else {
                                NO_ANSWER
                            }
                            .into(),
                        ),
                        None,
                        None,
                    ),
                    DirectorResult::Unknown => return Ok(()),
                };
                let made = draft.as_ref().map(|draft| Happened {
                    work: transcript.map(|transcript| DirectorWork {
                        machine,
                        transcript,
                        turn: None,
                    }),
                    ..happened(self.project.id, run, DirectorEventKind::DraftMade, draft)
                });
                let to = Move {
                    reason,
                    draft,
                    ..Move::to(to)
                };
                self.write_text(run, from, to, made)?;
                Ok(())
            }
        }
    }

    fn unanswered(
        &self,
        run: &RunId,
        from: &DirectorState,
        machine: MachineId,
        missing: bool,
    ) -> Result<(), LeaseLost> {
        if self.gone(machine) {
            let reason = format!(
                "The director's machine {} was unreachable for {} minutes.",
                self.shared.machine_name(machine),
                gate::GONE_MINUTES
            );
            self.write(run, from, DirectorState::LeftForPerson, Some(reason), None)?;
            return Ok(());
        }
        if missing {
            return self.unread(run, from);
        }
        Ok(())
    }

    fn unread(&self, run: &RunId, from: &DirectorState) -> Result<(), LeaseLost> {
        self.unread_ended(run, from).map(|_| ())
    }

    fn unread_ended(&self, run: &RunId, from: &DirectorState) -> Result<bool, LeaseLost> {
        let passes = {
            let mut unseen = lock(self.unseen);
            let passes = unseen.entry(run.clone()).or_insert(0);
            *passes += 1;
            *passes
        };
        if passes >= UNSEEN_PASSES {
            self.forget(run);
            let reason = format!(
                "The director session's state could not be read for {UNSEEN_PASSES} passes."
            );
            return self.write(run, from, DirectorState::LeftForPerson, Some(reason), None);
        }
        Ok(false)
    }
}

const ASKED_TWICE: &str = "The director asked the council again after it decided.";

fn session_run(record: &DirectorRecord) -> String {
    let run = &record.run;
    let session = if record.council.is_some() { 2 } else { 1 };
    format!("{}-{}-d{session}", run.issue(), run.attempt())
}

fn cited(citation: &Cited) -> Option<DirectorCitation> {
    match citation {
        Cited::Learning(number) => Some(DirectorCitation::Learning { number: *number }),
        Cited::Read(path) => Some(DirectorCitation::Read { path: path.clone() }),
        Cited::Issue => Some(DirectorCitation::Issue),
        Cited::Unknown(_) => None,
    }
}

pub fn waiting_on_the_label(record: &DirectorRecord) -> bool {
    record.state == DirectorState::Waiting && matches!(record.stop, DirectorStop::NeedsInfo { .. })
}

pub fn draft_of(
    record: &DirectorRecord,
    version: u64,
    questions: Option<String>,
    shared: &SharedSettings,
) -> Option<HeldDraft> {
    if record.state == DirectorState::NotDrafted {
        return None;
    }
    let kind = match record.stop {
        DirectorStop::NeedsInfo { .. } => HeldDraftKind::NeedsInfo,
        DirectorStop::StuckRetry { .. } => HeldDraftKind::StuckRetry,
    };
    let machine = match &record.state {
        DirectorState::Drafting { machine, .. } => Some(shared.machine_name(*machine)),
        _ => None,
    };
    let (answer, retry) = match &record.draft {
        Some(DirectorDraft::Answer {
            text,
            citations,
            learnings,
        }) => (
            Some(HeldAnswer {
                text: text.clone(),
                citations: citations.iter().map(citation_of).collect(),
                learnings: learnings
                    .iter()
                    .map(|learning| HeldLearning {
                        number: learning.number,
                        text: learning.text.clone(),
                    })
                    .collect(),
            }),
            None,
        ),
        Some(DirectorDraft::Retry {
            reason,
            checks,
            default_commit,
        }) => (
            None,
            Some(HeldRetry {
                reason: reason.clone(),
                checks: checks.clone(),
                commit: default_commit.clone(),
            }),
        ),
        None => (None, None),
    };
    Some(HeldDraft {
        kind,
        state: record.state.name().to_owned(),
        reason: record.reason.clone(),
        machine,
        questions: questions.filter(|text| !text.is_empty() && kind == HeldDraftKind::NeedsInfo),
        answer,
        retry,
        decision: record
            .decision
            .as_ref()
            .map(|decision| decision.name().to_owned()),
        comment: record.comment.clone(),
        version: Some(version),
        council: record.council.clone(),
    })
}

fn citation_of(citation: &DirectorCitation) -> HeldCitation {
    match citation {
        DirectorCitation::Learning { number } => HeldCitation::Learning { number: *number },
        DirectorCitation::Read { path } => HeldCitation::Read { path: path.clone() },
        DirectorCitation::Issue => HeldCitation::Issue,
    }
}

pub(super) fn happened(
    project: ProjectId,
    run: &RunId,
    event: DirectorEventKind,
    draft: &DirectorDraft,
) -> Happened {
    Happened {
        project: Some(project),
        issue: Some(run.issue()),
        run: Some(run.clone()),
        event,
        text: match draft {
            DirectorDraft::Answer { text, .. } => text.clone(),
            DirectorDraft::Retry { reason, .. } => reason.clone(),
        },
        work: None,
    }
}
