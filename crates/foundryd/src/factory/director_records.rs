use std::sync::{Arc, Mutex};

use foundry_proto::director_thread::{CouncilAsked, CouncilVote, DirectorAct, DirectorActionState};
use foundry_proto::factory::{
    DirectorCitation, DirectorDecided, DirectorDecision, DirectorDraft, DirectorLearning,
    DirectorQuestion, DirectorRecord, DirectorState, DirectorStateName, DirectorStop, FactoryBody,
    IssueKey, RunEvent, RunId,
};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::Stamp;

use crate::factory::director_thread::acts::Results;
use crate::factory::director_thread::{DirectorThread, Happened};
use crate::factory::ledger::read::issue_events;
use crate::factory::ledger::{Hide, WallClock};
use crate::factory::text::sha256;
use crate::lock::lock;
use crate::store::factory::StoredDirector;
use crate::store::{Applied, Store, StoreError};

pub fn is_app_login(login: &str) -> bool {
    login.ends_with("[bot]")
}

pub fn names_app(apps: &[String], login: &str) -> bool {
    crate::secrets::lists_login(apps, login)
}

pub fn add_app(apps: &mut Vec<String>, login: &str) {
    if is_app_login(login) && !names_app(apps, login) {
        apps.push(login.to_owned());
    }
}

pub const SAID_ID: &str = "director:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub id: String,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DirectorRecordError {
    #[error("run {run} has no director record")]
    Missing { run: RunId },
    #[error("run {run} already has a director record")]
    Exists { run: RunId },
    #[error(
        "the director record of run {run} is held under generation {held}, above this \
         machine's {mine}"
    )]
    Superseded { run: RunId, held: u64, mine: u64 },
    #[error("a director record cannot start {state}, as run {run}'s would")]
    Starts {
        run: RunId,
        state: DirectorStateName,
    },
    #[error("the director record of run {run} is {is}, not {from}")]
    NotIn {
        run: RunId,
        from: DirectorStateName,
        is: DirectorStateName,
    },
    #[error("the director record of run {run} already holds the decision {stands}")]
    Decided { run: RunId, stands: &'static str },
    #[error("the director record of run {run} already holds its draft")]
    Drafted { run: RunId },
    #[error("the director record of run {run} already holds its comment")]
    Commented { run: RunId },
    #[error("the director record of run {run} cannot be drafted with no draft")]
    NoDraft { run: RunId },
    #[error("the director record of run {run} cannot be posted with no comment")]
    NoComment { run: RunId },
    #[error("the director record of run {run} was not stored: {applied:?}")]
    NotStored { run: RunId, applied: Applied },
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub struct New<'a> {
    pub run: RunId,
    pub stop: DirectorStop,
    pub title: &'a str,
    pub body: &'a str,
    pub approved_at: &'a str,
    pub approved_by: &'a str,
    pub apps: &'a [String],
    pub state: DirectorState,
    pub reason: Option<&'a str>,
}

#[derive(Clone)]
pub struct Move {
    pub to: DirectorState,
    pub reason: Option<String>,
    pub draft: Option<DirectorDraft>,
    pub comment: Option<String>,
    pub decision: Option<DirectorDecision>,
    pub digests: Option<(String, String)>,
    pub posted_by: Option<String>,
    pub apps: Vec<String>,
    pub refused_label: Option<String>,
    pub council: Option<DirectorQuestion>,
}

impl Move {
    pub fn to(state: DirectorState) -> Self {
        Self {
            to: state,
            reason: None,
            draft: None,
            comment: None,
            decision: None,
            digests: None,
            posted_by: None,
            apps: Vec::new(),
            refused_label: None,
            council: None,
        }
    }
}

#[derive(Clone)]
pub struct DirectorRecords {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    generation: u64,
    hide: Hide,
    wall: WallClock,
}

impl DirectorRecords {
    pub fn new(store: Arc<Mutex<Store>>, me: MachineId, generation: u64, hide: Hide) -> Self {
        Self {
            store,
            me,
            generation,
            hide,
            wall: Arc::new(crate::wall::system_ms),
        }
    }

    pub fn with_wall(self, wall: WallClock) -> Self {
        Self { wall, ..self }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn comments_on(&self, repo: &str, issue: IssueKey) -> Result<Vec<Said>, StoreError> {
        let results = Results::of(self.lock().director_actions_on(repo, issue)?);
        Ok(results
            .records()
            .filter(|action| action.state == DirectorActionState::Done)
            .filter_map(|action| match &action.act {
                DirectorAct::Comment { text, .. } => Some(Said {
                    id: format!(
                        "{SAID_ID}{}-{}-{}",
                        action.reply.seq, action.reply.by, action.index
                    ),
                    text: text.clone(),
                }),
                _ => None,
            })
            .collect())
    }

    pub fn thread(&self) -> DirectorThread {
        DirectorThread::new(
            self.store.clone(),
            self.me,
            self.hide.clone(),
            self.wall.clone(),
        )
    }

    pub fn read(&self, run: &RunId) -> Result<Option<StoredDirector>, StoreError> {
        self.lock().director_record(run)
    }

    pub fn of_issue(&self, repo: &str, issue: IssueKey) -> Result<Vec<StoredDirector>, StoreError> {
        self.lock().director_records_of_issue(repo, issue)
    }

    pub fn issue_events(&self, repo: &str, issue: IssueKey) -> Result<Vec<RunEvent>, StoreError> {
        issue_events(&self.lock(), repo, issue)
    }

    pub fn of_project(&self, repo: &str) -> Result<Vec<StoredDirector>, StoreError> {
        self.lock().director_records(repo)
    }

    pub fn write(&self, new: New<'_>) -> Result<DirectorRecord, DirectorRecordError> {
        let mut store = self.lock();
        if !matches!(
            new.state,
            DirectorState::Waiting
                | DirectorState::NotDrafted
                | DirectorState::Drafting { .. }
                | DirectorState::LeftForPerson
        ) {
            return Err(DirectorRecordError::Starts {
                run: new.run,
                state: new.state.named(),
            });
        }
        if store.director_record(&new.run)?.is_some() {
            return Err(DirectorRecordError::Exists { run: new.run });
        }
        let mut apps = Vec::new();
        for app in new.apps {
            add_app(&mut apps, &self.hidden(app));
        }
        let record = DirectorRecord {
            generation: self.generation,
            stop: new.stop,
            title_digest: sha256(new.title),
            body_digest: sha256(new.body),
            approved_at: new.approved_at.to_owned(),
            approved_by: new.approved_by.to_owned(),
            state: new.state,
            reason: new.reason.map(|reason| self.hidden(reason)),
            draft: None,
            comment: None,
            decision: None,
            decided: None,
            posted_by: None,
            apps,
            refused_label: None,
            council: None,
            run: new.run,
        };
        self.store(&mut store, record, None::<fn(Stamp) -> FactoryBody>)
    }

    pub fn move_to(
        &self,
        run: &RunId,
        from: DirectorStateName,
        to: Move,
    ) -> Result<DirectorRecord, DirectorRecordError> {
        self.move_telling(run, from, to, |_| None)
    }

    pub fn move_telling(
        &self,
        run: &RunId,
        from: DirectorStateName,
        to: Move,
        tell: impl Fn(&DirectorRecord) -> Option<Happened>,
    ) -> Result<DirectorRecord, DirectorRecordError> {
        let to = self.hidden_move(to);
        let decides = to.decision.is_some();
        loop {
            let Some(held) = self.read(run)? else {
                return Err(DirectorRecordError::Missing { run: run.clone() });
            };
            let mut record = self.moved(run, from, held.record.clone(), to.clone())?;
            let entry = tell(&record).map(|happened| self.thread().entry(happened));
            let mut store = self.lock();
            if store.director_record(run)?.as_ref() != Some(&held) {
                continue;
            }
            if decides {
                record.decided = Some(DirectorDecided {
                    generation: self.generation,
                    version: store.own_next_factory_version()?,
                });
            }
            return self.store(&mut store, record, entry);
        }
    }

    fn moved(
        &self,
        run: &RunId,
        from: DirectorStateName,
        mut record: DirectorRecord,
        to: Move,
    ) -> Result<DirectorRecord, DirectorRecordError> {
        if record.generation > self.generation {
            return Err(DirectorRecordError::Superseded {
                run: run.clone(),
                held: record.generation,
                mine: self.generation,
            });
        }
        if record.state.named() != from {
            return Err(DirectorRecordError::NotIn {
                run: run.clone(),
                from,
                is: record.state.named(),
            });
        }
        if to.draft.is_some() && (record.draft.is_some() || record.decision.is_some()) {
            return Err(DirectorRecordError::Drafted { run: run.clone() });
        }
        if to.comment.is_some() && record.comment.is_some() {
            return Err(DirectorRecordError::Commented { run: run.clone() });
        }
        if record.state == DirectorState::Sending && to.to == DirectorState::Drafted {
            record.decision = None;
            record.decided = None;
            record.posted_by = None;
        }
        if let Some(decision) = to.decision {
            if let Some(stands) = &record.decision {
                return Err(DirectorRecordError::Decided {
                    run: run.clone(),
                    stands: stands.name(),
                });
            }
            record.decision = Some(decision);
        }
        if let Some(draft) = to.draft {
            record.draft = Some(draft);
        }
        if let Some(comment) = to.comment {
            record.comment = Some(comment);
        }
        if let Some(login) = to.posted_by {
            record.posted_by = Some(login);
        }
        for app in &to.apps {
            add_app(&mut record.apps, app);
        }
        if let Some(login) = &record.posted_by {
            add_app(&mut record.apps, login);
        }
        if let Some((title, body)) = to.digests {
            record.title_digest = title;
            record.body_digest = body;
        }
        if let Some(labeled_at) = to.refused_label {
            record.refused_label = Some(labeled_at);
        }
        if let Some(council) = to.council {
            record.council = Some(council);
        }
        record.reason = to.reason;
        record.state = to.to;
        if record.state == DirectorState::Drafted && record.draft.is_none() {
            return Err(DirectorRecordError::NoDraft { run: run.clone() });
        }
        if record.state == DirectorState::Posted && record.comment.is_none() {
            return Err(DirectorRecordError::NoComment { run: run.clone() });
        }
        record.generation = self.generation;
        Ok(record)
    }

    fn store(
        &self,
        store: &mut Store,
        record: DirectorRecord,
        entry: Option<impl FnOnce(Stamp) -> FactoryBody>,
    ) -> Result<DirectorRecord, DirectorRecordError> {
        let body = FactoryBody::Director(record.clone());
        let (_, applied) = match entry {
            Some(entry) => store.write_own_factory_telling(self.me, body, entry)?,
            None => store.write_own_factory(self.me, body)?,
        };
        match applied {
            Applied::Stored => Ok(record),
            applied => Err(DirectorRecordError::NotStored {
                run: record.run,
                applied,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        lock(&self.store)
    }

    pub fn holds(
        &self,
        held: &StoredDirector,
        state: &DirectorState,
        reason: Option<&str>,
    ) -> bool {
        held.owner == self.me
            && held.record.generation == self.generation
            && held.record.state == *state
            && held.record.reason == reason.map(|reason| self.hidden(reason))
    }

    fn hidden(&self, text: &str) -> String {
        (self.hide)(text)
    }

    fn hidden_move(&self, to: Move) -> Move {
        Move {
            reason: to.reason.map(|reason| self.hidden(&reason)),
            draft: to.draft.map(|draft| self.hidden_draft(draft)),
            comment: to.comment.map(|comment| self.hidden(&comment)),
            decision: to.decision.map(|decision| self.hidden_decision(decision)),
            posted_by: to.posted_by.map(|login| self.hidden(&login)),
            apps: to.apps.iter().map(|app| self.hidden(app)).collect(),
            council: to.council.map(|asked| hidden_question(asked, &self.hide)),
            ..to
        }
    }

    fn hidden_draft(&self, draft: DirectorDraft) -> DirectorDraft {
        match draft {
            DirectorDraft::Answer {
                text,
                citations,
                learnings,
            } => DirectorDraft::Answer {
                text: self.hidden(&text),
                citations: citations
                    .into_iter()
                    .map(|citation| match citation {
                        DirectorCitation::Read { path } => DirectorCitation::Read {
                            path: self.hidden(&path),
                        },
                        other => other,
                    })
                    .collect(),
                learnings: learnings
                    .into_iter()
                    .map(|learning| DirectorLearning {
                        number: learning.number,
                        text: self.hidden(&learning.text),
                    })
                    .collect(),
            },
            DirectorDraft::Retry {
                reason,
                checks,
                default_commit,
            } => DirectorDraft::Retry {
                reason: self.hidden(&reason),
                checks: checks.iter().map(|check| self.hidden(check)).collect(),
                default_commit: default_commit.map(|commit| self.hidden(&commit)),
            },
        }
    }

    fn hidden_decision(&self, decision: DirectorDecision) -> DirectorDecision {
        match decision {
            DirectorDecision::SentEdited { machine, text } => DirectorDecision::SentEdited {
                machine,
                text: self.hidden(&text),
            },
            other => other,
        }
    }
}

pub const DECIDED_SAMPLE: usize = 20;

fn hidden_question(asked: DirectorQuestion, hide: &Hide) -> DirectorQuestion {
    DirectorQuestion {
        question: hide(&asked.question),
        choices: asked.choices.iter().map(|choice| hide(choice)).collect(),
        why: hide(&asked.why),
        reason: asked.reason.as_deref().map(|reason| hide(reason)),
        asked: CouncilAsked {
            votes: asked
                .asked
                .votes
                .into_iter()
                .map(|vote| CouncilVote {
                    why: hide(&vote.why),
                    ..vote
                })
                .collect(),
            ..asked.asked
        },
        ..asked
    }
}

pub(crate) fn keep_question(
    store: &mut Store,
    me: MachineId,
    hide: &Hide,
    held: &StoredDirector,
    asked: DirectorQuestion,
) -> Result<Option<StoredDirector>, StoreError> {
    let run = &held.record.run;
    if held.owner != me || store.director_record(run)?.as_ref() != Some(held) {
        return Ok(None);
    }
    let record = DirectorRecord {
        council: Some(hidden_question(asked, hide)),
        ..held.record.clone()
    };
    store.write_own_factory(me, FactoryBody::Director(record))?;
    store.director_record(run)
}

pub fn newest_decided(
    store: &Store,
    repo: &str,
    of: impl Fn(&DirectorStop) -> bool,
    sample: usize,
) -> Result<Vec<DirectorDecision>, StoreError> {
    let mut held: Vec<_> = store
        .director_records(repo)?
        .into_iter()
        .filter(|held| of(&held.record.stop))
        .collect();
    held.sort_by_key(|held| {
        std::cmp::Reverse(held.record.decided.unwrap_or(DirectorDecided {
            generation: held.record.generation,
            version: held.version,
        }))
    });
    Ok(held
        .into_iter()
        .filter_map(|held| held.record.decision)
        .filter(|decision| !matches!(decision, DirectorDecision::Director))
        .take(sample)
        .collect())
}

#[cfg(test)]
impl DirectorRecords {
    pub fn keep_act(
        &self,
        seq: u64,
        act: foundry_proto::director_thread::DirectorAct,
        state: foundry_proto::director_thread::DirectorActionState,
    ) {
        let action = foundry_proto::director_thread::DirectorAction {
            message: foundry_proto::director_thread::DirectorMessageId(uuid::Uuid::from_u128(1)),
            reply: Stamp { seq, by: self.me },
            index: 0,
            at: "2026-12-30T14:00:00Z".into(),
            act,
            before: None,
            releases: Vec::new(),
            result: None,
            state,
            council: None,
        };
        self.lock()
            .write_own_factory(self.me, FactoryBody::DirectorAction(action))
            .unwrap();
    }

    pub fn keep_comment(
        &self,
        repo: &str,
        issue: u64,
        seq: u64,
        text: &str,
        state: foundry_proto::director_thread::DirectorActionState,
    ) -> String {
        let act = foundry_proto::director_thread::DirectorAct::Comment {
            repo: repo.to_owned(),
            issue: issue.into(),
            text: text.to_owned(),
        };
        self.keep_act(seq, act, state);
        format!("director:{seq}-{}-0", self.me)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{
        DirectorCitation, DirectorDecision, DirectorDraft, DirectorLearning, DirectorRecord,
        DirectorState, DirectorStateName, DirectorStop, RunId,
    };
    use foundry_proto::ids::{MachineId, WorkspaceId};
    use foundry_proto::settings::{NeedsInfoMode, StuckRetryMode};
    use tempfile::TempDir;

    use super::{DirectorRecordError, DirectorRecords, Move, New};
    use crate::factory::ledger::testing::{hiding, open_store, shown};
    use crate::factory::text::sha256;
    use crate::store::{Applied, Store};

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    fn run(issue: u64, attempt: u32) -> RunId {
        RunId::new("acme/app", issue, attempt).unwrap()
    }

    fn new(run: RunId) -> New<'static> {
        New {
            run,
            stop: DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            },
            title: "Add the director record",
            body: "## Outcome\n\nOne record per stopped run.",
            approved_at: "2026-12-18T09:00:00Z",
            approved_by: "tomkaczocha",
            apps: &[],
            state: DirectorState::Waiting,
            reason: None,
        }
    }

    fn answer(text: &str) -> DirectorDraft {
        DirectorDraft::Answer {
            text: text.into(),
            citations: vec![
                DirectorCitation::Learning { number: 4 },
                DirectorCitation::Read {
                    path: "docs/specs/director.md".into(),
                },
            ],
            learnings: vec![DirectorLearning {
                number: 4,
                text: "Keys carry the lease generation.".into(),
            }],
        }
    }

    fn records(store: &Arc<Mutex<Store>>, me: MachineId, generation: u64) -> DirectorRecords {
        DirectorRecords::new(store.clone(), me, generation, shown())
    }

    fn drafted(records: &DirectorRecords, stopped: &RunId) -> DirectorRecord {
        records.write(new(stopped.clone())).unwrap();
        records
            .move_to(
                stopped,
                DirectorStateName::Waiting,
                Move {
                    draft: Some(answer("Use the run and the generation.")),
                    ..Move::to(DirectorState::Drafted)
                },
            )
            .unwrap()
    }

    fn version(store: &Arc<Mutex<Store>>, stopped: &RunId) -> u64 {
        store
            .lock()
            .unwrap()
            .director_record(stopped)
            .unwrap()
            .unwrap()
            .version
    }

    fn setup() -> (TempDir, Arc<Mutex<Store>>, MachineId, RunId) {
        let (dir, store) = open_store();
        (dir, store, MachineId::random(), run(7, 1))
    }

    #[test]
    fn a_written_record_reads_back_with_its_digests_owner_and_generation() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 3);
        let written = records.write(new(stopped.clone())).unwrap();
        let read = records.read(&stopped).unwrap().unwrap();
        assert_eq!(read.owner, me);
        assert_eq!(read.record, written);
        assert_eq!(read.record.generation, 3);
        assert_eq!(read.record.run, stopped);
        assert_eq!(read.record.title_digest, sha256("Add the director record"));
        assert_eq!(
            read.record.body_digest,
            sha256("## Outcome\n\nOne record per stopped run.")
        );
        assert_eq!(read.record.title_digest.len(), 64);
        assert_eq!(read.record.approved_at, "2026-12-18T09:00:00Z");
        assert_eq!(read.record.approved_by, "tomkaczocha");
        assert_eq!(read.record.state, DirectorState::Waiting);
        assert_eq!(
            read.record.stop,
            DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft
            }
        );
        assert!(records.read(&run(7, 2)).unwrap().is_none());
    }

    #[test]
    fn a_record_keeps_every_app_it_was_told_of_and_no_later_move_drops_one() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        let written = records
            .write(New {
                apps: &["first[bot]".into(), "FIRST[bot]".into(), "tom".into()],
                ..new(stopped.clone())
            })
            .unwrap();
        assert_eq!(written.apps, ["first[bot]"]);

        for (from, to, apps, posted_by, expected) in [
            (
                DirectorStateName::Waiting,
                DirectorState::LeftForPerson,
                vec!["second[bot]".into(), "First[bot]".into()],
                "tom",
                vec!["first[bot]", "second[bot]"],
            ),
            (
                DirectorStateName::LeftForPerson,
                DirectorState::Waiting,
                Vec::new(),
                "third[bot]",
                vec!["first[bot]", "second[bot]", "third[bot]"],
            ),
            (
                DirectorStateName::Waiting,
                DirectorState::LeftForPerson,
                Vec::new(),
                "tom",
                vec!["first[bot]", "second[bot]", "third[bot]"],
            ),
        ] {
            let moved = records
                .move_to(
                    &stopped,
                    from,
                    Move {
                        apps,
                        posted_by: Some(posted_by.into()),
                        ..Move::to(to)
                    },
                )
                .unwrap();
            assert_eq!(moved.apps, expected);
            assert_eq!(records.read(&stopped).unwrap().unwrap().record, moved);
        }
    }

    #[test]
    fn a_second_record_for_the_same_run_is_refused() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        records.write(new(stopped.clone())).unwrap();
        let error = records.write(new(stopped.clone())).unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::Exists { .. }),
            "{error}"
        );
        let later = DirectorRecords::new(store.clone(), MachineId::random(), 2, shown());
        let error = later.write(new(stopped.clone())).unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::Exists { .. }),
            "{error}"
        );
    }

    #[test]
    fn a_move_from_a_state_the_record_is_not_in_is_refused_and_changes_nothing() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        records.write(new(stopped.clone())).unwrap();
        let before = version(&store, &stopped);
        let error = records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move::to(DirectorState::Sending),
            )
            .unwrap_err();
        assert!(
            matches!(&error, DirectorRecordError::NotIn { from, is, .. } if *from == DirectorStateName::Drafted && *is == DirectorStateName::Waiting),
            "{error}"
        );
        assert_eq!(version(&store, &stopped), before);
        let read = records.read(&stopped).unwrap().unwrap();
        assert_eq!(read.record.state, DirectorState::Waiting);
        let error = records
            .move_to(
                &run(8, 1),
                DirectorStateName::Waiting,
                Move::to(DirectorState::NotDrafted),
            )
            .unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::Missing { .. }),
            "{error}"
        );
    }

    #[test]
    fn a_move_goes_through_drafting_with_its_machine_and_workspace_and_keeps_the_reason_given() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        records.write(new(stopped.clone())).unwrap();
        let workspace = WorkspaceId::random();
        let moved = records
            .move_to(
                &stopped,
                DirectorStateName::Waiting,
                Move {
                    reason: Some("placed on the quietest machine".into()),
                    ..Move::to(DirectorState::Drafting {
                        machine: me,
                        workspace,
                    })
                },
            )
            .unwrap();
        assert_eq!(
            moved.state,
            DirectorState::Drafting {
                machine: me,
                workspace
            }
        );
        assert_eq!(
            moved.reason.as_deref(),
            Some("placed on the quietest machine")
        );
        let moved = records
            .move_to(
                &stopped,
                DirectorStateName::Drafting,
                Move::to(DirectorState::NotDrafted),
            )
            .unwrap();
        assert_eq!(moved.state, DirectorState::NotDrafted);
        assert_eq!(moved.reason, None);
        assert_eq!(records.read(&stopped).unwrap().unwrap().record, moved);
    }

    #[test]
    fn drafted_needs_a_draft_and_posted_needs_the_comment() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        records.write(new(stopped.clone())).unwrap();
        let error = records
            .move_to(
                &stopped,
                DirectorStateName::Waiting,
                Move::to(DirectorState::Drafted),
            )
            .unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::NoDraft { .. }),
            "{error}"
        );
        drafted_from_waiting(&records, &stopped);
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Director),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let error = records
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move::to(DirectorState::Posted),
            )
            .unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::NoComment { .. }),
            "{error}"
        );
        assert_eq!(
            records.read(&stopped).unwrap().unwrap().record.state,
            DirectorState::Sending
        );
    }

    fn drafted_from_waiting(records: &DirectorRecords, stopped: &RunId) {
        records
            .move_to(
                stopped,
                DirectorStateName::Waiting,
                Move {
                    draft: Some(answer("Use the run and the generation.")),
                    ..Move::to(DirectorState::Drafted)
                },
            )
            .unwrap();
    }

    #[test]
    fn the_draft_comment_and_decision_stay_through_every_later_state() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        let first = drafted(&records, &stopped);
        let draft = Some(answer("Use the run and the generation."));
        assert_eq!(first.draft, draft);
        let decision = Some(DirectorDecision::SentEdited {
            machine: me,
            text: "Use the run id and the lease generation.".into(),
        });
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: decision.clone(),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let comment = Some("https://github.com/acme/app/issues/7#issuecomment-1".to_owned());
        let posted = records
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move {
                    comment: comment.clone(),
                    ..Move::to(DirectorState::Posted)
                },
            )
            .unwrap();
        assert_eq!(posted.draft, draft);
        assert_eq!(posted.decision, decision);
        assert_eq!(posted.comment, comment);
        let readied = records
            .move_to(
                &stopped,
                DirectorStateName::Posted,
                Move::to(DirectorState::Readied { attempt: 2 }),
            )
            .unwrap();
        assert_eq!(readied.state, DirectorState::Readied { attempt: 2 });
        assert_eq!(readied.draft, draft);
        assert_eq!(readied.decision, decision);
        assert_eq!(readied.comment, comment);
        assert_eq!(records.read(&stopped).unwrap().unwrap().record, readied);
    }

    #[test]
    fn a_retry_draft_keeps_its_reason_checks_and_commit() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        records
            .write(New {
                stop: DirectorStop::StuckRetry {
                    mode: StuckRetryMode::Draft,
                },
                ..new(stopped.clone())
            })
            .unwrap();
        let draft = Some(DirectorDraft::Retry {
            reason: "the gate failed on a flaky check".into(),
            checks: vec!["ci / test".into()],
            default_commit: Some("250f6b512".into()),
        });
        records
            .move_to(
                &stopped,
                DirectorStateName::Waiting,
                Move {
                    draft: draft.clone(),
                    ..Move::to(DirectorState::Drafted)
                },
            )
            .unwrap();
        let held = records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move::to(DirectorState::Held),
            )
            .unwrap();
        assert_eq!(held.draft, draft);
        assert_eq!(
            held.stop,
            DirectorStop::StuckRetry {
                mode: StuckRetryMode::Draft
            }
        );
    }

    #[test]
    fn a_record_starts_waiting_not_drafted_drafting_or_left_for_person_and_in_no_later_state() {
        let (_dir, store, me, _) = setup();
        let records = records(&store, me, 1);
        let starts = [
            DirectorState::Waiting,
            DirectorState::NotDrafted,
            DirectorState::Drafting {
                machine: me,
                workspace: WorkspaceId::random(),
            },
            DirectorState::LeftForPerson,
        ];
        for (attempt, state) in (1..).zip(starts) {
            let written = records
                .write(New {
                    state: state.clone(),
                    ..new(run(7, attempt))
                })
                .unwrap();
            assert_eq!(written.state, state);
        }
        let later = [
            DirectorState::Drafted,
            DirectorState::Left,
            DirectorState::Sending,
            DirectorState::Posted,
            DirectorState::Readied { attempt: 2 },
            DirectorState::Held,
            DirectorState::Dead,
            DirectorState::Refused,
        ];
        for state in later {
            let named = state.named();
            let error = records
                .write(New {
                    state,
                    ..new(run(8, 1))
                })
                .unwrap_err();
            assert!(
                matches!(&error, DirectorRecordError::Starts { state, .. } if *state == named),
                "{error}"
            );
            assert!(records.read(&run(8, 1)).unwrap().is_none());
        }
    }

    #[test]
    fn a_draft_once_written_is_kept_and_a_second_is_refused_in_every_later_state() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        let first = drafted(&records, &stopped);
        let redraft = |from: DirectorStateName, to: DirectorState| {
            let before = version(&store, &stopped);
            let error = records
                .move_to(
                    &stopped,
                    from,
                    Move {
                        draft: Some(answer("Something else.")),
                        comment: Some("https://github.com/acme/app/issues/7#issuecomment-2".into()),
                        ..Move::to(to)
                    },
                )
                .unwrap_err();
            assert!(
                matches!(error, DirectorRecordError::Drafted { .. }),
                "{error}"
            );
            assert_eq!(version(&store, &stopped), before);
            assert_eq!(
                records.read(&stopped).unwrap().unwrap().record.draft,
                first.draft
            );
        };
        redraft(DirectorStateName::Drafted, DirectorState::Drafted);
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Sent { machine: me }),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        redraft(DirectorStateName::Sending, DirectorState::Posted);
        redraft(DirectorStateName::Sending, DirectorState::Drafted);
        let record = records.read(&stopped).unwrap().unwrap().record;
        assert_eq!(record.state, DirectorState::Sending);
        assert_eq!(
            record.decision,
            Some(DirectorDecision::Sent { machine: me })
        );
        assert_eq!(record.comment, None);
    }

    #[test]
    fn a_comment_once_posted_is_kept_and_a_second_is_refused() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        drafted(&records, &stopped);
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Director),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let comment = Some("https://github.com/acme/app/issues/7#issuecomment-1".to_owned());
        let posted = records
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move {
                    comment: comment.clone(),
                    ..Move::to(DirectorState::Posted)
                },
            )
            .unwrap();
        let before = version(&store, &stopped);
        let error = records
            .move_to(
                &stopped,
                DirectorStateName::Posted,
                Move {
                    comment: Some("https://github.com/acme/app/issues/7#issuecomment-2".into()),
                    ..Move::to(DirectorState::Readied { attempt: 2 })
                },
            )
            .unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::Commented { .. }),
            "{error}"
        );
        assert_eq!(version(&store, &stopped), before);
        assert_eq!(records.read(&stopped).unwrap().unwrap().record, posted);
        assert_eq!(posted.comment, comment);
    }

    #[test]
    fn a_move_by_a_machine_that_does_not_own_the_record_at_the_same_generation_is_not_stored() {
        let (_dir, store, owner, stopped) = setup();
        let records = records(&store, owner, 1);
        records.write(new(stopped.clone())).unwrap();
        let before = records.read(&stopped).unwrap().unwrap();
        let other = DirectorRecords::new(store.clone(), MachineId::random(), 1, shown());
        let error = other
            .move_to(
                &stopped,
                DirectorStateName::Waiting,
                Move::to(DirectorState::NotDrafted),
            )
            .unwrap_err();
        assert!(
            matches!(
                error,
                DirectorRecordError::NotStored {
                    applied: Applied::NotOwner,
                    ..
                }
            ),
            "{error}"
        );
        let after = records.read(&stopped).unwrap().unwrap();
        assert_eq!(after.owner, owner);
        assert_eq!(after.version, before.version);
        assert_eq!(after.record, before.record);
    }

    #[test]
    fn a_second_decision_is_refused_naming_the_one_that_stands() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        drafted(&records, &stopped);
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Sent { machine: me }),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let before = version(&store, &stopped);
        let error = records
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move {
                    decision: Some(DirectorDecision::Left { machine: me }),
                    ..Move::to(DirectorState::Left)
                },
            )
            .unwrap_err();
        assert!(
            matches!(&error, DirectorRecordError::Decided { stands, .. } if *stands == "sent"),
            "{error}"
        );
        assert!(error.to_string().contains("sent"), "{error}");
        assert_eq!(version(&store, &stopped), before);
    }

    #[test]
    fn a_record_back_from_sending_to_drafted_has_its_decision_cleared_so_a_person_decides_again() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        drafted(&records, &stopped);
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Sent { machine: me }),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let back = records
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move::to(DirectorState::Drafted),
            )
            .unwrap();
        assert_eq!(back.decision, None);
        assert_eq!(back.draft, Some(answer("Use the run and the generation.")));
        let left = records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Left { machine: me }),
                    ..Move::to(DirectorState::Left)
                },
            )
            .unwrap();
        assert_eq!(left.decision, Some(DirectorDecision::Left { machine: me }));
    }

    #[test]
    fn a_second_machine_carries_the_record_on_under_its_generation_and_the_old_one_is_never_read() {
        let (_dir, store, first, stopped) = setup();
        let second = MachineId::random();
        let old = records(&store, first, 1);
        drafted(&old, &stopped);
        let new_coordinator = records(&store, second, 2);
        let carried = new_coordinator
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::Director),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        assert_eq!(carried.generation, 2);
        assert_eq!(carried.title_digest, sha256("Add the director record"));
        assert_eq!(
            carried.draft,
            Some(answer("Use the run and the generation."))
        );
        let read = new_coordinator.read(&stopped).unwrap().unwrap();
        assert_eq!(read.owner, second);
        assert_eq!(read.record, carried);
        let error = old
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move::to(DirectorState::Drafted),
            )
            .unwrap_err();
        assert!(
            matches!(
                error,
                DirectorRecordError::Superseded {
                    held: 2,
                    mine: 1,
                    ..
                }
            ),
            "{error}"
        );
        let listed = old.of_issue("acme/app", 7.into()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].record, carried);
        assert_eq!(old.read(&stopped).unwrap().unwrap().record, carried);
    }

    #[test]
    fn an_issue_lists_one_record_per_attempt_and_a_project_one_per_stopped_run() {
        let (_dir, store, me, _) = setup();
        let records = records(&store, me, 1);
        for stopped in [run(7, 1), run(7, 2), run(8, 1)] {
            records.write(new(stopped)).unwrap();
        }
        records
            .move_to(
                &run(7, 1),
                DirectorStateName::Waiting,
                Move::to(DirectorState::NotDrafted),
            )
            .unwrap();
        let of_issue: Vec<_> = records
            .of_issue("acme/app", 7.into())
            .unwrap()
            .into_iter()
            .map(|held| (held.record.run, held.version))
            .collect();
        assert_eq!(of_issue, vec![(run(7, 2), 2), (run(7, 1), 4)]);
        let of_project: Vec<_> = records
            .of_project("acme/app")
            .unwrap()
            .into_iter()
            .map(|held| held.record.run)
            .collect();
        assert_eq!(of_project, vec![run(7, 2), run(8, 1), run(7, 1)]);
    }

    #[test]
    fn every_text_from_a_session_or_a_person_is_hidden_before_it_is_written() {
        let (_dir, store, me, stopped) = setup();
        let records = DirectorRecords::new(store.clone(), me, 1, hiding(TOKEN));
        records
            .write(New {
                reason: Some(&format!("the session printed {TOKEN}")),
                ..new(stopped.clone())
            })
            .unwrap();
        records
            .move_to(
                &stopped,
                DirectorStateName::Waiting,
                Move {
                    draft: Some(DirectorDraft::Answer {
                        text: format!("Set the token to {TOKEN} and retry."),
                        citations: vec![DirectorCitation::Read {
                            path: format!("notes/{TOKEN}.md"),
                        }],
                        learnings: vec![DirectorLearning {
                            number: 1,
                            text: format!("Never print {TOKEN}."),
                        }],
                    }),
                    reason: Some(format!("drafted with {TOKEN}")),
                    ..Move::to(DirectorState::Drafted)
                },
            )
            .unwrap();
        records
            .move_to(
                &stopped,
                DirectorStateName::Drafted,
                Move {
                    decision: Some(DirectorDecision::SentEdited {
                        machine: me,
                        text: format!("Edited: {TOKEN}"),
                    }),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        records
            .move_to(
                &stopped,
                DirectorStateName::Sending,
                Move {
                    comment: Some(format!("https://github.com/acme/app/issues/7#{TOKEN}")),
                    ..Move::to(DirectorState::Posted)
                },
            )
            .unwrap();
        let stored = store
            .lock()
            .unwrap()
            .director_record(&stopped)
            .unwrap()
            .unwrap();
        let json = serde_json::to_string(&stored.record).unwrap();
        assert!(!json.contains(TOKEN), "{json}");
        assert!(!json.contains("madeUpToken"), "{json}");
        let Some(DirectorDraft::Answer { text, .. }) = &stored.record.draft else {
            panic!("no answer: {json}");
        };
        assert!(text.starts_with("Set the token to "), "{text}");
    }

    mod director_thread {
        use super::*;
        use std::sync::OnceLock;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use foundry_proto::director_thread::{DirectorEvent, DirectorEventKind, DirectorWork};
        use foundry_proto::factory::FactoryBody;

        use crate::factory::director_thread::Happened;

        fn made(text: &str) -> Happened {
            Happened {
                project: None,
                issue: Some(7.into()),
                run: Some(run(7, 1)),
                event: DirectorEventKind::DraftMade,
                text: text.into(),
                work: Some(DirectorWork {
                    machine: MachineId::random(),
                    transcript: "/home/f/1.jsonl".into(),
                    turn: None,
                }),
            }
        }

        fn events(records: &DirectorRecords) -> Vec<DirectorEvent> {
            records
                .thread()
                .read()
                .unwrap()
                .into_iter()
                .filter_map(|body| match body {
                    FactoryBody::DirectorEvent(event) => Some(event),
                    _ => None,
                })
                .collect()
        }

        fn decided() -> Move {
            Move {
                reason: Some("the reason".into()),
                comment: Some("the comment".into()),
                decision: Some(DirectorDecision::SentEdited {
                    machine: MachineId::random(),
                    text: "the edited text".into(),
                }),
                posted_by: Some("the poster".into()),
                apps: vec!["an-app[bot]".into()],
                ..Move::to(DirectorState::Posted)
            }
        }

        #[test]
        fn a_move_hides_its_record_and_its_event_while_the_store_is_free() {
            let (_dir, store, me, stopped) = setup();
            let hidden: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
            let hide = {
                let (store, hidden) = (store.clone(), hidden.clone());
                Arc::new(move |text: &str| {
                    let free = store.try_lock().is_ok();
                    hidden.lock().unwrap().push((text.to_owned(), free));
                    text.to_owned()
                })
            };
            let records = DirectorRecords::new(store.clone(), me, 1, hide);
            records.write(new(stopped.clone())).unwrap();
            hidden.lock().unwrap().clear();
            records
                .move_telling(
                    &stopped,
                    DirectorStateName::Waiting,
                    Move {
                        draft: Some(answer("the draft")),
                        ..Move::to(DirectorState::Drafted)
                    },
                    |_| Some(made("the told draft")),
                )
                .unwrap();
            records
                .move_telling(&stopped, DirectorStateName::Drafted, decided(), |_| {
                    Some(made("the told ruling"))
                })
                .unwrap();
            let hidden = hidden.lock().unwrap();
            for text in [
                "the draft",
                "the told draft",
                "the told ruling",
                "/home/f/1.jsonl",
                "the reason",
                "the comment",
                "the edited text",
                "the poster",
                "an-app[bot]",
            ] {
                assert!(hidden.iter().any(|(seen, _)| seen == text), "{text}");
            }
            for (text, free) in hidden.iter() {
                assert!(free, "{text:?} was hidden while the store was locked");
            }
        }

        type Between = Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>;

        fn written_between(store: &Arc<Mutex<Store>>, me: MachineId) -> (DirectorRecords, Between) {
            let between: Between = Arc::default();
            let hide = {
                let (between, once) = (between.clone(), AtomicBool::new(false));
                Arc::new(move |text: &str| {
                    if text == "the draft"
                        && let Some(write) = between.get()
                        && !once.swap(true, Ordering::SeqCst)
                    {
                        write();
                    }
                    text.to_owned()
                })
            };
            (DirectorRecords::new(store.clone(), me, 1, hide), between)
        }

        fn draft_told(
            records: &DirectorRecords,
            stopped: &RunId,
            told: impl Fn(&DirectorRecord) + Copy,
        ) -> Result<DirectorRecord, DirectorRecordError> {
            records.move_telling(
                stopped,
                DirectorStateName::Waiting,
                Move {
                    draft: Some(answer("a draft")),
                    ..Move::to(DirectorState::Drafted)
                },
                |record| {
                    told(record);
                    Some(Happened {
                        text: "the draft".into(),
                        ..made(&record.title_digest)
                    })
                },
            )
        }

        #[test]
        fn a_record_written_while_the_event_is_prepared_is_moved_and_told_as_it_stands() {
            let (_dir, store, me, stopped) = setup();
            let (moving, between) = written_between(&store, me);
            let other = records(&store, me, 1);
            other.write(new(stopped.clone())).unwrap();
            let run = stopped.clone();
            let _ = between.set(Box::new(move || {
                other
                    .move_to(
                        &run,
                        DirectorStateName::Waiting,
                        Move {
                            digests: Some(("new title".into(), "new body".into())),
                            ..Move::to(DirectorState::Waiting)
                        },
                    )
                    .unwrap();
            }));
            let tells = AtomicUsize::new(0);
            let last = Mutex::new(String::new());
            let moved = draft_told(&moving, &stopped, |record: &DirectorRecord| {
                tells.fetch_add(1, Ordering::SeqCst);
                *last.lock().unwrap() = record.title_digest.clone();
            })
            .unwrap();
            assert_eq!(moved.title_digest, "new title");
            assert_eq!(moved.state, DirectorState::Drafted);
            assert_eq!(moving.read(&stopped).unwrap().unwrap().record, moved);
            assert_eq!(*last.lock().unwrap(), "new title");
            assert_eq!(tells.load(Ordering::SeqCst), 2);
            assert_eq!(events(&moving).len(), 1);
        }

        #[test]
        fn a_record_moved_on_while_the_event_is_prepared_is_neither_moved_nor_told() {
            let (_dir, store, me, stopped) = setup();
            let (moving, between) = written_between(&store, me);
            let other = records(&store, me, 1);
            other.write(new(stopped.clone())).unwrap();
            let run = stopped.clone();
            let _ = between.set(Box::new(move || {
                other
                    .move_to(
                        &run,
                        DirectorStateName::Waiting,
                        Move::to(DirectorState::LeftForPerson),
                    )
                    .unwrap();
            }));
            let refused = draft_told(&moving, &stopped, |_| {}).unwrap_err();
            assert!(
                matches!(
                    refused,
                    DirectorRecordError::NotIn {
                        is: DirectorStateName::LeftForPerson,
                        ..
                    }
                ),
                "{refused:?}"
            );
            let held = moving.read(&stopped).unwrap().unwrap().record;
            assert_eq!(held.state, DirectorState::LeftForPerson);
            assert_eq!(held.draft, None);
            assert!(events(&moving).is_empty());
        }
    }

    mod holds {
        use foundry_proto::factory::DirectorState;
        use foundry_proto::ids::MachineId;

        use super::super::DirectorRecords;
        use super::{TOKEN, new, setup};
        use crate::factory::ledger::testing::hiding;

        #[test]
        fn a_record_holds_its_own_state_and_reason_as_hidden_at_its_own_generation() {
            let (_dir, store, me, stopped) = setup();
            let records = DirectorRecords::new(store.clone(), me, 3, hiding(TOKEN));
            let reason = format!("token {TOKEN} refused");
            records
                .write(super::New {
                    reason: Some(&reason),
                    ..new(stopped.clone())
                })
                .unwrap();
            let held = records.read(&stopped).unwrap().unwrap();
            assert!(records.holds(&held, &DirectorState::Waiting, Some(&reason)));
            assert!(!records.holds(&held, &DirectorState::Waiting, Some("paused")));
            assert!(!records.holds(&held, &DirectorState::Waiting, None));
            assert!(!records.holds(&held, &DirectorState::LeftForPerson, Some(&reason)));
            let later = DirectorRecords::new(store.clone(), me, 4, hiding(TOKEN));
            assert!(!later.holds(&held, &DirectorState::Waiting, Some(&reason)));
            let other = DirectorRecords::new(store.clone(), MachineId::random(), 3, hiding(TOKEN));
            assert!(!other.holds(&held, &DirectorState::Waiting, Some(&reason)));
        }
    }

    mod director_decided {
        use foundry_proto::factory::{
            DirectorDecision, DirectorState, DirectorStateName, DirectorStop,
        };
        use foundry_proto::ids::MachineId;
        use foundry_proto::settings::{NeedsInfoMode, StuckRetryMode};

        use super::super::{DECIDED_SAMPLE, newest_decided};
        use super::{Move, New, answer, new, records, run, setup};

        fn decided(
            records: &super::DirectorRecords,
            stopped: &foundry_proto::factory::RunId,
            stop: DirectorStop,
            decision: Option<DirectorDecision>,
        ) {
            records
                .write(New {
                    stop,
                    ..new(stopped.clone())
                })
                .unwrap();
            records
                .move_to(
                    stopped,
                    DirectorStateName::Waiting,
                    Move {
                        draft: Some(answer("Use the run and the generation.")),
                        ..Move::to(DirectorState::Drafted)
                    },
                )
                .unwrap();
            if let Some(decision) = decision {
                let to = match decision {
                    DirectorDecision::Left { .. } => DirectorState::Left,
                    _ => DirectorState::Sending,
                };
                records
                    .move_to(
                        stopped,
                        DirectorStateName::Drafted,
                        Move {
                            decision: Some(decision),
                            ..Move::to(to)
                        },
                    )
                    .unwrap();
            }
        }

        const NEEDS_INFO: DirectorStop = DirectorStop::NeedsInfo {
            mode: NeedsInfoMode::Draft,
        };
        const STUCK_RETRY: DirectorStop = DirectorStop::StuckRetry {
            mode: StuckRetryMode::Draft,
        };

        fn needs_info(stop: &DirectorStop) -> bool {
            matches!(stop, DirectorStop::NeedsInfo { .. })
        }

        #[test]
        fn the_sample_is_twenty() {
            assert_eq!(DECIDED_SAMPLE, 20);
        }

        #[test]
        fn the_newest_decided_come_first_and_only_a_persons_decisions_count() {
            let (_dir, store, me, _) = setup();
            let records = records(&store, me, 1);
            let machine = MachineId::random();
            decided(
                &records,
                &run(1, 1),
                NEEDS_INFO,
                Some(DirectorDecision::Left { machine }),
            );
            decided(
                &records,
                &run(2, 1),
                NEEDS_INFO,
                Some(DirectorDecision::Director),
            );
            decided(&records, &run(3, 1), NEEDS_INFO, None);
            decided(
                &records,
                &run(4, 1),
                NEEDS_INFO,
                Some(DirectorDecision::SentEdited {
                    machine,
                    text: "Use the generation.".into(),
                }),
            );
            decided(
                &records,
                &run(5, 1),
                STUCK_RETRY,
                Some(DirectorDecision::Sent { machine }),
            );
            decided(
                &records,
                &run(6, 1),
                NEEDS_INFO,
                Some(DirectorDecision::Sent { machine }),
            );

            let held = newest_decided(&store.lock().unwrap(), "acme/app", needs_info, 20).unwrap();

            let names: Vec<_> = held.iter().map(DirectorDecision::name).collect();
            assert_eq!(names, vec!["sent", "sent_edited", "left"]);
        }

        #[test]
        fn only_the_newest_of_the_sample_are_read() {
            let (_dir, store, me, _) = setup();
            let records = records(&store, me, 1);
            let machine = MachineId::random();
            for issue in 1..=3 {
                decided(
                    &records,
                    &run(issue, 1),
                    NEEDS_INFO,
                    Some(DirectorDecision::Sent { machine }),
                );
            }
            for issue in 4..=5 {
                decided(
                    &records,
                    &run(issue, 1),
                    NEEDS_INFO,
                    Some(DirectorDecision::Left { machine }),
                );
            }

            let held = newest_decided(&store.lock().unwrap(), "acme/app", needs_info, 2).unwrap();

            let names: Vec<_> = held.iter().map(DirectorDecision::name).collect();
            assert_eq!(names, vec!["left", "left"]);
        }

        #[test]
        fn a_directors_decision_or_none_among_the_newest_still_leaves_a_full_sample_of_a_persons() {
            let (_dir, store, me, _) = setup();
            let records = records(&store, me, 1);
            let machine = MachineId::random();
            for issue in 1..=24 {
                decided(
                    &records,
                    &run(issue, 1),
                    NEEDS_INFO,
                    Some(DirectorDecision::Left { machine }),
                );
            }
            decided(
                &records,
                &run(25, 1),
                NEEDS_INFO,
                Some(DirectorDecision::Director),
            );
            decided(&records, &run(26, 1), NEEDS_INFO, None);

            let held = newest_decided(
                &store.lock().unwrap(),
                "acme/app",
                needs_info,
                DECIDED_SAMPLE,
            )
            .unwrap();

            assert_eq!(held.len(), DECIDED_SAMPLE);
        }

        #[test]
        fn a_record_of_a_later_generation_is_newer_than_a_later_version_of_an_earlier_one() {
            let (_dir, store, me, _) = setup();
            let machine = MachineId::random();
            decided(
                &records(&store, me, 2),
                &run(1, 1),
                NEEDS_INFO,
                Some(DirectorDecision::Left { machine }),
            );
            decided(
                &records(&store, me, 1),
                &run(2, 1),
                NEEDS_INFO,
                Some(DirectorDecision::Sent { machine }),
            );

            let held = newest_decided(&store.lock().unwrap(), "acme/app", needs_info, 1).unwrap();

            let names: Vec<_> = held.iter().map(DirectorDecision::name).collect();
            assert_eq!(names, vec!["left"]);
        }
    }

    mod ordered_by_decision {
        use std::sync::{Arc, Mutex};

        use foundry_proto::factory::{
            DirectorDecided, DirectorDecision, DirectorRecord, DirectorState, DirectorStateName,
            DirectorStop, FactoryBody, RunId,
        };
        use foundry_proto::ids::MachineId;
        use foundry_proto::settings::NeedsInfoMode;

        use super::super::{DECIDED_SAMPLE, newest_decided};
        use super::{DirectorRecords, Move, answer, drafted, records, run, setup, version};
        use crate::factory::text::sha256;
        use crate::store::{Applied, Store};

        fn decide(records: &DirectorRecords, stopped: &RunId, decision: DirectorDecision) {
            drafted(records, stopped);
            let to = match decision {
                DirectorDecision::Left { .. } => DirectorState::Left,
                _ => DirectorState::Sending,
            };
            records
                .move_to(
                    stopped,
                    DirectorStateName::Drafted,
                    Move {
                        decision: Some(decision),
                        ..Move::to(to)
                    },
                )
                .unwrap();
        }

        fn post_and_ready(records: &DirectorRecords, stopped: &RunId) -> DirectorRecord {
            records
                .move_to(
                    stopped,
                    DirectorStateName::Sending,
                    Move {
                        comment: Some(format!(
                            "https://github.com/acme/app/issues/{}#issuecomment-1",
                            stopped.issue()
                        )),
                        ..Move::to(DirectorState::Posted)
                    },
                )
                .unwrap();
            records
                .move_to(
                    stopped,
                    DirectorStateName::Posted,
                    Move::to(DirectorState::Readied { attempt: 2 }),
                )
                .unwrap()
        }

        fn decided_of(store: &Arc<Mutex<Store>>, stopped: &RunId) -> Option<DirectorDecided> {
            store
                .lock()
                .unwrap()
                .director_record(stopped)
                .unwrap()
                .unwrap()
                .record
                .decided
        }

        fn sent_unchanged(store: &Arc<Mutex<Store>>) -> (usize, usize) {
            let held = newest_decided(
                &store.lock().unwrap(),
                "acme/app",
                |stop| matches!(stop, DirectorStop::NeedsInfo { .. }),
                DECIDED_SAMPLE,
            )
            .unwrap();
            let sent = held
                .iter()
                .filter(|decision| matches!(decision, DirectorDecision::Sent { .. }))
                .count();
            (sent, held.len())
        }

        fn written_before_the_position(
            store: &Arc<Mutex<Store>>,
            me: MachineId,
            stopped: RunId,
            generation: u64,
            decision: DirectorDecision,
        ) {
            let record = DirectorRecord {
                run: stopped,
                generation,
                stop: DirectorStop::NeedsInfo {
                    mode: NeedsInfoMode::Draft,
                },
                title_digest: sha256("Add the director record"),
                body_digest: sha256("## Outcome"),
                approved_at: "2026-12-18T09:00:00Z".into(),
                approved_by: "tomkaczocha".into(),
                state: DirectorState::Left,
                reason: None,
                draft: Some(answer("Use the run and the generation.")),
                comment: None,
                decision: Some(decision),
                decided: None,
                posted_by: None,
                apps: Vec::new(),
                refused_label: None,
                council: None,
            };
            let (_, applied) = store
                .lock()
                .unwrap()
                .write_own_factory(me, FactoryBody::Director(record))
                .unwrap();
            assert_eq!(applied, Applied::Stored);
        }

        #[test]
        fn the_write_that_sets_the_decision_stores_its_generation_and_its_place_among_the_versions()
        {
            let (_dir, store, me, stopped) = setup();
            let records = records(&store, me, 3);
            drafted(&records, &stopped);
            assert_eq!(decided_of(&store, &stopped), None);
            let before = version(&store, &stopped);
            let sending = records
                .move_to(
                    &stopped,
                    DirectorStateName::Drafted,
                    Move {
                        decision: Some(DirectorDecision::Sent { machine: me }),
                        ..Move::to(DirectorState::Sending)
                    },
                )
                .unwrap();
            let after = version(&store, &stopped);
            let decided = sending
                .decided
                .expect("the decision write stores its position");
            assert_eq!(decided.generation, 3);
            assert!(
                before < decided.version && decided.version <= after,
                "{before} < {} <= {after}",
                decided.version
            );
            assert_eq!(decided_of(&store, &stopped), Some(decided));
        }

        #[test]
        fn later_moves_and_a_failover_keep_the_position_the_decision_was_written_at() {
            let (_dir, store, first, stopped) = setup();
            let old = records(&store, first, 1);
            decide(&old, &stopped, DirectorDecision::Sent { machine: first });
            let decided = decided_of(&store, &stopped).unwrap();
            let readied = post_and_ready(&old, &stopped);
            assert_eq!(readied.decided, Some(decided));
            let carried = records(&store, MachineId::random(), 2)
                .move_to(
                    &stopped,
                    DirectorStateName::Readied,
                    Move::to(DirectorState::Held),
                )
                .unwrap();
            assert_eq!(carried.generation, 2);
            assert_eq!(carried.decided, Some(decided));
            assert_eq!(decided_of(&store, &stopped), Some(decided));
        }

        #[test]
        fn a_record_back_from_sending_to_drafted_loses_its_position_and_its_next_decision_sets_a_new_one()
         {
            let (_dir, store, me, stopped) = setup();
            let records = records(&store, me, 1);
            decide(&records, &stopped, DirectorDecision::Sent { machine: me });
            let first = decided_of(&store, &stopped).unwrap();
            let back = records
                .move_to(
                    &stopped,
                    DirectorStateName::Sending,
                    Move::to(DirectorState::Drafted),
                )
                .unwrap();
            assert_eq!(back.decided, None);
            let left = records
                .move_to(
                    &stopped,
                    DirectorStateName::Drafted,
                    Move {
                        decision: Some(DirectorDecision::Left { machine: me }),
                        ..Move::to(DirectorState::Left)
                    },
                )
                .unwrap();
            let second = left.decided.unwrap();
            assert!(second > first, "{second:?} > {first:?}");
        }

        #[test]
        fn a_move_that_sets_no_decision_writes_no_position() {
            let (_dir, store, me, stopped) = setup();
            let records = records(&store, me, 1);
            let drafted = drafted(&records, &stopped);
            assert_eq!(drafted.decided, None);
            let left = records
                .move_to(
                    &stopped,
                    DirectorStateName::Drafted,
                    Move::to(DirectorState::LeftForPerson),
                )
                .unwrap();
            assert_eq!(left.decided, None);
        }

        #[test]
        fn ten_sent_then_twenty_left_then_the_sent_posted_and_readied_reads_none_of_twenty_sent_unchanged()
         {
            let (_dir, store, me, _) = setup();
            let records = records(&store, me, 1);
            let machine = MachineId::random();
            for issue in 1..=10 {
                decide(&records, &run(issue, 1), DirectorDecision::Sent { machine });
            }
            for issue in 11..=30 {
                decide(&records, &run(issue, 1), DirectorDecision::Left { machine });
            }
            for issue in 1..=10 {
                post_and_ready(&records, &run(issue, 1));
            }

            assert_eq!(sent_unchanged(&store), (0, 20));
        }

        #[test]
        fn a_failover_that_restamps_the_generation_does_not_lift_earlier_sent_drafts_above_later_left_ones()
         {
            let (_dir, store, first, _) = setup();
            let old = records(&store, first, 1);
            let machine = MachineId::random();
            for issue in 1..=10 {
                decide(&old, &run(issue, 1), DirectorDecision::Sent { machine });
            }
            for issue in 11..=30 {
                decide(&old, &run(issue, 1), DirectorDecision::Left { machine });
            }
            let new_coordinator = records(&store, MachineId::random(), 2);
            for issue in 1..=10 {
                post_and_ready(&new_coordinator, &run(issue, 1));
            }

            assert_eq!(sent_unchanged(&store), (0, 20));
        }

        #[test]
        fn a_record_written_before_the_position_sorts_by_its_record_generation_and_version() {
            let (_dir, store, me, _) = setup();
            let records = records(&store, me, 1);
            let machine = MachineId::random();
            decide(&records, &run(1, 1), DirectorDecision::Sent { machine });
            written_before_the_position(
                &store,
                me,
                run(2, 1),
                1,
                DirectorDecision::Left { machine },
            );
            decide(&records, &run(3, 1), DirectorDecision::Sent { machine });
            written_before_the_position(
                &store,
                me,
                run(4, 1),
                0,
                DirectorDecision::Left { machine },
            );

            let held = newest_decided(
                &store.lock().unwrap(),
                "acme/app",
                |stop| matches!(stop, DirectorStop::NeedsInfo { .. }),
                DECIDED_SAMPLE,
            )
            .unwrap();

            let names: Vec<_> = held.iter().map(DirectorDecision::name).collect();
            assert_eq!(names, vec!["sent", "left", "sent", "left"]);
        }
    }

    mod the_question_kept_on_a_record {
        use foundry_proto::director_thread::CouncilAsked;
        use foundry_proto::factory::DirectorQuestion;

        use super::*;
        use crate::factory::director_records::keep_question;

        fn question(why: &str) -> DirectorQuestion {
            DirectorQuestion {
                question: "What does one seed cover?".into(),
                choices: vec!["Each client".into(), "Each bill".into()],
                leaning: 1,
                why: why.into(),
                asked: CouncilAsked::default(),
                reason: None,
            }
        }

        #[test]
        fn is_not_written_over_a_record_that_changed_since_it_was_read() {
            let (_dir, store, me, stopped) = setup();
            let records = records(&store, me, 3);
            records.write(new(stopped.clone())).unwrap();
            let read = store
                .lock()
                .unwrap()
                .director_record(&stopped)
                .unwrap()
                .unwrap();
            records
                .move_to(
                    &stopped,
                    DirectorStateName::Waiting,
                    Move {
                        draft: Some(answer("Use the run and the generation.")),
                        ..Move::to(DirectorState::Drafted)
                    },
                )
                .unwrap();
            let mut store = store.lock().unwrap();
            let changed = store.director_record(&stopped).unwrap();
            let kept = keep_question(
                &mut store,
                me,
                &shown(),
                &read,
                question("The criterion names it."),
            )
            .unwrap();
            assert_eq!(kept, None);
            assert_eq!(store.director_record(&stopped).unwrap(), changed);
        }

        #[test]
        fn is_kept_with_its_secrets_hidden_when_the_record_is_the_one_read() {
            let (_dir, store, me, stopped) = setup();
            records(&store, me, 3).write(new(stopped.clone())).unwrap();
            let mut store = store.lock().unwrap();
            let read = store.director_record(&stopped).unwrap().unwrap();
            let kept = keep_question(
                &mut store,
                me,
                &hiding(TOKEN),
                &read,
                question(&format!("It uses {TOKEN}.")),
            )
            .unwrap()
            .unwrap();
            assert!(kept.version > read.version);
            let why = kept.record.council.unwrap().why;
            assert!(why.starts_with("It uses "), "{why}");
            assert!(!why.contains(TOKEN), "{why}");
        }
    }
}
