use std::sync::{Arc, Mutex, PoisonError};

use foundry_proto::factory::{FactoryBody, ResumeAsk, ResumeAsker, ResumeState, RunId};
use foundry_proto::ids::{MachineId, SessionId};

use crate::factory::ledger::{Hide, Ledger};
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

    pub fn generation(&self) -> u64 {
        self.generation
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
        let record = ResumeAsk {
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
        let mut store = self.lock();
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
        }
        let record = ResumeAsk {
            run: new.run,
            generation: self.generation,
            session: new.session,
            asked_by: new.asked_by,
            message: new.message.map(|text| (self.hide)(&text)),
            state: ResumeState::Starting,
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

pub fn count_starting(ledger: &Ledger, repo: &str) -> u32 {
    let Ok(asks) = ledger.resume_asks().of_project(repo) else {
        return 0;
    };
    let started = asks
        .iter()
        .filter(|held| held.record.starting())
        .filter(|held| {
            let run = &held.record.run;
            ledger
                .next_attempt(run.repo(), run.issue())
                .is_ok_and(|next| next <= run.attempt() + 1)
        })
        .count();
    u32::try_from(started).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod the_resume_asks {
    use super::*;
    use foundry_proto::factory::ResumeFailure;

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
}
