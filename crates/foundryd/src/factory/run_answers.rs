use std::sync::{Arc, Mutex, MutexGuard};

use foundry_proto::factory::{AnswerFailure, FactoryBody, GivenAnswer, RunAnswerRecord, RunId};
use foundry_proto::ids::MachineId;

use crate::factory::ledger::Hide;
use crate::factory::resume_asks::SECRETS_UNREADABLE;
use crate::lock::lock;
use crate::secrets::if_read;
use crate::store::{Applied, Store, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum RunAnswerError {
    #[error("the answer to run {run} is held under generation {held}, above this machine's {mine}")]
    Superseded { run: RunId, held: u64, mine: u64 },
    #[error("the question of run {run} is already answered")]
    Answered { run: RunId },
    #[error("run {run} has no stored answer")]
    Unanswered { run: RunId },
    #[error("the answer to run {run} was not stored: {applied:?}")]
    NotStored { run: RunId, applied: Applied },
    #[error("the secret store could not be read, so the answer to run {run} was not stored")]
    SecretsUnreadable { run: RunId },
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Clone)]
pub struct RunAnswers {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    generation: u64,
    hide: Hide,
}

impl RunAnswers {
    pub fn new(store: Arc<Mutex<Store>>, me: MachineId, generation: u64, hide: Hide) -> Self {
        Self {
            store,
            me,
            generation,
            hide,
        }
    }

    pub fn read(&self, run: &RunId) -> Result<Option<RunAnswerRecord>, StoreError> {
        Ok(self.lock().run_answer(run)?.map(|held| held.record))
    }

    pub fn answer(
        &self,
        run: &RunId,
        answers: Vec<GivenAnswer>,
    ) -> Result<RunAnswerRecord, RunAnswerError> {
        let Some(answers) = answers
            .into_iter()
            .map(|answer| {
                let text = self.hidden(&answer.text)?;
                Some(GivenAnswer { text, ..answer })
            })
            .collect()
        else {
            return Err(RunAnswerError::SecretsUnreadable { run: run.clone() });
        };
        let mut store = self.lock();
        if self.held(&store, run)?.is_some() {
            return Err(RunAnswerError::Answered { run: run.clone() });
        }
        self.put(
            &mut store,
            RunAnswerRecord {
                run: run.clone(),
                generation: self.generation,
                answers,
                logins: Vec::new(),
                posted: None,
                resumed: false,
                failed: None,
            },
        )
    }

    pub fn posting(&self, run: &RunId, login: &str) -> Result<RunAnswerRecord, RunAnswerError> {
        self.change(run, |mut held| {
            if !tried_under(&held, login) {
                held.logins.push(login.to_owned());
            }
            held
        })
    }

    pub fn posted(&self, run: &RunId, url: &str) -> Result<RunAnswerRecord, RunAnswerError> {
        self.change(run, |held| RunAnswerRecord {
            posted: Some(url.to_owned()),
            failed: None,
            ..held
        })
    }

    pub fn resumed(&self, run: &RunId) -> Result<RunAnswerRecord, RunAnswerError> {
        self.change(run, |held| RunAnswerRecord {
            resumed: true,
            failed: None,
            ..held
        })
    }

    pub fn failed(
        &self,
        run: &RunId,
        failure: AnswerFailure,
    ) -> Result<RunAnswerRecord, RunAnswerError> {
        let reason = self
            .hidden(&failure.reason)
            .unwrap_or_else(|| SECRETS_UNREADABLE.to_owned());
        self.change(run, |held| RunAnswerRecord {
            failed: Some(AnswerFailure { reason, ..failure }),
            ..held
        })
    }

    fn change(
        &self,
        run: &RunId,
        change: impl FnOnce(RunAnswerRecord) -> RunAnswerRecord,
    ) -> Result<RunAnswerRecord, RunAnswerError> {
        let mut store = self.lock();
        let held = self
            .held(&store, run)?
            .ok_or_else(|| RunAnswerError::Unanswered { run: run.clone() })?;
        self.put(&mut store, change(held))
    }

    fn hidden(&self, text: &str) -> Option<String> {
        if_read(text, (self.hide)(text))
    }

    fn held(&self, store: &Store, run: &RunId) -> Result<Option<RunAnswerRecord>, RunAnswerError> {
        match store.run_answer(run)?.map(|held| held.record) {
            Some(held) if held.generation > self.generation => Err(RunAnswerError::Superseded {
                run: run.clone(),
                held: held.generation,
                mine: self.generation,
            }),
            held => Ok(held),
        }
    }

    fn put(
        &self,
        store: &mut Store,
        record: RunAnswerRecord,
    ) -> Result<RunAnswerRecord, RunAnswerError> {
        let record = RunAnswerRecord {
            generation: self.generation,
            ..record
        };
        let (_, applied) =
            store.write_own_factory(self.me, FactoryBody::RunAnswer(record.clone()))?;
        match applied {
            Applied::Stored => Ok(record),
            applied => Err(RunAnswerError::NotStored {
                run: record.run,
                applied,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

pub fn tried_under(record: &RunAnswerRecord, login: &str) -> bool {
    crate::secrets::lists_login(&record.logins, login)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod the_run_answers {
    use foundry_proto::factory::{AnswerKind, AnswerPart};

    use super::*;

    fn opened(generation: u64) -> (tempfile::TempDir, RunAnswers) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let hide: Hide = Arc::new(|text| text.replace("SECRET", "[hidden]"));
        let answers = RunAnswers::new(store, MachineId::random(), generation, hide);
        (dir, answers)
    }

    fn under(answers: &RunAnswers, generation: u64) -> RunAnswers {
        RunAnswers {
            generation,
            me: MachineId::random(),
            ..answers.clone()
        }
    }

    fn run() -> RunId {
        RunId::new("acme/app", 7, 1).unwrap()
    }

    fn settle(text: &str) -> Vec<GivenAnswer> {
        vec![GivenAnswer {
            id: "f1".into(),
            kind: AnswerKind::Settle,
            text: text.into(),
        }]
    }

    #[test]
    fn an_answer_is_stored_once_with_its_text_hidden_and_a_second_changes_nothing() {
        let (_dir, answers) = opened(3);
        assert_eq!(answers.read(&run()).unwrap(), None);
        let stored = answers.answer(&run(), settle("keep SECRET")).unwrap();
        assert_eq!(stored.answers, settle("keep [hidden]"));
        assert_eq!(stored.generation, 3);
        let again = answers.answer(&run(), settle("drop it"));
        assert!(matches!(again, Err(RunAnswerError::Answered { .. })));
        assert_eq!(answers.read(&run()).unwrap(), Some(stored));
    }

    fn failure(part: AnswerPart, reason: &str) -> AnswerFailure {
        AnswerFailure {
            part,
            reason: reason.into(),
            unanswered: false,
        }
    }

    #[test]
    fn a_failure_names_its_part_and_the_next_success_clears_it() {
        let (_dir, answers) = opened(1);
        answers.answer(&run(), settle("keep it")).unwrap();
        let failed = answers
            .failed(&run(), failure(AnswerPart::Post, "SECRET was refused"))
            .unwrap();
        assert_eq!(
            failed.failed,
            Some(failure(AnswerPart::Post, "[hidden] was refused"))
        );
        let posted = answers.posted(&run(), "https://x/pull/9#1").unwrap();
        assert_eq!(posted.posted.as_deref(), Some("https://x/pull/9#1"));
        assert_eq!(posted.failed, None);
        let failed = answers
            .failed(&run(), failure(AnswerPart::Resume, "down"))
            .unwrap();
        assert_eq!(failed.posted, posted.posted);
        let resumed = answers.resumed(&run()).unwrap();
        assert!(resumed.resumed);
        assert_eq!(resumed.failed, None);
        assert_eq!(resumed.answers, settle("keep it"));
        assert_eq!(answers.read(&run()).unwrap(), Some(resumed));
    }

    #[test]
    fn each_login_a_post_is_tried_under_is_kept_once_and_changes_nothing_else() {
        let (_dir, answers) = opened(1);
        answers.answer(&run(), settle("keep it")).unwrap();
        let failed = answers
            .failed(&run(), failure(AnswerPart::Post, "down"))
            .unwrap();
        for login in ["para-director", "Para-Director", "next-director"] {
            answers.posting(&run(), login).unwrap();
        }
        let held = answers.read(&run()).unwrap().unwrap();
        assert_eq!(held.logins, ["para-director", "next-director"]);
        assert_eq!(
            RunAnswerRecord {
                logins: Vec::new(),
                ..held
            },
            failed
        );
    }

    #[test]
    fn a_new_lease_holder_goes_on_from_the_answer_the_last_one_stored() {
        let (_dir, first) = opened(1);
        first.answer(&run(), settle("keep it")).unwrap();
        let second = under(&first, 2);
        assert!(matches!(
            second.answer(&run(), settle("drop it")),
            Err(RunAnswerError::Answered { .. })
        ));
        let posted = second.posted(&run(), "https://x/pull/9#1").unwrap();
        assert_eq!((posted.generation, posted.answers), (2, settle("keep it")));
        assert!(matches!(
            first.resumed(&run()),
            Err(RunAnswerError::Superseded {
                held: 2,
                mine: 1,
                ..
            })
        ));
    }

    #[test]
    fn a_run_with_no_answer_is_not_marked_posted() {
        let (_dir, answers) = opened(1);
        assert!(matches!(
            answers.posted(&run(), "https://x/pull/9#1"),
            Err(RunAnswerError::Unanswered { .. })
        ));
    }

    #[test]
    fn an_answer_is_not_stored_while_the_secrets_to_hide_cannot_be_read() {
        let (_dir, answers) = opened(1);
        let blind = RunAnswers {
            hide: Arc::new(|_| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
            ..answers.clone()
        };
        assert!(matches!(
            blind.answer(&run(), settle("keep it")),
            Err(RunAnswerError::SecretsUnreadable { .. })
        ));
        assert_eq!(answers.read(&run()).unwrap(), None);
    }
}
