use foundry_proto::factory::{MergeQueue, QueueStop, QueueStopWhy};

use super::{Driver, MINUTE_MS, Reading, refused};
use crate::factory::github::RefCheckState;
use crate::factory::ledger::steps::Step;
use crate::factory::queue::board;
use crate::factory::queue::candidate::{self, Landings};
use crate::factory::queue::entry::{self, Mode, Project};
use crate::factory::queue::members::{self, Gathered, Member};
use crate::factory::queue::rules::{Hold, Landed, Notice, Pauses};
use crate::factory::runs::RunError;
use crate::factory::runs::merging::{self, Answered, Next, Sending};

const BASE_MOVED: &str = "Base branch was modified";

pub(super) struct Front<'a> {
    pub(super) head: &'a str,
    pub(super) k: u32,
    pub(super) tip: &'a str,
    pub(super) waited_ms: u64,
}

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
        front: &Front<'_>,
    ) -> Result<(), RunError> {
        let Some(made) = Tested::of(member, front) else {
            return Ok(());
        };
        if !self.judged_again(project, member)? || Tested::of(member, front).as_ref() != Some(&made)
        {
            return Ok(());
        }
        let repo = self.ctx.repo();
        let message = self.ctx.tracker()?.squash_message(repo, member.pull)?;
        if made.on != front.tip && !self.lands_as_tested(project, member, front, &made.tree)? {
            return Ok(());
        }
        let tip = self.ctx.tracker()?.branch_tip(repo, &project.branch)?;
        if tip != front.tip {
            return Ok(());
        }
        self.ctx.held()?;
        let sending = Sending {
            ctx: self.ctx,
            run: &member.run,
            pr: member.pull,
            head: front.head,
        };
        match sending.ask(&message)? {
            Answered::Merged(Next::Held(Some(why)) | Next::Later(Some(why)))
            | Answered::Lost(why) => Err(RunError::Invalid(why)),
            Answered::Merged(_) => Ok(()),
            Answered::Refused(words) => self.refused(project, member, front, words),
        }
    }

    fn refused(
        &self,
        project: &Project,
        member: &Member,
        front: &Front<'_>,
        words: String,
    ) -> Result<(), RunError> {
        let tip = self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), &project.branch);
        let moved = words.contains(BASE_MOVED) || tip.is_ok_and(|now| now != front.tip);
        if !moved {
            let (kind, words) = board::held(&Hold::MergeRefused(words.clone()), &project.branch);
            let held = Step::QueueHeld {
                head: front.head.to_owned(),
                k: front.k,
                kind,
                words,
            };
            candidate::write(self.ctx, &member.run, &held)?;
        }
        let refused = Step::QueueRefused {
            head: front.head.to_owned(),
            k: front.k,
            tip: front.tip.to_owned(),
            words,
        };
        candidate::write(self.ctx, &member.run, &refused)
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
            Ok(now) => now,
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

    pub(super) fn ask_landing(
        &self,
        project: &Project,
        member: &Member,
        front: &Front<'_>,
    ) -> Result<(), RunError> {
        candidate::ask_landing(
            self.ctx,
            member,
            &Landings {
                head: front.head,
                k: front.k,
                tip: front.tip,
                waited_ms: front.waited_ms,
                branch: &project.branch,
            },
        )
    }

    fn lands_as_tested(
        &self,
        project: &Project,
        member: &Member,
        front: &Front<'_>,
        tree: &str,
    ) -> Result<bool, RunError> {
        self.ask_landing(project, member, front)?;
        let reads = self.ctx.reads();
        let landing = reads.queue.landings.get(&(member.pull, front.k));
        Ok(landing.is_some_and(|landing| {
            landing.tip == front.tip
                && matches!(&landing.answer, Some(Landed::Tree(landed)) if landed == tree)
        }))
    }

    pub(super) fn read_what_landed(&self, tip: &str, gathered: &Gathered) -> Result<(), RunError> {
        let pasts = gathered.pasts();
        let merged = |pull: u64| {
            pasts
                .iter()
                .filter(move |(of, _)| *of == pull)
                .find_map(|(_, past)| Some((pull, past.merged.as_ref()?.1.clone())))
        };
        let mut landed: Vec<(u64, String)> = gathered
            .members
            .iter()
            .filter_map(|member| merged(member.pull))
            .collect();
        if pasts.iter().any(|(_, past)| past.merged.is_some()) {
            let behind = self.shape(tip)?.parents;
            landed.extend(
                gathered
                    .ended
                    .keys()
                    .filter_map(|pull| merged(*pull))
                    .filter(|(_, sha)| behind.contains(sha)),
            );
        }
        for (pull, sha) in landed {
            if self.ctx.reads().queue.verified.contains(&sha) {
                continue;
            }
            let shape = self.shape(&sha)?;
            let found = members::merged(&pasts, &sha, &shape, None);
            if let Some(found) = found.filter(|found| found.pull == pull) {
                let found = self.as_built(&pasts, found)?;
                if found.parent != found.onto {
                    self.ctx.reads().queue.untested = Some((pull, sha.clone()));
                } else if found.landed.tree != found.candidate.tree {
                    self.stop_for_other_content(pull, &sha)?;
                }
            }
            self.ctx.reads().queue.verified.insert(sha);
        }
        Ok(())
    }

    fn stop_for_other_content(&self, pull: u64, sha: &str) -> Result<(), RunError> {
        let why = QueueStopWhy::OtherContent {
            pull,
            commit: sha.to_owned(),
        };
        let records = self.ctx.ledger.queue_records();
        let project = self.ctx.project.id;
        let known = records
            .read(project)?
            .is_some_and(|record| record.stops.iter().any(|stop| stop.why == why));
        if known {
            return Ok(());
        }
        self.ctx.held()?;
        let stop = QueueStop {
            why,
            tip: sha.to_owned(),
            tried_again: false,
        };
        records.stop(project, stop).map_err(refused)
    }

    pub(super) fn untested_behind(
        &self,
        project: &Project,
        tip: &str,
    ) -> Result<Option<Notice>, RunError> {
        let untested = self.ctx.reads().queue.untested.clone();
        let Some((pull, sha)) = untested.filter(|(_, sha)| sha != tip) else {
            return Ok(None);
        };
        let checks = self.checks_on(&sha, &project.branch, &project.checks)?;
        let waited_ms = self
            .ctx
            .ledger
            .now_ms()
            .saturating_sub(members::first_seen(self.ctx, &sha));
        let overdue = waited_ms
            >= project
                .config
                .limits
                .checks_minutes
                .saturating_mul(MINUTE_MS);
        let running = checks.iter().any(|check| match check.state {
            RefCheckState::Pending => true,
            RefCheckState::NoRun => !overdue,
            _ => false,
        });
        if !running {
            self.ctx.reads().queue.untested = None;
            return Ok(None);
        }
        Ok(Some(Notice::LandedUntested { pull }))
    }
}

#[derive(PartialEq, Eq)]
struct Tested {
    on: String,
    commit: String,
    tree: String,
}

impl Tested {
    fn of(member: &Member, front: &Front<'_>) -> Option<Tested> {
        let (k, on, content) = member.made()?;
        let same = k == front.k
            && member.joined_under() == Some(front.head)
            && member.windowed()
            && member.past.passed.contains(&k)
            && member.past.merged.is_none();
        same.then(|| Tested {
            on: on.to_owned(),
            commit: content.commit.clone(),
            tree: content.tree.clone(),
        })
    }
}
