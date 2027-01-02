use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use foundry_proto::director_thread::{
    DirectorAnswer, DirectorEvent, DirectorEventKind, DirectorSummary, DirectorWork,
};
use foundry_proto::factory::{
    AnswerFailure, AnswerPart, DirectorRecord, DirectorStop, FactoryRecord, ProjectFactory,
    ResumeAsker, ResumeState, RunAnswerRecord, RunEvent,
};
use foundry_proto::ids::{ProjectId, SessionId};
use foundry_proto::settings::{NeedsInfoMode, Project};
use tempfile::TempDir;
use uuid::Uuid;

use super::*;
use crate::factory::director_thread::body::can_do;
use crate::factory::director_thread::sessions::FakeThreads;
use crate::factory::director_thread::{Acted, DirectorThread};
use crate::factory::ledger::testing::{T0, hiding, open_store, shown, ticking};

const ME: u128 = 1;
const OTHER: u128 = 2;
const REPO: &str = "acme/app";
const SECRET: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";

fn machine(id: u128) -> MachineId {
    MachineId(Uuid::from_u128(id))
}

fn run(issue: u64) -> RunId {
    RunId::new(REPO, issue, 1).unwrap()
}

fn list(items: &Value) -> String {
    format!("On it.\n\n```actions\n{items}\n```")
}

fn no() -> Pressed {
    Pressed::Answered {
        status: 204,
        body: Value::Null,
    }
}

type GitHub = Arc<Mutex<Option<Vec<String>>>>;
type Effect = Box<dyn Fn() + Send + Sync>;

struct Buttons {
    presses: Mutex<Vec<(String, Option<Value>)>>,
    says: Mutex<Pressed>,
    says_of_comments: Mutex<Option<Pressed>>,
    github: GitHub,
    effect: Option<Effect>,
    dies: bool,
}

impl Cards for Buttons {
    fn press(&self, path: &str, body: Option<&Value>) -> Pressed {
        self.presses
            .lock()
            .unwrap()
            .push((path.to_owned(), body.cloned()));
        if let Some(effect) = &self.effect {
            effect();
        }
        assert!(!self.dies, "the coordinator stopped");
        let comments = self.says_of_comments.lock().unwrap().clone();
        if let Some(says) = comments.filter(|_| path.ends_with("/director-comment")) {
            return says;
        }
        self.says.lock().unwrap().clone()
    }

    fn labels(&self, _: &str, _: IssueKey) -> Option<Vec<String>> {
        self.github.lock().unwrap().clone()
    }
}

struct Machine {
    _dir: TempDir,
    id: MachineId,
    store: Arc<Mutex<Store>>,
    cards: Arc<Buttons>,
    acting: Acting,
}

fn github(labels: &[&str]) -> GitHub {
    Arc::new(Mutex::new(Some(
        labels.iter().map(|&label| label.to_owned()).collect(),
    )))
}

impl Machine {
    fn new(id: u128, github: &GitHub) -> Self {
        Self::with(id, github, no(), shown(), |_| None, false)
    }

    fn says(id: u128, says: Pressed) -> Self {
        Self::with(
            id,
            &github(&["factory:stuck"]),
            says,
            shown(),
            |_| None,
            false,
        )
    }

    fn with(
        id: u128,
        github: &GitHub,
        says: Pressed,
        hide: Hide,
        effect: impl FnOnce(Arc<Mutex<Store>>) -> Option<Effect>,
        dies: bool,
    ) -> Self {
        let (dir, store) = open_store();
        {
            let mut store = store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.push(Project {
                id: ProjectId(Uuid::from_u128(9)),
                name: "app".into(),
                repo: format!("https://github.com/{REPO}"),
                login: None,
            });
            store.apply_settings(settings).unwrap();
        }
        let cards = Arc::new(Buttons {
            presses: Mutex::default(),
            says: Mutex::new(says),
            says_of_comments: Mutex::new(None),
            github: github.clone(),
            effect: effect(store.clone()),
            dies,
        });
        Self {
            _dir: dir,
            id: machine(id),
            acting: Acting::new(
                store.clone(),
                machine(id),
                hide,
                ticking(T0, 1000),
                cards.clone(),
            ),
            store,
            cards,
        }
    }

    fn thread(&self) -> DirectorThread {
        DirectorThread::new(self.store.clone(), self.id, shown(), ticking(T0, 1000))
    }

    fn message(&self, n: u128) -> DirectorMessageId {
        let id = DirectorMessageId(Uuid::from_u128(n));
        self.thread()
            .message(id, "unblock all stuck issues")
            .unwrap();
        id
    }

    fn replied(&self, n: u128, text: &str, follow_up: bool) {
        let listed = listed(text);
        self.thread()
            .reply_with(
                DirectorMessageId(Uuid::from_u128(n)),
                DirectorAnswer::Answered { text: listed.text },
                None::<DirectorWork>,
                Acted {
                    actions: listed.actions,
                    left: listed.left,
                    follow_up,
                    decision: None,
                },
            )
            .unwrap();
    }

    fn asked_to(&self, items: &Value) {
        self.message(1);
        self.replied(1, &list(items), false);
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.acting.turn().unwrap();
        }
    }

    fn records(&self) -> Vec<DirectorAction> {
        self.store.lock().unwrap().director_actions().unwrap()
    }

    fn states(&self) -> Vec<DirectorActionState> {
        let results = Results::of(self.records());
        results.records().map(|held| held.state.clone()).collect()
    }

    fn presses(&self) -> Vec<(String, Option<Value>)> {
        self.cards.presses.lock().unwrap().clone()
    }

    fn pause(&self, paused: bool) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.director.paused = paused;
        store.apply_settings(settings).unwrap();
    }

    fn hand_over(&self, to: &Self) {
        for owner in [machine(ME), machine(OTHER)] {
            let held: Vec<FactoryRecord> = self
                .store
                .lock()
                .unwrap()
                .factory_since(owner, 0, usize::MAX)
                .unwrap();
            for record in held {
                to.store
                    .lock()
                    .unwrap()
                    .apply_factory(&record, owner)
                    .unwrap();
            }
        }
    }
}

#[path = "acts_council_tests.rs"]
mod council;

fn refusal(reason: &str) -> DirectorActionState {
    refused(reason)
}

mod reading_the_list {
    use super::*;

    fn names(reply: &str) -> Vec<(String, String)> {
        listed(reply)
            .actions
            .into_iter()
            .map(|act| match act {
                DirectorAct::NotTaken { name, reason } => (name, reason),
                other => panic!("{other:?} was taken"),
            })
            .collect()
    }

    #[test]
    fn the_five_actions_are_read_and_the_list_is_cut_from_the_text() {
        let read = listed(&list(&json!([
            { "do": "retry", "run": run(1) },
            { "do": "resume", "run": run(2), "message": "go on" },
            { "do": "answer", "run": run(3), "text": "yes" },
            { "do": "stop", "run": run(4) },
            { "do": "label", "repo": REPO, "issue": 5, "label": "factory:ready" },
        ])));
        assert_eq!(read.text, "On it.");
        assert_eq!(read.left, 0);
        assert_eq!(
            read.actions,
            [
                DirectorAct::Retry { run: run(1) },
                DirectorAct::Resume {
                    run: run(2),
                    message: Some("go on".into())
                },
                DirectorAct::Answer {
                    run: run(3),
                    text: Some("yes".into()),
                    answers: vec![]
                },
                DirectorAct::Stop { run: run(4) },
                DirectorAct::Label {
                    repo: REPO.into(),
                    issue: 5.into(),
                    label: "factory:ready".into()
                },
            ]
        );
    }

    #[test]
    fn merge_settle_archive_and_a_settings_change_are_refused() {
        let asked = ["merge", "settle", "archive", "settings", "queue", "waive"];
        let items: Vec<_> = asked
            .iter()
            .map(|name| json!({ "do": name, "run": run(1) }))
            .collect();
        assert_eq!(
            names(&list(&Value::Array(items))),
            asked.map(|name| (
                name.to_owned(),
                "The Director has no such action.".to_owned()
            ))
        );
    }

    #[test]
    fn a_label_other_than_the_two_is_refused() {
        for label in ["factory:building", "factory:stuck", "bug", ""] {
            let items = json!([{ "do": "label", "repo": REPO, "issue": 5, "label": label }]);
            assert_eq!(
                names(&list(&items)),
                [("label".to_owned(), LABELS.to_owned())],
                "{label}"
            );
        }
    }

    #[test]
    fn an_action_on_a_key_with_a_prefix_is_refused_and_no_such_key_is_kept() {
        let run = "acme__app__ISS-6__1";
        let items = json!([
            { "do": "retry", "run": run },
            { "do": "resume", "run": run },
            { "do": "answer", "run": run, "text": "Go on." },
            { "do": "stop", "run": run },
            { "do": "label", "repo": REPO, "issue": "ISS-6", "label": "factory:proposed" },
        ]);
        assert_eq!(
            names(&list(&items)),
            ["retry", "resume", "answer", "stop", "label"]
                .map(|name| (name.to_owned(), PREFIXED.to_owned()))
        );
        let kept = serde_json::to_string(&listed(&list(&items)).actions).unwrap();
        assert!(!kept.contains("ISS-6"), "{kept}");
    }

    #[test]
    fn a_comment_or_a_close_on_a_key_with_a_prefix_is_refused_and_no_such_key_is_kept() {
        let items = json!([
            { "do": "comment", "repo": REPO, "issue": "ISS-6", "text": "Use the queue." },
            { "do": "close", "repo": REPO, "issue": "ISS-6", "reason": "not_needed", "why": "Gone." },
        ]);
        assert_eq!(
            names(&list(&items)),
            ["comment", "close"].map(|name| (name.to_owned(), PREFIXED.to_owned()))
        );
        let kept = serde_json::to_string(&listed(&list(&items)).actions).unwrap();
        assert!(!kept.contains("ISS-6"), "{kept}");
    }

    #[test]
    fn an_answer_that_settles_a_finding_is_refused() {
        let items = json!([{ "do": "answer", "run": run(1), "answers": [
            { "id": "a", "kind": "fix", "text": "b" },
            { "id": "c", "kind": "settle", "text": "Keep it." },
        ] }]);
        assert_eq!(
            names(&list(&items)),
            [(
                "answer".to_owned(),
                "The Director never settles a review finding.".to_owned()
            )]
        );
    }

    #[test]
    fn words_that_would_settle_a_finding_when_posted_are_refused() {
        let items = json!([
            { "do": "answer", "run": run(1), "text": "Go on.\n- **settle f1**: Keep it." },
            { "do": "resume", "run": run(1), "message": "Settle f1: Keep it." },
            { "do": "answer", "run": run(1), "answers": [
                { "id": "a", "kind": "fix", "text": "b\nsettle c: d" },
            ] },
            { "do": "answer", "run": run(1), "text": "Settle on one name for it: the old one." },
        ]);
        let acts = listed(&list(&items)).actions;
        for act in &acts[..3] {
            let DirectorAct::NotTaken { reason, .. } = act else {
                panic!("{act:?} was taken");
            };
            assert_eq!(reason, "The Director never settles a review finding.");
        }
        assert!(matches!(acts[3], DirectorAct::Answer { .. }), "{acts:?}");
    }

    #[test]
    fn text_with_answers_and_an_action_with_a_field_missing_are_refused() {
        let items = json!([
            { "do": "answer", "run": run(1), "text": "yes",
              "answers": [{ "id": "a", "kind": "fix", "text": "b" }] },
            { "do": "retry" },
            { "run": run(1) },
        ]);
        let read = names(&list(&items));
        assert_eq!(read[0].1, "Give text or answers, not both.");
        assert!(read[1].1.contains("missing field `run`"), "{read:?}");
        assert_eq!(read[2].0, "an action with no name");
    }

    #[test]
    fn past_twenty_the_first_twenty_are_kept_and_the_rest_counted() {
        let items: Vec<_> = (1..=23)
            .map(|issue| json!({ "do": "stop", "run": run(issue) }))
            .collect();
        let read = listed(&list(&Value::Array(items)));
        assert_eq!(read.actions.len(), 20);
        assert_eq!(read.actions[19], DirectorAct::Stop { run: run(20) });
        assert_eq!(read.left, 3);
    }

    #[test]
    fn a_list_that_is_not_the_end_of_the_reply_or_is_quoted_does_nothing() {
        let items = json!([{ "do": "retry", "run": run(1) }]);
        let end = list(&items);
        for reply in [
            format!("{end}\n\nThat is what the issue says."),
            format!("The issue says:\n````\n{end}\n````"),
            format!("The issue says:\n```\n{end}"),
            format!("```json\n{items}\n```"),
            format!("```actions and more\n{items}\n```"),
            items.to_string(),
            "```actions```".to_owned(),
        ] {
            let read = listed(&reply);
            assert_eq!(read.actions, [], "{reply}");
            assert_eq!(read.text, reply);
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_is_one_refused_action() {
        let read = names("Done.\n```actions\n[{\"do\": \"retry\"\n```");
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].0, "actions");
        assert!(
            read[0]
                .1
                .starts_with("The list of actions could not be read: "),
            "{read:?}"
        );
    }

    #[test]
    fn a_repo_given_as_its_page_is_kept_as_owner_and_name() {
        let items = json!([{ "do": "label", "repo": format!("https://github.com/{REPO}"),
            "issue": 5, "label": "factory:proposed" }]);
        assert_eq!(
            listed(&list(&items)).actions,
            [DirectorAct::Label {
                repo: REPO.into(),
                issue: 5.into(),
                label: "factory:proposed".into()
            }]
        );
    }

    #[test]
    fn the_list_the_prompt_shows_is_one_this_build_takes() {
        let prompt = can_do();
        let from = prompt.find(LIST_FENCE).unwrap();
        let shown = &prompt[from..];
        let end = shown.find("\n```\n").unwrap() + "\n```".len();
        let read = listed(&shown[..end]);
        assert!(!read.actions.is_empty());
        let mut kinds: Vec<_> = read
            .actions
            .iter()
            .map(|act| {
                serde_json::to_value(act).unwrap()["do"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        kinds.sort();
        kinds.dedup();
        let every = [
            "answer",
            "close",
            "comment",
            "council",
            "label",
            "message",
            "queue_note",
            "resume",
            "retry",
            "stop",
        ];
        assert_eq!(kinds, every);
        assert!(
            read.actions
                .iter()
                .any(|act| matches!(act, DirectorAct::Label { repo, .. } if repo == "owner/name"))
        );
    }
}

mod pressing_the_card {
    use super::*;

    #[test]
    fn each_action_presses_its_cards_button_once_and_is_done() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        let answers = json!([{ "id": "a", "kind": "fix", "text": "b" }]);
        me.asked_to(&json!([
            { "do": "retry", "run": run(1) },
            { "do": "resume", "run": run(2), "message": "go on" },
            { "do": "answer", "run": run(3), "text": "yes" },
            { "do": "answer", "run": run(4), "answers": answers },
            { "do": "stop", "run": run(5) },
            { "do": "label", "repo": "Acme/App", "issue": 6, "label": "factory:ready" },
            { "do": "answer", "run": run(7) },
        ]));
        me.settle();
        assert_eq!(
            me.presses(),
            [
                (format!("/api/attention/run_stuck:{}/retry", run(1)), None),
                (
                    format!("/api/factory/runs/{}/resume", run(2)),
                    Some(json!({ "message": "go on" }))
                ),
                (
                    format!("/api/attention/run_needs_info:{}/send", run(3)),
                    Some(json!({ "text": "yes" }))
                ),
                (
                    format!("/api/factory/runs/{}/answer", run(4)),
                    Some(json!({ "answers": answers, "director": true }))
                ),
                (format!("/api/factory/runs/{}/stop", run(5)), None),
                (
                    format!("/api/projects/{}/issues/6/state-label", Uuid::from_u128(9)),
                    Some(json!({ "label": "factory:ready" }))
                ),
                (
                    format!("/api/attention/run_needs_info:{}/send", run(7)),
                    None
                ),
            ]
        );
        assert_eq!(me.states(), vec![DirectorActionState::Done; 7]);
        let message = DirectorMessageId(Uuid::from_u128(1));
        assert!(me.records().iter().all(|held| held.message == message));
    }

    #[test]
    fn the_record_is_written_before_the_button_is_pressed() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        let mut me = Machine::with(
            ME,
            &github(&["factory:stuck"]),
            no(),
            shown(),
            |store| {
                Some(Box::new(move || {
                    let held = store.lock().unwrap().director_actions().unwrap();
                    kept.lock().unwrap().extend(held);
                }))
            },
            false,
        );
        me.asked_to(&json!([{ "do": "stop", "run": run(1) }]));
        me.settle();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].state, DirectorActionState::Asked);
        assert_eq!(seen[0].act, DirectorAct::Stop { run: run(1) });
    }

    #[test]
    fn a_cards_refusal_is_the_actions_refusal_word_for_word() {
        for status in [400, 404, 409, 422, 503] {
            let mut me = Machine::says(
                ME,
                Pressed::Answered {
                    status,
                    body: json!({ "error": "foundry-w3 is too old to be asked.", "code": "x" }),
                },
            );
            me.asked_to(&json!([{ "do": "retry", "run": run(1) }]));
            me.settle();
            assert_eq!(
                me.states(),
                [refusal("foundry-w3 is too old to be asked.")],
                "{status}"
            );
            assert_eq!(me.presses().len(), 1);
        }
    }

    #[test]
    fn an_answer_the_question_did_not_take_is_refused_with_its_reason() {
        for (body, state) in [
            (
                json!({ "given": { "failed": { "part": "post", "reason": "GitHub said no." } } }),
                refusal("GitHub said no."),
            ),
            (
                json!({ "given": null, "cannot_post": "No connection." }),
                refusal("No connection."),
            ),
            (json!({ "given": {} }), DirectorActionState::Done),
        ] {
            let mut me = Machine::says(ME, Pressed::Answered { status: 200, body });
            me.asked_to(&json!([{ "do": "answer", "run": run(1),
                "answers": [{ "id": "a", "kind": "fix", "text": "b" }] }]));
            me.settle();
            assert_eq!(me.states(), [state]);
        }
    }

    pub(super) fn lost() -> Vec<Pressed> {
        let answered = [500, 502, 504].map(|status| Pressed::Answered {
            status,
            body: json!({ "error": "The answer did not come." }),
        });
        let mut says = vec![Pressed::Lost("The answer did not come.".into())];
        says.extend(answered);
        says
    }

    #[test]
    fn a_press_whose_answer_was_lost_is_unknown_and_not_pressed_again() {
        for says in lost() {
            let mut me = Machine::says(ME, says);
            me.asked_to(&json!([{ "do": "retry", "run": run(1) }]));
            me.settle();
            assert_eq!(me.states(), [unknown("The answer did not come.")]);
            assert_eq!(me.presses().len(), 1);
        }
    }

    #[test]
    fn a_lost_answer_whose_effect_is_there_is_done() {
        for says in lost() {
            let labels = github(&["factory:stuck"]);
            let mut me = Machine::with(
                ME,
                &labels.clone(),
                says.clone(),
                shown(),
                |_| {
                    Some(Box::new(move || {
                        *labels.lock().unwrap() = Some(vec!["factory:ready".into()]);
                    }))
                },
                false,
            );
            me.asked_to(&json!([{ "do": "retry", "run": run(1) }]));
            me.settle();
            assert_eq!(me.states(), [DirectorActionState::Done], "{says:?}");
        }
    }

    #[test]
    fn an_answer_whose_post_got_no_answer_is_unknown() {
        let body = json!({ "given": { "failed": {
            "part": "post", "reason": "GitHub timed out.", "unanswered": true } } });
        let mut me = Machine::says(ME, Pressed::Answered { status: 200, body });
        me.asked_to(&json!([{ "do": "answer", "run": run(1),
            "answers": [{ "id": "a", "kind": "fix", "text": "b" }] }]));
        me.settle();
        assert_eq!(me.states(), [unknown("GitHub timed out.")]);
        assert_eq!(me.presses().len(), 1);
    }

    #[test]
    fn an_answer_a_machine_is_too_old_to_take_is_refused_and_names_it() {
        let older = "worker-2 runs an older Foundry, which cannot take this call";
        let body = json!({ "error": older });
        let mut me = Machine::says(ME, Pressed::Answered { status: 503, body });
        me.asked_to(&json!([{ "do": "answer", "run": run(1),
            "answers": [{ "id": "a", "kind": "fix", "text": "b" }] }]));
        me.settle();
        assert_eq!(me.states(), [refusal(older)]);
        assert_eq!(me.presses().len(), 1);
    }

    #[test]
    fn a_label_goes_to_the_project_the_factory_watches() {
        let mut me = Machine::new(ME, &github(&[]));
        let watched = ProjectId(Uuid::from_u128(10));
        {
            let mut store = me.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.push(Project {
                id: watched,
                name: "the watched one".into(),
                repo: format!("https://github.com/{REPO}"),
                login: None,
            });
            settings.project_factory.insert(
                watched,
                ProjectFactory {
                    on: true,
                    logins: vec!["tom".into()],
                    ..ProjectFactory::default()
                },
            );
            store.apply_settings(settings).unwrap();
        }
        me.asked_to(&json!([{ "do": "label", "repo": "Acme/App", "issue": 6,
            "label": "factory:proposed" }]));
        me.settle();
        assert_eq!(
            me.presses()[0].0,
            format!("/api/projects/{}/issues/6/state-label", watched.0)
        );
    }

    fn beside(folder: &Path) -> rusqlite::Connection {
        rusqlite::Connection::open(folder.join("foundry.db")).unwrap()
    }

    #[test]
    fn a_result_that_could_not_be_stored_is_kept_and_the_button_is_not_pressed_again() {
        let folder = Arc::new(OnceLock::<PathBuf>::new());
        let mut me = Machine::with(
            ME,
            &github(&["factory:stuck"]),
            Pressed::Answered {
                status: 409,
                body: json!({ "error": "The run is live." }),
            },
            shown(),
            |_| {
                let folder = folder.clone();
                Some(Box::new(move || {
                    let full = "CREATE TRIGGER full BEFORE INSERT ON factory_records BEGIN \
                                SELECT RAISE(ABORT, 'the disk is full'); END;";
                    beside(folder.get().unwrap()).execute_batch(full).unwrap();
                }))
            },
            false,
        );
        folder.set(me._dir.path().to_path_buf()).unwrap();
        me.asked_to(&json!([{ "do": "retry", "run": run(1) }]));
        assert!(me.acting.turn().is_err());
        assert_eq!(me.states(), [DirectorActionState::Asked]);
        assert!(me.acting.turn().is_err());
        beside(me._dir.path())
            .execute_batch("DROP TRIGGER full")
            .unwrap();
        me.settle();
        assert_eq!(me.states(), [refusal("The run is live.")]);
        assert_eq!(me.presses().len(), 1);
    }

    #[test]
    fn a_refused_name_and_a_repo_no_project_works_press_nothing() {
        let mut me = Machine::new(ME, &github(&[]));
        me.asked_to(&json!([
            { "do": "merge", "run": run(1) },
            { "do": "label", "repo": "acme/other", "issue": 6, "label": "factory:ready" },
        ]));
        me.settle();
        assert_eq!(me.presses(), []);
        assert_eq!(
            me.states(),
            [
                refusal(NOT_AN_ACTION),
                refusal("No project works acme/other.")
            ]
        );
    }

    #[test]
    fn an_action_a_later_build_adds_is_refused_and_the_rest_are_done() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.message(1);
        me.thread()
            .reply_with(
                DirectorMessageId(Uuid::from_u128(1)),
                DirectorAnswer::Answered {
                    text: "On it.".into(),
                },
                None,
                Acted {
                    actions: vec![DirectorAct::Unknown, DirectorAct::Stop { run: run(1) }],
                    ..Acted::default()
                },
            )
            .unwrap();
        me.settle();
        assert_eq!(me.states(), [refusal(NEWER_ACT), DirectorActionState::Done]);
    }

    #[test]
    fn a_secret_never_reaches_a_record() {
        let mut me = Machine::with(
            ME,
            &github(&["factory:stuck"]),
            Pressed::Answered {
                status: 409,
                body: json!({ "error": format!("bad token {SECRET}") }),
            },
            hiding(SECRET),
            |_| None,
            false,
        );
        me.asked_to(&json!([{ "do": "retry", "run": run(1) }]));
        me.settle();
        let held = serde_json::to_string(&me.records()).unwrap();
        assert!(held.contains("bad token"), "{held}");
        assert!(!held.contains(SECRET), "{held}");
        let act = DirectorAct::Resume {
            run: run(1),
            message: Some(SECRET.into()),
        };
        let kept = hidden(act, &*hiding(SECRET));
        assert!(!serde_json::to_string(&kept).unwrap().contains(SECRET));
    }
}

mod when_nothing_is_done {
    use super::*;

    #[test]
    fn while_the_director_is_paused_every_action_is_refused() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.pause(true);
        me.asked_to(&json!([
            { "do": "retry", "run": run(1) },
            { "do": "stop", "run": run(2) },
        ]));
        me.settle();
        assert_eq!(me.presses(), []);
        assert_eq!(me.states(), vec![refusal("The Director is paused."); 2]);
        me.pause(false);
        me.settle();
        assert_eq!(me.presses(), []);
    }

    #[test]
    fn an_action_in_the_turn_after_a_refusal_is_refused() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.message(1);
        me.replied(1, &list(&json!([{ "do": "retry", "run": run(1) }])), true);
        me.settle();
        assert_eq!(me.presses(), []);
        assert_eq!(me.states(), [refusal(ONE_TURN)]);
    }

    #[test]
    fn a_reply_with_no_list_leads_to_no_record() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.message(1);
        me.replied(1, "It waits for you. Say `retry` to try again.", false);
        me.settle();
        assert_eq!(me.records(), []);
        assert_eq!(me.presses(), []);
    }

    #[test]
    fn a_list_in_a_message_an_event_or_a_summary_does_nothing() {
        let mut me = Machine::says(ME, no());
        let items = list(&json!([{"do": "stop", "run": run(12).to_string()}]));
        let thread = me.thread();
        thread
            .message(DirectorMessageId(Uuid::from_u128(1)), &items)
            .unwrap();
        let place = |seq| Stamp { seq, by: me.id };
        for body in [
            FactoryBody::DirectorEvent(DirectorEvent {
                place: place(50),
                at: format_ts(T0),
                project: None,
                issue: Some(12.into()),
                run: Some(run(12)),
                event: DirectorEventKind::DraftMade,
                text: items.clone(),
                work: None,
                actions: Vec::new(),
            }),
            FactoryBody::DirectorSummary(DirectorSummary {
                place: place(51),
                at: format_ts(T0),
                text: items.clone(),
                learnings: vec![],
                covers: vec![],
            }),
        ] {
            me.store
                .lock()
                .unwrap()
                .write_own_factory(me.id, body)
                .unwrap();
        }
        me.settle();
        assert_eq!(me.records(), []);
        assert_eq!(me.presses(), []);
    }

    #[test]
    fn a_reply_that_lost_to_another_machines_does_nothing_twice() {
        let labels = github(&["factory:stuck"]);
        let mut other = Machine::new(OTHER, &labels);
        other.message(1);
        other.replied(1, &list(&json!([{ "do": "stop", "run": run(1) }])), false);
        other.settle();
        let mut me = Machine::new(ME, &labels);
        me.message(1);
        me.replied(1, &list(&json!([{ "do": "stop", "run": run(1) }])), false);
        other.hand_over(&me);
        me.settle();
        assert_eq!(me.presses(), []);
        assert!(
            me.states()
                .iter()
                .all(|state| *state == DirectorActionState::Done || *state == refusal(OTHER_REPLY)),
            "{:?}",
            me.states()
        );
    }
}

mod a_takeover_in_the_middle {
    use super::*;

    type Change = Box<dyn Fn(&Arc<Mutex<Store>>, &GitHub) + Send + Sync>;

    fn writes(body: impl Fn() -> FactoryBody + Send + Sync + 'static) -> Change {
        Box::new(move |store, _| {
            store
                .lock()
                .unwrap()
                .write_own_factory(machine(ME), body())
                .unwrap();
        })
    }

    fn relabels(label: &'static str) -> Change {
        Box::new(move |_, github| *github.lock().unwrap() = Some(vec![label.to_owned()]))
    }

    fn resume_ask(message: &str) -> FactoryBody {
        FactoryBody::ResumeAsk(ResumeAsk {
            run: run(1),
            generation: 1,
            session: SessionId(Uuid::from_u128(5)),
            asked_by: ResumeAsker::Card {
                machine: machine(ME),
            },
            message: Some(message.to_owned()),
            used: vec![],
            public_reason: false,
            state: ResumeState::Starting,
        })
    }

    fn given(text: &str) -> Vec<GivenAnswer> {
        vec![GivenAnswer {
            id: "a".into(),
            kind: AnswerKind::Fix,
            text: text.into(),
        }]
    }

    fn run_answer(text: &str, resumed: bool, failed: Option<AnswerFailure>) -> FactoryBody {
        FactoryBody::RunAnswer(RunAnswerRecord {
            run: run(1),
            generation: 1,
            answers: given(text),
            logins: vec![],
            posted: None,
            resumed,
            failed,
        })
    }

    fn posted_answer(failed: Option<AnswerFailure>) -> FactoryBody {
        let FactoryBody::RunAnswer(record) = run_answer("b", false, failed) else {
            unreachable!()
        };
        FactoryBody::RunAnswer(RunAnswerRecord {
            posted: Some("https://github.com/acme/app/pull/2#issuecomment-1".into()),
            ..record
        })
    }

    fn drafted(state: DirectorState, sent: Option<&str>) -> FactoryBody {
        FactoryBody::Director(DirectorRecord {
            run: run(1),
            generation: 1,
            stop: DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            },
            title_digest: "a".repeat(64),
            body_digest: "b".repeat(64),
            approved_at: format_ts(T0),
            approved_by: "tom".into(),
            state,
            reason: None,
            draft: Some(DirectorDraft::Answer {
                text: "drafted".into(),
                citations: vec![],
                learnings: vec![],
            }),
            comment: None,
            decision: sent.map(|text| DirectorDecision::SentEdited {
                machine: machine(ME),
                text: text.to_owned(),
            }),
            decided: None,
            posted_by: None,
            apps: vec![],
            refused_label: None,
        })
    }

    fn stop_requested() -> FactoryBody {
        FactoryBody::RunEvent(RunEvent {
            run: run(1),
            generation: 1,
            ts: format_ts(T0),
            ms: T0,
            event: STOP_REQUESTED.into(),
            data: json!({ "by": "operator" }),
            cause: None,
        })
    }

    struct Case {
        name: &'static str,
        act: Value,
        ready: Vec<FactoryBody>,
        effect: Change,
        elsewhere: Option<Change>,
    }

    fn cases() -> Vec<Case> {
        let waiting = || vec![drafted(DirectorState::Drafted, None)];
        vec![
            Case {
                name: "retry",
                act: json!({ "do": "retry", "run": run(1) }),
                ready: vec![],
                effect: relabels("factory:ready"),
                elsewhere: Some(relabels("factory:pr-open")),
            },
            Case {
                name: "resume",
                act: json!({ "do": "resume", "run": run(1), "message": "go on" }),
                ready: vec![],
                effect: writes(|| resume_ask("go on")),
                elsewhere: Some(writes(|| resume_ask("a person's words"))),
            },
            Case {
                name: "answer with the question's answers",
                act: json!({ "do": "answer", "run": run(1), "answers": given("b") }),
                ready: vec![],
                effect: writes(|| run_answer("b", true, None)),
                elsewhere: Some(writes(|| run_answer("a person's words", true, None))),
            },
            Case {
                name: "answer with text",
                act: json!({ "do": "answer", "run": run(1), "text": "yes" }),
                ready: waiting(),
                effect: writes(|| drafted(DirectorState::Posted, Some("yes"))),
                elsewhere: Some(writes(|| {
                    drafted(DirectorState::Posted, Some("a person's words"))
                })),
            },
            Case {
                name: "answer with the draft",
                act: json!({ "do": "answer", "run": run(1) }),
                ready: waiting(),
                effect: writes(|| drafted(DirectorState::Posted, None)),
                elsewhere: Some(writes(|| drafted(DirectorState::Left, None))),
            },
            Case {
                name: "stop",
                act: json!({ "do": "stop", "run": run(1) }),
                ready: vec![],
                effect: writes(stop_requested),
                elsewhere: None,
            },
            Case {
                name: "label",
                act: json!({ "do": "label", "repo": REPO, "issue": 1,
                    "label": "factory:ready" }),
                ready: vec![],
                effect: relabels("factory:ready"),
                elsewhere: Some(relabels("factory:building")),
            },
        ]
    }

    fn taken_over(case: &Case, change: Option<Change>, labels: &GitHub) -> Machine {
        let github = labels.clone();
        let mut first = Machine::with(
            ME,
            labels,
            no(),
            shown(),
            |store| change.map(|change| -> Effect { Box::new(move || change(&store, &github)) }),
            true,
        );
        for body in &case.ready {
            first
                .store
                .lock()
                .unwrap()
                .write_own_factory(machine(ME), body.clone())
                .unwrap();
        }
        first.asked_to(&json!([case.act]));
        let stopped = catch_unwind(AssertUnwindSafe(|| first.acting.turn()));
        assert!(stopped.is_err(), "{}", case.name);
        assert_eq!(first.presses().len(), 1, "{}", case.name);
        assert_eq!(
            first.states(),
            [DirectorActionState::Asked],
            "{}",
            case.name
        );

        let mut next = Machine::new(OTHER, labels);
        first.hand_over(&next);
        next.settle();
        next
    }

    #[test]
    fn after_the_effect_and_before_the_result_it_is_done_and_not_pressed_again() {
        for mut case in cases() {
            let effect = std::mem::replace(&mut case.effect, relabels("unused"));
            let next = taken_over(&case, Some(effect), &github(&["factory:stuck"]));
            assert_eq!(next.presses(), [], "{}", case.name);
            assert_eq!(next.states(), [DirectorActionState::Done], "{}", case.name);
        }
    }

    #[test]
    fn before_the_effect_it_is_pressed_once_more() {
        for case in cases() {
            let next = taken_over(&case, None, &github(&["factory:stuck"]));
            assert_eq!(next.presses().len(), 1, "{}", case.name);
            assert_eq!(next.states(), [DirectorActionState::Done], "{}", case.name);
        }
    }

    #[test]
    fn one_it_cannot_check_is_unknown_and_not_pressed_again() {
        for mut case in cases() {
            let Some(elsewhere) = case.elsewhere.take() else {
                continue;
            };
            let next = taken_over(&case, Some(elsewhere), &github(&["factory:stuck"]));
            assert_eq!(next.presses(), [], "{}", case.name);
            assert!(
                matches!(next.states()[..], [DirectorActionState::Unknown { .. }]),
                "{}: {:?}",
                case.name,
                next.states()
            );
        }
    }

    #[test]
    fn labels_that_cannot_be_read_leave_a_retry_and_a_label_unknown() {
        for case in cases()
            .iter()
            .filter(|case| ["retry", "label"].contains(&case.name))
        {
            let next = taken_over(
                case,
                Some(Box::new(|_, github| *github.lock().unwrap() = None)),
                &github(&["factory:stuck"]),
            );
            assert_eq!(next.presses(), [], "{}", case.name);
            assert_eq!(next.states(), [unknown(LABELS_UNREAD)], "{}", case.name);
        }
    }

    #[test]
    fn a_retry_whose_next_attempt_began_is_done() {
        let case = cases().remove(0);
        let begun = writes(|| {
            FactoryBody::RunEvent(RunEvent {
                run: RunId::new(REPO, 1, 2).unwrap(),
                generation: 1,
                ts: format_ts(T0),
                ms: T0,
                event: "claimed".into(),
                data: json!({}),
                cause: None,
            })
        });
        let next = taken_over(&case, Some(begun), &github(&["factory:stuck"]));
        assert_eq!(next.presses(), []);
        assert_eq!(next.states(), [DirectorActionState::Done]);
    }

    fn post_failed(unanswered: bool) -> AnswerFailure {
        AnswerFailure {
            part: AnswerPart::Post,
            reason: "GitHub said no.".into(),
            unanswered,
        }
    }

    #[test]
    fn an_answer_kept_and_not_known_to_be_posted_and_resumed_is_unknown() {
        for failed in [None, Some(post_failed(true))] {
            let case = cases().remove(2);
            let kept = failed.clone();
            let kept = writes(move || run_answer("b", false, kept.clone()));
            let next = taken_over(&case, Some(kept), &github(&["factory:stuck"]));
            assert_eq!(next.presses(), []);
            assert_eq!(next.states(), [unknown(ANSWER_UNFINISHED)], "{failed:?}");
        }
    }

    #[test]
    fn answers_posted_before_the_run_failed_to_resume_are_unknown_and_say_they_are_public() {
        let resume_failed = |unanswered| AnswerFailure {
            part: AnswerPart::Resume,
            ..post_failed(unanswered)
        };
        let public = "The answers were posted on the pull request, but the run is not known to \
                      have been resumed.";
        for (failed, reason) in [
            (None, public.to_owned()),
            (
                Some(resume_failed(false)),
                format!("{public} GitHub said no."),
            ),
            (
                Some(resume_failed(true)),
                format!("{public} GitHub said no."),
            ),
        ] {
            let case = cases().remove(2);
            let kept = writes(move || posted_answer(failed.clone()));
            let next = taken_over(&case, Some(kept), &github(&["factory:stuck"]));
            assert_eq!(next.presses(), []);
            assert_eq!(next.states(), [unknown(&reason)]);
        }
    }

    #[test]
    fn a_lost_answer_press_after_the_answers_were_posted_is_unknown_and_says_they_are_public() {
        let resume_failed = AnswerFailure {
            part: AnswerPart::Resume,
            ..post_failed(false)
        };
        let public = "The answers were posted on the pull request, but the run is not known to \
                      have been resumed.";
        for (failed, reason) in [
            (None, public.to_owned()),
            (Some(resume_failed), format!("{public} GitHub said no.")),
        ] {
            for says in super::pressing_the_card::lost() {
                let failed = failed.clone();
                let mut me = Machine::with(
                    ME,
                    &github(&["factory:stuck"]),
                    says.clone(),
                    shown(),
                    |store| {
                        Some(Box::new(move || {
                            let kept = posted_answer(failed.clone());
                            let mut store = store.lock().unwrap();
                            store.write_own_factory(machine(ME), kept).unwrap();
                        }))
                    },
                    false,
                );
                me.asked_to(&json!([{ "do": "answer", "run": run(1), "answers": given("b") }]));
                me.settle();
                assert_eq!(me.states(), [unknown(&reason)], "{says:?}");
                assert_eq!(me.presses().len(), 1, "{says:?}");
            }
        }
    }

    #[test]
    fn a_draft_sent_and_back_at_drafted_is_unknown_and_not_sent_again() {
        for name in ["answer with text", "answer with the draft"] {
            let case = cases()
                .into_iter()
                .find(|case| case.name == name)
                .expect("the case is listed");
            let back = writes(|| {
                let FactoryBody::Director(record) = drafted(DirectorState::Drafted, None) else {
                    unreachable!()
                };
                FactoryBody::Director(DirectorRecord {
                    reason: Some("The post did not reach GitHub. Send again.".into()),
                    ..record
                })
            });
            let next = taken_over(&case, Some(back), &github(&["factory:needs-info"]));
            assert_eq!(next.presses(), [], "{name}");
            assert_eq!(next.states(), [unknown(MOVED_ON)], "{name}");
        }
    }

    #[test]
    fn a_draft_posted_and_then_dead_is_unknown_with_the_reason_of_the_card() {
        let mut me = Machine::with(
            ME,
            &github(&["factory:needs-info"]),
            Pressed::Answered {
                status: 504,
                body: json!({ "error": "It was posted, and the issue was not set." }),
            },
            shown(),
            |store| {
                Some(Box::new(move || {
                    let dead = drafted(DirectorState::Dead, None);
                    let mut store = store.lock().unwrap();
                    store.write_own_factory(machine(ME), dead).unwrap();
                }))
            },
            false,
        );
        let waiting = drafted(DirectorState::Drafted, None);
        me.store
            .lock()
            .unwrap()
            .write_own_factory(machine(ME), waiting)
            .unwrap();
        me.asked_to(&json!([{ "do": "answer", "run": run(1) }]));
        me.settle();
        assert_eq!(
            me.states(),
            [unknown("It was posted, and the issue was not set.")]
        );
        assert_eq!(me.presses().len(), 1);
    }

    #[test]
    fn an_answer_that_was_kept_and_then_failed_is_refused_with_its_reason() {
        let case = cases().remove(2);
        let failed = writes(|| run_answer("b", false, Some(post_failed(false))));
        let next = taken_over(&case, Some(failed), &github(&["factory:stuck"]));
        assert_eq!(next.presses(), []);
        assert_eq!(next.states(), [refusal("GitHub said no.")]);
    }

    #[test]
    fn an_action_begun_before_the_pause_and_not_done_is_refused() {
        let labels = github(&["factory:stuck"]);
        let mut first = Machine::with(ME, &labels, no(), shown(), |_| None, true);
        first.asked_to(&json!([{ "do": "stop", "run": run(1) }]));
        assert!(catch_unwind(AssertUnwindSafe(|| first.acting.turn())).is_err());
        let mut next = Machine::new(OTHER, &labels);
        first.hand_over(&next);
        next.pause(true);
        next.settle();
        assert_eq!(next.presses(), []);
        assert_eq!(next.states(), [refusal(PAUSED)]);
    }
}

mod the_turn_after {
    use super::*;

    fn thread(me: &Machine) -> (Vec<FactoryBody>, Results) {
        let held = me.store.lock().unwrap().director_thread().unwrap();
        (held, Results::of(me.records()))
    }

    #[test]
    fn it_is_owed_once_every_action_ended_and_one_was_refused() {
        let mut me = Machine::says(
            ME,
            Pressed::Answered {
                status: 409,
                body: json!({ "error": "no" }),
            },
        );
        me.asked_to(&json!([
            { "do": "retry", "run": run(1) },
            { "do": "retry", "run": run(2) },
        ]));
        me.acting.turn().unwrap();
        let (held, results) = thread(&me);
        assert!(working(&held, &results));
        assert_eq!(next_turn(&held, &results).map(|due| due.message), None);
        me.settle();
        let (held, results) = thread(&me);
        assert!(!working(&held, &results));
        assert_eq!(
            next_turn(&held, &results).map(|due| due.message),
            Some(DirectorMessageId(Uuid::from_u128(1)))
        );
        me.replied(1, "The two were refused.", true);
        let (held, results) = thread(&me);
        assert_eq!(next_turn(&held, &results).map(|due| due.message), None);
    }

    #[test]
    fn it_is_not_owed_when_every_action_was_done() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.asked_to(&json!([{ "do": "retry", "run": run(1) }]));
        me.settle();
        let (held, results) = thread(&me);
        assert_eq!(next_turn(&held, &results).map(|due| due.message), None);
    }
}

mod comments_and_closes {
    use foundry_proto::director_thread::CloseReason;

    use super::*;

    fn comment(text: &str) -> Value {
        json!({ "do": "comment", "repo": REPO, "issue": 5, "text": text })
    }

    fn close() -> Value {
        json!({ "do": "close", "repo": REPO, "issue": 5, "reason": "duplicate", "other": "#9" })
    }

    fn not_taken(item: Value) -> String {
        let name = item["do"].as_str().unwrap().to_owned();
        match listed(&list(&json!([item]))).actions.remove(0) {
            DirectorAct::NotTaken { name: held, reason } if held == name => reason,
            other => panic!("{other:?} was taken"),
        }
    }

    fn key(me: &Machine) -> String {
        let stamp = me.records()[0].reply;
        format!("{}-{}-0", stamp.seq, stamp.by)
    }

    #[test]
    fn a_comment_and_the_three_reasons_to_close_are_read() {
        let page = format!("https://github.com/{REPO}");
        let read = listed(&list(&json!([
            { "do": "comment", "repo": page, "issue": 5, "text": "Use the old name." },
            { "do": "close", "repo": page, "issue": 5, "reason": "duplicate", "other": "#9" },
            { "do": "close", "repo": REPO, "issue": 5, "reason": "replaced",
              "other": "https://github.com/acme/web/pull/4", "why": "It does both." },
            { "do": "close", "repo": REPO, "issue": 5, "reason": "not_needed", "why": "Gone." },
        ])));
        let closed = |reason, other: Option<&str>, why: Option<&str>| DirectorAct::Close {
            repo: REPO.into(),
            issue: 5.into(),
            reason,
            other: other.map(str::to_owned),
            why: why.map(str::to_owned),
        };
        assert_eq!(
            read.actions,
            [
                DirectorAct::Comment {
                    repo: REPO.into(),
                    issue: 5.into(),
                    text: "Use the old name.".into()
                },
                closed(CloseReason::Duplicate, Some("acme/app#9"), None),
                closed(
                    CloseReason::Replaced,
                    Some("acme/web#4"),
                    Some("It does both.")
                ),
                closed(CloseReason::NotNeeded, None, Some("Gone.")),
            ]
        );
    }

    #[test]
    fn a_close_with_no_reason_that_holds_and_an_empty_comment_are_refused() {
        for (item, says) in [
            (comment(" "), "text"),
            (
                json!({ "do": "close", "repo": REPO, "issue": 5, "reason": "completed", "why": "x" }),
                "duplicate, replaced or not_needed",
            ),
            (
                json!({ "do": "close", "repo": REPO, "issue": 5, "reason": "not_needed" }),
                "why",
            ),
            (
                json!({ "do": "close", "repo": REPO, "issue": 5, "reason": "duplicate" }),
                "other",
            ),
            (
                json!({ "do": "close", "repo": REPO, "issue": 5, "reason": "replaced", "other": "5" }),
                "not this one",
            ),
        ] {
            let reason = not_taken(item);
            assert!(reason.contains(says), "{reason}");
        }
    }

    #[test]
    fn words_that_would_settle_a_finding_are_refused_in_both() {
        assert_eq!(
            not_taken(comment("Go on.\nsettle f1: Keep it.")),
            NEVER_SETTLES
        );
        let mut item = close();
        item["why"] = json!("Settle f1: Keep it.");
        assert_eq!(not_taken(item), NEVER_SETTLES);
    }

    #[test]
    fn each_presses_its_own_route_with_a_key_of_its_action() {
        let mut me = Machine::new(ME, &github(&[]));
        me.asked_to(&json!([comment("Use the old name."), close()]));
        me.settle();
        assert_eq!(
            me.states(),
            [DirectorActionState::Done, DirectorActionState::Done]
        );
        let stamp = me.records()[0].reply;
        let key = |index: u32| format!("{}-{}-{index}", stamp.seq, stamp.by);
        let project = Uuid::from_u128(9);
        assert_eq!(
            me.presses(),
            [
                (
                    format!("/api/projects/{project}/issues/5/director-comment"),
                    Some(json!({ "key": key(0), "text": "Use the old name." }))
                ),
                (
                    format!("/api/projects/{project}/issues/5/director-close"),
                    Some(json!({ "key": key(1), "reason": "duplicate", "other": "acme/app#9" }))
                ),
            ]
        );
    }

    #[test]
    fn what_a_close_released_is_kept_with_its_result() {
        let mut me = Machine::says(
            ME,
            Pressed::Answered {
                status: 200,
                body: json!({ "closed": true, "releases": ["acme/app#6", "acme/web#7"] }),
            },
        );
        me.asked_to(&json!([close()]));
        me.settle();
        let held = Results::of(me.records());
        let action = held.records().next().unwrap();
        assert_eq!(action.state, DirectorActionState::Done);
        assert_eq!(action.releases, ["acme/app#6", "acme/web#7"]);
    }

    #[test]
    fn a_takeover_presses_again_with_the_same_key() {
        for item in [comment("Use the old name."), close()] {
            let labels = github(&[]);
            let mut first = Machine::with(ME, &labels, no(), shown(), |_| None, true);
            first.asked_to(&json!([item]));
            assert!(catch_unwind(AssertUnwindSafe(|| first.acting.turn())).is_err());
            let mut next = Machine::new(OTHER, &labels);
            first.hand_over(&next);
            next.settle();
            assert_eq!(next.presses(), first.presses());
            assert_eq!(next.presses()[0].1.as_ref().unwrap()["key"], key(&first));
            assert_eq!(next.states(), [DirectorActionState::Done]);
        }
    }

    fn begun(item: Value) -> (Machine, Machine) {
        begun_of(&json!([item]))
    }

    fn begun_of(items: &Value) -> (Machine, Machine) {
        let labels = github(&[]);
        let mut first = Machine::with(ME, &labels, no(), shown(), |_| None, true);
        first.asked_to(items);
        assert!(catch_unwind(AssertUnwindSafe(|| first.acting.turn())).is_err());
        let next = Machine::new(OTHER, &labels);
        first.hand_over(&next);
        (first, next)
    }

    fn no_lease() -> Pressed {
        Pressed::Answered {
            status: 409,
            body: json!({
                "error": "no machine is known to hold the lease of acme/app",
                "reason": NO_LEASE,
            }),
        }
    }

    fn out_of_reach() -> Pressed {
        Pressed::Answered {
            status: 503,
            body: json!({ "error": "the machine cannot be reached" }),
        }
    }

    #[test]
    fn a_takeover_while_no_machine_holds_the_lease_presses_until_one_does() {
        for item in [comment("Use the old name."), close()] {
            for says in [no_lease(), out_of_reach()] {
                let (first, mut next) = begun(item.clone());
                *next.cards.says.lock().unwrap() = says;
                next.acting.turn().unwrap();
                let written = next.records().len();
                next.acting.turn().unwrap();
                assert_eq!(next.presses().len(), 2);
                assert_eq!(next.records().len(), written);
                assert_eq!(next.states(), [DirectorActionState::Asked]);

                *next.cards.says.lock().unwrap() = no();
                next.settle();
                assert_eq!(next.states(), [DirectorActionState::Done]);
                assert_eq!(next.presses().len(), 3);
                assert!(
                    next.presses()
                        .iter()
                        .all(|press| *press == first.presses()[0])
                );
            }
        }
    }

    #[test]
    fn a_takeover_that_waits_for_the_lease_writes_its_record_once() {
        let (_first, mut next) = begun(close());
        *next.cards.says.lock().unwrap() = no_lease();
        next.acting.turn().unwrap();
        let written = next.store.lock().unwrap().thread_revision().unwrap();
        next.settle();
        assert_eq!(
            next.store.lock().unwrap().thread_revision().unwrap(),
            written
        );
    }

    #[test]
    fn a_takeover_that_never_finds_the_lease_ends_unknown() {
        let (_first, mut next) = begun(close());
        *next.cards.says.lock().unwrap() = no_lease();
        for _ in 0..WAITS {
            next.acting.turn().unwrap();
        }
        assert_eq!(next.states(), [DirectorActionState::Asked]);
        next.settle();
        assert_eq!(
            next.states(),
            [unknown(&format!(
                "{HALF_DONE} no machine is known to hold the lease of acme/app"
            ))]
        );
        assert_eq!(next.presses().len(), WAITS as usize + 1);
    }

    #[test]
    fn a_coordinator_that_takes_the_role_again_waits_from_the_start() {
        let (_first, mut next) = begun(close());
        *next.cards.says.lock().unwrap() = no_lease();
        for _ in 0..WAITS {
            next.acting.turn().unwrap();
        }
        next.acting.stop(&FakeThreads::default());
        next.acting.turn().unwrap();
        assert_eq!(next.states(), [DirectorActionState::Asked]);
    }

    #[test]
    fn an_action_that_waits_for_the_lease_holds_back_only_its_own_projects() {
        let elsewhere =
            json!({ "do": "label", "repo": "acme/other", "issue": 6, "label": "factory:ready" });
        let (_first, mut next) =
            begun_of(&json!([close(), elsewhere, comment("Use the old name.")]));
        *next.cards.says.lock().unwrap() = no_lease();
        for _ in 0..3 {
            next.acting.turn().unwrap();
        }
        assert_eq!(
            next.states(),
            [
                DirectorActionState::Asked,
                refusal("No project works acme/other.")
            ]
        );
        assert!(
            next.presses()
                .iter()
                .all(|(path, _)| path.ends_with("/director-close")),
            "{:?}",
            next.presses()
        );

        *next.cards.says.lock().unwrap() = no();
        next.settle();
        let states = next.states();
        assert_eq!(states[0], DirectorActionState::Done);
        assert_eq!(states[2], DirectorActionState::Done);
        assert!(
            next.presses()
                .last()
                .unwrap()
                .0
                .ends_with("/director-comment")
        );
    }

    #[test]
    fn an_action_on_a_run_waits_behind_its_projects_comment() {
        for (button, act) in [
            ("/retry", json!({ "do": "retry", "run": run(5) })),
            (
                "/resume",
                json!({ "do": "resume", "run": run(5), "message": "go on" }),
            ),
            (
                "/send",
                json!({ "do": "answer", "run": run(5), "text": "yes" }),
            ),
            ("/stop", json!({ "do": "stop", "run": run(5) })),
        ] {
            let (_first, mut next) = begun_of(&json!([comment("Use the old name."), act]));
            *next.cards.says.lock().unwrap() = no_lease();
            for _ in 0..3 {
                next.acting.turn().unwrap();
            }
            let held = next.presses();
            assert!(!held.is_empty());
            assert!(
                held.iter()
                    .all(|(path, _)| path.ends_with("/director-comment")),
                "{act}: {held:?}"
            );
            assert_eq!(next.states(), [DirectorActionState::Asked]);

            *next.cards.says.lock().unwrap() = no();
            next.settle();
            assert_eq!(
                next.states(),
                [DirectorActionState::Done, DirectorActionState::Done]
            );
            let pressed = next.presses().split_off(held.len());
            assert_eq!(pressed.len(), 2, "{pressed:?}");
            assert!(pressed[0].0.ends_with("/director-comment"), "{pressed:?}");
            assert!(pressed[1].0.ends_with(button), "{pressed:?}");
        }
    }

    #[test]
    fn a_takeover_refused_for_another_reason_is_unknown() {
        for item in [comment("Use the old name."), close()] {
            let (_first, mut next) = begun(item);
            *next.cards.says.lock().unwrap() = Pressed::Answered {
                status: 409,
                body: json!({ "error": "a run is building it" }),
            };
            next.settle();
            assert_eq!(next.presses().len(), 1);
            assert_eq!(
                next.states(),
                [unknown(&format!("{HALF_DONE} a run is building it"))]
            );
        }
    }

    #[test]
    fn a_first_press_with_no_lease_held_is_refused() {
        for item in [comment("Use the old name."), close()] {
            let mut me = Machine::says(ME, no_lease());
            me.asked_to(&json!([item]));
            me.settle();
            assert_eq!(me.presses().len(), 1);
            assert_eq!(
                me.states(),
                [refused("no machine is known to hold the lease of acme/app")]
            );
        }
    }

    #[test]
    fn one_begun_before_the_pause_may_have_commented_so_it_is_unknown() {
        for item in [comment("Use the old name."), close()] {
            let labels = github(&[]);
            let mut first = Machine::with(ME, &labels, no(), shown(), |_| None, true);
            first.asked_to(&json!([item]));
            assert!(catch_unwind(AssertUnwindSafe(|| first.acting.turn())).is_err());
            let mut next = Machine::new(OTHER, &labels);
            first.hand_over(&next);
            next.pause(true);
            next.settle();
            assert_eq!(next.presses(), []);
            let states = next.states();
            let [DirectorActionState::Unknown { reason }] = &states[..] else {
                panic!("{states:?}");
            };
            assert!(reason.ends_with(PAUSED), "{reason}");
        }
    }

    #[test]
    fn a_lost_answer_leaves_either_unknown() {
        for item in [comment("Use the old name."), close()] {
            let mut me = Machine::says(ME, Pressed::Lost("no answer".into()));
            me.asked_to(&json!([item]));
            me.settle();
            assert_eq!(me.presses().len(), 1);
            assert_eq!(me.states(), [unknown("no answer")]);
        }
    }

    #[test]
    fn a_secret_in_what_a_close_released_never_reaches_the_record() {
        let mut me = Machine::with(
            ME,
            &github(&[]),
            Pressed::Answered {
                status: 200,
                body: json!({ "releases": [SECRET] }),
            },
            hiding(SECRET),
            |_| None,
            false,
        );
        me.asked_to(&json!([close()]));
        me.settle();
        let held = Results::of(me.records());
        assert_eq!(held.records().next().unwrap().releases.len(), 1);
        assert!(!format!("{:?}", me.records()).contains(SECRET));
    }
}

mod queue_note {
    use foundry_proto::factory::QueueNoteState;

    use super::*;
    use crate::factory::queue_records::QueueRecords;
    use crate::store::Op;

    const NOTE: &str = "#12 first, please.";

    fn project() -> ProjectId {
        ProjectId(Uuid::from_u128(9))
    }

    fn asks(note: &str) -> Value {
        json!([{ "do": "queue_note", "repo": REPO, "note": note }])
    }

    fn place(me: &Machine) -> Stamp {
        let held = me.store.lock().unwrap().director_thread().unwrap();
        held.iter()
            .find_map(|body| match body {
                FactoryBody::DirectorReply(reply) => Some(reply.place),
                _ => None,
            })
            .unwrap()
    }

    fn queue(me: &Machine) -> QueueRecords {
        QueueRecords::new(me.store.clone(), me.id, 3, shown())
    }

    fn hears(me: &Machine, ended: QueueNoteState) {
        let queue = queue(me);
        queue.note(project(), place(me), 0, NOTE).unwrap();
        queue
            .move_note(project(), place(me), 0, &QueueNoteState::Waiting, ended)
            .unwrap();
    }

    fn asked(me: &mut Machine) {
        me.asked_to(&asks(NOTE));
        me.settle();
        assert_eq!(me.states(), [DirectorActionState::Asked]);
    }

    #[test]
    fn it_is_passed_once_with_the_place_of_its_reply_and_waits() {
        let mut me = Machine::new(ME, &github(&[]));
        asked(&mut me);
        let body = json!({ "reply": place(&me), "index": 0, "note": NOTE });
        let path = format!("/api/projects/{}/merge-queue/note", project().0);
        assert_eq!(me.presses(), [(path, Some(body))]);
    }

    #[test]
    fn the_release_managers_reply_is_its_result() {
        let mut me = Machine::new(ME, &github(&[]));
        asked(&mut me);
        hears(
            &me,
            QueueNoteState::Answered {
                answer: "#12 is first.".into(),
            },
        );
        me.settle();
        assert_eq!(me.states(), [DirectorActionState::Done]);
        let results = Results::of(me.records());
        let held = results.records().next().unwrap();
        assert_eq!(held.result.as_deref(), Some("#12 is first."));
        assert_eq!(me.presses().len(), 1);
    }

    #[test]
    fn an_answered_note_ends_while_an_earlier_one_to_another_project_waits() {
        let mut me = Machine::new(ME, &github(&[]));
        let other = ProjectId(Uuid::from_u128(10));
        {
            let mut store = me.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.push(Project {
                id: other,
                name: "site".into(),
                repo: "https://github.com/acme/site".into(),
                login: None,
            });
            store.apply_settings(settings).unwrap();
        }
        me.asked_to(&json!([
            { "do": "queue_note", "repo": REPO, "note": NOTE },
            { "do": "queue_note", "repo": "acme/site", "note": NOTE },
        ]));
        me.settle();
        let waits = DirectorActionState::Asked;
        assert_eq!(me.states(), [waits.clone(), waits.clone()]);
        let queue = queue(&me);
        queue.note(other, place(&me), 1, NOTE).unwrap();
        let answered = QueueNoteState::Answered {
            answer: "Yes.".into(),
        };
        queue
            .move_note(other, place(&me), 1, &QueueNoteState::Waiting, answered)
            .unwrap();
        me.acting.turn().unwrap();
        assert_eq!(me.states(), [waits, DirectorActionState::Done]);
    }

    #[test]
    fn every_other_end_of_the_note_is_the_actions_with_its_reason() {
        for (ended, state) in [
            (
                QueueNoteState::NoReply,
                unknown("The Release Manager did not reply to the note."),
            ),
            (
                QueueNoteState::Refused {
                    reason: "it is off".into(),
                },
                refusal("it is off"),
            ),
            (
                QueueNoteState::Failed {
                    reason: "it moved".into(),
                },
                unknown("it moved"),
            ),
        ] {
            let mut me = Machine::new(ME, &github(&[]));
            asked(&mut me);
            hears(&me, ended);
            me.settle();
            assert_eq!(me.states(), [state]);
        }
    }

    #[test]
    fn a_note_of_500_characters_is_passed_and_a_longer_or_empty_one_is_refused() {
        let mut me = Machine::new(ME, &github(&[]));
        me.asked_to(&asks(&"é".repeat(500)));
        me.settle();
        assert_eq!(me.presses().len(), 1);
        for (note, reason) in [
            ("é".repeat(501), "A note is at most 500 characters."),
            ("  ".to_owned(), "The note is empty."),
        ] {
            let mut me = Machine::new(ME, &github(&[]));
            me.asked_to(&asks(&note));
            me.settle();
            assert_eq!(me.presses(), []);
            assert_eq!(me.states(), [refusal(reason)]);
        }
    }

    #[test]
    fn an_answer_that_leaves_it_unknown_waits_for_the_reply_and_passes_nothing_again() {
        for status in [500, 502, 504] {
            let body = json!({ "error": "the machine did not answer" });
            let mut me = Machine::says(ME, Pressed::Answered { status, body });
            asked(&mut me);
            hears(
                &me,
                QueueNoteState::Answered {
                    answer: "Done.".into(),
                },
            );
            me.settle();
            assert_eq!(me.states(), [DirectorActionState::Done], "{status}");
            assert_eq!(me.presses().len(), 1, "{status}");
        }
    }

    #[test]
    fn a_project_no_one_works_is_refused() {
        let mut me = Machine::new(ME, &github(&[]));
        me.asked_to(&json!([{ "do": "queue_note", "repo": "acme/other", "note": NOTE }]));
        me.settle();
        assert_eq!(me.presses(), []);
        assert_eq!(me.states(), [refusal("No project works acme/other.")]);
    }

    #[test]
    fn a_queue_that_refuses_the_note_is_the_actions_refusal() {
        let error = "the Release Manager is off for this project, so the note was not passed on";
        let mut me = Machine::says(
            ME,
            Pressed::Answered {
                status: 409,
                body: json!({ "error": error }),
            },
        );
        me.asked_to(&asks(NOTE));
        me.settle();
        assert_eq!(me.states(), [refusal(error)]);
    }

    #[test]
    fn what_is_asked_after_it_does_not_wait_for_the_reply_unless_it_is_for_the_same_queue() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.asked_to(&json!([
            { "do": "queue_note", "repo": REPO, "note": NOTE },
            { "do": "queue_note", "repo": "Acme/App", "note": "And #13." },
            { "do": "retry", "run": run(1) },
        ]));
        me.settle();
        assert_eq!(me.presses().len(), 2);
        hears(&me, QueueNoteState::NoReply);
        me.settle();
        assert_eq!(me.presses().len(), 3);
        assert_eq!(me.presses()[2].1.as_ref().unwrap()["note"], "And #13.");
    }

    #[test]
    fn a_look_while_only_notes_wait_reads_no_director_records() {
        let mut me = Machine::new(ME, &github(&[]));
        asked(&mut me);
        me.store.lock().unwrap().fail(Op::DirectorThread, 1);
        for _ in 0..5 {
            me.acting.turn().unwrap();
        }
        assert_eq!(me.store.lock().unwrap().failing(Op::DirectorThread), 1);
        me.store.lock().unwrap().fail(Op::DirectorThread, 0);
        hears(
            &me,
            QueueNoteState::Answered {
                answer: "#12 is first.".into(),
            },
        );
        me.store.lock().unwrap().fail(Op::DirectorThread, 1);
        me.acting.turn().unwrap();
        assert_eq!(me.states(), [DirectorActionState::Done]);
    }

    #[test]
    fn what_is_asked_while_a_note_waits_is_done_at_the_next_look() {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        asked(&mut me);
        me.message(2);
        me.replied(2, &list(&json!([{ "do": "retry", "run": run(1) }])), false);
        me.settle();
        assert_eq!(me.presses().len(), 2);
        assert_eq!(
            me.states(),
            [DirectorActionState::Asked, DirectorActionState::Done]
        );
    }

    #[test]
    fn a_note_that_never_reached_the_queue_and_one_never_answered_are_unknown() {
        for (kept, reason) in [
            (
                false,
                "The note is not known to have reached the merge queue.",
            ),
            (
                true,
                "The Release Manager did not reply to the note within 15 minutes. It may still read it.",
            ),
        ] {
            let mut me = Machine::says(ME, Pressed::Lost("no answer".into()));
            asked(&mut me);
            if kept {
                queue(&me).note(project(), place(&me), 0, NOTE).unwrap();
            }
            for _ in 0..1000 {
                me.acting.turn().unwrap();
            }
            assert_eq!(me.states(), [unknown(reason)]);
            assert_eq!(me.presses().len(), 1);
        }
    }

    #[test]
    fn the_machine_that_takes_over_waits_for_the_reply_and_passes_nothing_again() {
        let mut first = Machine::new(ME, &github(&[]));
        asked(&mut first);
        hears(
            &first,
            QueueNoteState::Answered {
                answer: "Done.".into(),
            },
        );
        let mut next = Machine::new(OTHER, &github(&[]));
        first.hand_over(&next);
        next.settle();
        assert_eq!(next.presses(), []);
        assert_eq!(next.states(), [DirectorActionState::Done]);
    }

    #[test]
    fn a_secret_in_the_reply_is_hidden() {
        let hide = hiding(SECRET);
        let mut me = Machine::with(ME, &github(&[]), no(), hide, |_| None, false);
        asked(&mut me);
        hears(
            &me,
            QueueNoteState::Answered {
                answer: format!("It is {SECRET}."),
            },
        );
        me.settle();
        assert_eq!(me.states(), [DirectorActionState::Done]);
        let said = format!("{:?}", me.records());
        assert!(!said.contains(SECRET), "{said}");
    }
}
