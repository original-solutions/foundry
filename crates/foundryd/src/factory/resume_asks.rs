use std::sync::{Arc, Mutex, PoisonError};

use foundry_proto::factory::{
    FactoryBody, ResumeAsk, ResumeAsker, ResumeFailure, ResumeState, RunId,
};
use foundry_proto::ids::{MachineId, SessionId};

use crate::factory::ledger::{Hide, Ledger};
use crate::secrets::HIDDEN_UNREADABLE;
use crate::store::factory::StoredResumeAsk;
use crate::store::{Applied, Store, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum ResumeAskError {
    #[error(
        "the resume ask of run {run} is held under generation {held}, above this machine's {mine}"
    )]
    Superseded { run: RunId, held: u64, mine: u64 },
    #[error("run {run} already has a resume ask starting")]
    Starting { run: RunId },
    #[error("the resume ask of run {run} was not stored: {applied:?}")]
    NotStored { run: RunId, applied: Applied },
    #[error("the secret store could not be read, so the resume ask of run {run} was not recorded")]
    SecretsUnreadable { run: RunId },
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub struct New {
    pub run: RunId,
    pub session: SessionId,
    pub asked_by: ResumeAsker,
    pub message: Option<String>,
}

#[derive(Clone)]
pub struct ResumeAsks {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    generation: u64,
    hide: Hide,
}

impl ResumeAsks {
    pub fn new(store: Arc<Mutex<Store>>, me: MachineId, generation: u64, hide: Hide) -> Self {
        Self {
            store,
            me,
            generation,
            hide,
        }
    }

    pub fn read(&self, run: &RunId) -> Result<Option<StoredResumeAsk>, StoreError> {
        Ok(self
            .lock()
            .resume_ask(run)?
            .filter(|held| held.record.state != ResumeState::Deleted))
    }

    pub fn read_any(&self, run: &RunId) -> Result<Option<StoredResumeAsk>, StoreError> {
        self.lock().resume_ask(run)
    }

    pub fn finish(&self, ask: &ResumeAsk, state: ResumeState) -> Result<(), ResumeAskError> {
        let mut store = self.lock();
        if let Some(held) = store.resume_ask(&ask.run)?
            && held.record.generation > self.generation
        {
            return Err(ResumeAskError::Superseded {
                run: ask.run.clone(),
                held: held.record.generation,
                mine: self.generation,
            });
        }
        let record = ResumeAsk {
            generation: self.generation,
            state,
            ..ask.clone()
        };
        let (_, applied) =
            store.write_own_factory(self.me, FactoryBody::ResumeAsk(record.clone()))?;
        match applied {
            Applied::Stored => Ok(()),
            applied => Err(ResumeAskError::NotStored {
                run: record.run,
                applied,
            }),
        }
    }

    pub fn of_project(&self, repo: &str) -> Result<Vec<StoredResumeAsk>, StoreError> {
        Ok(self
            .lock()
            .resume_asks(repo)?
            .into_iter()
            .filter(|held| held.record.state != ResumeState::Deleted)
            .collect())
    }

    pub fn write(&self, new: New) -> Result<ResumeAsk, ResumeAskError> {
        self.replace(new, ResumeState::Starting, false)
    }

    pub fn refuse(&self, new: New, reason: &str) -> Result<ResumeAsk, ResumeAskError> {
        let reason = Some(self.hidden(&new.run, reason)?);
        self.replace(
            new,
            ResumeState::Failed {
                cause: ResumeFailure::Refused,
                reason,
            },
            true,
        )
    }

    fn hidden(&self, run: &RunId, text: &str) -> Result<String, ResumeAskError> {
        let hidden = (self.hide)(text);
        if hidden == HIDDEN_UNREADABLE && text != HIDDEN_UNREADABLE {
            return Err(ResumeAskError::SecretsUnreadable { run: run.clone() });
        }
        Ok(hidden)
    }

    fn replace(
        &self,
        new: New,
        state: ResumeState,
        public_reason: bool,
    ) -> Result<ResumeAsk, ResumeAskError> {
        let message = new
            .message
            .map(|text| self.hidden(&new.run, &text))
            .transpose()?;
        let mut store = self.lock();
        let mut used = Vec::new();
        if let Some(held) = store.resume_ask(&new.run)? {
            if held.record.generation > self.generation {
                return Err(ResumeAskError::Superseded {
                    run: new.run,
                    held: held.record.generation,
                    mine: self.generation,
                });
            }
            if held.record.starting() {
                return Err(ResumeAskError::Starting { run: new.run });
            }
            used = used_by(held.record);
        }
        if let ResumeAsker::Comment { id, .. } = &new.asked_by
            && !used.contains(id)
        {
            used.push(*id);
        }
        let record = ResumeAsk {
            run: new.run,
            generation: self.generation,
            session: new.session,
            asked_by: new.asked_by,
            message,
            used,
            public_reason,
            state,
        };
        let (_, applied) =
            store.write_own_factory(self.me, FactoryBody::ResumeAsk(record.clone()))?;
        match applied {
            Applied::Stored => Ok(record),
            applied => Err(ResumeAskError::NotStored {
                run: record.run,
                applied,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn used_by(ask: ResumeAsk) -> Vec<u64> {
    let mut used = ask.used;
    if let ResumeAsker::Comment { id, .. } = ask.asked_by
        && !used.contains(&id)
    {
        used.push(id);
    }
    used
}

pub fn count_starting(ledger: &Ledger, repo: &str) -> Result<u32, StoreError> {
    let asks = ledger.resume_asks().of_project(repo)?;
    let mut started = 0;
    for held in asks.iter().filter(|held| held.record.starting()) {
        let run = &held.record.run;
        if ledger.next_attempt(run.repo(), run.issue())? <= run.attempt() + 1 {
            started += 1;
        }
    }
    Ok(started)
}

#[cfg(test)]
mod the_resume_asks {
    use super::*;

    fn asks(generation: u64) -> (tempfile::TempDir, Arc<Mutex<Store>>, ResumeAsks) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let hide: Hide = Arc::new(|text| text.replace("SECRET", "[hidden]"));
        let asks = ResumeAsks::new(store.clone(), MachineId::random(), generation, hide);
        (dir, store, asks)
    }

    fn run(issue: u64, attempt: u32) -> RunId {
        RunId::new("acme/app", issue, attempt).unwrap()
    }

    fn new(run: RunId, message: Option<&str>) -> New {
        New {
            run,
            session: SessionId::random(),
            asked_by: ResumeAsker::Card {
                machine: MachineId::random(),
            },
            message: message.map(str::to_owned),
        }
    }

    #[test]
    fn a_written_ask_is_starting_under_the_lease_generation_with_its_message_hidden() {
        let (_dir, _store, asks) = asks(3);
        let wrote = asks
            .write(new(run(7, 1), Some("try SECRET again")))
            .unwrap();
        assert_eq!(wrote.generation, 3);
        assert_eq!(wrote.state, ResumeState::Starting);
        assert_eq!(wrote.message.as_deref(), Some("try [hidden] again"));
        let read = asks.read(&run(7, 1)).unwrap().unwrap();
        assert_eq!(read.record, wrote);
        assert_eq!(asks.of_project("acme/app").unwrap().len(), 1);
        assert!(asks.of_project("acme/other").unwrap().is_empty());
        assert_eq!(asks.read(&run(8, 1)).unwrap(), None);
    }

    #[test]
    fn an_ask_starting_is_not_asked_again() {
        let (_dir, _store, asks) = asks(1);
        asks.write(new(run(7, 1), None)).unwrap();
        assert!(matches!(
            asks.write(new(run(7, 1), None)),
            Err(ResumeAskError::Starting { .. })
        ));
    }

    #[test]
    fn a_failed_ask_is_overwritten_by_a_new_one() {
        let (_dir, store, asks) = asks(1);
        let first = asks.write(new(run(7, 1), None)).unwrap();
        let failed = ResumeAsk {
            state: ResumeState::Failed {
                cause: ResumeFailure::Gone,
                reason: None,
            },
            ..first
        };
        store
            .lock()
            .unwrap()
            .write_own_factory(asks.me, FactoryBody::ResumeAsk(failed))
            .unwrap();
        assert_eq!(
            asks.read(&run(7, 1)).unwrap().unwrap().record.failed(),
            Some(ResumeFailure::Gone)
        );
        asks.write(new(run(7, 1), Some("again"))).unwrap();
        assert!(asks.read(&run(7, 1)).unwrap().unwrap().record.starting());
    }

    #[test]
    fn a_deleted_ask_reads_as_absent() {
        let (_dir, store, asks) = asks(1);
        let first = asks.write(new(run(7, 1), None)).unwrap();
        let deleted = ResumeAsk {
            state: ResumeState::Deleted,
            ..first
        };
        store
            .lock()
            .unwrap()
            .write_own_factory(asks.me, FactoryBody::ResumeAsk(deleted))
            .unwrap();
        assert_eq!(asks.read(&run(7, 1)).unwrap(), None);
        assert!(asks.of_project("acme/app").unwrap().is_empty());
        asks.write(new(run(7, 1), None)).unwrap();
    }

    #[test]
    fn a_higher_generation_ask_supersedes_this_one() {
        let (_dir, store, asks) = asks(1);
        let other = ResumeAsks::new(store.clone(), asks.me, 2, asks.hide.clone());
        other.write(new(run(7, 1), None)).unwrap();
        match asks.write(new(run(7, 1), None)) {
            Err(ResumeAskError::Superseded {
                held: 2, mine: 1, ..
            }) => {}
            other => panic!("not superseded: {other:?}"),
        }
    }

    #[test]
    fn a_new_holder_finishes_an_earlier_holders_ask_under_its_own_generation() {
        let (_dir, store, old) = asks(1);
        let ask = old.write(new(run(7, 1), None)).unwrap();
        let holder = ResumeAsks::new(store, MachineId::random(), 2, old.hide.clone());
        holder.finish(&ask, ResumeState::Deleted).unwrap();
        let held = holder.read_any(&run(7, 1)).unwrap().unwrap().record;
        assert_eq!((held.generation, held.state), (2, ResumeState::Deleted));
        assert_eq!(holder.read(&run(7, 1)).unwrap(), None);
    }

    #[test]
    fn an_ask_a_higher_generation_holds_is_not_finished() {
        let (_dir, store, old) = asks(1);
        let ask = old.write(new(run(7, 1), None)).unwrap();
        let holder = ResumeAsks::new(store, MachineId::random(), 2, old.hide.clone());
        holder.write(new(run(8, 1), None)).unwrap();
        holder
            .finish(
                &ask,
                ResumeState::Failed {
                    cause: ResumeFailure::Gone,
                    reason: None,
                },
            )
            .unwrap();
        holder.write(new(run(7, 1), None)).unwrap();
        match old.finish(&ask, ResumeState::Deleted) {
            Err(ResumeAskError::Superseded {
                held: 2, mine: 1, ..
            }) => {}
            other => panic!("not superseded: {other:?}"),
        }
        assert!(holder.read(&run(7, 1)).unwrap().unwrap().record.starting());
    }

    #[test]
    fn asks_that_cannot_be_read_are_an_error_and_never_no_ask() {
        let (dir, store, old) = asks(1);
        let ledger = Ledger::new(store.clone(), old.me, 1, old.hide.clone());
        old.write(new(run(7, 1), None)).unwrap();
        assert_eq!(count_starting(&ledger, "acme/app").unwrap(), 1);
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute_batch("DROP TABLE factory_records")
            .unwrap();
        assert!(count_starting(&ledger, "acme/app").is_err());
    }

    mod used_comments {
        use super::*;

        fn by(run: RunId, id: u64) -> New {
            New {
                asked_by: ResumeAsker::Comment {
                    id,
                    login: "tom".into(),
                },
                ..new(run, Some("again"))
            }
        }

        fn used(asks: &ResumeAsks) -> Vec<u64> {
            asks.read_any(&run(7, 1)).unwrap().unwrap().record.used
        }

        fn failed() -> ResumeState {
            ResumeState::Failed {
                cause: ResumeFailure::Gone,
                reason: None,
            }
        }

        #[test]
        fn an_ask_records_its_comment_as_used_in_the_same_write() {
            let (_dir, _store, asks) = asks(1);
            let wrote = asks.write(by(run(7, 1), 991)).unwrap();
            assert_eq!(wrote.used, [991]);
            assert!(!wrote.public_reason);
            assert_eq!(used(&asks), [991]);
        }

        #[test]
        fn an_ask_after_a_refusal_does_not_keep_its_public_reason() {
            let (_dir, _store, asks) = asks(1);
            asks.refuse(by(run(7, 1), 991), "no").unwrap();
            let next = asks.write(by(run(7, 1), 992)).unwrap();
            assert!(!next.public_reason);
        }

        #[test]
        fn the_asking_comment_stays_used_when_an_older_peer_dropped_the_list() {
            let (_dir, store, asks) = asks(1);
            let first = asks.write(by(run(7, 1), 991)).unwrap();
            store
                .lock()
                .unwrap()
                .write_own_factory(
                    asks.me,
                    FactoryBody::ResumeAsk(ResumeAsk {
                        used: Vec::new(),
                        state: failed(),
                        ..first
                    }),
                )
                .unwrap();
            let card = asks.write(new(run(7, 1), None)).unwrap();
            assert_eq!(card.used, [991]);
        }

        #[test]
        fn text_the_secret_store_could_not_hide_is_not_recorded() {
            use crate::secrets::HIDDEN_UNREADABLE;
            let (_dir, store, asks) = asks(1);
            let blind = ResumeAsks::new(
                store,
                asks.me,
                1,
                Arc::new(|_: &str| HIDDEN_UNREADABLE.to_owned()),
            );
            assert!(matches!(
                blind.write(by(run(7, 1), 991)),
                Err(ResumeAskError::SecretsUnreadable { .. })
            ));
            assert!(matches!(
                blind.refuse(new(run(7, 1), None), "no"),
                Err(ResumeAskError::SecretsUnreadable { .. })
            ));
            assert_eq!(asks.read_any(&run(7, 1)).unwrap(), None);
            let wrote = blind
                .write(new(run(7, 1), Some(HIDDEN_UNREADABLE)))
                .unwrap();
            assert_eq!(wrote.message.as_deref(), Some(HIDDEN_UNREADABLE));
        }

        #[test]
        fn a_later_ask_keeps_every_comment_used_before_it() {
            let (_dir, _store, asks) = asks(1);
            let first = asks.write(by(run(7, 1), 991)).unwrap();
            asks.finish(&first, failed()).unwrap();
            assert_eq!(used(&asks), [991]);
            let card = asks.write(new(run(7, 1), None)).unwrap();
            assert_eq!(card.used, [991]);
            asks.finish(&card, ResumeState::Deleted).unwrap();
            let last = asks.write(by(run(7, 1), 992)).unwrap();
            assert_eq!(last.used, [991, 992]);
        }

        #[test]
        fn a_refused_ask_is_failed_with_its_reason_hidden_and_its_comment_used() {
            let (_dir, _store, asks) = asks(1);
            let first = asks.write(by(run(7, 1), 991)).unwrap();
            asks.finish(&first, failed()).unwrap();
            let refused = asks.refuse(by(run(7, 1), 992), "no SECRET").unwrap();
            assert_eq!(refused.used, [991, 992]);
            assert!(refused.public_reason);
            assert_eq!(
                refused.state,
                ResumeState::Failed {
                    cause: ResumeFailure::Refused,
                    reason: Some("no [hidden]".into()),
                }
            );
            assert_eq!(asks.read(&run(7, 1)).unwrap().unwrap().record, refused);
        }

        #[test]
        fn a_refusal_never_replaces_a_starting_ask() {
            let (_dir, _store, asks) = asks(1);
            asks.write(new(run(7, 1), None)).unwrap();
            assert!(matches!(
                asks.refuse(by(run(7, 1), 991), "no"),
                Err(ResumeAskError::Starting { .. })
            ));
            assert!(asks.read(&run(7, 1)).unwrap().unwrap().record.starting());
        }
    }
}
