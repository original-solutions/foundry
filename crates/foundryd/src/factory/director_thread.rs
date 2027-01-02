use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use foundry_proto::director_thread::{
    CouncilPlace, DirectorAct, DirectorAction, DirectorAnswer, DirectorEvent, DirectorEventKind,
    DirectorMessage, DirectorMessageId, DirectorQuote, DirectorReply, DirectorSummary,
    DirectorWork, ProposedLearning, in_thread_order,
};
use foundry_proto::factory::{FactoryBody, IssueKey, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::Stamp;

use crate::factory::ledger::{Hide, WallClock, format_ts};
use crate::lock::lock;
use crate::store::{Applied, Store, StoreError};

use self::acts::Due;

pub mod acts;
pub mod asking;
pub mod body;
pub mod conversation;
pub mod hand_off;
pub mod message;
pub mod press;
pub mod question;
pub mod sessions;
pub mod sight;
pub mod tokens;

pub(crate) fn settles_before(reply: &DirectorReply, held: &DirectorReply) -> bool {
    let answered = |reply: &DirectorReply| matches!(reply.answer, DirectorAnswer::Answered { .. });
    match (answered(reply), answered(held)) {
        (true, false) => true,
        (false, true) => false,
        _ => in_thread_order(&reply.place, &held.place).is_lt(),
    }
}

pub(crate) fn settled(entries: Vec<FactoryBody>) -> Vec<FactoryBody> {
    let mut kept: HashMap<Due, DirectorReply> = HashMap::new();
    for body in &entries {
        if let FactoryBody::DirectorReply(reply) = body {
            let better = kept
                .get(&Due::of(reply))
                .is_none_or(|held| settles_before(reply, held));
            if better {
                kept.insert(Due::of(reply), reply.clone());
            }
        }
    }
    entries
        .into_iter()
        .filter(|body| match body {
            FactoryBody::DirectorReply(reply) => kept.get(&Due::of(reply)) == Some(reply),
            _ => true,
        })
        .collect()
}

fn replies_in_order(entries: Vec<FactoryBody>) -> Vec<DirectorReply> {
    let mut replies: Vec<_> = settled(entries)
        .into_iter()
        .filter_map(|body| match body {
            FactoryBody::DirectorReply(reply) => Some(reply),
            _ => None,
        })
        .collect();
    replies.sort_by(|a, b| in_thread_order(&a.place, &b.place));
    replies
}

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
    pub issue: Option<IssueKey>,
    pub run: Option<RunId>,
    pub event: DirectorEventKind,
    pub text: String,
    pub work: Option<DirectorWork>,
    pub actions: Vec<DirectorAct>,
}

#[derive(Clone, Debug, Default)]
pub struct Acted {
    pub actions: Vec<DirectorAct>,
    pub left: u32,
    pub follow_up: bool,
    pub decision: Option<CouncilPlace>,
}

#[derive(Clone)]
pub struct DirectorThread {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    hide: Hide,
    wall: WallClock,
}

pub struct EventActs {
    pub acts: Vec<(DirectorAct, Option<DirectorAction>)>,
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

    pub fn asked_by(&self, run: &RunId) -> Result<Option<EventActs>, StoreError> {
        let (thread, actions) = {
            let store = self.lock();
            (store.director_thread()?, store.director_actions()?)
        };
        let results = acts::Results::of(actions);
        Ok(thread
            .into_iter()
            .filter_map(|entry| match entry {
                FactoryBody::DirectorEvent(event)
                    if event.event == DirectorEventKind::RulingSaved
                        && event.run.as_ref() == Some(run) =>
                {
                    Some(event)
                }
                _ => None,
            })
            .max_by_key(|event| event.place)
            .map(|event| EventActs {
                acts: (0..)
                    .zip(event.actions)
                    .map(|(index, act)| {
                        let held = results.held_at(&event.place, index).cloned();
                        (act, held)
                    })
                    .collect(),
            }))
    }

    pub fn entry(&self, happened: Happened) -> impl FnOnce(Stamp) -> FactoryBody + use<> {
        let event = self.prepared(happened);
        move |place| FactoryBody::DirectorEvent(event(place))
    }

    fn prepared(&self, happened: Happened) -> impl FnOnce(Stamp) -> DirectorEvent + use<> {
        let Happened {
            project,
            issue,
            run,
            event,
            text,
            work,
            actions,
        } = happened;
        let actions = actions
            .into_iter()
            .map(|act| acts::hidden(act, &*self.hide))
            .collect();
        let event = match event {
            DirectorEventKind::ConversationRebuilt { reason } => {
                DirectorEventKind::ConversationRebuilt {
                    reason: self.hidden(&reason),
                }
            }
            other => other,
        };
        let text = self.hidden(&text);
        let work = self.hidden_work(work);
        let at = format_ts((self.wall)());
        move |place| DirectorEvent {
            place,
            at,
            project,
            issue,
            run,
            event,
            text,
            work,
            actions,
        }
    }

    pub fn event(&self, happened: Happened) -> Result<DirectorEvent, DirectorThreadError> {
        self.write(self.prepared(happened), FactoryBody::DirectorEvent)
    }

    pub fn message(
        &self,
        id: DirectorMessageId,
        text: &str,
    ) -> Result<DirectorMessage, DirectorThreadError> {
        let text = self.hidden(text);
        let at = format_ts((self.wall)());
        self.write(
            |place| DirectorMessage {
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
        work: Option<DirectorWork>,
    ) -> Result<DirectorReply, DirectorThreadError> {
        self.reply_with(message, answer, work, Acted::default())
    }

    pub fn reply_with(
        &self,
        message: DirectorMessageId,
        answer: DirectorAnswer,
        work: Option<DirectorWork>,
        acted: Acted,
    ) -> Result<DirectorReply, DirectorThreadError> {
        let Acted {
            actions,
            left,
            follow_up,
            decision,
        } = acted;
        let actions = actions
            .into_iter()
            .map(|act| acts::hidden(act, &*self.hide))
            .collect();
        let answer = match answer {
            DirectorAnswer::Answered { text } => DirectorAnswer::Answered {
                text: self.hidden(&text),
            },
            DirectorAnswer::Failed { reason } => DirectorAnswer::Failed {
                reason: self.hidden(&reason),
            },
            DirectorAnswer::Unknown => DirectorAnswer::Unknown,
        };
        let work = self.hidden_work(work);
        let at = format_ts((self.wall)());
        self.write(
            |place| DirectorReply {
                message,
                place,
                at,
                answer,
                work,
                actions,
                left,
                follow_up,
                decision,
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
        let at = format_ts((self.wall)());
        self.write(
            |place| DirectorSummary {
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
        entry: impl FnOnce(Stamp) -> T,
        body: impl FnOnce(T) -> FactoryBody,
    ) -> Result<T, DirectorThreadError> {
        let mut written = None;
        let (_, applied) = self.lock().write_thread_entry(self.me, |place| {
            let entry = entry(place);
            written = Some(entry.clone());
            body(entry)
        })?;
        match (applied, written) {
            (Applied::Stored, Some(entry)) => Ok(entry),
            (applied, _) => Err(DirectorThreadError::NotStored { applied }),
        }
    }

    fn hidden_work(&self, work: Option<DirectorWork>) -> Option<DirectorWork> {
        work.map(|work| DirectorWork {
            transcript: self.hidden(&work.transcript),
            ..work
        })
    }

    fn hidden(&self, text: &str) -> String {
        (self.hide)(text)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::{Arc, Mutex};

    use foundry_proto::director_thread::{
        DirectorAct, DirectorAnswer, DirectorEventKind, DirectorMessageId, DirectorQuote,
        DirectorWork, ProposedLearning,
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
            issue: Some(1991.into()),
            run: Some(RunId::new("acme/app", 1991, 1).unwrap()),
            event: DirectorEventKind::DraftMade,
            text: text.into(),
            work: None,
            actions: Vec::new(),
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
        assert_eq!(event.issue, Some(1991.into()));
        assert_eq!(event.run, Some(RunId::new("acme/app", 1991, 1).unwrap()));
        assert_eq!(event.event, DirectorEventKind::DraftMade);
        assert_eq!(event.text, "Use the lease generation.");
        assert_eq!(event.work, Some(work));
        assert_eq!(thread.read().unwrap(), [FactoryBody::DirectorEvent(event)]);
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
        let work = DirectorWork {
            machine: machine(2),
            transcript: format!("/tmp/{SECRET}.jsonl"),
            turn: None,
        };
        let event = thread
            .event(Happened {
                work: Some(work.clone()),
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
            .reply(
                message,
                DirectorAnswer::Answered { text: leak.clone() },
                Some(work),
            )
            .unwrap();
        thread
            .reply(
                message,
                DirectorAnswer::Failed {
                    reason: leak.clone(),
                },
                None,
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
                vec![],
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
    fn a_known_secret_is_hidden_in_a_question_an_event_asks_the_council() {
        let (_dir, store) = open_store();
        let thread =
            DirectorThread::new(store.clone(), machine(1), hiding(SECRET), ticking(T0, 1000));
        let leak = format!("the token is {SECRET}");
        thread
            .event(Happened {
                actions: vec![DirectorAct::Council {
                    question: leak.clone(),
                    choices: vec![leak.clone(), leak.clone()],
                    leaning: 0,
                    why: leak,
                    issues: vec![],
                    runs: vec![],
                    commit: None,
                }],
                ..made("ruled")
            })
            .unwrap();

        let stored = serde_json::to_string(&thread.read().unwrap()).unwrap();
        assert!(stored.contains("the token is "), "{stored}");
        assert!(!stored.contains(SECRET), "{stored}");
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
        let work = DirectorWork {
            machine: machine(2),
            transcript: "/home/tom/.claude/projects/a/b.jsonl".into(),
            turn: Some(id),
        };
        let reply = thread
            .reply(id, answer.clone(), Some(work.clone()))
            .unwrap();
        let covers = vec![Stamp {
            seq: 1,
            by: machine(2),
        }];
        let summary = thread
            .summary("One draft.", vec![], covers.clone())
            .unwrap();
        assert_eq!((message.id, message.text.as_str()), (id, "Why?"));
        assert_eq!((reply.message, &reply.answer), (id, &answer));
        assert_eq!(reply.work, Some(work));
        assert_eq!(summary.covers, covers);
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
