use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use foundry_proto::factory::{FactoryBody, FactoryRecord, MachineHeld};
use foundry_proto::settings::{CouncilSeat, DisputedFindingMode};
use foundryd::factory::worker::{FactoryFile, FileRead, ReviewStart, RulingRead, RulingState};
use foundryd::store::Applied;
use serde_json::{Value, json};

use super::build::named;
use super::director_council::{MODELS, line, member};
use super::director_message::{Director, whole};
use super::github::b64;
use super::{FakeTracker, Harness, INSTRUCTOR, LOGIN, Options, WAIT, config, isolated};
use crate::{lock, until};

const ISSUE: u64 = 12;
const PULL: u64 = 101;
const STANDS: u32 = 1;
const WRONG: u32 = 2;
const COMMENT: &str = "https://github.com/acme/widgets/pull/101#issuecomment-77";
const FINDING: &str = "F1 | blocker | feature.txt:1 | The feature is missing | fix: add it";
const UNSURE: &str = "the issue does not say";
const MEMBERS_REASON: &str = "it is hard to undo";
const SETTLES: &str = "settle F1:";

#[derive(Default)]
pub struct Canned {
    github: OnceLock<Arc<FakeTracker>>,
}

impl Canned {
    fn settled(&self) -> bool {
        self.github
            .get()
            .expect("the fake GitHub is set before the issue is ready")
            .comments_on(PULL)
            .iter()
            .any(|body| body.contains(SETTLES))
    }

    pub(super) fn review(&self, start: &ReviewStart) {
        if !self.settled() {
            return;
        }
        let state = json!({
            "round": 2,
            "head": start.review.head,
            "tool_version": "2.0.0",
            "findings": [],
            "score": 5,
            "status": "done",
        });
        self.github.get().unwrap().comment_as(
            PULL,
            LOGIN,
            &format!(
                "<!-- review-gate-v2:comment -->\n<!-- review-gate-v2:state {} -->",
                b64(state.to_string().as_bytes())
            ),
        );
    }

    pub(super) fn file(&self, file: FactoryFile, commit: &str) -> Option<FileRead> {
        let text = match file {
            FactoryFile::AcReceipt => "criterion: There is a feature.\n\
                 test: verified feature.txt\n\
                 implementation: feature.txt\n\
                 result: pass\n"
                .to_owned(),
            FactoryFile::ReviewResult if self.settled() => format!(
                "commit: {commit}\nexit: 0\n\
                 last: review-gate: done round 2 score 5/5 head {commit} open 0/0 comment {COMMENT}\n"
            ),
            FactoryFile::ReviewResult => format!(
                "commit: {commit}\nexit: 10\nfinding: {FINDING}\n\
                 last: review-gate: open round 1 score 3/5 head {commit} open 1/0 comment {COMMENT}\n"
            ),
            _ => return None,
        };
        Some(FileRead {
            text: Some(text),
            head: commit.to_owned(),
            blobs: BTreeSet::from(["feature.txt".to_owned()]),
            ..FileRead::default()
        })
    }
}

pub(super) fn unsure(commit: &str) -> RulingRead {
    RulingRead {
        state: RulingState::Done,
        result: Some(format!("ruling F1 unsure: {UNSURE}\n")),
        head: commit.to_owned(),
        status: Vec::new(),
        transcript: None,
    }
}

fn reviews_and_votes(h: &Harness, machine: usize) {
    let daemon = &h.fleet.daemons[machine];
    let mut store = lock(&daemon.store);
    let record = FactoryRecord {
        owner: daemon.id,
        version: store.own_next_factory_version().unwrap(),
        body: FactoryBody::Held(MachineHeld {
            logins: vec![LOGIN.into()],
            skill: true,
            sandbox: Some(true),
            claude_unnamed: true,
            review: true,
            ..Default::default()
        }),
    };
    assert_eq!(
        store.apply_factory(&record, daemon.id).unwrap(),
        Applied::Stored
    );
}

fn disputes() -> String {
    format!(
        r#"commit feature.txt 'the feature' 'add the feature'
git push -q origin HEAD
agent '- hook: {{event: SessionStart}}
- wait_prompt
- stop: {{last_assistant_message: "Opened it.\nFACTORY-DONE: https://github.com/acme/widgets/pull/{PULL}"}}
- wait_prompt
- stop: {{last_assistant_message: "F1 is wrong: the feature is there.\n\nFACTORY-STOP: stuck"}}
- wait_input'
"#
    )
}

const CHECKS: &str = "- hook: {event: SessionStart}\n\
    - wait_prompt\n\
    - stop: {last_assistant_message: \"The receipt is written.\"}\n\
    - wait_input";

async fn disputed(last_choices: [u32; 3]) -> (Harness, Director) {
    let canned = Arc::new(Canned::default());
    let h = Harness::start(Options {
        config: format!(
            "{}  review_gate: true\n",
            config(&[], &["test -f feature.txt"], 2)
        ),
        reviews: Some(canned.clone()),
        ..Options::default()
    })
    .await;
    assert!(canned.github.set(h.github.clone()).is_ok());
    for machine in 1..h.fleet.daemons.len() {
        reviews_and_votes(&h, machine);
    }
    h.edit_settings(|settings| {
        settings.director.disputed_finding = DisputedFindingMode::Rule;
        settings.council.members = MODELS
            .map(|model| CouncilSeat {
                model: Some(model.into()),
                ..Default::default()
            })
            .to_vec();
        for factory in settings.project_factory.values_mut() {
            factory.director = LOGIN.into();
        }
    })
    .await;

    whole(&h.scripts, "HEAD/1.sh", CHECKS);
    for (at, last) in last_choices.into_iter().enumerate() {
        whole(
            &h.scripts,
            &format!("HEAD/{}.sh", at + 2),
            &member(STANDS, last),
        );
    }
    whole(&h.scripts, "HEAD/5.sh", CHECKS);

    let director = Director::start(&h).await;
    h.github.pull(PULL, "fac/12-1", ISSUE);
    h.script(ISSUE, &disputes());
    h.github.issue(
        ISSUE,
        "Add the feature",
        "## Acceptance criteria\n\n- [ ] There is a feature.\n",
    );
    h.github.label(ISSUE, "factory:ready", INSTRUCTOR);
    (h, director)
}

fn rulings(h: &Harness) -> Vec<String> {
    h.github
        .comments_on(PULL)
        .into_iter()
        .filter(|body| body.contains(SETTLES))
        .collect()
}

async fn question_ended(h: &Harness, director: &Director) -> Value {
    for _ in 0..WAIT.as_secs() {
        let thread = director.call("/api/director/thread", None).await;
        if let Some(question) = line(&thread, "council")
            && ["done", "refused"].contains(&question["state"].as_str().unwrap_or_default())
        {
            return question.clone();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!(
        "the council's question did not end; the run is {:?}, {:#?}",
        h.state(ISSUE),
        h.events(ISSUE, 1)
    );
}

fn every_member_is_shown(question: &Value, last_choices: [u32; 3]) {
    assert!(
        question["act"]["question"].to_string().contains("F1"),
        "{question:#}"
    );
    let votes = question["council"]["votes"].as_array().unwrap();
    let mut models: Vec<_> = votes
        .iter()
        .map(|vote| vote["model"].as_str().unwrap())
        .collect();
    models.sort_unstable();
    assert_eq!(models, MODELS);
    let mut choices: Vec<_> = votes
        .iter()
        .map(|vote| vote["choice"].as_u64().unwrap())
        .collect();
    choices.sort_unstable();
    assert_eq!(choices, last_choices.map(u64::from));
    assert!(votes.iter().all(|vote| vote["why"] == MEMBERS_REASON));
}

async fn goes_on_when_the_members_agree() {
    let (h, director) = disputed([WRONG, WRONG, WRONG]).await;
    let question = question_ended(&h, &director).await;
    every_member_is_shown(&question, [WRONG, WRONG, WRONG]);
    assert_eq!(question["state"], "done", "{question:#}");
    assert_eq!(question["council"]["decided"], WRONG);

    h.reaches(ISSUE, "factory:pr-open").await;
    let rulings = rulings(&h);
    assert_eq!(rulings.len(), 1, "{rulings:#?}");
    assert!(
        rulings[0].contains("The council decided F1."),
        "{}",
        rulings[0]
    );
    assert!(rulings[0].contains(MEMBERS_REASON), "{}", rulings[0]);
    assert!(
        named(&h, ISSUE, "director-asked").is_empty(),
        "no person was asked"
    );
    h.no_unknown_calls();
}

async fn waits_for_the_person_when_one_disagrees() {
    let (h, director) = disputed([STANDS, WRONG, WRONG]).await;
    let question = question_ended(&h, &director).await;
    every_member_is_shown(&question, [STANDS, WRONG, WRONG]);
    assert_eq!(question["state"], "refused", "{question:#}");
    assert_eq!(question["council"]["decided"], Value::Null);

    h.reaches(ISSUE, "factory:stuck").await;
    until(WAIT, "the person is told how each member voted", || {
        h.github.comments_on(ISSUE).iter().any(|body| {
            MODELS.iter().all(|model| body.contains(model)) && body.contains(MEMBERS_REASON)
        })
    })
    .await;
    assert_eq!(rulings(&h), Vec::<String>::new());
    h.no_unknown_calls();
}

#[test]
fn a_run_goes_on_when_three_members_agree_that_its_disputed_finding_is_wrong() {
    isolated(
        module_path!(),
        "a_run_goes_on_when_three_members_agree_that_its_disputed_finding_is_wrong",
        goes_on_when_the_members_agree,
    );
}

#[test]
fn a_run_waits_for_the_person_when_one_member_disagrees_about_its_disputed_finding() {
    isolated(
        module_path!(),
        "a_run_waits_for_the_person_when_one_member_disagrees_about_its_disputed_finding",
        waits_for_the_person_when_one_disagrees,
    );
}
