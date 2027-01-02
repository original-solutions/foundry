use std::sync::{Arc, Mutex};

use foundry_proto::director_thread::{DirectorAct, DirectorAction, DirectorActionState};
use foundry_proto::factory::{
    AgentCan, AgentHeld, FactoryBody, FactoryRecord, IssueKey, MachineHeld, Provider,
};
use foundry_proto::settings::{CouncilSeat, SeatAgent};
use foundryd::factory::director_thread::acts::{Cards, Pressed};
use foundryd::store::Applied;
use serde_json::{Value, json};

use super::director_message::{Director, first_turn, whole};
use super::{FakeTracker, Harness, LOGIN, Options, REPO, WAIT, codex, isolated, live};
use crate::{lock, until};

const ISSUE: u64 = 41;
const QUESTION: &str = "Should the export wait for approval, or start now?";
const WAITS: &str = "Propose it and wait for approval";
const STARTS: &str = "Start it now";
const LEANING: &str = "The export looks small";
const PROPOSED: &str = "factory:proposed";
const MODELS: [&str; 3] = ["fable", "opus", "sonnet"];
const ASKS_TOM: &str = "The council did not agree. Should the export wait for approval?";

struct Buttons {
    github: Arc<FakeTracker>,
    pressed: Mutex<Vec<(String, Value)>>,
}

impl Buttons {
    fn pressed(&self) -> Vec<(String, Value)> {
        lock(&self.pressed).clone()
    }
}

impl Cards for Buttons {
    fn press(&self, path: &str, body: Option<&Value>) -> Pressed {
        let body = body.cloned().unwrap_or_default();
        if let Some(label) = body["label"].as_str() {
            self.github.label(ISSUE, label, LOGIN);
        }
        lock(&self.pressed).push((path.to_owned(), body));
        Pressed::Answered {
            status: 204,
            body: Value::Null,
        }
    }

    fn labels(&self, _: &str, _: IssueKey) -> Option<Vec<String>> {
        Some(self.github.labels(ISSUE))
    }
}

pub(super) fn can_seat(provider: Provider) -> AgentHeld {
    AgentHeld {
        provider,
        seat: AgentCan {
            can: true,
            why: None,
            account_only: false,
        },
        ..codex::held()
    }
}

pub(super) fn can_run(h: &Harness, machine: usize, agents: Vec<AgentHeld>) {
    let daemon = &h.fleet.daemons[machine];
    let mut store = lock(&daemon.store);
    let version = store.own_next_factory_version().unwrap();
    let record = FactoryRecord {
        owner: daemon.id,
        version,
        body: FactoryBody::Held(MachineHeld {
            logins: vec![LOGIN.into()],
            skill: true,
            sandbox: Some(true),
            claude_unnamed: true,
            agents,
            ..Default::default()
        }),
    };
    assert_eq!(
        store.apply_factory(&record, daemon.id).unwrap(),
        Applied::Stored
    );
}

fn member(first: u32, last: u32) -> String {
    member_told_by("wait_prompt", first, last)
}

fn member_told_by(opening: &str, first: u32, last: u32) -> String {
    let turn = |told_by: &str, choice: u32, why: &str| {
        let said = format!("CHOICE: {choice}\nWHY: {why}");
        let said = serde_json::to_string(&said).unwrap();
        format!("- {told_by}\n- stop: {{last_assistant_message: {said}}}\n")
    };
    format!(
        "- hook: {{event: SessionStart}}\n{}{}- wait_input",
        turn(opening, first, "it touches every user"),
        turn("wait_prompt", last, "it is hard to undo"),
    )
}

fn with_actions(said: &str, actions: &Value) -> String {
    format!("{said}\n\n```actions\n{actions}\n```")
}

fn director_says(h: &Harness, turn: u32, said: &str) {
    let steps = format!(
        "{}- wait_input",
        first_turn(&format!("conv-director-{turn}"), said)
    );
    whole(&h.scripts, &format!("{turn}.sh"), &steps);
}

fn question_action(h: &Harness) -> Option<DirectorAction> {
    lock(&h.fleet.daemons[0].store)
        .director_actions()
        .unwrap()
        .into_iter()
        .find(|action| matches!(action.act, DirectorAct::Council { .. }))
}

fn line<'a>(thread: &'a Value, name: &str) -> Option<&'a Value> {
    thread["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["actions"].as_array())
        .flatten()
        .find(|line| line["act"]["do"] == name)
}

fn says(thread: &Value, text: &str) -> bool {
    thread["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry.to_string().contains(text))
}

struct Asked {
    h: Harness,
    buttons: Arc<Buttons>,
    director: Director,
    action: DirectorAction,
}

async fn asked(last_choices: [u32; 3], then: &[String]) -> Asked {
    let h = Harness::start(Options::default()).await;
    for machine in 1..h.fleet.daemons.len() {
        can_run(&h, machine, Vec::new());
    }
    h.edit_settings(|settings| {
        settings.council.members = MODELS
            .map(|model| CouncilSeat {
                model: Some(model.into()),
                ..Default::default()
            })
            .to_vec();
    })
    .await;
    for (at, last) in last_choices.into_iter().enumerate() {
        whole(
            &h.scripts,
            &format!("HEAD/{}.sh", at + 1),
            &member(1 + u32::from(at == 0), last),
        );
    }
    the_director_asks(h, then).await
}

async fn the_director_asks(h: Harness, then: &[String]) -> Asked {
    h.github
        .issue(ISSUE, "Export every invoice", "Export them all.");
    let council = json!([{
        "do": "council",
        "question": QUESTION,
        "choices": [WAITS, STARTS],
        "leaning": 2,
        "why": LEANING,
        "issues": [{"repo": REPO, "issue": ISSUE}],
    }]);
    director_says(&h, 1, &with_actions("I am not sure.", &council));
    for (turn, said) in (2..).zip(then) {
        director_says(&h, turn, said);
    }
    let buttons = Arc::new(Buttons {
        github: h.github.clone(),
        pressed: Mutex::default(),
    });
    let director = Director::start_with(&h, buttons.clone()).await;
    director
        .call(
            "/api/director/messages",
            Some(json!({"text": "Get the export going."})),
        )
        .await;
    until(WAIT, "the council's question ends", || {
        question_action(&h).is_some_and(|action| action.state.ended())
    })
    .await;
    let action = question_action(&h).unwrap();
    Asked {
        h,
        buttons,
        director,
        action,
    }
}

async fn three_sessions_answered(asked: &Asked, last_choices: [u32; 3]) {
    let council = asked.action.council.as_ref().expect("the council answered");
    let mut models: Vec<_> = council.votes.iter().map(|vote| &*vote.model).collect();
    models.sort_unstable();
    assert_eq!(models, MODELS);
    let mut choices: Vec<_> = council.votes.iter().map(|vote| vote.choice).collect();
    choices.sort_unstable();
    assert_eq!(choices, last_choices.map(Some));
    assert!(
        council
            .votes
            .iter()
            .all(|vote| vote.why == "it is hard to undo"),
        "{council:?}"
    );

    let workspaces = asked.h.workspaces_named("council-question");
    assert_eq!(workspaces.len(), 1);
    let sessions = asked.h.sessions_in(workspaces[0].body.id);
    assert_eq!(sessions.len(), MODELS.len(), "one for each member, no seat");
    until(WAIT, "every member's session ends", || {
        !asked.h.sessions_in(workspaces[0].body.id).iter().any(live)
    })
    .await;
}

async fn the_thread_when(asked: &Asked, shows: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..WAIT.as_secs() {
        let thread = asked.director.call("/api/director/thread", None).await;
        if shows(&thread) {
            return thread;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let thread = asked.director.call("/api/director/thread", None).await;
    panic!("the thread does not show it: {thread:#}");
}

async fn what_three_members_agree_on_runs() {
    let label = json!([{"do": "label", "repo": REPO, "issue": ISSUE, "label": PROPOSED}]);
    let asked = asked(
        [1, 1, 1],
        &[with_actions("The council chose to wait.", &label)],
    )
    .await;
    assert_eq!(
        asked.action.state,
        DirectorActionState::Done,
        "{:?}",
        asked.action
    );
    assert_eq!(asked.action.council.as_ref().unwrap().decided, Some(1));
    three_sessions_answered(&asked, [1, 1, 1]).await;

    let thread = the_thread_when(&asked, |thread| {
        line(thread, "label").is_some_and(|line| line["state"] == "done")
    })
    .await;
    assert_eq!(asked.h.github.labels(ISSUE), [PROPOSED]);
    let question = line(&thread, "council").expect("the thread shows the question");
    assert_eq!(question["act"]["question"], QUESTION);
    assert_eq!(question["act"]["why"], LEANING);
    assert_eq!(question["council"]["decided"], 1);
    assert_eq!(question["council"]["votes"].as_array().unwrap().len(), 3);

    let pressed = asked.buttons.pressed();
    assert_eq!(pressed.len(), 2, "{pressed:?}");
    assert!(pressed[0].0.ends_with("/issues/41/state-label"));
    assert!(pressed[1].0.ends_with("/issues/41/director-comment"));
    let comment = pressed[1].1["text"].as_str().unwrap();
    assert!(comment.contains(QUESTION), "{comment}");
    assert!(comment.contains(WAITS), "{comment}");
}

async fn nothing_runs_when_one_member_disagrees() {
    let asked = asked([1, 1, 2], &[ASKS_TOM.to_owned()]).await;
    assert_eq!(
        asked.action.state,
        DirectorActionState::Refused {
            reason: "The council did not agree.".into()
        },
        "{:?}",
        asked.action
    );
    assert_eq!(asked.action.council.as_ref().unwrap().decided, None);
    three_sessions_answered(&asked, [1, 1, 2]).await;

    let thread = the_thread_when(&asked, |thread| says(thread, ASKS_TOM)).await;
    let question = line(&thread, "council").expect("the thread shows the question");
    assert_eq!(question["state"], "refused");
    assert_eq!(question["council"]["votes"].as_array().unwrap().len(), 3);
    assert_eq!(asked.buttons.pressed(), []);
    assert_eq!(asked.h.github.labels(ISSUE), Vec::<String>::new());
}

pub(super) fn on(provider: Provider, model: &str) -> CouncilSeat {
    CouncilSeat {
        agent: Some(SeatAgent {
            provider,
            model: model.into(),
            effort: Some(codex::EFFORT.into()),
        }),
        ..Default::default()
    }
}

async fn what_two_of_three_members_agree_on_runs() {
    let h = Harness::start(Options {
        codex: true,
        ..Options::default()
    })
    .await;
    for machine in 1..h.fleet.daemons.len() {
        can_run(
            &h,
            machine,
            vec![can_seat(Provider::Codex), can_seat(Provider::Grok)],
        );
    }
    h.edit_settings(|settings| {
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .order
            .push(codex::identity());
        settings.council.members = vec![
            CouncilSeat {
                model: Some("opus".into()),
                ..Default::default()
            },
            on(Provider::Codex, codex::MODEL),
            on(Provider::Grok, "grok-4.5"),
        ];
    })
    .await;
    whole(&h.scripts, "HEAD/1.sh", &member(2, 1));
    whole(
        &h.scripts,
        "HEAD/2.sh",
        &member_told_by("first_prompt", 1, 1),
    );
    let label = json!([{"do": "label", "repo": REPO, "issue": ISSUE, "label": PROPOSED}]);
    let asked = the_director_asks(h, &[with_actions("The council chose to wait.", &label)]).await;
    assert_eq!(
        asked.action.state,
        DirectorActionState::Done,
        "{:?}",
        asked.action
    );
    let council = asked.action.council.as_ref().unwrap();
    assert_eq!(council.decided, Some(1));
    let voted: Vec<_> = council.votes.iter().map(|vote| vote.provider).collect();
    assert_eq!(voted, [Provider::Claude, Provider::Codex]);

    let thread = the_thread_when(&asked, |thread| {
        line(thread, "label").is_some_and(|line| line["state"] == "done")
    })
    .await;
    assert_eq!(asked.h.github.labels(ISSUE), [PROPOSED]);
    let question = line(&thread, "council").expect("the thread shows the question");
    assert_eq!(question["council"]["votes"].as_array().unwrap().len(), 2);
    assert_eq!(
        question["council"]["missing"],
        json!([{"provider": "grok", "reason": "not signed in"}])
    );

    let pressed = asked.buttons.pressed();
    let comment = pressed[1].1["text"].as_str().unwrap();
    assert!(
        comment.contains("2 of 3 members ran. Grok: not available."),
        "{comment}"
    );
}

#[test]
fn what_two_of_three_members_agree_on_runs_while_grok_is_signed_in_nowhere() {
    isolated(
        module_path!(),
        "what_two_of_three_members_agree_on_runs_while_grok_is_signed_in_nowhere",
        what_two_of_three_members_agree_on_runs,
    );
}

#[test]
fn the_director_asks_the_council_and_what_three_members_agree_on_runs() {
    isolated(
        module_path!(),
        "the_director_asks_the_council_and_what_three_members_agree_on_runs",
        what_three_members_agree_on_runs,
    );
}

#[test]
fn nothing_runs_and_the_person_is_asked_when_one_member_disagrees() {
    isolated(
        module_path!(),
        "nothing_runs_and_the_person_is_asked_when_one_member_disagrees",
        nothing_runs_when_one_member_disagrees,
    );
}
