use std::sync::atomic::{AtomicU64, Ordering};

use foundry_proto::director_thread::{DirectorAnswer, DirectorMessageId, DirectorWork};
use foundry_proto::factory::FactoryBody;
use foundry_proto::ids::{ProjectId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Session, Terminal, Workspace};
use foundry_proto::state::{SessionState, TerminalState};
use tempfile::TempDir;
use uuid::Uuid;

use super::super::acts::{Acting, listed};
use super::super::sessions::FakeThreads;
use super::super::{Acted, DirectorThread};
use super::*;
use crate::factory::ledger::testing::{T0, hiding, open_store, shown, ticking};
use crate::store::Op;

const ME: u128 = 1;
const OTHER: u128 = 2;
const SECRET: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
const MINUTES: u64 = 60_000;

fn machine(id: u128) -> MachineId {
    MachineId(Uuid::from_u128(id))
}

fn session(id: u128) -> SessionId {
    SessionId(Uuid::from_u128(id))
}

fn read(read: MessageRead) -> Told {
    Told::Read(read)
}

fn waiting(reason: &str) -> Told {
    read(MessageRead::Waiting {
        reason: reason.into(),
    })
}

fn answered(text: &str) -> Told {
    read(MessageRead::Answered { text: text.into() })
}

fn refused(reason: &str) -> DirectorActionState {
    acts::refused(reason)
}

fn unknown(reason: &str) -> DirectorActionState {
    acts::unknown(reason)
}

fn item(to: SessionId, text: &str, answer: bool) -> String {
    serde_json::json!({"do": "message", "session": to, "text": text, "answer": answer}).to_string()
}

struct Rig {
    _dir: TempDir,
    id: MachineId,
    store: Arc<Mutex<Store>>,
    clock: Arc<AtomicU64>,
    threads: Arc<FakeThreads>,
    telling: Telling,
}

impl Rig {
    fn new() -> Self {
        Self::on(ME, shown())
    }

    fn on(id: u128, hide: Hide) -> Self {
        let (dir, store) = open_store();
        let clock = Arc::new(AtomicU64::new(T0));
        let rig = Self {
            _dir: dir,
            id: machine(id),
            telling: telling(id, &store, &clock, hide),
            store,
            clock,
            threads: Arc::default(),
        };
        rig.has_session(7);
        rig
    }

    fn put(&self, record: &AnyRecord) {
        self.store
            .lock()
            .unwrap()
            .apply(record, machine(OTHER))
            .unwrap();
    }

    fn has_session(&self, id: u128) {
        self.put(&AnyRecord::Session(Record {
            owner: machine(OTHER),
            version: u64::try_from(id).unwrap(),
            deleted: false,
            body: Session {
                id: session(id),
                state: SessionState::Working,
                ..Session::fixture()
            },
        }));
    }

    fn has_terminal(&self, id: u128, setup: bool) {
        let workspace = WorkspaceId(Uuid::from_u128(id + 100));
        let terminal = TerminalId(Uuid::from_u128(id));
        let version = u64::try_from(id).unwrap();
        self.put(&AnyRecord::Workspace(Record {
            owner: machine(OTHER),
            version: version * 10,
            deleted: false,
            body: Workspace {
                id: workspace,
                setup: setup.then_some(terminal),
                project: ProjectId(Uuid::from_u128(9)),
                name: "fix login".into(),
                branch: "fix-login".into(),
                base: "main".into(),
            },
        }));
        self.put(&AnyRecord::Terminal(Record {
            owner: machine(OTHER),
            version: version * 10 + 1,
            deleted: false,
            body: Terminal {
                id: terminal,
                workspace,
                state: TerminalState::Running,
                exit_code: None,
            },
        }));
    }

    fn asks(&self, n: u128, items: &[String]) {
        let id = DirectorMessageId(Uuid::from_u128(n));
        let thread = DirectorThread::new(self.store.clone(), self.id, shown(), ticking(T0, 1000));
        thread.message(id, "ask it").unwrap();
        let said = listed(&format!("On it.\n\n```actions\n[{}]\n```", items.join(",")));
        assert_eq!(said.actions.len(), items.len());
        thread
            .reply_with(
                id,
                DirectorAnswer::Answered { text: said.text },
                None::<DirectorWork>,
                Acted {
                    actions: said.actions,
                    left: said.left,
                    follow_up: false,
                    decision: None,
                },
            )
            .unwrap();
    }

    fn tick(&mut self) {
        self.telling.turn(&*self.threads).unwrap();
    }

    fn cannot_keep_what_it_hears(&mut self) {
        self.store.lock().unwrap().fail(Op::ApplyFactory, 1);
        self.telling.turn(&*self.threads).unwrap_err();
    }

    fn hears(&mut self, told: Told) {
        self.threads.on_message(told);
        self.tick();
    }

    fn pass(&self, ms: u64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    fn pause(&self, paused: bool) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.director.paused = paused;
        store.apply_settings(settings).unwrap();
    }

    fn records(&self) -> Vec<DirectorAction> {
        let actions = self.store.lock().unwrap().director_actions().unwrap();
        Results::of(actions).records().cloned().collect()
    }

    fn states(&self) -> Vec<DirectorActionState> {
        self.records().into_iter().map(|held| held.state).collect()
    }

    fn sends(&self) -> Vec<bool> {
        let told = self.threads.told_to();
        told.into_iter().map(|(_, ask)| ask.send).collect()
    }

    fn taken_over(&self) -> Rig {
        let next = Rig::on(3, shown());
        next.clock
            .store(self.clock.load(Ordering::SeqCst), Ordering::SeqCst);
        for owner in [self.id, next.id] {
            let held = self
                .store
                .lock()
                .unwrap()
                .factory_since(owner, 0, usize::MAX)
                .unwrap();
            for record in held {
                next.store
                    .lock()
                    .unwrap()
                    .apply_factory(&record, owner)
                    .unwrap();
            }
        }
        next
    }
}

fn telling(id: u128, store: &Arc<Mutex<Store>>, clock: &Arc<AtomicU64>, hide: Hide) -> Telling {
    let clock = clock.clone();
    let wall: WallClock = Arc::new(move || clock.load(Ordering::SeqCst));
    Telling::new(machine(id), store.clone(), hide, wall)
}

mod the_list {
    use super::*;

    fn not_taken(item: &str) -> String {
        let said = listed(&format!("On it.\n\n```actions\n[{item}]\n```"));
        match &said.actions[..] {
            [DirectorAct::NotTaken { reason, .. }] => reason.clone(),
            taken => panic!("{taken:?}"),
        }
    }

    #[test]
    fn a_message_is_read_and_asks_for_no_answer_unless_it_says_so() {
        let to = session(7);
        let text = format!(r#"[{{"do":"message","session":"{to}","text":"Rebase it."}}]"#);
        let said = listed(&format!("On it.\n\n```actions\n{text}\n```"));
        assert_eq!(
            said.actions,
            [DirectorAct::Message {
                session: to,
                text: "Rebase it.".into(),
                answer: false,
            }]
        );
    }

    #[test]
    fn a_message_with_no_text_or_too_much_is_not_taken() {
        assert_eq!(
            not_taken(&item(session(7), "  \n", false)),
            "A message needs text."
        );
        let long = "é".repeat(MESSAGE_LIMIT + 1);
        assert_eq!(
            not_taken(&item(session(7), &long, false)),
            "A message holds at most 4000 characters."
        );
        assert_eq!(
            not_taken(&item(session(7), "settle f3: fine", false)),
            acts::NEVER_SETTLES
        );
        let fits = item(session(7), &"é".repeat(MESSAGE_LIMIT), false);
        let said = listed(&format!("On it.\n\n```actions\n[{fits}]\n```"));
        assert_eq!(said.actions.len(), 1);
    }
}

mod told {
    use super::*;

    #[test]
    fn a_message_goes_to_the_machine_that_runs_the_session_under_a_key_of_its_own() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(read(MessageRead::Sent));
        let place = rig.records()[0].reply;
        assert_eq!(
            rig.threads.told_to(),
            [(
                machine(OTHER),
                MessageAsk {
                    key: key(&place, 0),
                    session: session(7),
                    text: "Rebase it.".into(),
                    answer: false,
                    send: true,
                }
            )]
        );
        assert_eq!(rig.states(), [DirectorActionState::Done]);
        assert_eq!(rig.records()[0].result, None);
        rig.tick();
        assert_eq!(rig.threads.told_to().len(), 1);
    }

    #[test]
    fn the_text_a_session_gets_starts_with_the_directors_mark() {
        assert_eq!(
            marked("Rebase it."),
            "From the Director, for a person's message\n\nRebase it."
        );
    }

    #[test]
    fn a_session_that_is_working_is_asked_again_until_it_takes_the_message() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(waiting("The session is working."));
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        rig.hears(read(MessageRead::Typed));
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        rig.hears(read(MessageRead::Sent));
        assert_eq!(rig.states(), [DirectorActionState::Done]);
        let keys: Vec<String> = rig
            .threads
            .told_to()
            .into_iter()
            .map(|(_, ask)| ask.key)
            .collect();
        assert_eq!(keys.len(), 3);
        assert!(keys.iter().all(|held| *held == keys[0]), "{keys:?}");
    }

    #[test]
    fn an_answer_that_was_asked_for_is_the_result_and_holds_no_known_secret() {
        let mut rig = Rig::on(ME, hiding(SECRET));
        rig.asks(1, &[item(session(7), "What is left?", true)]);
        rig.hears(read(MessageRead::Sent));
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        rig.hears(answered(&format!("Two tests and {SECRET}.")));
        assert_eq!(rig.states(), [DirectorActionState::Done]);
        let answer = rig.records()[0].result.clone().unwrap();
        assert!(answer.starts_with("Two tests and "), "{answer}");
        assert!(!answer.contains(SECRET), "{answer}");
    }

    #[test]
    fn a_session_that_answers_after_the_half_hour_is_still_heard() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "What is left?", true)]);
        rig.hears(read(MessageRead::Sent));
        rig.pass(60 * MINUTES);
        rig.hears(read(MessageRead::Sent));
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        rig.hears(answered("Nothing."));
        assert_eq!(rig.records()[0].result.as_deref(), Some("Nothing."));
    }

    #[test]
    fn a_session_that_never_answers_is_given_up_on_after_a_day() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "What is left?", true)]);
        rig.hears(read(MessageRead::Sent));
        rig.pass(24 * 60 * MINUTES);
        rig.hears(read(MessageRead::Sent));
        assert_eq!(rig.states(), [unknown(NO_ANSWER)]);
    }

    #[test]
    fn a_message_that_waits_holds_up_no_other() {
        let mut rig = Rig::new();
        rig.has_session(8);
        rig.asks(
            1,
            &[
                item(session(7), "First.", false),
                item(session(8), "Second.", false),
            ],
        );
        rig.asks(2, &[item(session(8), "Third.", false)]);
        rig.threads
            .on_message_to(session(7), waiting("The session is working."))
            .on_message_to(session(8), read(MessageRead::Sent))
            .on_message_to(session(8), read(MessageRead::Sent));
        rig.tick();
        assert_eq!(
            rig.states(),
            [
                DirectorActionState::Asked,
                DirectorActionState::Done,
                DirectorActionState::Done
            ]
        );
    }

    #[test]
    fn sessions_are_asked_at_the_same_time_so_a_silent_machine_holds_up_no_other() {
        let mut rig = Rig::new();
        rig.has_session(8);
        rig.asks(
            1,
            &[
                item(session(7), "First.", false),
                item(session(8), "Second.", false),
            ],
        );
        rig.threads
            .answers_only_when_asked_together(2)
            .on_message(read(MessageRead::Sent))
            .on_message(read(MessageRead::Sent));
        rig.tick();
        assert_eq!(
            rig.states(),
            [DirectorActionState::Done, DirectorActionState::Done]
        );
    }

    #[test]
    fn a_session_that_leaves_one_message_in_doubt_is_asked_for_no_other_that_turn() {
        let mut rig = Rig::new();
        rig.asks(
            1,
            &[
                item(session(7), "First.", false),
                item(session(7), "Second.", false),
            ],
        );
        rig.hears(Told::MaybeSent(
            "Its machine did not answer in time.".into(),
        ));
        let texts = |rig: &Rig| -> Vec<String> {
            let told = rig.threads.told_to();
            told.into_iter().map(|(_, ask)| ask.text).collect()
        };
        assert_eq!(texts(&rig), ["First."]);
        rig.pass(30 * MINUTES);
        rig.threads.on_message(Told::MaybeSent(
            "Its machine did not answer in time.".into(),
        ));
        rig.tick();
        assert_eq!(
            rig.states(),
            [
                unknown(
                    "It is not known whether the message was sent. Its machine did not answer in time."
                ),
                refused(
                    "The message was dropped after it waited 30 minutes. Its machine did not answer in time."
                )
            ]
        );
    }

    #[test]
    fn a_wait_changes_no_record_and_a_change_to_the_thread_is_read_at_once() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "What is left?", true)]);
        rig.hears(read(MessageRead::Sent));
        let revision = |rig: &Rig| rig.store.lock().unwrap().thread_revision().unwrap();
        let before = revision(&rig);
        rig.hears(read(MessageRead::Sent));
        rig.hears(read(MessageRead::Sent));
        assert_eq!(revision(&rig), before);
        rig.asks(2, &[item(session(7), "And push.", false)]);
        rig.hears(answered("Nothing."));
        assert_eq!(rig.states()[0], DirectorActionState::Done);
        rig.hears(read(MessageRead::Sent));
        assert_eq!(
            rig.states(),
            [DirectorActionState::Done, DirectorActionState::Done]
        );
        let asked = rig.threads.told_to().len();
        rig.tick();
        assert_eq!(rig.threads.told_to().len(), asked);
    }

    #[test]
    fn a_message_that_waits_is_no_work_the_next_turn_waits_for() {
        let working = |rig: &Rig| {
            let store = rig.store.lock().unwrap();
            let results = Results::of(store.director_actions().unwrap());
            acts::working(&store.director_thread().unwrap(), &results)
        };
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "What is left?", true)]);
        assert!(working(&rig));
        rig.hears(waiting("The session is working."));
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        assert!(!working(&rig));
        let stop = r#"{"do": "stop", "run": "tom__foundry__13__1"}"#.to_owned();
        rig.asks(2, &[stop]);
        assert!(working(&rig));
    }

    #[test]
    fn a_message_listed_after_another_action_waits_for_it_to_end() {
        let mut rig = Rig::new();
        rig.asks(
            1,
            &[
                r#"{"do":"stop","run":"acme/app#12/1"}"#.into(),
                item(session(7), "It is stopped.", false),
            ],
        );
        rig.tick();
        assert_eq!(rig.threads.told_to(), []);
        assert_eq!(rig.records(), []);
    }

    #[test]
    fn a_message_listed_after_a_note_waits_until_the_note_is_handed_over_not_for_its_reply() {
        let mut rig = Rig::new();
        rig.asks(
            1,
            &[
                r##"{"do":"queue_note","repo":"acme/app","note":"#5 first"}"##.into(),
                item(session(7), "Your pull request goes first.", false),
            ],
        );
        rig.tick();
        assert_eq!(rig.threads.told_to(), []);

        let reply = rig
            .store
            .lock()
            .unwrap()
            .director_thread()
            .unwrap()
            .into_iter()
            .find_map(|body| match body {
                FactoryBody::DirectorReply(reply) => Some(reply),
                _ => None,
            })
            .unwrap();
        let handed = DirectorAction {
            message: reply.message,
            reply: reply.place,
            index: 0,
            at: reply.at.clone(),
            act: reply.actions[0].clone(),
            before: None,
            releases: Vec::new(),
            result: None,
            state: DirectorActionState::Asked,
            council: None,
        };
        acts::write(&rig.store, machine(1), handed).unwrap();
        rig.tick();
        assert_eq!(rig.threads.told_to().len(), 1);
    }
}

mod refusals {
    use super::*;

    fn after(told: Told) -> Vec<DirectorActionState> {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", true)]);
        rig.hears(told);
        rig.states()
    }

    #[test]
    fn what_is_no_agent_session_is_refused_with_its_reason_and_no_machine_is_called() {
        let mut rig = Rig::new();
        rig.has_terminal(21, true);
        rig.has_terminal(22, false);
        rig.asks(
            1,
            &[
                item(session(21), "Hello.", false),
                item(session(22), "Hello.", false),
                item(session(23), "Hello.", false),
            ],
        );
        rig.tick();
        assert_eq!(
            rig.states(),
            [
                refused("That is a setup terminal. A message reaches only an agent session."),
                refused("That is a plain shell. A message reaches only an agent session."),
                refused("Foundry knows no session with that id."),
            ]
        );
        assert_eq!(rig.threads.told_to(), []);
    }

    #[test]
    fn what_its_machine_refuses_is_refused_in_its_words() {
        let reason = "That is a review session.";
        assert_eq!(
            after(read(MessageRead::Refused {
                reason: reason.into()
            })),
            [refused(reason)]
        );
        assert_eq!(after(Told::Refused(reason.into())), [refused(reason)]);
    }

    #[test]
    fn what_its_machine_cannot_tell_is_unknown() {
        assert_eq!(
            after(read(MessageRead::Unsure {
                reason: "It ended.".into()
            })),
            [unknown("It ended.")]
        );
        assert_eq!(after(read(MessageRead::Unknown)), [unknown(NEWER_ANSWER)]);
    }

    #[test]
    fn a_reason_holds_no_known_secret() {
        let mut rig = Rig::on(ME, hiding(SECRET));
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(Told::Refused(format!("No {SECRET}.")));
        assert!(!format!("{:?}", rig.records()).contains(SECRET));
    }

    #[test]
    fn a_message_not_delivered_in_half_an_hour_is_dropped_and_says_why() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(waiting("The session is working."));
        rig.pass(30 * MINUTES - 1);
        rig.hears(waiting("The session is working."));
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        rig.pass(1);
        rig.hears(waiting("A person has typed into it."));
        assert_eq!(
            rig.states(),
            [refused(
                "The message was dropped after it waited 30 minutes. A person has typed into it."
            )]
        );
        assert_eq!(rig.sends(), [true, true, false]);
    }

    #[test]
    fn a_dropped_message_keeps_the_last_reason_when_its_last_answer_gives_none() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(waiting("The session is still starting."));
        rig.pass(30 * MINUTES);
        rig.hears(waiting(""));
        assert_eq!(
            rig.states(),
            [refused(
                "The message was dropped after it waited 30 minutes. The session is still starting."
            )]
        );
    }

    #[test]
    fn a_machine_that_stays_away_is_refused_after_the_half_hour() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(Told::NotSent("Its machine is offline.".into()));
        rig.pass(30 * MINUTES);
        rig.hears(Told::NotSent("Its machine is offline.".into()));
        assert_eq!(
            rig.states(),
            [refused(
                "The message was dropped after it waited 30 minutes. Its machine is offline."
            )]
        );
    }

    #[test]
    fn a_message_that_may_have_been_sent_is_never_called_refused() {
        for maybe in [
            Told::MaybeSent("Its machine did not answer in time.".into()),
            read(MessageRead::Typed),
        ] {
            let mut rig = Rig::new();
            rig.asks(1, &[item(session(7), "Rebase it.", false)]);
            rig.hears(maybe);
            rig.pass(30 * MINUTES);
            rig.hears(Told::NotSent("Its machine is offline.".into()));
            assert_eq!(
                rig.states(),
                [unknown(
                    "It is not known whether the message was sent. Its machine is offline."
                )]
            );
        }
    }

    #[test]
    fn a_refusal_after_the_message_was_or_may_have_been_sent_is_unknown() {
        for (heard, says) in [
            (
                read(MessageRead::Sent),
                "The message was sent, but its answer was lost.",
            ),
            (
                read(MessageRead::Typed),
                "It is not known whether the message was sent.",
            ),
            (
                Told::MaybeSent("Its machine did not answer in time.".into()),
                "It is not known whether the message was sent.",
            ),
        ] {
            for refusal in [
                read(MessageRead::Refused {
                    reason: "That session has ended.".into(),
                }),
                Told::Refused("That session has ended.".into()),
            ] {
                let mut rig = Rig::new();
                rig.asks(1, &[item(session(7), "Rebase it.", true)]);
                rig.hears(heard.clone());
                rig.hears(refusal);
                assert_eq!(
                    rig.states(),
                    [unknown(&format!("{says} That session has ended."))]
                );
            }
        }
    }

    #[test]
    fn a_message_its_machine_says_it_dropped_is_refused_even_after_a_doubt() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", true)]);
        rig.hears(Told::MaybeSent(
            "Its machine did not answer in time.".into(),
        ));
        rig.hears(read(MessageRead::Dropped));
        assert_eq!(
            rig.states(),
            [refused("The message was dropped before it was sent.")]
        );
    }

    #[test]
    fn a_machine_that_says_it_still_waits_settles_the_doubt() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(Told::MaybeSent(
            "Its machine did not answer in time.".into(),
        ));
        rig.pass(30 * MINUTES);
        rig.hears(waiting("The session is working."));
        assert_eq!(
            rig.states(),
            [refused(
                "The message was dropped after it waited 30 minutes. The session is working."
            )]
        );
    }

    #[test]
    fn a_paused_director_sends_nothing_and_drops_what_waits() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(waiting("The session is working."));
        rig.pause(true);
        rig.asks(2, &[item(session(7), "And push.", false)]);
        rig.hears(waiting("The session is working."));
        assert_eq!(
            rig.states(),
            [
                refused("The Director is paused. The session is working."),
                refused("The Director is paused.")
            ]
        );
        assert_eq!(rig.sends(), [true, false]);
    }
}

mod a_result_that_was_not_kept {
    use super::*;

    #[test]
    fn is_asked_for_again_and_ends_the_action() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", true)]);
        rig.hears(waiting("The session is working."));
        rig.threads.on_message(answered("Done."));
        rig.cannot_keep_what_it_hears();
        assert_eq!(rig.states(), [DirectorActionState::Asked]);
        rig.hears(answered("Done."));
        assert_eq!(rig.states(), [DirectorActionState::Done]);
        assert_eq!(rig.records()[0].result.as_deref(), Some("Done."));
    }

    #[test]
    fn leaves_the_message_known_to_be_sent() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", true)]);
        rig.threads.on_message(waiting("The session is working."));
        rig.tick();
        rig.threads.on_message(answered("Done."));
        rig.cannot_keep_what_it_hears();
        rig.hears(Told::Refused("That session has ended.".into()));
        assert_eq!(
            rig.states(),
            [unknown(
                "The message was sent, but its answer was lost. That session has ended."
            )]
        );
    }

    #[test]
    fn leaves_the_message_in_doubt_when_its_machine_was() {
        for heard in [
            read(MessageRead::Unsure {
                reason: "The session ended.".into(),
            }),
            read(MessageRead::Unknown),
        ] {
            let mut rig = Rig::new();
            rig.asks(1, &[item(session(7), "Rebase it.", false)]);
            rig.hears(waiting("The session is working."));
            rig.threads.on_message(heard);
            rig.cannot_keep_what_it_hears();
            rig.pass(30 * MINUTES);
            rig.hears(Told::NotSent("Its machine is offline.".into()));
            assert_eq!(
                rig.states(),
                [unknown(
                    "It is not known whether the message was sent. Its machine is offline."
                )]
            );
        }
    }

    #[test]
    fn takes_nothing_from_what_another_message_heard_in_the_same_turn() {
        let mut rig = Rig::new();
        rig.has_session(8);
        rig.asks(
            1,
            &[
                item(session(7), "First.", false),
                item(session(8), "Second.", false),
            ],
        );
        rig.threads
            .on_message(waiting("The session is working."))
            .on_message(waiting("The session is working."));
        rig.tick();
        rig.threads
            .on_message_to(session(7), read(MessageRead::Sent))
            .on_message_to(session(8), Told::MaybeSent("No answer.".into()));
        rig.cannot_keep_what_it_hears();
        rig.pass(30 * MINUTES);
        rig.threads
            .on_message_to(session(7), read(MessageRead::Sent))
            .on_message_to(session(8), Told::NotSent("Its machine is offline.".into()));
        rig.tick();
        assert_eq!(
            rig.states(),
            [
                DirectorActionState::Done,
                unknown("It is not known whether the message was sent. Its machine is offline.")
            ]
        );
    }
}

mod a_takeover {
    use super::*;

    #[test]
    fn asks_with_the_same_key_so_the_message_is_not_sent_twice() {
        let mut first = Rig::new();
        first.asks(1, &[item(session(7), "What is left?", true)]);
        first.hears(read(MessageRead::Typed));
        let mut next = first.taken_over();
        next.hears(read(MessageRead::Sent));
        next.hears(answered("Nothing."));
        let before = first.threads.told_to();
        assert!(next.threads.told_to().iter().all(|ask| *ask == before[0]));
        assert_eq!(next.states(), [DirectorActionState::Done]);
        assert_eq!(next.records()[0].result.as_deref(), Some("Nothing."));
    }

    #[test]
    fn hears_an_answer_that_is_still_due_after_the_machine_was_away() {
        let mut first = Rig::new();
        first.asks(1, &[item(session(7), "What is left?", true)]);
        first.hears(read(MessageRead::Sent));
        let mut next = first.taken_over();
        next.pass(60 * MINUTES);
        next.hears(Told::NotSent("Its machine is offline.".into()));
        next.hears(Told::MaybeSent(
            "Its machine did not answer in time.".into(),
        ));
        assert_eq!(next.states(), [DirectorActionState::Asked]);
        next.hears(answered("Nothing."));
        assert_eq!(next.records()[0].result.as_deref(), Some("Nothing."));
    }

    #[test]
    fn gives_up_on_a_machine_that_stays_away_for_a_day() {
        let mut first = Rig::new();
        first.asks(1, &[item(session(7), "What is left?", true)]);
        first.hears(read(MessageRead::Sent));
        let mut next = first.taken_over();
        next.pass(24 * 60 * MINUTES);
        next.hears(Told::NotSent("Its machine is offline.".into()));
        assert_eq!(
            next.states(),
            [unknown(
                "It is not known whether the message was sent. Its machine is offline."
            )]
        );
    }

    #[test]
    fn that_comes_back_to_the_same_machine_keeps_no_certainty_from_before() {
        let mut rig = Rig::new();
        rig.asks(1, &[item(session(7), "Rebase it.", false)]);
        rig.hears(waiting("The session is working."));
        Part::stop(&mut rig.telling, &*rig.threads);
        rig.pass(30 * MINUTES);
        rig.hears(Told::NotSent("Its machine is offline.".into()));
        assert_eq!(
            rig.states(),
            [unknown(
                "It is not known whether the message was sent. Its machine is offline."
            )]
        );
    }

    #[test]
    fn does_not_know_whether_it_was_sent_until_the_machine_says() {
        let mut first = Rig::new();
        first.asks(1, &[item(session(7), "Rebase it.", false)]);
        first.hears(waiting("The session is working."));
        let mut next = first.taken_over();
        next.pass(30 * MINUTES);
        next.hears(Told::NotSent("Its machine is offline.".into()));
        assert_eq!(
            next.states(),
            [unknown(
                "It is not known whether the message was sent. Its machine is offline."
            )]
        );
    }
}

#[test]
fn an_action_of_another_kind_is_done_while_a_message_waits() {
    struct Nothing;
    impl acts::Cards for Nothing {
        fn press(&self, _: &str, _: Option<&serde_json::Value>) -> acts::Pressed {
            acts::Pressed::Answered {
                status: 204,
                body: serde_json::Value::Null,
            }
        }

        fn labels(&self, _: &str, _: foundry_proto::factory::IssueKey) -> Option<Vec<String>> {
            None
        }
    }
    let mut rig = Rig::new();
    let mut acting = Acting::new(
        rig.store.clone(),
        rig.id,
        shown(),
        ticking(T0, 1),
        Arc::new(Nothing),
    );
    rig.asks(
        1,
        &[
            item(session(7), "Rebase it.", false),
            r#"{"do":"stop","run":"acme/app#12/1"}"#.into(),
        ],
    );
    for _ in 0..5 {
        acting.turn().unwrap();
        rig.tick();
    }
    let states = rig.states();
    assert_eq!(states.len(), 2);
    assert_eq!(states[0], DirectorActionState::Asked);
    assert!(states[1].ended(), "{states:?}");
}
