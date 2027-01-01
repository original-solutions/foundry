use std::sync::atomic::{AtomicU64, Ordering};

use foundry_proto::director_thread::{DirectorAnswer, DirectorMessageId, DirectorWork};
use foundry_proto::factory::RunId;
use foundry_proto::settings::{Learning, Project};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

use super::super::acts::listed;
use super::super::sessions::FakeThreads;
use super::super::sight::GitHubReads;
use super::super::{Acted, DirectorThread};
use super::*;
use crate::factory::ledger::testing::{T0, hiding, open_store, shown, ticking};

const REPO: &str = "acme/app";
const LEANING: &str = "It nearly passed.";
const SECRET: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
const MINUTE: u64 = 60_000;

fn machine(id: u128) -> MachineId {
    MachineId(Uuid::from_u128(id))
}

fn project() -> ProjectId {
    ProjectId(Uuid::from_u128(10))
}

fn question(text: &str) -> Value {
    json!({
        "do": "council",
        "question": text,
        "choices": ["Retry the run", "Close the issue"],
        "leaning": 1,
        "why": LEANING,
        "issues": [{ "repo": REPO, "issue": 7 }],
        "runs": [],
    })
}

fn vote(member: &str, choice: Option<u32>) -> CouncilVote {
    CouncilVote {
        member: member.into(),
        provider: Provider::Claude,
        model: "fable".into(),
        choice,
        why: format!("{member} says so."),
    }
}

fn answered(choices: [Option<u32>; 3]) -> QuestionRead {
    let votes = (1..)
        .zip(choices)
        .map(|(n, choice)| vote(&format!("Member {n:02}"), choice))
        .collect();
    QuestionRead::Answered { votes }
}

fn waits(reason: &str) -> QuestionRead {
    QuestionRead::Waits {
        reason: reason.into(),
    }
}

fn seat(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.into()),
        effort: Some("high".into()),
        ..CouncilSeat::default()
    }
}

struct Rig {
    _dir: TempDir,
    store: Arc<Mutex<Store>>,
    clock: Arc<AtomicU64>,
    hide: Hide,
    threads: FakeThreads,
    asking: Asking,
}

fn asking(store: &Arc<Mutex<Store>>, clock: &Arc<AtomicU64>, hide: &Hide) -> Asking {
    let now = clock.clone();
    let wall: WallClock = Arc::new(move || now.load(Ordering::SeqCst));
    let eyes = Eyes::new(
        machine(1),
        store.clone(),
        hide.clone(),
        GitHubReads {
            github: Arc::new(|_, _| Err("no hub here".to_owned())),
            clock: crate::clock::system(),
        },
    );
    let issues: Issues = Arc::new(|_| None);
    Asking::new(machine(1), store.clone(), hide.clone(), wall, issues, eyes)
}

impl Rig {
    fn new() -> Self {
        Self::hiding(shown())
    }

    fn hiding(hide: Hide) -> Self {
        let (dir, store) = open_store();
        let clock = Arc::new(AtomicU64::new(T0));
        let rig = Self {
            _dir: dir,
            asking: asking(&store, &clock, &hide),
            store,
            clock,
            hide,
            threads: FakeThreads::default(),
        };
        rig.set(|settings| {
            settings.projects = vec![Project {
                id: project(),
                name: "app".into(),
                repo: format!("https://github.com/{REPO}"),
                login: None,
            }];
            settings.council.members = vec![seat("fable"), seat("opus"), seat("sonnet")];
            settings.learnings.entry(project()).or_default().insert(
                4,
                Learning {
                    text: "Retries are cheap here.".into(),
                },
            );
        });
        rig
    }

    fn set(&self, change: impl FnOnce(&mut SharedSettings)) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        change(&mut settings);
        store.apply_settings(settings).unwrap();
    }

    fn asks(&self, n: u128, items: &[Value]) {
        let id = DirectorMessageId(Uuid::from_u128(n));
        let thread =
            DirectorThread::new(self.store.clone(), machine(1), shown(), ticking(T0, 1000));
        thread.message(id, "what now?").unwrap();
        let said = listed(&format!("On it.\n\n```actions\n{}\n```", json!(items)));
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
        self.asking.turn(&self.threads).unwrap();
    }

    fn hears(&mut self, read: QuestionRead) {
        self.threads.on_council(Ok(read));
        self.tick();
    }

    fn restarts(&mut self) {
        self.asking = asking(&self.store, &self.clock, &self.hide);
    }

    fn pass(&self, minutes: u64) {
        self.clock.fetch_add(minutes * MINUTE, Ordering::SeqCst);
    }

    fn records(&self) -> Vec<DirectorAction> {
        let actions = self.store.lock().unwrap().director_actions().unwrap();
        Results::of(actions).records().cloned().collect()
    }

    fn of(&self, question: &str) -> DirectorAction {
        self.records()
            .into_iter()
            .find(|held| {
                matches!(&held.act, DirectorAct::Council { question: said, .. } if said == question)
            })
            .unwrap()
    }

    fn only(&self) -> (DirectorActionState, CouncilAsked) {
        let mut records = self.records();
        assert_eq!(records.len(), 1);
        let held = records.remove(0);
        (held.state, held.council.unwrap_or_default())
    }
}

#[test]
fn a_question_goes_once_to_every_member_and_to_no_seat() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    for _ in 0..3 {
        rig.tick();
    }

    let asked = rig.threads.questions();
    assert_eq!(asked.len(), 1);
    let members: Vec<_> = asked[0]
        .1
        .members
        .iter()
        .map(|member| (member.name.as_str(), member.model.as_str()))
        .collect();
    assert_eq!(
        members,
        [
            ("Member 01", "fable"),
            ("Member 02", "opus"),
            ("Member 03", "sonnet")
        ]
    );
    assert_eq!(asked[0].1.project, project());
    assert_eq!(asked[0].1.choices, 2);
    assert_eq!(rig.only().0, DirectorActionState::Asked);
}

#[test]
fn the_brief_has_the_question_its_choices_and_the_learnings_but_not_the_leaning() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();

    let brief = rig.threads.questions()[0].1.brief.clone();
    for held in [
        "Retry it?",
        "1. Retry the run",
        "2. Close the issue",
        "acme/app#7",
        "Retries are cheap here.",
    ] {
        assert!(brief.contains(held), "{held}: {brief}");
    }
    assert!(!brief.contains(LEANING), "{brief}");
    assert!(!brief.to_lowercase().contains("leaning"), "{brief}");
    assert!(brief.len() <= BRIEF_BYTES);
}

#[test]
fn a_run_the_question_names_is_shown_as_unverified() {
    let mut rig = Rig::new();
    let mut asked = question("Retry it?");
    asked["runs"] = json!([RunId::new(REPO, 7, 1).unwrap()]);
    rig.asks(1, &[asked]);
    rig.tick();

    let brief = rig.threads.questions()[0].1.brief.clone();
    assert!(
        brief.contains(&unverified_block("The run has no session to read.")),
        "{brief}"
    );
}

#[test]
fn a_brief_with_too_much_to_say_is_cut_to_what_a_member_can_take() {
    let mut rig = Rig::new();
    rig.set(|settings| {
        let held = settings.learnings.entry(project()).or_default();
        for n in 10..40 {
            held.insert(
                n,
                Learning {
                    text: "word ".repeat(1000),
                },
            );
        }
    });
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();

    let brief = rig.threads.questions()[0].1.brief.clone();
    assert!(brief.len() <= BRIEF_BYTES, "{}", brief.len());
    assert!(brief.contains("2. Close the issue"));
    assert!(brief.contains("acme/app#7"));
}

#[test]
fn a_choice_every_member_makes_is_the_decision() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();
    rig.hears(answered([Some(2); 3]));

    let (state, asked) = rig.only();
    assert_eq!(state, DirectorActionState::Done);
    assert_eq!(asked.decided, Some(2));
    assert_eq!(asked.votes.len(), 3);
    assert_eq!(rig.threads.question_hold(), None);
}

#[test]
fn a_split_or_a_vote_for_a_person_decides_nothing_and_keeps_each_vote() {
    for (choices, said) in [
        ([Some(1), Some(1), Some(2)], SPLIT),
        ([Some(1), Some(1), None], TO_A_PERSON),
        ([None; 3], TO_A_PERSON),
    ] {
        let mut rig = Rig::new();
        rig.asks(1, &[question("Retry it?")]);
        rig.tick();
        rig.hears(answered(choices));

        let (state, asked) = rig.only();
        assert_eq!(state, acts::refused(said));
        assert_eq!(asked.decided, None);
        let kept: Vec<_> = asked.votes.iter().map(|vote| vote.choice).collect();
        assert_eq!(kept, choices);
        assert_eq!(asked.votes[0].why, "Member 01 says so.");
    }
}

#[test]
fn a_council_that_cannot_run_asks_no_one_and_says_why_at_once() {
    let mut rig = Rig::new();
    rig.threads.on_question_place(QuestionPlace::Never(
        "its members need two different models".into(),
    ));
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();

    assert!(rig.threads.questions().is_empty());
    assert_eq!(
        rig.only().0,
        acts::refused("The council could not answer: its members need two different models.")
    );
}

#[test]
fn a_member_that_fails_is_a_question_the_council_could_not_answer() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();
    rig.hears(QuestionRead::CouldNotRun {
        reason: "Member 02 gave no answer".into(),
        votes: vec![vote("Member 01", Some(1))],
    });

    let (state, asked) = rig.only();
    assert_eq!(
        state,
        acts::refused("The council could not answer: Member 02 gave no answer.")
    );
    assert_eq!(asked.votes, [vote("Member 01", Some(1))]);
}

#[test]
fn a_question_waits_an_hour_for_a_machine_and_no_longer() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    for _ in 0..3 {
        rig.threads
            .on_question_place(QuestionPlace::Waits("every machine is busy".into()));
    }
    rig.tick();
    rig.pass(59);
    rig.tick();
    assert_eq!(rig.only().0, DirectorActionState::Asked);

    rig.pass(1);
    rig.tick();
    assert_eq!(
        rig.only().0,
        acts::refused(
            "The council could not answer: no machine or account was free within 60 minutes: \
             every machine is busy."
        )
    );
    assert!(rig.threads.questions().is_empty());
}

#[test]
fn an_account_at_its_limit_gives_the_machine_back_and_waits_the_same_hour() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.hears(waits("an account is at its limit"));
    assert_eq!(rig.only().1.machine, None);
    assert_eq!(rig.threads.question_hold(), None);

    rig.pass(30);
    rig.hears(waits("an account is at its limit"));
    assert_eq!(rig.threads.questions().len(), 2);
    assert_eq!(rig.only().0, DirectorActionState::Asked);

    rig.pass(30);
    rig.tick();
    assert!(matches!(
        rig.only().0,
        DirectorActionState::Refused { reason } if reason.contains("an account is at its limit")
    ));
}

#[test]
fn a_question_that_started_late_in_its_hour_is_not_ended_by_it() {
    let mut rig = Rig::new();
    rig.threads
        .on_question_place(QuestionPlace::Waits("every machine is busy".into()));
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();
    rig.pass(59);
    rig.tick();
    rig.pass(40);
    rig.hears(answered([Some(1); 3]));
    assert_eq!(rig.only().1.decided, Some(1));
}

#[test]
fn one_question_runs_at_a_time_and_the_next_has_its_own_hour() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("First?")]);
    rig.asks(2, &[question("Second?")]);
    rig.tick();
    rig.pass(80);
    rig.tick();
    assert_eq!(rig.threads.questions().len(), 1);
    assert!(rig.of("Second?").council.is_none());

    rig.hears(answered([Some(1); 3]));
    assert_eq!(rig.of("First?").state, DirectorActionState::Done);
    rig.threads
        .on_question_place(QuestionPlace::Waits("every machine is busy".into()));
    rig.tick();
    rig.pass(59);
    rig.tick();
    assert_eq!(rig.of("Second?").state, DirectorActionState::Asked);
    assert_eq!(rig.threads.questions().len(), 2);
}

#[test]
fn the_rest_of_the_list_is_done_before_the_council_is_asked() {
    let mut rig = Rig::new();
    let comment = json!({"do": "comment", "repo": REPO, "issue": 7, "text": "Looking."});
    rig.asks(1, &[question("Retry it?"), comment]);
    rig.tick();
    assert!(rig.threads.questions().is_empty());
    assert!(rig.records().is_empty());

    let store = rig.store.clone();
    let reply = {
        let thread = store.lock().unwrap().director_thread().unwrap();
        replies_in_order(thread).remove(0)
    };
    acts::write(
        &store,
        machine(1),
        DirectorAction {
            message: reply.message,
            reply: reply.place,
            index: 1,
            at: "now".into(),
            act: reply.actions[1].clone(),
            before: None,
            releases: Vec::new(),
            result: None,
            state: DirectorActionState::Done,
            council: None,
        },
    )
    .unwrap();
    rig.tick();
    assert_eq!(rig.threads.questions().len(), 1);
}

#[test]
fn a_paused_director_asks_nothing_and_stops_what_runs() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();
    rig.set(|settings| settings.director.paused = true);
    rig.tick();

    assert_eq!(rig.only().0, acts::refused(PAUSED));
    assert_eq!(rig.threads.stopped().len(), 1);
    assert_eq!(rig.threads.question_hold(), None);

    rig.asks(2, &[question("Another?")]);
    rig.tick();
    assert_eq!(rig.of("Another?").state, acts::refused(PAUSED));
    assert_eq!(rig.threads.questions().len(), 1);
}

#[test]
fn a_coordinator_that_restarts_asks_the_same_machine_by_the_same_key() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();
    let first = rig.threads.questions();
    rig.threads.hold_question(None);

    rig.restarts();
    rig.tick();
    let both = rig.threads.questions();
    assert_eq!(both.len(), 2);
    assert_eq!(both[1].0, first[0].0);
    assert_eq!(both[1].1.key, first[0].1.key);
    assert_eq!(rig.threads.question_hold(), Some(first[0].0));

    rig.hears(answered([Some(1); 3]));
    assert_eq!(rig.only().1.decided, Some(1));
}

#[test]
fn a_machine_that_cannot_be_reached_is_given_up_before_the_start_and_waited_for_after() {
    let mut rig = Rig::new();
    let lost = || Err(WorkerError::Unreachable("no route".into()));
    rig.asks(1, &[question("Retry it?")]);
    rig.threads.on_council(lost());
    rig.tick();
    assert_eq!(rig.only().1.machine, None);
    assert_eq!(rig.threads.stopped().len(), 1);

    rig.tick();
    rig.threads.on_council(lost());
    rig.tick();
    assert!(rig.only().1.machine.is_some());
    assert_eq!(rig.only().0, DirectorActionState::Asked);

    rig.pass(110);
    rig.tick();
    assert_eq!(
        rig.only().0,
        acts::refused(&format!("The council could not answer: {TOO_LONG}."))
    );
    assert_eq!(rig.threads.stopped().len(), 2);
}

#[test]
fn a_secret_in_what_a_member_says_is_kept_nowhere() {
    let mut rig = Rig::hiding(hiding(SECRET));
    rig.asks(1, &[question("Retry it?")]);
    rig.tick();
    let mut told = vote("Member 01", Some(1));
    told.why = format!("It prints {SECRET}.");
    rig.hears(QuestionRead::CouldNotRun {
        reason: format!("it said {SECRET}"),
        votes: vec![told],
    });
    let kept = serde_json::to_string(&rig.records()).unwrap();
    assert!(!kept.contains(SECRET), "{kept}");
}

#[test]
fn a_question_about_no_project_of_the_fleet_goes_to_a_person() {
    let mut rig = Rig::new();
    rig.asks(1, &[question("Retry it?")]);
    rig.set(|settings| settings.projects.clear());
    rig.tick();
    assert!(rig.threads.questions().is_empty());
    assert!(matches!(rig.only().0, DirectorActionState::Refused { .. }));
}
