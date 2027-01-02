use super::*;
use crate::settings::{NeedsInfoMode, StuckRetryMode};

pub(crate) fn record() -> DirectorRecord {
    DirectorRecord {
        run: new_run("original-solutions/foundry", 1722, 2),
        generation: 3,
        stop: DirectorStop::NeedsInfo {
            mode: NeedsInfoMode::Draft,
        },
        title_digest: "a".repeat(64),
        body_digest: "b".repeat(64),
        approved_at: "2026-12-18T09:00:00Z".into(),
        approved_by: "tomkaczocha".into(),
        state: DirectorState::Waiting,
        reason: None,
        draft: None,
        comment: None,
        decision: None,
        decided: None,
        posted_by: None,
        apps: Vec::new(),
        refused_label: None,
        council: None,
    }
}

fn every_state() -> Vec<(DirectorState, &'static str)> {
    vec![
        (DirectorState::Waiting, "waiting"),
        (DirectorState::NotDrafted, "not_drafted"),
        (
            DirectorState::Drafting {
                machine: MachineId::random(),
                workspace: WorkspaceId::random(),
            },
            "drafting",
        ),
        (DirectorState::Drafted, "drafted"),
        (DirectorState::LeftForPerson, "left_for_person"),
        (DirectorState::Left, "left"),
        (DirectorState::Sending, "sending"),
        (DirectorState::Posted, "posted"),
        (DirectorState::Readied { attempt: 3 }, "readied"),
        (DirectorState::Held, "held"),
        (DirectorState::Dead, "dead"),
        (DirectorState::Refused, "refused"),
    ]
}

fn answer() -> DirectorDraft {
    DirectorDraft::Answer {
        text: "Use the lease generation in the key.".into(),
        citations: vec![
            DirectorCitation::Learning { number: 4 },
            DirectorCitation::Read {
                path: "crates/foundryd/src/factory/lease.rs".into(),
            },
            DirectorCitation::Issue,
        ],
        learnings: vec![DirectorLearning {
            number: 4,
            text: "A key carries its lease generation.".into(),
        }],
    }
}

#[test]
fn every_state_is_written_by_its_word_and_reads_back() {
    let states = every_state();
    assert_eq!(states.len(), 12);
    for (state, word) in states {
        assert_eq!(state.name(), word);
        assert_eq!(state.named().name(), word);
        let record = DirectorRecord {
            state: state.clone(),
            reason: Some("the card says why".into()),
            ..record()
        };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["state"], word, "{json}");
        assert_eq!(json["kind"], "needs_info", "{json}");
        assert_eq!(json["mode"], "draft", "{json}");
        assert_eq!(json["reason"], "the card says why", "{json}");
        assert_round_trip(&record);
        assert_round_trip(&FactoryRecord {
            owner: MachineId::random(),
            version: 7,
            body: FactoryBody::Director(record),
        });
    }
}

#[test]
fn a_drafting_record_names_the_machine_and_workspace_and_a_readied_one_its_attempt() {
    let machine = MachineId::random();
    let workspace = WorkspaceId::random();
    let drafting = DirectorRecord {
        state: DirectorState::Drafting { machine, workspace },
        ..record()
    };
    let json = serde_json::to_value(&drafting).unwrap();
    assert_eq!(json["machine"], machine.to_string(), "{json}");
    assert_eq!(json["workspace"], workspace.to_string(), "{json}");
    let readied = DirectorRecord {
        state: DirectorState::Readied { attempt: 3 },
        ..record()
    };
    assert_eq!(serde_json::to_value(&readied).unwrap()["attempt"], 3);
}

#[test]
fn a_stuck_retry_record_keeps_its_kind_and_the_mode_it_was_in() {
    for (mode, word) in [
        (StuckRetryMode::Draft, "draft"),
        (StuckRetryMode::Send, "send"),
        (StuckRetryMode::Off, "off"),
    ] {
        let record = DirectorRecord {
            stop: DirectorStop::StuckRetry { mode },
            ..record()
        };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["kind"], "stuck_retry", "{json}");
        assert_eq!(json["mode"], word, "{json}");
        assert_round_trip(&record);
    }
}

#[test]
fn what_is_empty_is_left_out_and_reads_back_as_empty() {
    let json = serde_json::to_value(record()).unwrap();
    for key in [
        "reason",
        "draft",
        "comment",
        "decision",
        "decided",
        "posted_by",
        "apps",
        "refused_label",
    ] {
        assert!(json.get(key).is_none(), "{key} in {json}");
    }
    let read: DirectorRecord = serde_json::from_value(json).unwrap();
    assert_eq!(read, record());
}

#[test]
fn an_answer_keeps_its_text_citations_and_learnings_and_a_retry_its_reason_and_checks() {
    let retry = DirectorDraft::Retry {
        reason: "the gate failed on a flaky check".into(),
        checks: vec!["web-e2e".into()],
        default_commit: Some("0123456789abcdef0123456789abcdef01234567".into()),
    };
    let bare_retry = DirectorDraft::Retry {
        reason: "the session ran out of time".into(),
        checks: Vec::new(),
        default_commit: None,
    };
    for draft in [answer(), retry, bare_retry.clone()] {
        let record = DirectorRecord {
            state: DirectorState::Posted,
            draft: Some(draft),
            comment: Some(
                "https://github.com/original-solutions/foundry/issues/1722#issuecomment-1".into(),
            ),
            ..record()
        };
        assert_round_trip(&record);
    }
    let json = serde_json::to_value(answer()).unwrap();
    assert_eq!(json["kind"], "answer", "{json}");
    assert_eq!(json["citations"][0]["kind"], "learning", "{json}");
    assert_eq!(json["citations"][0]["number"], 4, "{json}");
    assert_eq!(json["citations"][1]["kind"], "read", "{json}");
    assert_eq!(json["citations"][2]["kind"], "issue", "{json}");
    assert_eq!(json["learnings"][0]["number"], 4, "{json}");
    let json = serde_json::to_value(bare_retry).unwrap();
    assert_eq!(json["kind"], "retry", "{json}");
    assert!(json.get("checks").is_none(), "{json}");
    assert!(json.get("default_commit").is_none(), "{json}");
}

#[test]
fn every_decision_is_written_by_its_word_and_reads_back() {
    let machine = MachineId::random();
    for (decision, word) in [
        (DirectorDecision::Sent { machine }, "sent"),
        (
            DirectorDecision::SentEdited {
                machine,
                text: "Use the run id alone.".into(),
            },
            "sent_edited",
        ),
        (DirectorDecision::Left { machine }, "left"),
        (DirectorDecision::Director, "director"),
    ] {
        assert_eq!(decision.name(), word);
        let json = serde_json::to_value(&decision).unwrap();
        assert_eq!(json["kind"], word, "{json}");
        let record = DirectorRecord {
            state: DirectorState::Sending,
            draft: Some(answer()),
            decision: Some(decision),
            ..record()
        };
        assert_round_trip(&record);
    }
}

mod the_login_it_was_posted_by {
    use super::*;

    #[test]
    fn is_written_by_name_and_reads_back() {
        let named = DirectorRecord {
            posted_by: Some("softfac-bot".into()),
            apps: vec!["acme-foundry[bot]".into()],
            ..record()
        };
        let json = serde_json::to_value(&named).unwrap();
        assert_eq!(json["posted_by"], "softfac-bot", "{json}");
        assert_eq!(
            json["apps"],
            serde_json::json!(["acme-foundry[bot]"]),
            "{json}"
        );
        assert_eq!(
            serde_json::from_value::<DirectorRecord>(json).unwrap(),
            named
        );
    }
}

mod the_label_it_was_refused_on {
    use super::*;

    #[test]
    fn is_written_by_its_time_and_reads_back() {
        let refused = DirectorRecord {
            state: DirectorState::Refused,
            refused_label: Some("2026-12-20T09:00:00Z".into()),
            ..record()
        };
        let json = serde_json::to_value(&refused).unwrap();
        assert_eq!(json["refused_label"], "2026-12-20T09:00:00Z", "{json}");
        assert_round_trip(&refused);
    }
}

mod the_decided_position {
    use super::*;

    #[test]
    fn a_decided_record_writes_the_generation_and_version_of_its_decision_and_reads_them_back() {
        let record = DirectorRecord {
            generation: 4,
            state: DirectorState::Readied { attempt: 2 },
            draft: Some(answer()),
            decision: Some(DirectorDecision::Sent {
                machine: MachineId::random(),
            }),
            decided: Some(DirectorDecided {
                generation: 3,
                version: 41,
            }),
            ..record()
        };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["decided"]["generation"], 3, "{json}");
        assert_eq!(json["decided"]["version"], 41, "{json}");
        assert_eq!(json["generation"], 4, "{json}");
        assert_round_trip(&record);
        assert_round_trip(&FactoryRecord {
            owner: MachineId::random(),
            version: 52,
            body: FactoryBody::Director(record),
        });
    }

    #[test]
    fn a_decided_record_from_an_older_build_reads_with_no_position() {
        let mut json = serde_json::to_value(DirectorRecord {
            state: DirectorState::Left,
            draft: Some(answer()),
            decision: Some(DirectorDecision::Left {
                machine: MachineId::random(),
            }),
            ..record()
        })
        .unwrap();
        json.as_object_mut().unwrap().remove("decided");
        let read: DirectorRecord = serde_json::from_value(json).unwrap();
        assert_eq!(read.decided, None);
    }

    #[test]
    fn positions_order_by_generation_then_version() {
        let early = DirectorDecided {
            generation: 1,
            version: 90,
        };
        let later_version = DirectorDecided {
            generation: 1,
            version: 91,
        };
        let later_generation = DirectorDecided {
            generation: 2,
            version: 3,
        };
        assert!(early < later_version);
        assert!(later_version < later_generation);
    }
}

#[test]
fn a_director_record_is_keyed_by_its_run_and_generation_and_needs_director_since() {
    let record = FactoryRecord {
        owner: MachineId::random(),
        version: 5,
        body: FactoryBody::Director(record()),
    };
    let key = record.key();
    assert_eq!(key.kind, "director");
    assert_eq!(key.id, "original-solutions__foundry__1722__2/3");
    assert_eq!(record.body.kind(), "director");
    assert_eq!(record.body.since(), crate::messages::DIRECTOR_SINCE);
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["kind"], "director", "{json}");
    assert_eq!(json["body"]["generation"], 3, "{json}");
}

#[test]
fn a_state_or_kind_this_build_does_not_know_is_refused() {
    let json = serde_json::to_string(&record()).unwrap();
    parse_error::<DirectorRecord>(&json.replace(r#""waiting""#, r#""pondering""#));
    parse_error::<DirectorRecord>(&json.replace(r#""needs_info""#, r#""gave_up""#));
}
