use foundry_proto::factory::{IssueKey, ResumeAsk, ResumeAsker, ResumeFailure, ResumeState};

use super::*;
use crate::factory::github::Comment;
use crate::factory::resume_asks::{New, ResumeAskError, SECRETS_UNREADABLE, used_by};
use crate::factory::review::POSTED_MARKER;
use crate::factory::runs::question;
use crate::factory::runs::resumed::{Asking, NotAsked, StuckAt};

const MARKER: &str = "foundry:resume-failed";
const REASON_CHARS: usize = 12;

#[derive(Debug, Default)]
pub(super) struct StuckPoll {
    polled: Option<Duration>,
    stuck_at: Option<StuckAt>,
    backlog: Option<u64>,
    said: BTreeSet<String>,
    owed: Option<Owed>,
}

#[derive(Debug, Clone)]
struct Owed {
    ask: ResumeAsk,
    recorded: bool,
}

struct StuckSession {
    session: SessionId,
    stuck: StuckAt,
    resumes_by_comment: bool,
}

struct Unused {
    id: u64,
    comment: Comment,
}

fn newest_id(comments: &[Comment]) -> u64 {
    comments
        .iter()
        .filter_map(|comment| comment.id.parse().ok())
        .max()
        .unwrap_or_default()
}

fn oldest_unused(comments: Vec<Comment>, above: Option<u64>, used: &[u64]) -> Option<Unused> {
    comments
        .into_iter()
        .filter(|comment| !comment.body.starts_with(POSTED_MARKER))
        .filter_map(|comment| {
            let id = comment.id.parse().ok()?;
            Some(Unused { id, comment })
        })
        .filter(|found| above.is_none_or(|above| found.id > above))
        .filter(|found| !used.contains(&found.id))
        .min_by(|a, b| (&a.comment.created_at, a.id).cmp(&(&b.comment.created_at, b.id)))
}

fn marker(run: &RunId, cause: ResumeFailure, public: Option<&str>) -> String {
    let word = cause.word();
    let key = match public {
        Some(reason) => {
            let hash = crate::factory::text::sha256(reason);
            format!("{word}-{}", &hash[..REASON_CHARS])
        }
        None => word.to_string(),
    };
    format!("<!-- {MARKER} {} {key} -->", run.attempt())
}

fn marked(body: &str, marker: &str) -> bool {
    messages::is_resume_failed(body) && body.lines().any(|line| line.trim() == marker)
}

fn worded(refused: &NotAsked, repo: &str) -> (String, String) {
    let (public, detail) = match refused {
        NotAsked::Refused(said)
        | NotAsked::NoRoom(said)
        | NotAsked::Held(said)
        | NotAsked::LeaseLost(said) => {
            return (said.clone(), said.clone());
        }
        NotAsked::NoRun => ("the run is not in the factory's records".into(), None),
        NotAsked::NoTracker => (
            format!("the factory's machine holds no GitHub credential for {repo}"),
            None,
        ),
        NotAsked::Tracker(error) => (
            "GitHub could not be read to check the issue".into(),
            Some(error.to_string()),
        ),
        NotAsked::Store(error) => (
            "the factory's records could not be read".into(),
            Some(error.to_string()),
        ),
        NotAsked::Unrecorded(error @ ResumeAskError::SecretsUnreadable { .. }) => {
            (SECRETS_UNREADABLE.into(), Some(error.to_string()))
        }
        NotAsked::Unrecorded(error) => (
            "the resume could not be recorded".into(),
            Some(error.to_string()),
        ),
    };
    let detail = detail.unwrap_or_else(|| public.clone());
    (public, detail)
}

impl Pass<'_, '_> {
    pub(super) fn owe(&mut self, ask: &ResumeAsk, why: &str) {
        if !matches!(ask.asked_by, ResumeAsker::Comment { .. }) {
            return;
        }
        let ask = ResumeAsk {
            public_reason: true,
            state: ResumeState::Failed {
                cause: ResumeFailure::Refused,
                reason: Some(why.to_owned()),
            },
            ..ask.clone()
        };
        let poll = self.memo.stuck_polls.entry(ask.run.clone()).or_default();
        poll.owed = Some(Owed {
            ask,
            recorded: true,
        });
    }

    fn settle_owed(&mut self) -> Result<(), Ended> {
        let owed: Vec<Owed> = self
            .memo
            .stuck_polls
            .values()
            .filter_map(|poll| poll.owed.clone())
            .collect();
        for Owed { ask, recorded } in owed {
            let run = &ask.run;
            let newest = self.ledger.next_attempt(run.repo(), run.issue())?;
            let moved_on = newest != run.attempt().saturating_add(1);
            self.settle(ask, recorded || moved_on)?;
        }
        Ok(())
    }

    fn settle(&mut self, ask: ResumeAsk, recorded: bool) -> Result<bool, Ended> {
        let mut owed = Owed { ask, recorded };
        let run = owed.ask.run.clone();
        let mut unread = None;
        if !recorded {
            if self.world.guard.check().is_err() {
                self.memo.stuck_polls.entry(run).or_default().owed = None;
                return Err(Ended::Lost);
            }
            match self.ledger.resume_asks().refuse(&owed.ask) {
                Ok(()) => owed.recorded = true,
                Err(ResumeAskError::Superseded { .. }) => {
                    self.memo.stuck_polls.entry(run).or_default().owed = None;
                    return Err(Ended::Lost);
                }
                Err(ResumeAskError::Store(error)) => unread = Some(error),
                Err(error) => tracing::warn!(
                    project = %self.world.project.id,
                    issue = %run.issue(),
                    "factory: a refused resume was not recorded, so the next pass records it: {error}"
                ),
            }
        }
        let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
        poll.owed = Some(owed.clone());
        let settled = self.say_failed(&owed.ask)? && owed.recorded;
        if settled {
            self.memo.stuck_polls.entry(run).or_default().owed = None;
        }
        match unread {
            Some(error) => Err(error.into()),
            None => Ok(settled),
        }
    }

    pub(super) fn stuck_comments(&mut self, known: &[Known]) -> Result<(), Ended> {
        self.settle_owed()?;
        let listing = self.listing(State::Stuck);
        let issues: BTreeSet<IssueKey> = listing.items.iter().map(|issue| issue.number).collect();
        let mut newest: BTreeMap<IssueKey, RunId> = BTreeMap::new();
        if !issues.is_empty() {
            let runs = self.ledger.lock().runs_of(&self.world.project.repo)?;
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
                .retain(|run, poll| poll.owed.is_some() || newest.get(&run.issue()) == Some(run));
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
        let owes = |poll: &StuckPoll| poll.owed.is_some();
        if self.memo.stuck_polls.get(run).is_some_and(owes) {
            return Ok(());
        }
        let ask = self
            .ledger
            .resume_asks()
            .read_any(run)?
            .map(|held| held.record);
        if let Some(ask) = &ask
            && (ask.starting() || !self.settle(ask.clone(), true)?)
        {
            return Ok(());
        }
        if start::claims_paused(self.settings).is_some() {
            return Ok(());
        }
        let now = world.clock.now();
        let every = Duration::from_secs(self.settings.fleet.feedback_seconds);
        let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
        if poll.polled.is_some_and(|at| now.saturating_sub(at) < every) {
            return Ok(());
        }
        poll.polled = Some(now);
        let Some(StuckSession {
            session,
            stuck,
            resumes_by_comment,
        }) = self.stuck_session(run)?
        else {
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
                    %issue,
                    "factory: a stuck issue's comments could not be read, so the next poll reads them: {error}"
                );
                return Ok(());
            }
        };
        let above = if resumes_by_comment {
            stuck.comment
        } else {
            let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
            let backlog = *poll.backlog.get_or_insert_with(|| newest_id(&comments));
            stuck.comment.max(Some(backlog))
        };
        let used = ask.map(used_by).unwrap_or_default();
        let Some(Unused { id, comment }) = oldest_unused(comments, above, &used) else {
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
            id,
            &comment.body,
        ));
        let asking = Asking {
            ledger: self.ledger,
            project: project.id,
            book: world.book,
            online: &|| world.view_online(),
            holds: &|| world.guard.check().is_ok(),
            asked_by: asked_by.clone(),
            message: message.clone(),
        };
        let asked = resumed::ask(asking, run, |_| Some((world.tracker, project.identity())));
        let refused = match asked {
            Ok(()) => {
                self.note(run, format!("comment {id} asked to resume it"));
                return Ok(());
            }
            Err(NotAsked::NoRoom(why)) => {
                self.note(run, format!("comment {id} waits: {why}"));
                return Ok(());
            }
            Err(NotAsked::Held(why)) => {
                self.note(run, format!("comment {id} did not resume it: {why}"));
                return Ok(());
            }
            Err(NotAsked::LeaseLost(_)) => return Err(Ended::Lost),
            Err(refused) => refused,
        };
        let (public, detail) = worded(&refused, &project.repo);
        self.note(run, format!("comment {id} did not resume it: {detail}"));
        let refusal = self.ledger.resume_asks().refusal(
            New {
                run: run.clone(),
                session,
                asked_by,
                message,
            },
            &public,
        );
        self.settle(refusal, false)?;
        match refused {
            NotAsked::Store(error) => Err(error.into()),
            _ => Ok(()),
        }
    }

    fn stuck_session(&mut self, run: &RunId) -> Result<Option<StuckSession>, Ended> {
        let world = self.world;
        let events = self.ledger.read(run)?;
        let seen = read_progress(&events);
        if seen.state != Some(State::Stuck) || !seen.finished || question::waits(&events, &seen) {
            return Ok(None);
        }
        let Some((workspace, session)) = launched(&events).1 else {
            return Ok(None);
        };
        let record = resumed::build_record(&self.ledger.lock(), run, workspace, session)?;
        if record.is_none_or(|record| record.body.conversation.is_none()) {
            return Ok(None);
        }
        let resumes_by_comment = seen.resume_by_comment;
        let kept = self
            .memo
            .stuck_polls
            .get(run)
            .and_then(|poll| poll.stuck_at.clone());
        if let Some(stuck) = kept {
            return Ok(Some(StuckSession {
                session,
                stuck,
                resumes_by_comment,
            }));
        }
        let stuck = match resumed::stuck_at(&self.ctx(self.config), run.issue(), &seen) {
            Ok(Some(stuck)) => stuck,
            Ok(None) => return Ok(None),
            Err(RunError::Tracker(error)) => {
                tracing::warn!(
                    project = %world.project.id,
                    issue = %run.issue(),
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
        Ok(Some(StuckSession {
            session,
            stuck,
            resumes_by_comment,
        }))
    }

    fn say_failed(&mut self, ask: &ResumeAsk) -> Result<bool, Ended> {
        let (ResumeAsker::Comment { .. }, ResumeState::Failed { cause, reason }) =
            (&ask.asked_by, &ask.state)
        else {
            return Ok(true);
        };
        let run = &ask.run;
        let public = reason.as_deref().filter(|_| ask.public_reason);
        let marker = marker(run, *cause, public);
        let kept = self.memo.stuck_polls.get(run);
        if kept.is_some_and(|poll| poll.said.contains(&marker)) {
            return Ok(true);
        }
        let body = format!(
            "{}\n\n{marker}",
            messages::resume_failed_publicly(*cause, public)
        );
        let said = self.say_once(run.issue(), "failed resume's comment", &body, |body| {
            marked(body, &marker)
        })?;
        if said {
            let poll = self.memo.stuck_polls.entry(run.clone()).or_default();
            poll.said.insert(marker);
        }
        Ok(said)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod a_refused_ask_is_worded {
    use super::*;
    use crate::factory::github::OtherKind;

    fn run() -> RunId {
        RunId::new("acme/app", 7, 1).unwrap()
    }

    #[test]
    fn with_a_public_sentence_that_never_carries_an_errors_own_text() {
        let refusals = [
            NotAsked::NoRun,
            NotAsked::NoTracker,
            NotAsked::Tracker(TrackerError::Other {
                kind: OtherKind::Parse,
                message: "SECRET".into(),
            }),
            NotAsked::Store(StoreError::Sqlite(rusqlite::Error::InvalidColumnName(
                "SECRET".into(),
            ))),
            NotAsked::Unrecorded(ResumeAskError::SecretsUnreadable { run: run() }),
            NotAsked::Unrecorded(ResumeAskError::NotStored {
                run: run(),
                applied: crate::store::Applied::Stale,
            }),
        ];
        let public: Vec<String> = refusals
            .iter()
            .map(|refused| worded(refused, "acme/app").0)
            .collect();
        assert_eq!(
            public,
            [
                "the run is not in the factory's records",
                "the factory's machine holds no GitHub credential for acme/app",
                "GitHub could not be read to check the issue",
                "the factory's records could not be read",
                "the factory's secret store could not be read",
                "the resume could not be recorded",
            ]
        );
        assert!(worded(&refusals[2], "acme/app").1.contains("SECRET"));
        let said = "run 7 is not stuck".to_owned();
        assert_eq!(
            worded(&NotAsked::Refused(said.clone()), "acme/app"),
            (said.clone(), said)
        );
    }
}
