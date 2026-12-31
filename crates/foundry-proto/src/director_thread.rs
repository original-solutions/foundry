use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::factory::{IssueKey, RunId};
use crate::ids::{MachineId, ProjectId};
use crate::settings::Stamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub struct DirectorMessageId(pub Uuid);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorEvent {
    pub place: Stamp,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub issue: Option<IssueKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub run: Option<RunId>,
    pub event: DirectorEventKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub work: Option<DirectorWork>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectorEventKind {
    DraftMade,
    DraftEdited,
    DraftSent,
    DraftLeft,
    DraftRefused,
    RulingAsked,
    RulingSaved,
    RulingEnded {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        answer: Option<RulingEnd>,
    },
    ConversationRebuilt {
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RulingEnd {
    BeforePost,
    Posting,
    Finished,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorWork {
    pub machine: MachineId,
    pub transcript: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub turn: Option<DirectorMessageId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorMessage {
    pub id: DirectorMessageId,
    pub place: Stamp,
    pub at: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorReply {
    pub message: DirectorMessageId,
    pub place: Stamp,
    pub at: String,
    #[serde(flatten)]
    pub answer: DirectorAnswer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub work: Option<DirectorWork>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DirectorAnswer {
    Answered {
        text: String,
    },
    Failed {
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorSummary {
    pub place: Stamp,
    pub at: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Option<Vec<ProposedLearning>>", optional)
    )]
    pub learnings: Vec<ProposedLearning>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<Vec<Stamp>>", optional))]
    pub covers: Vec<Stamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ProposedLearning {
    pub project: ProjectId,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Option<Vec<DirectorQuote>>", optional)
    )]
    pub quotes: Vec<DirectorQuote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorQuote {
    pub event: Stamp,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorSaved {
    pub summary: Stamp,
    pub proposal: u32,
}

pub fn in_thread_order(a: &Stamp, b: &Stamp) -> Ordering {
    (a.seq, a.by).cmp(&(b.seq, b.by))
}

pub fn place_key(place: &Stamp) -> String {
    format!("{:020}/{}", place.seq, place.by)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::*;
    use crate::factory::{FactoryBody, FactoryRecord};
    use crate::messages::DIRECTOR_THREAD_SINCE;
    use crate::{assert_round_trip, parse_error};

    fn machine(id: u128) -> MachineId {
        MachineId(Uuid::from_u128(id))
    }

    fn place(seq: u64, by: u128) -> Stamp {
        Stamp {
            seq,
            by: machine(by),
        }
    }

    fn event() -> DirectorEvent {
        DirectorEvent {
            place: place(7, 1),
            at: "2026-12-22T09:00:00.000Z".into(),
            project: Some(ProjectId(Uuid::from_u128(9))),
            issue: Some(1991.into()),
            run: Some(RunId::new("acme/app", 1991, 1).unwrap()),
            event: DirectorEventKind::DraftMade,
            text: "Use the lease generation.".into(),
            work: Some(DirectorWork {
                machine: machine(2),
                transcript: "/home/foundry/.claude/projects/x/1.jsonl".into(),
                turn: None,
            }),
        }
    }

    fn message() -> DirectorMessage {
        DirectorMessage {
            id: DirectorMessageId(Uuid::from_u128(5)),
            place: place(8, 1),
            at: "2026-12-22T09:01:00.000Z".into(),
            text: "Why was it sent?".into(),
        }
    }

    fn reply(answer: DirectorAnswer) -> DirectorReply {
        DirectorReply {
            message: message().id,
            place: place(9, 1),
            at: "2026-12-22T09:02:00.000Z".into(),
            answer,
            work: None,
        }
    }

    fn summary() -> DirectorSummary {
        DirectorSummary {
            place: place(10, 1),
            at: "2026-12-22T09:03:00.000Z".into(),
            text: "One answer went out.".into(),
            learnings: vec![ProposedLearning {
                project: ProjectId(Uuid::from_u128(9)),
                text: "A key carries its lease generation.".into(),
                quotes: vec![DirectorQuote {
                    event: place(7, 1),
                    text: "Use the lease generation.".into(),
                }],
            }],
            covers: vec![place(7, 1)],
        }
    }

    fn saved() -> DirectorSaved {
        DirectorSaved {
            summary: place(10, 1),
            proposal: 0,
        }
    }

    fn bodies() -> Vec<(&'static str, FactoryBody)> {
        vec![
            ("director_event", FactoryBody::DirectorEvent(event())),
            ("director_message", FactoryBody::DirectorMessage(message())),
            (
                "director_reply",
                FactoryBody::DirectorReply(reply(DirectorAnswer::Answered {
                    text: "A person sent it.".into(),
                })),
            ),
            ("director_summary", FactoryBody::DirectorSummary(summary())),
            ("director_saved", FactoryBody::DirectorSaved(saved())),
        ]
    }

    #[test]
    fn each_thread_record_round_trips_under_its_kind_and_needs_director_thread_since() {
        for (kind, body) in bodies() {
            assert_eq!(body.kind(), kind);
            assert_eq!(body.since(), DIRECTOR_THREAD_SINCE, "{kind}");
            let record = FactoryRecord {
                owner: machine(1),
                version: 3,
                body,
            };
            assert_eq!(record.key().kind, kind);
            assert_eq!(serde_json::to_value(&record).unwrap()["kind"], kind);
            assert_round_trip(&record);
        }
        assert_round_trip(&reply(DirectorAnswer::Failed {
            reason: "it timed out".into(),
        }));
    }

    #[test]
    fn a_thread_record_with_a_field_of_a_later_build_still_parses() {
        for (kind, body) in bodies() {
            let record = FactoryRecord {
                owner: machine(1),
                version: 3,
                body,
            };
            let mut json = serde_json::to_value(&record).unwrap();
            json["body"]["later"] = json!({"kept": true});
            assert_eq!(
                serde_json::from_value::<FactoryRecord>(json).unwrap(),
                record,
                "{kind}"
            );
        }
    }

    #[test]
    fn every_event_kind_is_written_by_its_word() {
        for (event, json) in [
            (DirectorEventKind::DraftMade, json!({"kind": "draft_made"})),
            (
                DirectorEventKind::DraftEdited,
                json!({"kind": "draft_edited"}),
            ),
            (DirectorEventKind::DraftSent, json!({"kind": "draft_sent"})),
            (DirectorEventKind::DraftLeft, json!({"kind": "draft_left"})),
            (
                DirectorEventKind::DraftRefused,
                json!({"kind": "draft_refused"}),
            ),
            (
                DirectorEventKind::RulingAsked,
                json!({"kind": "ruling_asked"}),
            ),
            (
                DirectorEventKind::RulingSaved,
                json!({"kind": "ruling_saved"}),
            ),
            (
                DirectorEventKind::RulingEnded {
                    answer: Some(RulingEnd::BeforePost),
                },
                json!({"kind": "ruling_ended", "answer": "before_post"}),
            ),
            (
                DirectorEventKind::RulingEnded {
                    answer: Some(RulingEnd::Posting),
                },
                json!({"kind": "ruling_ended", "answer": "posting"}),
            ),
            (
                DirectorEventKind::RulingEnded {
                    answer: Some(RulingEnd::Finished),
                },
                json!({"kind": "ruling_ended", "answer": "finished"}),
            ),
            (
                DirectorEventKind::RulingEnded { answer: None },
                json!({"kind": "ruling_ended"}),
            ),
            (
                DirectorEventKind::ConversationRebuilt {
                    reason: "it was compacted".into(),
                },
                json!({"kind": "conversation_rebuilt", "reason": "it was compacted"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&event).unwrap(), json);
            assert_eq!(
                serde_json::from_value::<DirectorEventKind>(json).unwrap(),
                event
            );
        }
    }

    #[test]
    fn an_event_kind_or_a_ruling_answer_of_a_later_build_parses_as_unknown() {
        let mut json = serde_json::to_value(event()).unwrap();
        json["event"] = json!({"kind": "draft_pondered", "depth": 3});
        let read: DirectorEvent = serde_json::from_value(json).unwrap();
        assert_eq!(
            read,
            DirectorEvent {
                event: DirectorEventKind::Unknown,
                ..event()
            }
        );
        assert_eq!(
            serde_json::from_value::<DirectorEventKind>(
                json!({"kind": "ruling_ended", "answer": "shelved"})
            )
            .unwrap(),
            DirectorEventKind::RulingEnded {
                answer: Some(RulingEnd::Unknown)
            }
        );
    }

    #[test]
    fn a_reply_with_the_state_of_a_later_build_parses_as_unknown_and_keeps_its_message() {
        let sent = reply(DirectorAnswer::Failed {
            reason: "no room".into(),
        });
        let mut json = serde_json::to_value(FactoryBody::DirectorReply(sent.clone())).unwrap();
        let text = json.to_string().replace("\"failed\"", "\"withdrawn\"");
        assert_ne!(text, json.to_string());
        json = serde_json::from_str(&text).unwrap();
        assert_eq!(
            serde_json::from_value::<FactoryBody>(json).unwrap(),
            FactoryBody::DirectorReply(DirectorReply {
                answer: DirectorAnswer::Unknown,
                ..sent
            })
        );
    }

    #[test]
    fn what_a_record_does_not_hold_is_left_out_and_reads_back_as_nothing() {
        let bare = DirectorEvent {
            project: None,
            issue: None,
            run: None,
            work: None,
            ..event()
        };
        let json = serde_json::to_value(&bare).unwrap();
        let mut held: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        held.sort_unstable();
        assert_eq!(held, ["at", "event", "place", "text"]);
        assert_round_trip(&bare);

        let work = serde_json::to_value(event()).unwrap()["work"].clone();
        assert_eq!(work.get("turn"), None, "{work}");

        let empty = DirectorSummary {
            learnings: Vec::new(),
            covers: Vec::new(),
            ..summary()
        };
        let json = serde_json::to_value(&empty).unwrap();
        assert_eq!(json.get("learnings"), None::<&Value>, "{json}");
        assert_eq!(json.get("covers"), None::<&Value>, "{json}");
        assert_round_trip(&empty);
    }

    #[test]
    fn a_reply_is_answered_with_its_text_or_failed_with_its_reason() {
        let answered = serde_json::to_value(reply(DirectorAnswer::Answered {
            text: "A person sent it.".into(),
        }))
        .unwrap();
        assert_eq!(answered["state"], "answered");
        assert_eq!(answered["text"], "A person sent it.");
        let failed = serde_json::to_string(&reply(DirectorAnswer::Failed {
            reason: "it timed out".into(),
        }))
        .unwrap();
        assert!(failed.contains(r#""state":"failed""#), "{failed}");
        parse_error::<DirectorReply>(&failed.replace(r#""reason""#, r#""because""#));
    }

    mod reply_work {
        use super::*;

        #[test]
        fn a_reply_keeps_the_work_behind_it_beside_its_answer() {
            let work = DirectorWork {
                machine: machine(2),
                transcript: "/home/tom/.claude/projects/a/b.jsonl".into(),
                turn: Some(message().id),
            };
            for answer in [
                DirectorAnswer::Answered {
                    text: "A person sent it.".into(),
                },
                DirectorAnswer::Failed {
                    reason: "it timed out".into(),
                },
            ] {
                let sent = DirectorReply {
                    work: Some(work.clone()),
                    ..reply(answer)
                };
                let json = serde_json::to_value(&sent).unwrap();
                assert_eq!(json["work"], serde_json::to_value(&work).unwrap());
                assert_round_trip(&sent);
            }
        }

        #[test]
        fn a_reply_written_before_the_field_parses_with_no_work_and_none_is_left_out() {
            let written = serde_json::json!({
                "message": message().id,
                "place": place(9, 1),
                "at": "2026-12-22T09:02:00.000Z",
                "state": "answered",
                "text": "A person sent it.",
            });
            let read: DirectorReply = serde_json::from_value(written.clone()).unwrap();
            assert_eq!(read.work, None);
            assert_eq!(serde_json::to_value(&read).unwrap(), written);
        }
    }

    #[test]
    fn a_thread_records_key_names_its_place_and_so_its_writer() {
        let by = machine(1);
        let key = |body: FactoryBody| {
            FactoryRecord {
                owner: by,
                version: 3,
                body,
            }
            .key()
            .id
        };
        assert_eq!(
            key(FactoryBody::DirectorEvent(event())),
            format!("00000000000000000007/{by}")
        );
        assert_eq!(
            key(FactoryBody::DirectorSaved(saved())),
            format!("00000000000000000010/{by}/0/{by}")
        );
        let elsewhere = FactoryRecord {
            owner: machine(2),
            version: 3,
            body: FactoryBody::DirectorSaved(saved()),
        };
        assert_eq!(
            elsewhere.key().id,
            format!("00000000000000000010/{by}/0/{}", machine(2))
        );
    }

    #[test]
    fn the_keys_of_a_kind_sort_by_count_then_machine() {
        let mut places = vec![place(10, 1), place(9, 2), place(9, 1), place(100, 1)];
        places.sort_by(in_thread_order);
        assert_eq!(
            places,
            [place(9, 1), place(9, 2), place(10, 1), place(100, 1)]
        );
        let keys: Vec<String> = places.iter().map(place_key).collect();
        assert!(keys.is_sorted(), "{keys:?}");
    }

    #[test]
    fn a_body_names_its_place_unless_it_is_no_entry_of_the_thread() {
        let places: Vec<Option<u64>> = bodies()
            .iter()
            .map(|(_, body)| body.place().map(|place| place.seq))
            .collect();
        assert_eq!(places, [Some(7), Some(8), Some(9), Some(10), None]);
    }
}
