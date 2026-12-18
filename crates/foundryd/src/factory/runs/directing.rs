use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use foundry_proto::factory::{
    DirectorCitation, DirectorDraft, DirectorRecord, DirectorState, DirectorStateName,
    DirectorStop, HeldAnswer, HeldCitation, HeldDraft, HeldDraftKind, HeldLearning, HeldRetry,
    HostKind, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{DirectorSettings, NeedsInfoMode, SharedSettings};

use super::RunProject;
use super::progress::Seen;
use crate::factory::director_records::{DirectorRecordError, DirectorRecords, Move, New};
use crate::factory::github::{Commenting, IssueSnapshot, NoPoster};
use crate::factory::ledger::Ledger;
use crate::factory::stuck_rounds::{self, Ending};
use crate::factory::worker::{Guard, LeaseLost, Target};
use crate::store::Store;
use crate::store::factory::StoredDirector;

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
pub const NEWER: &str = "A newer run of the issue started before a draft was made.";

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

pub fn settle(
    records: &DirectorRecords,
    me: MachineId,
    generation: u64,
    first: &First<'_>,
    state: DirectorState,
    reason: Option<String>,
) -> Result<bool, DirectorRecordError> {
    let Some(held) = records.read(first.run)? else {
        let Some((title, body)) = first.text else {
            return Ok(false);
        };
        records.write(New {
            run: first.run.clone(),
            stop: DirectorStop::NeedsInfo { mode: first.mode },
            title,
            body,
            approved_at: first.seen.approved_at.as_deref().unwrap_or_default(),
            approved_by: first.seen.approved_by.as_deref().unwrap_or_default(),
            state,
            reason: reason.as_deref(),
        })?;
        return Ok(true);
    };
    if held.owner == me
        && held.record.generation == generation
        && held.record.state == state
        && held.record.reason == reason
    {
        return Ok(false);
    }
    moved(records.move_to(
        first.run,
        DirectorStateName::Waiting,
        Move {
            reason,
            ..Move::to(state)
        },
    ))
}

pub fn bury(
    records: &DirectorRecords,
    run: &RunId,
    reason: &str,
) -> Result<bool, DirectorRecordError> {
    moved(records.move_to(
        run,
        DirectorStateName::Waiting,
        Move {
            reason: Some(reason.to_owned()),
            ..Move::to(DirectorState::Dead)
        },
    ))
}

fn moved(result: Result<DirectorRecord, DirectorRecordError>) -> Result<bool, DirectorRecordError> {
    match result {
        Ok(_) => Ok(true),
        Err(
            DirectorRecordError::Missing { .. }
            | DirectorRecordError::NotIn { .. }
            | DirectorRecordError::Superseded { .. },
        ) => Ok(false),
        Err(error) => Err(error),
    }
}

pub struct Rounds {
    pub stuck_rounds: u64,
    pub window_hours: u64,
    pub now_ms: u64,
}

pub struct Director<'a> {
    pub project: &'a RunProject,
    pub guard: &'a dyn Guard,
    pub ledger: &'a Ledger,
    pub me: MachineId,
    pub tracker: &'a dyn Commenting,
    pub settings: &'a DirectorSettings,
    pub refusal: Option<String>,
    pub snapshot: Option<&'a IssueSnapshot>,
    pub endings: Vec<(u64, Option<Ending>)>,
    pub rounds: Rounds,
    pub never: OnceCell<Option<String>>,
}

impl Director<'_> {
    pub fn waiting(&self) -> Vec<DirectorRecord> {
        let read = self
            .ledger
            .director_records()
            .of_project(&self.project.repo);
        match read {
            Ok(records) => records
                .into_iter()
                .map(|held| held.record)
                .filter(waiting_on_the_label)
                .collect(),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    "factory: the director records could not be read, so no waiting one is checked against its label: {error}"
                );
                Vec::new()
            }
        }
    }

    pub fn direct(&self, run: &RunId, seen: &Seen) -> Result<(), LeaseLost> {
        let issue = run.issue();
        let read = self
            .ledger
            .director_records()
            .of_issue(&self.project.repo, issue);
        let records = match read {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the issue's director records could not be read, so the stop is not directed this pass: {error}"
                );
                return Ok(());
            }
        };
        let own = records.iter().find(|held| held.record.run == *run);
        if own.is_some_and(|held| held.record.state != DirectorState::Waiting) {
            return Ok(());
        }
        let stopped = Stopped {
            seen,
            held: self.held(issue),
            answered: answered(&records),
            answers_per_issue: self.settings.answers_per_issue.get(),
        };
        let (state, reason) = match left_for_person(&stopped) {
            Some(reason) => (DirectorState::LeftForPerson, Some(reason)),
            None => (
                DirectorState::Waiting,
                waiting_reason(self.settings.paused, self.refusal.clone(), || self.never()),
            ),
        };
        let text = if own.is_some() {
            None
        } else {
            match self.text(run) {
                Some(text) => Some(text),
                None => return Ok(()),
            }
        };
        let first = First {
            run,
            mode: self.settings.needs_info,
            text: text
                .as_ref()
                .map(|(title, body)| (title.as_str(), body.as_str())),
            seen,
        };
        let reason = reason.map(|reason| self.tracker.hide(&reason));
        let (records, generation) = self.records()?;
        if let Err(error) = settle(&records, self.me, generation, &first, state, reason) {
            tracing::warn!(
                project = %self.project.id,
                run = %run,
                "factory: the stop's director record was not written: {error}"
            );
        }
        Ok(())
    }

    pub fn sweep(
        &self,
        waiting: &[DirectorRecord],
        labelled: &BTreeSet<u64>,
        newest: &BTreeMap<u64, &RunId>,
    ) -> Result<(), LeaseLost> {
        for record in waiting {
            let issue = record.run.issue();
            let reason = if !labelled.contains(&issue) {
                LEFT_LABEL
            } else if newest
                .get(&issue)
                .is_some_and(|run| run.attempt() > record.run.attempt())
            {
                NEWER
            } else {
                continue;
            };
            let (records, _) = self.records()?;
            if let Err(error) = bury(&records, &record.run, reason) {
                tracing::warn!(
                    project = %self.project.id,
                    run = %record.run,
                    "factory: the waiting director record was not ended: {error}"
                );
            }
        }
        Ok(())
    }

    fn records(&self) -> Result<(DirectorRecords, u64), LeaseLost> {
        let generation = self.guard.check()?;
        Ok((self.ledger.at(generation).director_records(), generation))
    }

    fn held(&self, issue: u64) -> Option<String> {
        let endings: Vec<Option<Ending>> = self
            .endings
            .iter()
            .filter(|(of, _)| *of == issue)
            .map(|(_, ending)| ending.clone())
            .collect();
        let Rounds {
            stuck_rounds,
            window_hours,
            now_ms,
        } = self.rounds;
        let hold = stuck_rounds::hold(&endings, stuck_rounds, window_hours, now_ms)?;
        Some(stuck_rounds::reason(&hold, stuck_rounds, window_hours))
    }

    fn never(&self) -> Option<String> {
        self.never
            .get_or_init(|| match self.tracker.director_poster() {
                Err(NoPoster::Never(reason)) => Some(reason),
                Ok(_) | Err(NoPoster::Later(_)) => None,
            })
            .clone()
    }

    fn text(&self, run: &RunId) -> Option<(String, String)> {
        let issue = run.issue();
        if let Some(snapped) = self.snapshot.and_then(|snapshot| snapshot.issue(issue)) {
            return Some((snapped.title.clone(), snapped.body.clone()));
        }
        match self.tracker.issue(&self.project.repo, issue) {
            Ok(read) => Some((read.title, read.body)),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the issue's title and body could not be read, so the stop gets no director record this pass: {error}"
                );
                None
            }
        }
    }
}

pub fn shown(
    store: &Mutex<Store>,
    project: &ProjectId,
    run: &RunId,
    questions: Option<String>,
    shared: &SharedSettings,
) -> Option<HeldDraft> {
    let read = store
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .director_record(run);
    match read {
        Ok(held) => held.and_then(|held| draft_of(&held.record, questions, shared)),
        Err(error) => {
            tracing::warn!(
                project = %project,
                run = %run,
                "factory: the run's director record could not be read, so it shows no draft: {error}"
            );
            None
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
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{DirectorState, RunId};
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::NeedsInfoMode;

    use std::cell::OnceCell;
    use std::collections::{BTreeMap, BTreeSet};

    use foundry_proto::settings::DirectorSettings;

    use super::{Director, First, LEFT_LABEL, NEWER, Rounds, bury, settle};
    use crate::factory::director_records::{DirectorRecordError, DirectorRecords};
    use crate::factory::github::fake::FakeGitHub;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::testing::{hiding, open_store, shown};
    use crate::factory::runs::RunProject;
    use crate::factory::runs::progress::Seen;
    use crate::factory::worker::AlwaysHeld;
    use crate::store::factory::StoredDirector;
    use crate::store::{Applied, Store};

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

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

    fn records(store: &Arc<Mutex<Store>>, me: MachineId, generation: u64) -> DirectorRecords {
        DirectorRecords::new(store.clone(), me, generation, shown())
    }

    fn held(store: &Arc<Mutex<Store>>, run: &RunId) -> StoredDirector {
        store.lock().unwrap().director_record(run).unwrap().unwrap()
    }

    #[test]
    fn a_record_past_waiting_is_neither_resettled_nor_buried() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        assert!(
            settle(
                &records,
                me,
                3,
                &first(&run, &seen),
                DirectorState::LeftForPerson,
                Some("held".into())
            )
            .unwrap()
        );
        assert!(
            !settle(
                &records,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                None
            )
            .unwrap()
        );
        assert!(!bury(&records, &run, "gone").unwrap());
        let held = held(&store, &run);
        assert_eq!(held.record.state, DirectorState::LeftForPerson);
        assert_eq!(held.record.reason.as_deref(), Some("held"));
    }

    #[test]
    fn a_record_of_a_newer_generation_is_neither_resettled_nor_buried() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let newer = records(&store, me, 4);
        assert!(
            settle(
                &newer,
                me,
                4,
                &first(&run, &seen),
                DirectorState::Waiting,
                None
            )
            .unwrap()
        );
        let older = records(&store, me, 3);
        assert!(
            !settle(
                &older,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                Some("paused".into())
            )
            .unwrap()
        );
        assert!(!bury(&older, &run, "gone").unwrap());
        let held = held(&store, &run);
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
        let records = records(&store, me, 3);
        let unread = First {
            text: None,
            ..first(&run, &seen)
        };
        assert!(!settle(&records, me, 3, &unread, DirectorState::Waiting, None).unwrap());
        assert!(
            store
                .lock()
                .unwrap()
                .director_record(&run)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_waiting_record_that_already_holds_the_state_and_reason_gets_no_new_version() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let three = records(&store, me, 3);
        let paused = || Some("paused".to_string());
        assert!(
            settle(
                &three,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                paused()
            )
            .unwrap()
        );
        let version = held(&store, &run).version;
        assert!(
            !settle(
                &three,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                paused()
            )
            .unwrap()
        );
        assert_eq!(held(&store, &run).version, version);
        assert!(
            settle(
                &three,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                Some("refused".into())
            )
            .unwrap()
        );
        let moved = held(&store, &run);
        assert!(moved.version > version);
        assert_eq!(moved.record.reason.as_deref(), Some("refused"));
        let later = records(&store, me, 4);
        assert!(
            settle(
                &later,
                me,
                4,
                &first(&run, &seen),
                DirectorState::Waiting,
                Some("refused".into())
            )
            .unwrap()
        );
        assert_eq!(held(&store, &run).record.generation, 4);
    }

    #[test]
    fn a_waiting_record_moves_to_left_for_person_and_is_written_by_its_first_settle() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        assert!(
            settle(
                &records,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                None
            )
            .unwrap()
        );
        let written = held(&store, &run);
        assert_eq!(written.owner, me);
        assert_eq!(written.record.approved_by, "tomkaczocha");
        assert_eq!(written.record.approved_at, "2026-12-18T09:00:00Z");
        assert!(
            settle(
                &records,
                me,
                3,
                &first(&run, &seen),
                DirectorState::LeftForPerson,
                Some("held".into())
            )
            .unwrap()
        );
        let moved = held(&store, &run);
        assert_eq!(moved.record.state, DirectorState::LeftForPerson);
        assert_eq!(moved.record.reason.as_deref(), Some("held"));
    }

    #[test]
    fn a_waiting_record_is_buried_dead_with_its_reason() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        settle(
            &records,
            me,
            3,
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
        )
        .unwrap();
        assert!(bury(&records, &run, NEWER).unwrap());
        let buried = held(&store, &run);
        assert_eq!(buried.record.state, DirectorState::Dead);
        assert_eq!(buried.record.reason.as_deref(), Some(NEWER));
        assert!(!bury(&records, &run, NEWER).unwrap());
        assert!(!bury(&records, &RunId::new("acme/app", 6, 1).unwrap(), NEWER).unwrap());
    }

    #[test]
    fn a_secret_in_a_settled_reason_is_hidden_by_the_records() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = DirectorRecords::new(store.clone(), me, 3, hiding(TOKEN));
        settle(
            &records,
            me,
            3,
            &first(&run, &seen),
            DirectorState::Waiting,
            Some(format!("token {TOKEN} refused")),
        )
        .unwrap();
        let first_reason = held(&store, &run).record.reason.unwrap();
        assert!(!first_reason.contains(TOKEN), "{first_reason}");
        settle(
            &records,
            me,
            3,
            &first(&run, &seen),
            DirectorState::LeftForPerson,
            Some(format!("held by {TOKEN}")),
        )
        .unwrap();
        let moved = held(&store, &run).record.reason.unwrap();
        assert!(!moved.contains(TOKEN), "{moved}");
    }

    #[test]
    fn a_waiting_reason_the_records_hide_is_unchanged_when_settled_again() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = DirectorRecords::new(store.clone(), me, 3, hiding(TOKEN));
        let reason = || Some(format!("token {TOKEN} refused"));
        assert!(
            settle(
                &records,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                reason()
            )
            .unwrap()
        );
        let before = held(&store, &run).version;
        assert!(
            !settle(
                &records,
                me,
                3,
                &first(&run, &seen),
                DirectorState::Waiting,
                reason()
            )
            .unwrap()
        );
        assert_eq!(held(&store, &run).version, before);
    }

    #[test]
    fn a_waiting_record_another_machine_holds_at_the_same_generation_is_an_error_not_unchanged() {
        let (_dir, store) = open_store();
        let owner = MachineId::random();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        settle(
            &records(&store, owner, 3),
            owner,
            3,
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
        )
        .unwrap();
        let before = held(&store, &run);
        let error = settle(
            &records(&store, me, 3),
            me,
            3,
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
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
        let after = held(&store, &run);
        assert_eq!(after.owner, owner);
        assert_eq!(after.version, before.version);
    }

    #[test]
    fn the_director_writes_at_the_generation_its_guard_answers_not_its_ledgers() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        settle(
            &records(&store, me, 3),
            me,
            3,
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
        )
        .unwrap();
        let waiting = vec![held(&store, &run).record];
        let ledger = Ledger::new(store.clone(), me, 2, shown());
        let tracker = FakeGitHub::new("fleet", std::sync::Arc::new(|text: &str| text.to_owned()));
        let settings = DirectorSettings::default();
        let project = RunProject {
            id: crate::factory::runs::testing::project_id(),
            repo: "acme/app".into(),
            fleet_login: "fleet".into(),
            logins: vec!["fleet".into()],
            bot: None,
            host: None,
            finishing: BTreeMap::new(),
            host_login: None,
            overflow: None,
        };
        let director = Director {
            project: &project,
            guard: &AlwaysHeld(5),
            ledger: &ledger,
            me,
            tracker: &tracker,
            settings: &settings,
            refusal: None,
            snapshot: None,
            endings: Vec::new(),
            rounds: Rounds {
                stuck_rounds: 0,
                window_hours: 0,
                now_ms: 0,
            },
            never: OnceCell::new(),
        };
        director
            .sweep(&waiting, &BTreeSet::new(), &BTreeMap::new())
            .unwrap();
        let buried = held(&store, &run);
        assert_eq!(buried.record.state, DirectorState::Dead);
        assert_eq!(buried.record.reason.as_deref(), Some(LEFT_LABEL));
        assert_eq!(buried.record.generation, 5);
    }
}
