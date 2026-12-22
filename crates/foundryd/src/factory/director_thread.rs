use std::sync::{Arc, Mutex, PoisonError};

use foundry_proto::director_thread::{
    DirectorAnswer, DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId,
    DirectorQuote, DirectorReply, DirectorSummary, DirectorWork, ProposedLearning,
};
use foundry_proto::factory::{FactoryBody, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::Stamp;

use crate::factory::ledger::{Hide, WallClock, format_ts};
use crate::store::{Applied, Store, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum DirectorThreadError {
    #[error("the Director thread's entry was not stored: {applied:?}")]
    NotStored { applied: Applied },
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Clone, Debug)]
pub struct Happened {
    pub project: Option<ProjectId>,
    pub issue: Option<u64>,
    pub run: Option<RunId>,
    pub event: DirectorEventKind,
    pub text: String,
    pub work: Option<DirectorWork>,
}

#[derive(Clone)]
pub struct DirectorThread {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    hide: Hide,
    wall: WallClock,
}

impl DirectorThread {
    pub fn new(store: Arc<Mutex<Store>>, me: MachineId, hide: Hide, wall: WallClock) -> Self {
        Self {
            store,
            me,
            hide,
            wall,
        }
    }

    pub fn read(&self) -> Result<Vec<FactoryBody>, StoreError> {
        self.lock().director_thread()
    }

    pub fn ruling_ended(&self, run: &RunId) -> Result<bool, StoreError> {
        let newest = self
            .read()?
            .into_iter()
            .rev()
            .filter_map(|body| match body {
                FactoryBody::DirectorEvent(event) if event.run.as_ref() == Some(run) => {
                    Some(event.event)
                }
                _ => None,
            })
            .find(|event| {
                matches!(
                    event,
                    DirectorEventKind::RulingAsked
                        | DirectorEventKind::RulingSaved
                        | DirectorEventKind::RulingEnded { .. }
                )
            });
        Ok(matches!(
            newest,
            Some(DirectorEventKind::RulingEnded { .. })
        ))
    }

    pub fn event(&self, happened: Happened) -> Result<DirectorEvent, DirectorThreadError> {
        let Happened {
            project,
            issue,
            run,
            event,
            text,
            work,
        } = happened;
        let event = match event {
            DirectorEventKind::ConversationRebuilt { reason } => {
                DirectorEventKind::ConversationRebuilt {
                    reason: self.hidden(&reason),
                }
            }
            other => other,
        };
        let text = self.hidden(&text);
        let work = work.map(|work| DirectorWork {
            transcript: self.hidden(&work.transcript),
            ..work
        });
        self.write(
            |place, at| DirectorEvent {
                place,
                at,
                project,
                issue,
                run,
                event,
                text,
                work,
            },
            FactoryBody::DirectorEvent,
        )
    }

    pub fn tell(&self, happened: Happened) {
        if let Err(error) = self.event(happened) {
            tracing::warn!("factory: the Director thread's event was not written: {error}");
        }
    }

    pub fn message(
        &self,
        id: DirectorMessageId,
        text: &str,
    ) -> Result<DirectorMessage, DirectorThreadError> {
        let text = self.hidden(text);
        self.write(
            |place, at| DirectorMessage {
                id,
                place,
                at,
                text,
            },
            FactoryBody::DirectorMessage,
        )
    }

    pub fn reply(
        &self,
        message: DirectorMessageId,
        answer: DirectorAnswer,
    ) -> Result<DirectorReply, DirectorThreadError> {
        let answer = match answer {
            DirectorAnswer::Answered { text } => DirectorAnswer::Answered {
                text: self.hidden(&text),
            },
            DirectorAnswer::Failed { reason } => DirectorAnswer::Failed {
                reason: self.hidden(&reason),
            },
            DirectorAnswer::Unknown => DirectorAnswer::Unknown,
        };
        self.write(
            |place, at| DirectorReply {
                message,
                place,
                at,
                answer,
            },
            FactoryBody::DirectorReply,
        )
    }

    pub fn summary(
        &self,
        text: &str,
        learnings: Vec<ProposedLearning>,
        covers: Vec<Stamp>,
    ) -> Result<DirectorSummary, DirectorThreadError> {
        let text = self.hidden(text);
        let learnings = learnings
            .into_iter()
            .map(|learning| ProposedLearning {
                project: learning.project,
                text: self.hidden(&learning.text),
                quotes: learning
                    .quotes
                    .into_iter()
                    .map(|quote| DirectorQuote {
                        event: quote.event,
                        text: self.hidden(&quote.text),
                    })
                    .collect(),
            })
            .collect();
        self.write(
            |place, at| DirectorSummary {
                place,
                at,
                text,
                learnings,
                covers,
            },
            FactoryBody::DirectorSummary,
        )
    }

    fn write<T: Clone>(
        &self,
        entry: impl FnOnce(Stamp, String) -> T,
        body: impl FnOnce(T) -> FactoryBody,
    ) -> Result<T, DirectorThreadError> {
        let at = format_ts((self.wall)());
        let mut written = None;
        let (_, applied) = self.lock().write_thread_entry(self.me, |place| {
            let entry = entry(place, at);
            written = Some(entry.clone());
            body(entry)
        })?;
        match (applied, written) {
            (Applied::Stored, Some(entry)) => Ok(entry),
            (applied, _) => Err(DirectorThreadError::NotStored { applied }),
        }
    }

    fn hidden(&self, text: &str) -> String {
        (self.hide)(text)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use foundry_proto::director_thread::{
        DirectorAnswer, DirectorEventKind, DirectorMessageId, DirectorQuote, DirectorWork,
        ProposedLearning,
    };
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunId};
    use foundry_proto::ids::{MachineId, ProjectId};
    use foundry_proto::settings::Stamp;
    use uuid::Uuid;

    use super::{DirectorThread, Happened};
    use crate::factory::ledger::testing::{T0, hiding, open_store, shown, ticking};
    use crate::store::{Applied, Store};

    const SECRET: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";

    fn machine(id: u128) -> MachineId {
        MachineId(Uuid::from_u128(id))
    }

    fn project() -> ProjectId {
        ProjectId(Uuid::from_u128(9))
    }

    fn writer(store: &Arc<Mutex<Store>>, me: MachineId) -> DirectorThread {
        DirectorThread::new(store.clone(), me, shown(), ticking(T0, 1000))
    }

    fn made(text: &str) -> Happened {
        Happened {
            project: Some(project()),
            issue: Some(1991),
            run: Some(RunId::new("acme/app", 1991, 1).unwrap()),
            event: DirectorEventKind::DraftMade,
            text: text.into(),
            work: None,
        }
    }

    fn texts(thread: &DirectorThread) -> Vec<(u64, MachineId, String)> {
        thread
            .read()
            .unwrap()
            .into_iter()
            .map(|entry| match entry {
                FactoryBody::DirectorEvent(event) => (event.place.seq, event.place.by, event.text),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn hand_over(from: &Arc<Mutex<Store>>, owner: MachineId, to: &Arc<Mutex<Store>>) {
        let records: Vec<FactoryRecord> = from
            .lock()
            .unwrap()
            .factory_since(owner, 0, usize::MAX)
            .unwrap();
        for record in records {
            assert_eq!(
                to.lock().unwrap().apply_factory(&record, owner).unwrap(),
                Applied::Stored
            );
        }
    }

    #[test]
    fn an_event_is_stored_with_its_place_its_time_and_a_copy_of_its_text() {
        let (_dir, store) = open_store();
        let me = machine(1);
        let thread = writer(&store, me);
        let work = DirectorWork {
            machine: machine(2),
            transcript: "/home/tom/.claude/projects/a/b.jsonl".into(),
            turn: None,
        };
        let event = thread
            .event(Happened {
                work: Some(work.clone()),
                ..made("Use the lease generation.")
            })
            .unwrap();
        assert_eq!(event.place, Stamp { seq: 1, by: me });
        assert_eq!(event.at, "2026-10-04T10:13:16.123Z");
        assert_eq!(event.project, Some(project()));
        assert_eq!(event.issue, Some(1991));
        assert_eq!(event.run, Some(RunId::new("acme/app", 1991, 1).unwrap()));
        assert_eq!(event.event, DirectorEventKind::DraftMade);
        assert_eq!(event.text, "Use the lease generation.");
        assert_eq!(event.work, Some(work));
        assert_eq!(thread.read().unwrap(), [FactoryBody::DirectorEvent(event)]);
    }

    #[test]
    fn a_ruling_asked_again_after_it_ended_has_not_ended_and_another_runs_end_is_not_its_own() {
        let (_dir, store) = open_store();
        let thread = writer(&store, machine(1));
        let run = RunId::new("acme/app", 1991, 1).unwrap();
        let other = RunId::new("acme/app", 1991, 2).unwrap();
        let ended = || DirectorEventKind::RulingEnded { answer: None };
        for (event, is_ended) in [
            (DirectorEventKind::RulingAsked, false),
            (ended(), true),
            (DirectorEventKind::DraftMade, true),
            (DirectorEventKind::RulingAsked, false),
            (ended(), true),
        ] {
            thread
                .event(Happened {
                    event: event.clone(),
                    ..made("f1")
                })
                .unwrap();
            assert_eq!(thread.ruling_ended(&run).unwrap(), is_ended, "{event:?}");
            assert!(!thread.ruling_ended(&other).unwrap());
        }
    }

    #[test]
    fn two_coordinators_in_a_split_keep_every_event_in_one_order_and_renumber_none() {
        let (_a_dir, a_store) = open_store();
        let (_b_dir, b_store) = open_store();
        let (a, b) = (machine(1), machine(2));
        let (on_a, on_b) = (writer(&a_store, a), writer(&b_store, b));
        on_a.event(made("before the split")).unwrap();
        hand_over(&a_store, a, &b_store);

        on_b.event(made("b first")).unwrap();
        on_a.event(made("a first")).unwrap();
        on_b.event(made("b second")).unwrap();
        on_b.event(made("b third")).unwrap();
        on_a.event(made("a second")).unwrap();

        let late = |from: &Arc<Mutex<Store>>, owner, after| {
            from.lock()
                .unwrap()
                .factory_since(owner, after, usize::MAX)
                .unwrap()
        };
        for record in late(&a_store, a, 1) {
            b_store.lock().unwrap().apply_factory(&record, a).unwrap();
        }
        for record in late(&b_store, b, 0) {
            a_store.lock().unwrap().apply_factory(&record, b).unwrap();
        }

        let joined = [
            (1, a, "before the split".to_owned()),
            (2, a, "a first".to_owned()),
            (2, b, "b first".to_owned()),
            (3, a, "a second".to_owned()),
            (3, b, "b second".to_owned()),
            (4, b, "b third".to_owned()),
        ];
        assert_eq!(texts(&on_a), joined);
        assert_eq!(texts(&on_b), joined);

        let next = on_a.event(made("after the join")).unwrap();
        assert_eq!(next.place, Stamp { seq: 5, by: a });
    }

    #[test]
    fn a_known_secret_is_hidden_in_every_text_the_thread_stores() {
        let (_dir, store) = open_store();
        let thread =
            DirectorThread::new(store.clone(), machine(1), hiding(SECRET), ticking(T0, 1000));
        let leak = format!("the token is {SECRET}");
        let message = DirectorMessageId(Uuid::from_u128(3));
        let event = thread
            .event(Happened {
                work: Some(DirectorWork {
                    machine: machine(2),
                    transcript: format!("/tmp/{SECRET}.jsonl"),
                    turn: None,
                }),
                ..made(&leak)
            })
            .unwrap();
        thread
            .event(Happened {
                event: DirectorEventKind::ConversationRebuilt {
                    reason: leak.clone(),
                },
                ..made("rebuilt")
            })
            .unwrap();
        thread.message(message, &leak).unwrap();
        thread
            .reply(message, DirectorAnswer::Answered { text: leak.clone() })
            .unwrap();
        thread
            .reply(
                message,
                DirectorAnswer::Failed {
                    reason: leak.clone(),
                },
            )
            .unwrap();
        thread
            .summary(
                &leak,
                vec![ProposedLearning {
                    project: project(),
                    text: leak.clone(),
                    quotes: vec![DirectorQuote {
                        event: event.place,
                        text: leak.clone(),
                    }],
                }],
                vec![event.place],
            )
            .unwrap();

        let stored = thread.read().unwrap();
        assert_eq!(stored.len(), 6);
        for body in stored {
            let json = serde_json::to_string(&body).unwrap();
            assert!(!json.contains(SECRET), "{json}");
        }
    }

    #[test]
    fn messages_replies_and_summaries_take_their_place_among_the_events() {
        let (_dir, store) = open_store();
        let me = machine(1);
        let thread = writer(&store, me);
        let id = DirectorMessageId(Uuid::from_u128(3));
        let event = thread.event(made("Use the lease generation.")).unwrap();
        let message = thread.message(id, "Why?").unwrap();
        let answer = DirectorAnswer::Answered {
            text: "It cannot be clicked twice.".into(),
        };
        let reply = thread.reply(id, answer.clone()).unwrap();
        let summary = thread
            .summary("One draft.", vec![], vec![event.place, message.place])
            .unwrap();
        assert_eq!((message.id, message.text.as_str()), (id, "Why?"));
        assert_eq!((reply.message, &reply.answer), (id, &answer));
        assert_eq!(summary.covers, [event.place, message.place]);
        assert_eq!(
            [event.place, message.place, reply.place, summary.place].map(|place| place.seq),
            [1, 2, 3, 4]
        );
        assert_eq!(
            thread.read().unwrap(),
            [
                FactoryBody::DirectorEvent(event),
                FactoryBody::DirectorMessage(message),
                FactoryBody::DirectorReply(reply),
                FactoryBody::DirectorSummary(summary),
            ]
        );
    }
}
