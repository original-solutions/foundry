use foundry_proto::factory::{ResumeAsk, ResumeAsker, ResumeFailure, ResumeState};

use super::*;
use crate::factory::github::Comment;
use crate::factory::resume_asks::{New, ResumeAskError};
use crate::factory::review::POSTED_MARKER;
use crate::factory::runs::resumed::{Asking, NotAsked, StuckAt};

const OPENING: &str = "Resume failed (";
const MARKER: &str = "foundry:resume-failed";
const REASON_CHARS: usize = 12;

#[derive(Debug, Default)]
pub(super) struct StuckPoll {
    polled: Option<Duration>,
    stuck_at: Option<StuckAt>,
    said: BTreeSet<String>,
}

struct Unused {
    id: u64,
    comment: Comment,
}

fn oldest_unused(comments: Vec<Comment>, stuck: &StuckAt, used: &[u64]) -> Option<Unused> {
    comments
        .into_iter()
        .filter(|comment| !comment.body.starts_with(POSTED_MARKER))
        .filter_map(|comment| {
            let id = comment.id.parse().ok()?;
            Some(Unused { id, comment })
        })
        .filter(|found| stuck.comment.is_none_or(|stuck| found.id > stuck))
        .filter(|found| !used.contains(&found.id))
        .min_by(|a, b| (&a.comment.created_at, a.id).cmp(&(&b.comment.created_at, b.id)))
}

fn marker(run: &RunId, cause: ResumeFailure, reason: &str) -> String {
    let word = cause.word();
    let key = if cause == ResumeFailure::Refused {
        let hash = crate::factory::text::sha256(reason);
        format!("{word}-{}", &hash[..REASON_CHARS])
    } else {
        word.to_string()
    };
    format!("<!-- {MARKER} {} {key} -->", run.attempt())
}

fn marked(body: &str, marker: &str) -> bool {
    body.trim_start().starts_with(OPENING) && body.lines().any(|line| line.trim() == marker)
}

impl Pass<'_, '_> {
    pub(super) fn stuck_comments(&mut self, known: &[Known]) -> Result<(), Ended> {
        let listing = self.listing(State::Stuck);
        let issues: BTreeSet<u64> = listing.items.iter().map(|issue| issue.number).collect();
        let mut newest: BTreeMap<u64, RunId> = BTreeMap::new();
        if !issues.is_empty() {
            let runs = self.world.ledger.lock().runs_of(&self.world.project.repo)?;
            for run in runs {
                if issues.contains(&run.issue())
                    && newest
                        .get(&run.issue())
                        .is_none_or(|held| held.attempt() < run.attempt())
                {
                    newest.insert(run.issue(), run);
                }
            }
        }
        if !listing.cut {
            self.memo
                .stuck_polls
                .retain(|run, _| newest.get(&run.issue()) == Some(run));
        }
        let mut refreshed = false;
        for run in newest.values() {
            if known.iter().all(|k| k.info.id != *run) {
                self.poll_stuck(run, known, &mut refreshed)?;
            }
        }
        Ok(())
    }

    fn poll_stuck(
        &mut self,
        run: &RunId,
        known: &[Known],
        refreshed: &mut bool,
    ) -> Result<(), Ended> {
        let world = self.world;
        let project = world.project;
        let issue = run.issue();
        let ask = world
            .ledger
            .resume_asks()
            .read_any(run)?
            .map(|held| held.record);
        if let Some(ask) = &ask
            && (ask.starting() || !self.say_failed(ask)?)
        {
            return Ok(());
        }
        let now = world.clock.now();
        let every = Duration::from_secs(self.settings.fleet.feedback_seconds);
        let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
        if poll.polled.is_some_and(|at| now.saturating_sub(at) < every) {
            return Ok(());
        }
        poll.polled = Some(now);
        let Some((session, stuck)) = self.stuck_session(run)? else {
            return Ok(());
        };
        let found = world.tracker.activity_since(
            &project.repo,
            issue,
            &stuck.floor,
            &self.config.instructors,
        );
        let comments = match found {
            Ok(activity) => activity.comments,
            Err(error) => {
                tracing::warn!(
                    project = %project.id,
                    issue,
                    "factory: a stuck issue's comments could not be read, so the next poll reads them: {error}"
                );
                return Ok(());
            }
        };
        let used = ask.map(|ask| ask.used).unwrap_or_default();
        let Some(Unused { id, comment }) = oldest_unused(comments, &stuck, &used) else {
            return Ok(());
        };
        if self.stuck_hold(issue, known, refreshed)?.is_some() {
            return Ok(());
        }
        if world.guard.check().is_err() {
            return Err(Ended::Lost);
        }
        let asked_by = ResumeAsker::Comment {
            id,
            login: comment.author,
        };
        let message = Some(messages::asking_comment(
            &project.repo,
            issue,
            &comment.body,
        ));
        let asking = Asking {
            ledger: world.ledger,
            project: project.id,
            book: &world.book,
            online: &|| world.view_online(),
            asked_by: asked_by.clone(),
            message: message.clone(),
        };
        let asked = resumed::ask(asking, run, |_| Some((world.tracker, project.bot.clone())));
        let said = match asked {
            Ok(()) => format!("comment {id} asked to resume it"),
            Err(NotAsked::Refused(reason)) => {
                let refused = world.ledger.resume_asks().refuse(
                    New {
                        run: run.clone(),
                        session,
                        asked_by,
                        message,
                    },
                    &reason,
                );
                match refused {
                    Ok(ask) => {
                        self.say_failed(&ask)?;
                        format!("comment {id} did not resume it: {reason}")
                    }
                    Err(ResumeAskError::Superseded { .. }) => return Err(Ended::Lost),
                    Err(ResumeAskError::Store(error)) => return Err(error.into()),
                    Err(error) => {
                        format!("comment {id} waits, its refusal was not recorded: {error}")
                    }
                }
            }
            Err(NotAsked::Store(error)) => return Err(error.into()),
            Err(NotAsked::NoRoom(why) | NotAsked::Overtaken(why)) => {
                format!("comment {id} waits: {why}")
            }
            Err(NotAsked::NoRun) => format!("comment {id} waits: the run is not in the ledger"),
            Err(NotAsked::NoTracker) => format!("comment {id} waits: no GitHub credential"),
            Err(NotAsked::Tracker(error)) => format!("comment {id} waits: {error}"),
            Err(NotAsked::Unrecorded(error)) => format!("comment {id} waits: {error}"),
        };
        self.note(run, said);
        Ok(())
    }

    fn stuck_session(&mut self, run: &RunId) -> Result<Option<(SessionId, StuckAt)>, Ended> {
        let world = self.world;
        let events = world.ledger.read(run)?;
        let seen = read_progress(&events);
        if seen.state != Some(State::Stuck) || !seen.finished {
            return Ok(None);
        }
        let Some((workspace, session)) = launched(&events).1 else {
            return Ok(None);
        };
        let record = resumed::build_record(&world.ledger.lock(), run, workspace, session)?;
        if record.is_none_or(|record| record.body.conversation.is_none()) {
            return Ok(None);
        }
        let kept = self
            .memo
            .stuck_polls
            .get(run)
            .and_then(|poll| poll.stuck_at.clone());
        if let Some(stuck) = kept {
            return Ok(Some((session, stuck)));
        }
        let stuck = match resumed::stuck_at(&self.ctx(self.config), run.issue(), &seen) {
            Ok(Some(stuck)) => stuck,
            Ok(None) => return Ok(None),
            Err(RunError::Tracker(error)) => {
                tracing::warn!(
                    project = %world.project.id,
                    issue = run.issue(),
                    "factory: a stuck run's own comment could not be read, so the next poll reads it: {error}"
                );
                return Ok(None);
            }
            Err(error) => {
                let said = ending(error)?;
                self.note(run, said);
                return Ok(None);
            }
        };
        if stuck.comment.is_some() {
            let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
            poll.stuck_at = Some(stuck.clone());
        }
        Ok(Some((session, stuck)))
    }

    fn say_failed(&mut self, ask: &ResumeAsk) -> Result<bool, Ended> {
        let (ResumeAsker::Comment { .. }, ResumeState::Failed { cause, reason }) =
            (&ask.asked_by, &ask.state)
        else {
            return Ok(true);
        };
        let run = &ask.run;
        let issue = run.issue();
        let reason = reason.as_deref().unwrap_or("no reason was recorded");
        let marker = marker(run, *cause, reason);
        let kept = self.memo.stuck_polls.get(run);
        if kept.is_some_and(|poll| poll.said.contains(&marker)) {
            return Ok(true);
        }
        let world = self.world;
        let project = world.project;
        let comments = match world.tracker.issue_comments(&project.repo, issue) {
            Ok(comments) => comments,
            Err(error) => {
                tracing::warn!(
                    project = %project.id,
                    issue,
                    "factory: a stuck issue's comments could not be read, so its failed resume's comment waits for the next pass: {error}"
                );
                return Ok(false);
            }
        };
        let identity = project.identity();
        let said = comments.iter().any(|comment| {
            identity.is_own_comment(comment.author.as_deref()) && marked(&comment.body, &marker)
        });
        if !said {
            if world.guard.check().is_err() {
                return Err(Ended::Lost);
            }
            let body = format!(
                "{}\n\n{marker}",
                messages::resume_failed(cause.word(), reason)
            );
            let posted = post_comment_if(world.tracker, &project.repo, issue, &body, |sent| {
                marked(sent, &marker)
            });
            match posted {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(
                        project = %project.id,
                        issue,
                        "factory: a failed resume's comment would lose its marker once hidden (the secret store may be unreadable), so it is not posted and the next pass tries again"
                    );
                    return Ok(false);
                }
                Err(error) => {
                    tracing::warn!(
                        project = %project.id,
                        issue,
                        "factory: a failed resume's comment could not be posted, so the next pass tries again: {error}"
                    );
                    return Ok(false);
                }
            }
        }
        let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
        poll.said.insert(marker);
        Ok(true)
    }
}
