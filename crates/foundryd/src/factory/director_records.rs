#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{
        DirectorCitation, DirectorDecision, DirectorDraft, DirectorLearning, DirectorRecord,
        DirectorState, DirectorStop, RunId,
    };
    use foundry_proto::ids::{MachineId, WorkspaceId};
    use foundry_proto::settings::{NeedsInfoMode, StuckRetryMode};
    use tempfile::TempDir;

    use super::{DirectorRecordError, DirectorRecords, Move, New};
    use crate::factory::ledger::testing::{hiding, open_store, shown};
    use crate::factory::text::sha256;
    use crate::store::Store;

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
                "waiting",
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
            .move_to(&stopped, "drafted", Move::to(DirectorState::Sending))
            .unwrap_err();
        assert!(
            matches!(&error, DirectorRecordError::NotIn { from, is, .. } if from == "drafted" && *is == "waiting"),
            "{error}"
        );
        assert_eq!(version(&store, &stopped), before);
        let read = records.read(&stopped).unwrap().unwrap();
        assert_eq!(read.record.state, DirectorState::Waiting);
        let error = records
            .move_to(&run(8, 1), "waiting", Move::to(DirectorState::NotDrafted))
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
                "waiting",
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
            .move_to(&stopped, "drafting", Move::to(DirectorState::NotDrafted))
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
            .move_to(&stopped, "waiting", Move::to(DirectorState::Drafted))
            .unwrap_err();
        assert!(
            matches!(error, DirectorRecordError::NoDraft { .. }),
            "{error}"
        );
        drafted_from_waiting(&records, &stopped);
        records
            .move_to(
                &stopped,
                "drafted",
                Move {
                    decision: Some(DirectorDecision::Director),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let error = records
            .move_to(&stopped, "sending", Move::to(DirectorState::Posted))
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
                "waiting",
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
                "drafted",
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
                "sending",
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
                "posted",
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
                "waiting",
                Move {
                    draft: draft.clone(),
                    ..Move::to(DirectorState::Drafted)
                },
            )
            .unwrap();
        let held = records
            .move_to(&stopped, "drafted", Move::to(DirectorState::Held))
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
    fn a_second_decision_is_refused_naming_the_one_that_stands() {
        let (_dir, store, me, stopped) = setup();
        let records = records(&store, me, 1);
        drafted(&records, &stopped);
        records
            .move_to(
                &stopped,
                "drafted",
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
                "sending",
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
                "drafted",
                Move {
                    decision: Some(DirectorDecision::Sent { machine: me }),
                    ..Move::to(DirectorState::Sending)
                },
            )
            .unwrap();
        let back = records
            .move_to(&stopped, "sending", Move::to(DirectorState::Drafted))
            .unwrap();
        assert_eq!(back.decision, None);
        assert_eq!(back.draft, Some(answer("Use the run and the generation.")));
        let left = records
            .move_to(
                &stopped,
                "drafted",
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
                "drafted",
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
            .move_to(&stopped, "sending", Move::to(DirectorState::Drafted))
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
        let listed = old.of_issue("acme/app", 7).unwrap();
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
            .move_to(&run(7, 1), "waiting", Move::to(DirectorState::NotDrafted))
            .unwrap();
        let of_issue: Vec<_> = records
            .of_issue("acme/app", 7)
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
                "waiting",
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
                "drafted",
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
                "sending",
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
}
