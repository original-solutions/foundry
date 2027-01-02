use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, ReviewEnd, ReviewOutcome, ReviewSession, Session};

use super::expiry::{ended_for, past_window};
use super::transcripts::{self, Left, Removed};
use super::unsettle::{Turn, terminal_there};
use super::{Backoff, Inner, SessionError, Sessions, blocking, is_busy, lock, told};
use crate::review_gate::run::Found;
use crate::store::{SessionRows, Store, StoreError, UnreadableSession};

pub(super) const DELETED_A_PASS: usize = 50;
pub(super) const FAILED_A_PASS: usize = 100;
const CLAUDE_KEEPS_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub(super) const STILL_RUNNING: &str =
    "its review is still running; it can be resumed once the review has ended";

pub(crate) const BROKE_OFF: &str = "the review broke off before it ended";

#[derive(Clone)]
pub(crate) struct Judgement {
    pub(crate) outcome: ReviewOutcome,
    pub(crate) end: Option<ReviewEnd>,
}

impl From<ReviewOutcome> for Judgement {
    fn from(outcome: ReviewOutcome) -> Self {
        Self { outcome, end: None }
    }
}

impl Judgement {
    pub(crate) fn incomplete(why: &str) -> Self {
        Self {
            outcome: ReviewOutcome::Incomplete,
            end: Some(ReviewEnd {
                why: Some(why.to_owned()),
                ..ReviewEnd::default()
            }),
        }
    }

    fn of(self, review: &mut ReviewSession) {
        if review.outcome.is_none() {
            review.outcome = Some(self.outcome);
            review.end = self.end;
        }
    }
}

#[derive(Default)]
pub(super) struct Reviews {
    rounds: Mutex<HashMap<(ProjectId, u64), u32>>,
    running: Mutex<HashMap<WorkspaceId, usize>>,
    failed: Mutex<HashMap<SessionId, u32>>,
}

impl Reviews {
    fn least_failed_first(&self, mut due: Vec<SessionId>) -> Vec<SessionId> {
        let mut failed = lock(&self.failed);
        let held: HashSet<SessionId> = due.iter().copied().collect();
        failed.retain(|id, _| held.contains(id));
        due.sort_by_key(|id| failed.get(id).copied().unwrap_or(0));
        due
    }

    fn count_failed(&self, id: SessionId) {
        *lock(&self.failed).entry(id).or_insert(0) += 1;
    }
}

pub(super) struct Conversations {
    version: u64,
    of: HashMap<SessionId, String>,
    unreadable: HashMap<String, String>,
}

impl Conversations {
    fn read(store: &Store, me: MachineId) -> Result<Self, StoreError> {
        Ok(Self::of(store.session_rows_of(me)?))
    }

    fn of(rows: SessionRows) -> Self {
        let mut held = Self {
            version: 0,
            of: HashMap::new(),
            unreadable: HashMap::new(),
        };
        held.take_all(rows);
        held
    }

    fn take_all(&mut self, rows: SessionRows) {
        for record in rows.records {
            self.take(record);
        }
        for row in rows.unreadable {
            self.take_unreadable(row);
        }
    }

    fn take_unreadable(&mut self, row: UnreadableSession) {
        self.version = self.version.max(row.version);
        self.of.retain(|id, _| id.to_string() != row.id);
        self.unreadable.insert(row.id, row.text);
    }

    fn take(&mut self, record: Record<Session>) {
        self.version = self.version.max(record.version);
        self.unreadable.remove(&record.body.id.to_string());
        match record.body.conversation {
            Some(conversation) if !record.deleted => self.of.insert(record.body.id, conversation),
            _ => self.of.remove(&record.body.id),
        };
    }

    fn another_has(&self, conversation: &str, id: SessionId) -> bool {
        self.of
            .iter()
            .any(|(other, held)| *other != id && held == conversation)
            || self
                .unreadable
                .values()
                .any(|text| text.contains(conversation))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    round: u32,
    workspace: WorkspaceId,
}

#[derive(Clone, Copy, Default)]
struct Latest {
    started: Option<Place>,
    finished: Option<Place>,
}

#[derive(Default)]
struct Seen {
    of: HashMap<WorkspaceId, (ProjectId, u64)>,
    latest: HashMap<(ProjectId, u64), Latest>,
    unplaced: HashMap<u64, u32>,
}

impl Seen {
    fn read(store: &Store) -> Result<Self, StoreError> {
        let mut places = BTreeMap::new();
        for owner in store.versions()?.into_keys() {
            for record in store.sessions_and_deleted_of(owner)? {
                let workspace = record.body.workspace;
                let Some(review) = record.body.review else {
                    continue;
                };
                let Some(number) = review.pull_request else {
                    continue;
                };
                let finished =
                    (review.outcome == Some(ReviewOutcome::Finished)).then_some(review.round);
                let (_, last, last_finished) = places.entry(workspace).or_insert((number, 0, None));
                *last = review.round.max(*last);
                *last_finished = finished.max(*last_finished);
            }
        }
        let mut seen = Self::default();
        for (workspace, (number, round, finished)) in places {
            let record = match store.workspace(workspace) {
                Ok(Some(record)) => record,
                Ok(None) => {
                    seen.count_unplaced(number, round);
                    continue;
                }
                Err(error) if is_busy(&error) => return Err(error),
                Err(error) => {
                    tracing::warn!(%workspace, %error, "a review's workspace cannot be read, so its sessions are deleted only by their age");
                    seen.count_unplaced(number, round);
                    continue;
                }
            };
            let pull_request = (record.body.project, number);
            let place = |round| Place { round, workspace };
            seen.of.insert(workspace, pull_request);
            let latest = seen.latest.entry(pull_request).or_default();
            latest.started = latest.started.max(Some(place(round)));
            latest.finished = latest.finished.max(finished.map(place));
        }
        Ok(seen)
    }

    fn count_unplaced(&mut self, number: u64, round: u32) {
        let highest = self.unplaced.entry(number).or_default();
        *highest = (*highest).max(round);
    }

    fn last_round(&self, pull_request: (ProjectId, u64)) -> u32 {
        let placed = self
            .latest
            .get(&pull_request)
            .and_then(|latest| latest.started)
            .map_or(0, |place| place.round);
        let unplaced = self.unplaced.get(&pull_request.1).copied().unwrap_or(0);
        placed.max(unplaced)
    }

    fn replaced(&self, workspace: WorkspaceId, review: &ReviewSession) -> bool {
        let Some(latest) = self.of.get(&workspace).and_then(|of| self.latest.get(of)) else {
            return false;
        };
        let place = Some(Place {
            round: review.round,
            workspace,
        });
        match review.outcome {
            None => false,
            Some(ReviewOutcome::Incomplete) => latest.started > place,
            Some(ReviewOutcome::Finished | ReviewOutcome::Unknown) => latest.finished > place,
        }
    }
}

fn due(seen: &Seen, body: &Session, now: u64) -> bool {
    let Some(review) = &body.review else {
        return false;
    };
    body.state.is_ended()
        && (past_window(body.since, now)
            || (review.outcome.is_some() && body.conversation.is_none())
            || seen.replaced(body.workspace, review))
}

fn all_due(
    store: &Store,
    me: MachineId,
    now: u64,
) -> Result<(Vec<SessionId>, Conversations), StoreError> {
    let rows = store.session_rows_of(me)?;
    let mine: Vec<Session> = rows
        .records
        .iter()
        .filter(|record| !record.deleted && record.body.review.is_some())
        .map(|record| record.body.clone())
        .collect();
    let conversations = Conversations::of(rows);
    if mine.is_empty() {
        return Ok((Vec::new(), conversations));
    }
    let seen = Seen::read(store).unwrap_or_else(|error| {
        tracing::warn!(%error, "which reviews were replaced could not be read, so this pass deletes review sessions only by their age");
        Seen::default()
    });
    let due = mine
        .iter()
        .filter(|body| due(&seen, body, now))
        .map(|body| body.id)
        .collect();
    Ok((due, conversations))
}

pub(super) fn unjudged(body: &Session) -> bool {
    body.review
        .as_ref()
        .is_some_and(|review| review.outcome.is_none())
}

pub struct Running {
    inner: Arc<Inner>,
    workspace: WorkspaceId,
}

impl Running {
    pub(crate) async fn ended(self, how: impl Into<Judgement>) {
        let how = how.into();
        let Err(error) = self.judge(&how).await else {
            return;
        };
        tracing::warn!(workspace = %self.workspace, %error, "how a review ended was not written on its sessions; trying again");
        tokio::spawn(async move {
            let mut backoff = Backoff::new();
            loop {
                tokio::time::sleep(backoff.next_wait()).await;
                if self.judge(&how).await.is_ok() {
                    return;
                }
            }
        });
    }

    async fn judge(&self, how: &Judgement) -> Result<(), SessionError> {
        let workspace = self.workspace;
        let found = self
            .inner
            .unjudged(move |body| body.workspace == workspace)
            .await?;
        let mut failed = None;
        for (id, _) in found {
            if let Err(error) = self.inner.judge_one(id, how.clone()).await {
                failed.get_or_insert(error);
            }
        }
        failed.map_or(Ok(()), Err)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = lock(&self.inner.reviews.running);
        if let Some(held) = running.get_mut(&self.workspace) {
            *held -= 1;
            if *held == 0 {
                running.remove(&self.workspace);
            }
        }
    }
}

impl Sessions {
    pub(crate) async fn found(&self, id: SessionId, found: Found) {
        let written = self
            .inner
            .on_review(id, move |review| match found {
                Found::Findings(findings) => review.findings = Some(findings),
                Found::Checked(checked) => review.checked = Some(checked),
            })
            .await;
        if let Err(error) = written {
            tracing::warn!(session = %id, %error, "what a review's session found was not written on it");
        }
    }

    pub async fn next_round(
        &self,
        project: ProjectId,
        pull_request: u64,
    ) -> Result<u32, SessionError> {
        let key = (project, pull_request);
        let recorded = self
            .inner
            .on_store(move |store| Ok(Seen::read(store)?.last_round(key)))
            .await?;
        let mut rounds = lock(&self.inner.reviews.rounds);
        let last = rounds.entry(key).or_insert(0);
        *last = recorded.max(*last).saturating_add(1);
        Ok(*last)
    }

    pub fn review_running(&self, workspace: WorkspaceId) -> Running {
        *lock(&self.inner.reviews.running)
            .entry(workspace)
            .or_insert(0) += 1;
        Running {
            inner: self.inner.clone(),
            workspace,
        }
    }

    pub async fn reviewed_head(&self, id: SessionId) -> Result<Option<String>, SessionError> {
        self.inner
            .on_store(move |store| {
                Ok(store
                    .session(id)?
                    .and_then(|record| record.body.review)
                    .map(|review| review.head))
            })
            .await
    }

    pub async fn expire_reviews(&self) {
        if let Err(error) = self.end_forsaken().await {
            tracing::warn!(%error, "the sessions of a review that broke off were not ended");
        }
        let (me, now) = (self.inner.me, self.inner.wall_now());
        let found = self
            .inner
            .on_store(move |store| all_due(store, me, now))
            .await;
        let (found, mut conversations) = match found {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, "the review sessions to delete could not be read");
                return;
            }
        };
        let (mut deleted, mut failed) = (0, 0);
        for id in self.inner.reviews.least_failed_first(found) {
            if deleted == DELETED_A_PASS || failed == FAILED_A_PASS {
                break;
            }
            match self.delete_review_session(id, &mut conversations).await {
                Ok(true) => {
                    deleted += 1;
                    tracing::info!(session = %id, "a review's session was deleted");
                }
                Ok(false) => {}
                Err(error) => {
                    failed += 1;
                    self.inner.reviews.count_failed(id);
                    tracing::warn!(session = %id, %error, "a review's session was not deleted");
                }
            }
        }
    }

    async fn end_forsaken(&self) -> Result<(), SessionError> {
        let unjudged = self.inner.unjudged(|_| true).await?;
        let running = lock(&self.inner.reviews.running).clone();
        for (id, workspace) in unjudged {
            if running.contains_key(&workspace) {
                continue;
            }
            if let Err(error) = self.end_one_forsaken(id).await {
                tracing::warn!(session = %id, %error, "a session of a review that broke off was not ended; the next pass tries again");
            }
        }
        Ok(())
    }

    async fn end_one_forsaken(&self, id: SessionId) -> Result<(), SessionError> {
        self.end_factory_session(id).await?;
        self.inner
            .judge_one(id, Judgement::incomplete(BROKE_OFF))
            .await
    }

    pub(super) async fn delete_review_session(
        &self,
        id: SessionId,
        conversations: &mut Conversations,
    ) -> Result<bool, SessionError> {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        if self.inner.live(id).is_some() {
            return Ok(false);
        }
        if self.finish_half_done(id).await?.is_some() {
            return Ok(true);
        }
        let me = self.inner.me;
        let found = self
            .inner
            .on_store(move |store| {
                let Some(record) = store.session(id)? else {
                    return Ok(None);
                };
                if record.owner != me || record.deleted || !record.body.state.is_ended() {
                    return Ok(None);
                }
                let there = terminal_there(store, record.body.terminal)?;
                Ok(Some((record.body, there)))
            })
            .await?;
        let Some((body, there)) = found else {
            return Ok(false);
        };
        match self.remove_transcript(&body, conversations).await {
            Err(error @ SessionError::TranscriptKept(_))
                if ended_for(CLAUDE_KEEPS_FOR, body.since, self.inner.wall_now()) =>
            {
                tracing::warn!(session = %id, %error, "a review's session is deleted without its transcript, 30 days after it ended");
            }
            removed => removed?,
        }
        self.close_and_forget(body, there).await?;
        let dir = self.inner.dir.clone();
        blocking(move || told::remove(&dir, id)).await?;
        Ok(true)
    }

    pub(super) async fn conversations(&self) -> Result<Conversations, SessionError> {
        let me = self.inner.me;
        self.inner
            .on_store(move |store| Conversations::read(store, me))
            .await
    }

    pub(super) async fn remove_transcript(
        &self,
        body: &Session,
        conversations: &mut Conversations,
    ) -> Result<(), SessionError> {
        if body.review.is_none() {
            return Ok(());
        }
        let (Some(conversation), Some(path)) = (body.conversation.clone(), body.transcript.clone())
        else {
            return Ok(());
        };
        let (me, id, held) = (self.inner.me, body.id, conversations.version);
        let newer = self
            .inner
            .on_store(move |store| store.sessions_since(me, held))
            .await?;
        conversations.take_all(newer);
        if conversations.another_has(&conversation, id) {
            tracing::warn!(session = %id, "a review session's transcript was left: another session has it, or a session record this build cannot read names it");
            return Ok(());
        }
        let config = match &body.account {
            Some(account) => Some(account.directory.clone().into()),
            None => self.inner.login.default_dir(),
        };
        let Some(projects) = config.map(|config| config.join(super::claude::PROJECTS)) else {
            tracing::warn!(session = %id, "a review session's transcript was left: Claude Code's folder is not known");
            return Ok(());
        };
        let removed =
            blocking(move || transcripts::remove(&projects, Path::new(&path), &conversation))
                .await?;
        match removed {
            Ok(Removed::Gone | Removed::NotThere) => {}
            Err(why @ (Left::Failed(_) | Left::Changed)) => {
                return Err(SessionError::TranscriptKept(why.to_string()));
            }
            Err(why) => {
                tracing::warn!(session = %id, %why, "a review session's transcript was left");
            }
        }
        Ok(())
    }
}

impl Inner {
    async fn unjudged(
        &self,
        of: impl Fn(&Session) -> bool + Send + 'static,
    ) -> Result<Vec<(SessionId, WorkspaceId)>, SessionError> {
        let me = self.me;
        self.on_store(move |store| {
            Ok(store
                .sessions_of(me)?
                .into_iter()
                .filter(|record| unjudged(&record.body) && of(&record.body))
                .map(|record| (record.body.id, record.body.workspace))
                .collect())
        })
        .await
    }

    async fn judge_one(&self, id: SessionId, how: Judgement) -> Result<(), SessionError> {
        self.on_review(id, move |review| how.of(review)).await
    }

    async fn on_review(
        &self,
        id: SessionId,
        change: impl FnOnce(&mut ReviewSession) + Send + 'static,
    ) -> Result<(), SessionError> {
        if let Some(live) = self.live(id) {
            let mut body = live.body.lock().await;
            if self.is_live(&live) {
                let mut changed = body.clone();
                let Some(review) = changed.review.as_mut() else {
                    return Ok(());
                };
                change(review);
                self.write(changed.clone()).await?;
                *body = changed;
                return Ok(());
            }
        }
        let me = self.me;
        self.on_store(move |store| {
            let Some(mut record) = store.session(id)? else {
                return Ok(());
            };
            if record.owner != me || record.deleted {
                return Ok(());
            }
            let Some(review) = record.body.review.as_mut() else {
                return Ok(());
            };
            change(review);
            store.write_own(|version| {
                AnyRecord::Session(Record {
                    owner: me,
                    version,
                    deleted: false,
                    body: record.body,
                })
            })?;
            Ok(())
        })
        .await
    }
}
