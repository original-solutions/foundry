use foundry_proto::factory::MergeQueue;

use super::{Driver, Reading, refused};
use crate::factory::github::read::Mergeable;
use crate::factory::ledger::steps::{QueueHeldKind, Step};
use crate::factory::queue::board;
use crate::factory::queue::candidate;
use crate::factory::queue::entry::{self, Mode, Project};
use crate::factory::queue::members::{Gathered, Member};
use crate::factory::queue::rules::Pauses;
use crate::factory::runs::RunError;
use crate::factory::runs::merging::{self, Answered, Next, Sending};

const BASE_MOVED: &str = "base branch was modified";
const CONFLICTS: &str = "merge conflict";

pub(super) struct Finished {
    pub(super) answered: bool,
    pub(super) over: bool,
}

pub(super) fn about(pull: u64) -> String {
    format!("#{pull} merge")
}

impl Driver<'_, '_> {
    pub(super) fn finish_sent(&self, gathered: &mut Gathered) -> Result<Finished, RunError> {
        let mut finished = Finished {
            answered: true,
            over: true,
        };
        for member in &mut gathered.members {
            if member.now.sending.is_none() && member.past.merged.is_none() {
                continue;
            }
            if merging::waits_for_the_next_pass(self.ctx, &member.run) {
                finished.over = false;
                continue;
            }
            let done = merging::finish(self.ctx, &member.run, &member.events);
            let over = matches!(done, Ok(Next::Later(_)));
            let told = done.and_then(|next| match next {
                Next::Held(Some(why)) | Next::Later(Some(why)) => Err(RunError::Invalid(why)),
                Next::Held(None) | Next::Later(None) => Ok(()),
            });
            self.settled(&about(member.pull), told)?;
            member.read_again(self.ctx, self.ctx.config)?;
            finished.over &= over;
            finished.answered &=
                over || member.now.sending.is_none() || member.past.merged.is_some();
        }
        Ok(finished)
    }

    pub(super) fn merge(
        &self,
        project: &Project,
        member: &mut Member,
        head: &str,
    ) -> Result<(), RunError> {
        if !self.still_stands(project, member, head)? {
            return Ok(());
        }
        let repo = self.ctx.repo();
        let message = self.ctx.tracker()?.squash_message(repo, member.pull)?;
        let tip = self.ctx.tracker()?.branch_tip(repo, &project.branch)?;
        self.ctx.held()?;
        let sending = Sending {
            ctx: self.ctx,
            run: &member.run,
            pr: member.pull,
            head,
        };
        match sending.ask(&message)? {
            Answered::Merged(Next::Held(Some(why)) | Next::Later(Some(why)))
            | Answered::Lost(why) => Err(RunError::Invalid(why)),
            Answered::Merged(_) => Ok(()),
            Answered::Refused(words) => self.refused(project, member, head, tip, words),
        }
    }

    fn refused(
        &self,
        project: &Project,
        member: &Member,
        head: &str,
        tip: String,
        words: String,
    ) -> Result<(), RunError> {
        let repo = self.ctx.repo();
        let tracker = self.ctx.tracker()?;
        let said = words.to_lowercase();
        let moved = said.contains(BASE_MOVED)
            || said.contains(CONFLICTS)
            || tracker
                .branch_tip(repo, &project.branch)
                .is_ok_and(|now| now != tip)
            || !tracker
                .pull_to_merge(repo, member.pull)
                .is_ok_and(|now| now.mergeable == Mergeable::Mergeable);
        let k = member.past.next();
        if !moved {
            let held = Step::QueueHeld {
                head: head.to_owned(),
                k,
                kind: QueueHeldKind::MergeRefused,
                words: board::merge_refused(&words),
            };
            candidate::write(self.ctx, &member.run, &held)?;
        }
        let refused = Step::QueueRefused {
            head: head.to_owned(),
            k,
            tip,
            words,
        };
        candidate::write(self.ctx, &member.run, &refused)
    }

    pub(super) fn still_stands(
        &self,
        project: &Project,
        member: &mut Member,
        head: &str,
    ) -> Result<bool, RunError> {
        Ok(self.judged_again(project, member)?
            && member.joined_under() == Some(head)
            && member.past.merged.is_none())
    }

    fn judged_again(&self, project: &Project, member: &mut Member) -> Result<bool, RunError> {
        let shared = (self.newest)()?;
        let mode = match shared
            .project_factory
            .get(&self.ctx.project.id)
            .map(|factory| factory.merge_queue)
        {
            Some(MergeQueue::Press) => Mode::Press,
            Some(MergeQueue::Auto) => Mode::Auto,
            Some(MergeQueue::Off) | None => return Ok(false),
        };
        if self.behind(&shared)?.is_some() || self.pauses(&shared) != Pauses::default() {
            return Ok(false);
        }
        let now = match entry::project(self.ctx.tracker()?, self.ctx.repo()) {
            Ok(now) => now.with_gate(shared.council_gate(self.ctx.project.id)),
            Err(stopped) => return stopped.fault.map_or(Ok(false), |fault| Err(fault.into())),
        };
        if now != *project {
            return Ok(false);
        }
        let record = self
            .ctx
            .ledger
            .queue_records()
            .adopt(self.ctx.project.id)
            .map_err(refused)?;
        self.judge(project, record.as_ref(), mode, member, Reading::Live)?;
        Ok(true)
    }
}
