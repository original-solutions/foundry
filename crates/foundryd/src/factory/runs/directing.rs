use std::sync::{Mutex, PoisonError};

use foundry_proto::factory::{
    DirectorCitation, DirectorDraft, DirectorRecord, DirectorState, DirectorStop, FactoryBody,
    HeldAnswer, HeldCitation, HeldDraft, HeldDraftKind, HeldLearning, HeldRetry, HostKind, RunId,
};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::{NeedsInfoMode, SharedSettings};

use super::progress::Seen;
use crate::factory::text::sha256;
use crate::factory::worker::Target;
use crate::store::factory::StoredDirector;
use crate::store::{Applied, Store, StoreError};

pub const NO_CRITERIA_CAUSE: &str = "no-acceptance-criteria";
pub const REVIEW_KIND: &str = "review";

pub const UNAPPROVED: &str = "This run has no recorded approval.";
pub const NO_CRITERIA: &str =
    "The issue has no acceptance criteria, and a comment cannot add them.";
pub const REVIEWED: &str = "The run stopped after a review sent it back.";
pub const ANSWERED: &str = "The Director has already posted its answers on this issue.";
pub const ON_VIMS: &str = "The run was built on a Vims host.";
pub const PAUSED: &str = "The Director is paused.";
pub const LEFT_LABEL: &str = "The issue left factory:needs-info before a draft was made.";

#[derive(Debug, thiserror::Error)]
pub enum DirectingError {
    #[error("the director record of run {run} was not stored: {applied:?}")]
    NotStored { run: RunId, applied: Applied },
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub struct Stopped<'a> {
    pub seen: &'a Seen,
    pub held: Option<String>,
    pub answered: usize,
    pub answers_per_issue: u8,
}

pub fn left_for_person(stopped: &Stopped<'_>) -> Option<String> {
    let seen = stopped.seen;
    if seen.approved_at.is_none() {
        return Some(UNAPPROVED.into());
    }
    if seen.questions_cause.as_deref() == Some(NO_CRITERIA_CAUSE) {
        return Some(NO_CRITERIA.into());
    }
    if seen.sent_back_kind.as_deref() == Some(REVIEW_KIND) {
        return Some(REVIEWED.into());
    }
    if let Some(held) = &stopped.held {
        return Some(held.clone());
    }
    if stopped.answered >= usize::from(stopped.answers_per_issue) {
        return Some(ANSWERED.into());
    }
    if Target::claimed_host(seen.machine.as_deref()) == Some(HostKind::Vims) {
        return Some(ON_VIMS.into());
    }
    None
}

pub fn answered(records: &[StoredDirector]) -> usize {
    records
        .iter()
        .filter(|held| held.record.comment.is_some())
        .count()
}

pub fn waiting_reason(
    paused: bool,
    refusal: Option<String>,
    never: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if paused {
        return Some(PAUSED.into());
    }
    refusal.or_else(never)
}

pub struct First<'a> {
    pub run: &'a RunId,
    pub mode: NeedsInfoMode,
    pub text: Option<(&'a str, &'a str)>,
    pub seen: &'a Seen,
}

pub struct Writer<'a> {
    pub store: &'a Mutex<Store>,
    pub me: MachineId,
    pub generation: u64,
}

impl Writer<'_> {
    pub fn settle(
        &self,
        first: &First<'_>,
        state: DirectorState,
        reason: Option<String>,
    ) -> Result<bool, DirectingError> {
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let record = match store.director_record(first.run)? {
            Some(held) => {
                let unchanged = held.owner == self.me
                    && held.record.generation == self.generation
                    && held.record.state == state
                    && held.record.reason == reason;
                if held.record.state != DirectorState::Waiting
                    || held.record.generation > self.generation
                    || unchanged
                {
                    return Ok(false);
                }
                DirectorRecord {
                    generation: self.generation,
                    state,
                    reason,
                    ..held.record
                }
            }
            None => {
                let Some((title, body)) = first.text else {
                    return Ok(false);
                };
                let approved =
                    state != DirectorState::LeftForPerson || first.seen.approved_at.is_some();
                DirectorRecord {
                    run: first.run.clone(),
                    generation: self.generation,
                    stop: DirectorStop::NeedsInfo { mode: first.mode },
                    title_digest: sha256(title),
                    body_digest: sha256(body),
                    approved_at: first
                        .seen
                        .approved_at
                        .clone()
                        .filter(|_| approved)
                        .unwrap_or_default(),
                    approved_by: first
                        .seen
                        .approved_by
                        .clone()
                        .filter(|_| approved)
                        .unwrap_or_default(),
                    state,
                    reason,
                    draft: None,
                    comment: None,
                    decision: None,
                }
            }
        };
        self.store(&mut store, record).map(|()| true)
    }

    pub fn bury(&self, run: &RunId, reason: &str) -> Result<bool, DirectingError> {
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(held) = store.director_record(run)? else {
            return Ok(false);
        };
        if held.record.state != DirectorState::Waiting || held.record.generation > self.generation {
            return Ok(false);
        }
        let record = DirectorRecord {
            generation: self.generation,
            state: DirectorState::Dead,
            reason: Some(reason.to_owned()),
            ..held.record
        };
        self.store(&mut store, record).map(|()| true)
    }

    fn store(&self, store: &mut Store, record: DirectorRecord) -> Result<(), DirectingError> {
        let run = record.run.clone();
        let (_, applied) = store.write_own_factory(self.me, FactoryBody::Director(record))?;
        match applied {
            Applied::Stored => Ok(()),
            applied => Err(DirectingError::NotStored { run, applied }),
        }
    }
}

pub fn waiting_on_the_label(record: &DirectorRecord) -> bool {
    record.state == DirectorState::Waiting && matches!(record.stop, DirectorStop::NeedsInfo { .. })
}

pub fn draft_of(
    record: &DirectorRecord,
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
    })
}

fn citation_of(citation: &DirectorCitation) -> HeldCitation {
    match citation {
        DirectorCitation::Learning { number } => HeldCitation::Learning { number: *number },
        DirectorCitation::Read { path } => HeldCitation::Read { path: path.clone() },
        DirectorCitation::Issue => HeldCitation::Issue,
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::factory::{DirectorState, RunId};
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::NeedsInfoMode;

    use super::{First, Writer};
    use crate::factory::ledger::testing::open_store;
    use crate::factory::runs::progress::Seen;

    fn run() -> RunId {
        RunId::new("acme/app", 5, 1).unwrap()
    }

    fn approved() -> Seen {
        Seen {
            approved_at: Some("2026-12-18T09:00:00Z".into()),
            approved_by: Some("tomkaczocha".into()),
            ..Seen::default()
        }
    }

    fn first<'a>(run: &'a RunId, seen: &'a Seen) -> First<'a> {
        First {
            run,
            mode: NeedsInfoMode::Draft,
            text: Some(("Add the director record", "## Outcome")),
            seen,
        }
    }

    #[test]
    fn a_record_past_waiting_is_neither_resettled_nor_buried() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let writer = Writer {
            store: &store,
            me,
            generation: 3,
        };
        assert!(
            writer
                .settle(
                    &first(&run, &seen),
                    DirectorState::LeftForPerson,
                    Some("held".into())
                )
                .unwrap()
        );
        assert!(
            !writer
                .settle(&first(&run, &seen), DirectorState::Waiting, None)
                .unwrap()
        );
        assert!(!writer.bury(&run, "gone").unwrap());
        let held = store
            .lock()
            .unwrap()
            .director_record(&run)
            .unwrap()
            .unwrap();
        assert_eq!(held.record.state, DirectorState::LeftForPerson);
        assert_eq!(held.record.reason.as_deref(), Some("held"));
    }

    #[test]
    fn a_record_of_a_newer_generation_is_neither_resettled_nor_buried() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let newer = Writer {
            store: &store,
            me,
            generation: 4,
        };
        assert!(
            newer
                .settle(&first(&run, &seen), DirectorState::Waiting, None)
                .unwrap()
        );
        let older = Writer {
            store: &store,
            me,
            generation: 3,
        };
        assert!(
            !older
                .settle(
                    &first(&run, &seen),
                    DirectorState::Waiting,
                    Some("paused".into())
                )
                .unwrap()
        );
        assert!(!older.bury(&run, "gone").unwrap());
        let held = store
            .lock()
            .unwrap()
            .director_record(&run)
            .unwrap()
            .unwrap();
        assert_eq!(held.record.generation, 4);
        assert_eq!(held.record.state, DirectorState::Waiting);
        assert_eq!(held.record.reason, None);
    }

    #[test]
    fn a_stop_whose_issue_is_not_in_the_snapshot_writes_no_first_record() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let writer = Writer {
            store: &store,
            me,
            generation: 3,
        };
        let unread = First {
            text: None,
            ..first(&run, &seen)
        };
        assert!(
            !writer
                .settle(&unread, DirectorState::Waiting, None)
                .unwrap()
        );
        assert!(
            store
                .lock()
                .unwrap()
                .director_record(&run)
                .unwrap()
                .is_none()
        );
    }
}
