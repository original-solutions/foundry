use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::factory::{GivenAnswer, IssueKey, Provider, RunId};
use crate::ids::{MachineId, ProjectId, SessionId};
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Option<Vec<DirectorAct>>", optional)
    )]
    pub actions: Vec<DirectorAct>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Option<Vec<DirectorAct>>", optional)
    )]
    pub actions: Vec<DirectorAct>,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<u32>", optional))]
    pub left: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<bool>", optional))]
    pub follow_up: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub decision: Option<CouncilPlace>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct CouncilPlace {
    pub reply: Stamp,
    pub index: u32,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum DirectorAct {
    Retry {
        run: RunId,
    },
    Resume {
        run: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        message: Option<String>,
    },
    Answer {
        run: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(as = "Option<Vec<GivenAnswer>>", optional)
        )]
        answers: Vec<GivenAnswer>,
    },
    Stop {
        run: RunId,
    },
    Label {
        repo: String,
        issue: IssueKey,
        label: String,
    },
    Comment {
        repo: String,
        issue: IssueKey,
        text: String,
    },
    Close {
        repo: String,
        issue: IssueKey,
        reason: CloseReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        other: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        why: Option<String>,
    },
    Message {
        session: SessionId,
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<bool>", optional))]
        answer: bool,
    },
    QueueNote {
        repo: String,
        note: String,
    },
    Council {
        question: String,
        choices: Vec<String>,
        leaning: u32,
        why: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(
            any(test, feature = "ts"),
            ts(as = "Option<Vec<DirectorIssue>>", optional)
        )]
        issues: Vec<DirectorIssue>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<Vec<RunId>>", optional))]
        runs: Vec<RunId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        commit: Option<String>,
    },
    NotTaken {
        name: String,
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

impl DirectorAct {
    pub fn since(&self) -> u16 {
        match self {
            Self::Comment { .. } | Self::Close { .. } => crate::messages::DIRECTOR_COMMENTS_SINCE,
            Self::QueueNote { .. } => crate::messages::QUEUE_NOTE_SINCE,
            Self::Message { .. } => crate::messages::DIRECTOR_MESSAGE_SINCE,
            Self::Council {
                commit: Some(_), ..
            } => crate::messages::RULING_COUNCIL_SINCE,
            Self::Council { .. } => crate::messages::COUNCIL_ASK_SINCE,
            Self::Retry { .. }
            | Self::Resume { .. }
            | Self::Answer { .. }
            | Self::Stop { .. }
            | Self::Label { .. }
            | Self::NotTaken { .. }
            | Self::Unknown => crate::messages::DIRECTOR_ACTS_SINCE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorIssue {
    pub repo: String,
    pub issue: IssueKey,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct CouncilVote {
    pub member: String,
    pub provider: Provider,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub choice: Option<u32>,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct CouncilAsked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub turn_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub given_at: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<u32>", optional))]
    pub given_back: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub machine: Option<MachineId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Option<Vec<CouncilVote>>", optional)
    )]
    pub votes: Vec<CouncilVote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub decided: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Duplicate,
    Replaced,
    NotNeeded,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorAction {
    pub message: DirectorMessageId,
    pub reply: Stamp,
    pub index: u32,
    pub at: String,
    pub act: DirectorAct,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<Vec<String>>", optional))]
    pub releases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub council: Option<CouncilAsked>,
    #[serde(flatten)]
    pub state: DirectorActionState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DirectorActionState {
    Asked,
    Done,
    Refused {
        reason: String,
    },
    Unknown {
        reason: String,
    },
    #[serde(other)]
    Later,
}

impl DirectorActionState {
    pub fn ended(&self) -> bool {
        !matches!(self, Self::Asked)
    }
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
            actions: Vec::new(),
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
            actions: Vec::new(),
            left: 0,
            follow_up: false,
            decision: None,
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

#[cfg(test)]
pub(crate) mod director_acts {
    use serde_json::json;

    use super::*;
    use crate::assert_round_trip;
    use crate::factory::{AnswerKind, FactoryBody, FactoryRecord, GivenAnswer};
    use crate::messages::{
        DIRECTOR_ACTS_SINCE, DIRECTOR_COMMENTS_SINCE, DIRECTOR_MESSAGE_SINCE, QUEUE_NOTE_SINCE,
    };

    fn run() -> RunId {
        RunId::new("original-solutions/foundry", 2783, 1).unwrap()
    }

    fn message() -> DirectorMessageId {
        DirectorMessageId(Uuid::from_u128(7))
    }

    fn place() -> Stamp {
        Stamp {
            seq: 12,
            by: MachineId(Uuid::from_u128(1)),
        }
    }

    pub(crate) fn action(state: DirectorActionState) -> DirectorAction {
        DirectorAction {
            message: message(),
            reply: place(),
            index: 3,
            at: "2026-12-31T10:00:00.000Z".into(),
            act: DirectorAct::Retry { run: run() },
            before: None,
            releases: Vec::new(),
            result: None,
            state,
            council: None,
        }
    }

    fn comment() -> DirectorAct {
        DirectorAct::Comment {
            repo: "original-solutions/foundry".into(),
            issue: 12.into(),
            text: "Keep the old name.".into(),
        }
    }

    fn close(reason: CloseReason, other: Option<&str>, why: Option<&str>) -> DirectorAct {
        DirectorAct::Close {
            repo: "original-solutions/foundry".into(),
            issue: 12.into(),
            reason,
            other: other.map(Into::into),
            why: why.map(Into::into),
        }
    }

    #[test]
    fn a_comment_a_close_a_message_and_a_note_need_a_newer_link_than_the_first_five_actions() {
        let since = |act| {
            FactoryBody::DirectorAction(DirectorAction {
                act,
                ..action(DirectorActionState::Asked)
            })
            .since()
        };
        assert_eq!(since(comment()), DIRECTOR_COMMENTS_SINCE);
        assert_eq!(
            since(close(CloseReason::NotNeeded, None, Some("Gone."))),
            DIRECTOR_COMMENTS_SINCE
        );
        let note = DirectorAct::QueueNote {
            repo: "original-solutions/foundry".into(),
            note: "#12 first".into(),
        };
        assert_eq!(since(note), QUEUE_NOTE_SINCE);
        let message = DirectorAct::Message {
            session: SessionId(Uuid::from_u128(70)),
            text: "Is the branch done?".into(),
            answer: true,
        };
        assert_eq!(since(message), DIRECTOR_MESSAGE_SINCE);
        assert_eq!(since(DirectorAct::Stop { run: run() }), DIRECTOR_ACTS_SINCE);
    }

    #[test]
    fn a_close_says_what_it_released_and_a_record_without_it_still_parses() {
        let plain = DirectorAction {
            act: close(CloseReason::NotNeeded, None, Some("Gone.")),
            ..action(DirectorActionState::Done)
        };
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("releases").is_none());
        assert_eq!(
            serde_json::from_value::<DirectorAction>(json).unwrap(),
            plain
        );
        assert_round_trip(&DirectorAction {
            releases: vec!["original-solutions/foundry#14".into()],
            ..plain
        });
    }

    #[test]
    fn a_close_reason_a_later_build_adds_is_read_as_other() {
        let read: DirectorAct = serde_json::from_value(json!({
            "do": "close", "repo": "o/r", "issue": 1, "reason": "stale"
        }))
        .unwrap();
        assert!(matches!(
            read,
            DirectorAct::Close {
                reason: CloseReason::Other,
                ..
            }
        ));
    }

    #[test]
    fn each_action_is_written_by_its_word() {
        for (act, json) in [
            (
                DirectorAct::Retry { run: run() },
                json!({"do": "retry", "run": run()}),
            ),
            (
                DirectorAct::Resume {
                    run: run(),
                    message: Some("Go on.".into()),
                },
                json!({"do": "resume", "run": run(), "message": "Go on."}),
            ),
            (
                DirectorAct::Answer {
                    run: run(),
                    text: Some("Use the second.".into()),
                    answers: Vec::new(),
                },
                json!({"do": "answer", "run": run(), "text": "Use the second."}),
            ),
            (
                DirectorAct::Answer {
                    run: run(),
                    text: None,
                    answers: vec![GivenAnswer {
                        id: "f3".into(),
                        kind: AnswerKind::Fix,
                        text: "Fix it.".into(),
                    }],
                },
                json!({"do": "answer", "run": run(), "answers": [{"id": "f3", "kind": "fix", "text": "Fix it."}]}),
            ),
            (
                DirectorAct::Stop { run: run() },
                json!({"do": "stop", "run": run()}),
            ),
            (
                DirectorAct::Label {
                    repo: "original-solutions/foundry".into(),
                    issue: 12.into(),
                    label: "factory:ready".into(),
                },
                json!({"do": "label", "repo": "original-solutions/foundry", "issue": 12, "label": "factory:ready"}),
            ),
            (
                comment(),
                json!({"do": "comment", "repo": "original-solutions/foundry", "issue": 12, "text": "Keep the old name."}),
            ),
            (
                close(
                    CloseReason::Duplicate,
                    Some("original-solutions/foundry#9"),
                    None,
                ),
                json!({"do": "close", "repo": "original-solutions/foundry", "issue": 12, "reason": "duplicate", "other": "original-solutions/foundry#9"}),
            ),
            (
                close(
                    CloseReason::Replaced,
                    Some("original-solutions/foundry#9"),
                    None,
                ),
                json!({"do": "close", "repo": "original-solutions/foundry", "issue": 12, "reason": "replaced", "other": "original-solutions/foundry#9"}),
            ),
            (
                close(CloseReason::NotNeeded, None, Some("The page is gone.")),
                json!({"do": "close", "repo": "original-solutions/foundry", "issue": 12, "reason": "not_needed", "why": "The page is gone."}),
            ),
            (
                DirectorAct::QueueNote {
                    repo: "original-solutions/foundry".into(),
                    note: "#12 first.".into(),
                },
                json!({"do": "queue_note", "repo": "original-solutions/foundry", "note": "#12 first."}),
            ),
            (
                DirectorAct::NotTaken {
                    name: "merge".into(),
                    reason: "no".into(),
                },
                json!({"do": "not_taken", "name": "merge", "reason": "no"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&act).unwrap(), json);
            assert_round_trip(&act);
        }
    }

    #[test]
    fn an_action_record_is_keyed_by_its_replys_place_its_index_and_its_writer() {
        let owner = MachineId(Uuid::from_u128(2));
        let record = FactoryRecord {
            owner,
            version: 4,
            body: FactoryBody::DirectorAction(action(DirectorActionState::Asked)),
        };
        assert_eq!(record.key().kind, "director_action");
        assert_eq!(
            record.key().id,
            format!("{}/00003/{owner}", place_key(&place()))
        );
        assert_eq!(record.body.since(), DIRECTOR_ACTS_SINCE);
        assert_eq!(record.body.place(), None);
        assert_round_trip(&record);
    }

    #[test]
    fn an_action_ends_done_refused_or_unknown() {
        for (state, ended) in [
            (DirectorActionState::Asked, false),
            (DirectorActionState::Done, true),
            (DirectorActionState::Refused { reason: "a".into() }, true),
            (DirectorActionState::Unknown { reason: "b".into() }, true),
            (DirectorActionState::Later, true),
        ] {
            assert_eq!(state.ended(), ended, "{state:?}");
            if state != DirectorActionState::Later {
                assert_round_trip(&action(state));
            }
        }
    }

    #[test]
    fn an_action_kind_and_a_state_a_later_build_adds_are_read_as_unknown() {
        let mut json = serde_json::to_value(FactoryRecord {
            owner: MachineId(Uuid::from_u128(1)),
            version: 4,
            body: FactoryBody::DirectorAction(action(DirectorActionState::Done)),
        })
        .unwrap();
        json["body"]["act"] = json!({"do": "ponder", "pr": 4});
        json["body"]["state"] = json!("pondering");
        let read: FactoryRecord = serde_json::from_value(json).unwrap();
        let FactoryBody::DirectorAction(read) = read.body else {
            panic!("an action");
        };
        assert_eq!(read.act, DirectorAct::Unknown);
        assert_eq!(read.state, DirectorActionState::Later);
    }

    #[test]
    fn a_reply_carries_its_actions_and_one_written_before_them_still_parses() {
        let plain = DirectorReply {
            message: message(),
            place: place(),
            at: "2026-12-31T10:00:00.000Z".into(),
            answer: DirectorAnswer::Answered {
                text: "Yes.".into(),
            },
            work: None,
            actions: Vec::new(),
            left: 0,
            follow_up: false,
            decision: None,
        };
        let json = serde_json::to_value(&plain).unwrap();
        for field in ["actions", "left", "follow_up"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        assert_round_trip(&plain);
        assert_round_trip(&DirectorReply {
            actions: vec![DirectorAct::Stop { run: run() }],
            left: 2,
            follow_up: true,
            ..plain.clone()
        });
        let mut later = json;
        later["actions"] = json!([{"do": "ponder", "pr": 4}]);
        let read: DirectorReply = serde_json::from_value(later).unwrap();
        assert_eq!(read.actions, [DirectorAct::Unknown]);
    }
}

#[cfg(test)]
mod director_message {
    use serde_json::json;

    use super::director_acts::action;
    use super::*;
    use crate::assert_round_trip;

    fn message(answer: bool) -> DirectorAct {
        DirectorAct::Message {
            session: SessionId(Uuid::from_u128(5)),
            text: "What is left?".into(),
            answer,
        }
    }

    #[test]
    fn a_message_names_its_session_its_text_and_whether_the_answer_was_asked_for() {
        let session = SessionId(Uuid::from_u128(5));
        for (act, json) in [
            (
                message(false),
                json!({"do": "message", "session": session, "text": "What is left?"}),
            ),
            (
                message(true),
                json!({"do": "message", "session": session, "text": "What is left?", "answer": true}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&act).unwrap(), json);
            assert_round_trip(&act);
        }
    }

    #[test]
    fn an_action_carries_the_answer_it_brought_back_and_one_without_still_parses() {
        let plain = action(DirectorActionState::Done);
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("answer").is_none(), "{json}");
        assert_round_trip(&plain);
        let answered = DirectorAction {
            act: message(true),
            result: Some("Two tests.".into()),
            ..plain
        };
        assert_eq!(
            serde_json::to_value(&answered).unwrap()["result"],
            "Two tests."
        );
        assert_round_trip(&answered);
    }
}

#[cfg(test)]
mod council_question {
    use serde_json::json;

    use super::director_acts::action;
    use super::*;
    use crate::assert_round_trip;
    use crate::factory::FactoryBody;
    use crate::messages::COUNCIL_ASK_SINCE;

    fn question() -> DirectorAct {
        DirectorAct::Council {
            question: "Keep the old column?".into(),
            choices: vec!["Keep it".into(), "Drop it".into()],
            leaning: 2,
            why: "Nothing reads it.".into(),
            issues: vec![DirectorIssue {
                repo: "acme/app".into(),
                issue: 12.into(),
            }],
            runs: vec![RunId::new("acme/app", 12, 1).unwrap()],
            commit: None,
        }
    }

    fn vote(choice: Option<u32>) -> CouncilVote {
        CouncilVote {
            member: "Opus".into(),
            provider: Provider::Claude,
            model: "opus".into(),
            choice,
            why: "It is unused.".into(),
        }
    }

    #[test]
    fn a_question_names_its_choices_its_leaning_and_what_it_is_about() {
        let json = json!({
            "do": "council",
            "question": "Keep the old column?",
            "choices": ["Keep it", "Drop it"],
            "leaning": 2,
            "why": "Nothing reads it.",
            "issues": [{"repo": "acme/app", "issue": 12}],
            "runs": [RunId::new("acme/app", 12, 1).unwrap()],
        });
        assert_eq!(serde_json::to_value(question()).unwrap(), json);
        assert_round_trip(&question());
    }

    #[test]
    fn a_question_needs_the_council_ask_protocol() {
        let record = FactoryBody::DirectorAction(DirectorAction {
            act: question(),
            ..action(DirectorActionState::Asked)
        });
        assert_eq!(record.since(), COUNCIL_ASK_SINCE);
    }

    #[test]
    fn an_action_keeps_each_vote_and_one_without_a_council_still_parses() {
        let plain = action(DirectorActionState::Done);
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("council").is_none(), "{json}");
        let asked = DirectorAction {
            act: question(),
            council: Some(CouncilAsked {
                turn_at: Some("2027-01-02T09:00:00.000Z".into()),
                given_at: Some("2027-01-02T09:01:00.000Z".into()),
                given_back: 0,
                machine: Some(MachineId(Uuid::from_u128(3))),
                votes: vec![vote(Some(2)), vote(None)],
                decided: None,
            }),
            ..plain
        };
        let json = serde_json::to_value(&asked).unwrap();
        assert_eq!(json["council"]["votes"][0]["choice"], 2);
        assert!(json["council"]["votes"][1].get("choice").is_none());
        assert!(json["council"].get("decided").is_none());
        assert!(json["council"].get("given_back").is_none());
        assert_round_trip(&asked);
    }

    #[test]
    fn a_reply_says_which_decision_it_carries_out() {
        let plain = DirectorReply {
            message: DirectorMessageId(Uuid::from_u128(5)),
            place: Stamp {
                seq: 9,
                by: MachineId(Uuid::from_u128(1)),
            },
            at: "2027-01-02T09:00:00.000Z".into(),
            answer: DirectorAnswer::Answered { text: "Ok.".into() },
            work: None,
            actions: Vec::new(),
            left: 0,
            follow_up: false,
            decision: None,
        };
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("decision").is_none(), "{json}");
        assert_round_trip(&plain);
        assert_round_trip(&DirectorReply {
            decision: Some(CouncilPlace {
                reply: plain.place,
                index: 3,
            }),
            ..plain
        });
    }
}

#[cfg(test)]
mod ruling_council {
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::assert_round_trip;
    use crate::factory::FactoryBody;
    use crate::messages::{COUNCIL_ASK_SINCE, DIRECTOR_THREAD_SINCE, RULING_COUNCIL_SINCE};

    fn question(commit: Option<&str>) -> DirectorAct {
        DirectorAct::Council {
            question: "Does finding ab-12 stand?".into(),
            choices: vec!["The finding stands".into(), "The finding is wrong".into()],
            leaning: 0,
            why: String::new(),
            issues: Vec::new(),
            runs: Vec::new(),
            commit: commit.map(str::to_owned),
        }
    }

    fn saved(actions: Vec<DirectorAct>) -> DirectorEvent {
        DirectorEvent {
            place: Stamp {
                seq: 10,
                by: MachineId(Uuid::from_u128(1)),
            },
            at: "2027-01-02T10:00:00.000Z".into(),
            project: None,
            issue: None,
            run: None,
            event: DirectorEventKind::RulingSaved,
            text: "ab-12: unsure".into(),
            work: None,
            actions,
        }
    }

    #[test]
    fn a_ruling_carries_the_questions_it_asks_and_one_without_any_is_written_as_before() {
        let bare = serde_json::to_value(saved(Vec::new())).unwrap();
        assert!(bare.get("actions").is_none(), "{bare}");
        assert_eq!(
            serde_json::from_value::<DirectorEvent>(bare)
                .unwrap()
                .actions,
            Vec::new()
        );
        let asks = saved(vec![question(Some("c0ffee"))]);
        assert_round_trip(&asks);
        let json = serde_json::to_value(&asks).unwrap();
        assert_eq!(json["actions"][0]["do"], json!("council"));
        assert_eq!(json["actions"][0]["commit"], json!("c0ffee"));
    }

    #[test]
    fn only_an_event_that_asks_needs_the_ruling_council_protocol() {
        let since = |actions| FactoryBody::DirectorEvent(saved(actions)).since();
        assert_eq!(since(Vec::new()), DIRECTOR_THREAD_SINCE);
        assert_eq!(since(vec![question(None)]), RULING_COUNCIL_SINCE);
    }

    #[test]
    fn only_a_question_at_a_commit_needs_the_ruling_council_protocol() {
        assert_eq!(question(None).since(), COUNCIL_ASK_SINCE);
        assert_eq!(question(Some("c0ffee")).since(), RULING_COUNCIL_SINCE);
    }
}
