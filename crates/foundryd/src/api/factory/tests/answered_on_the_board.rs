use foundry_proto::factory::AnswerKind;

use super::*;
use crate::factory::arbiter;
use crate::factory::decision::{
    self, About, Asked, Choice, ChoiceKind, Decided, Question, SEND_BACK, is_answered_comment,
};
use crate::factory::github::fake::{DirectorCall, FakeIssue, Op, approval_history};
use crate::factory::ledger::events::Outcome;
use crate::factory::ledger::steps::Step;
use crate::factory::runs::{Stop, StuckCode, StuckStop, recorded_reason};
use crate::factory::worker::{LeaseLost, Lost};
use foundry_proto::factory::GivenAnswer;
use foundry_proto::messages::RUN_ANSWER_SINCE;
use std::sync::atomic::{AtomicUsize, Ordering};

const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const APPROVED: &str = "2026-12-01T00:00:00Z";
const DIRECTOR: &str = "para-director";
const ISSUE: u64 = 8;
const PR: u64 = 12;

fn path(route: &str) -> String {
    format!("/api/factory/runs/{}/{route}", run_id())
}

fn write(machine: &Served, event: &Event) {
    machine
        .ledger(3)
        .write(&run_id(), event, &Cause::new(CauseStep::Gate, "test"))
        .unwrap();
}

fn step(machine: &Served, step: &Step) {
    write(
        machine,
        &Event::StepChanged {
            step: step.to_string(),
        },
    );
}

fn asked() -> Asked {
    Asked {
        k: 1,
        head: HEAD.into(),
        pr: PR,
        url: pull(),
        questions: vec![
            Question {
                id: "F1".into(),
                text: "Should the draft be kept for good?".into(),
                choices: vec![
                    Choice {
                        kind: ChoiceKind::Settle,
                        text: "Keep the change as it is.".into(),
                    },
                    Choice {
                        kind: ChoiceKind::Fix,
                        text: "Delete the draft after a day.".into(),
                    },
                ],
            },
            Question {
                id: "F2".into(),
                text: "Is the slow path worth a test?".into(),
                choices: vec![Choice {
                    kind: ChoiceKind::Fix,
                    text: SEND_BACK.into(),
                }],
            },
        ],
        decided: vec![Decided {
            id: "F3".into(),
            stands: false,
            reason: "The test is there.".into(),
        }],
        about: vec![About {
            id: "F1".into(),
            site: "src/draft.rs:7".into(),
            title: "The draft is lost.".into(),
            reasoning: "The issue does not say how long.".into(),
            objection: "The issue asks for one day.".into(),
            council: String::new(),
        }],
        report: "I dispute F1 and F2.".into(),
    }
}

fn pull() -> String {
    format!("https://github.com/{REPO}/pull/{PR}")
}

pub(super) fn the_issue(machine: &Served, label: &str, edits: &[(&str, &str)]) {
    machine.hub.put_issue(
        REPO,
        ISSUE,
        FakeIssue {
            title: "Keep the draft".into(),
            body: "The brief.".into(),
            labels: vec![label.into()],
            history: approval_history(APPROVED, "softfac-bot", edits),
            ..FakeIssue::default()
        },
    );
}

fn unsure(machine: &Served) {
    unsure_of(machine, &asked());
}

fn unsure_of(machine: &Served, asked: &Asked) {
    machine.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
    machine.hub.set_director(Some(DIRECTOR));
    machine.hub.set_tip(REPO, "main", HEAD);
    machine.hub.put_file(
        REPO,
        ".dw/config.yml",
        HEAD,
        "factory:\n  instructors: [softfac-bot]\n  base: main\n  provision: []\n  \
                 gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n",
    );
    the_issue(machine, "factory:stuck", &[]);
    building_run(machine, 3);
    step(
        machine,
        &Step::Approved {
            at: APPROVED.into(),
        },
    );
    write(
        machine,
        &Event::PrOpened {
            pr: PR,
            url: pull(),
        },
    );
    step(
        machine,
        &Step::DirectorAsked {
            asked: serde_json::to_string(asked).unwrap(),
        },
    );
    let stop = Stop::new("the Director is unsure");
    step(
        machine,
        &Step::StuckStop {
            decision: serde_json::to_string(&StuckStop {
                code: StuckCode::ArbiterUnsure,
                stop: stop.clone(),
            })
            .unwrap(),
        },
    );
    write(
        machine,
        &Event::Stuck {
            reason: recorded_reason(&stop),
            branch: None,
            commits_ahead: None,
        },
    );
    let end = Cause::new(CauseStep::Gate, "test");
    machine
        .ledger(3)
        .finish(&run_id(), Outcome::Stuck, None, None, &end, None)
        .unwrap();
}

fn directed(director: &str) -> Option<ProjectFactory> {
    on().map(|factory| ProjectFactory {
        director: director.into(),
        ..factory
    })
}

async fn waiting_with(director: &str) -> Vec<Served> {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed(director)).await;
    unsure(&fleet[0]);
    reviews(&fleet[0]);
    fleet
}

fn reviews(machine: &Served) {
    reviews_as(machine, machine.me);
}

fn reviews_as(machine: &Served, owner: MachineId) {
    use foundry_proto::factory::MachineHeld;
    use foundry_proto::record::{AnyRecord, MachineSample, Record};
    let mut store = machine.store.lock().unwrap();
    let (version, held_version) = if owner == machine.me {
        (
            store.own_next_version().unwrap(),
            store.own_next_factory_version().unwrap(),
        )
    } else {
        (1, 1)
    };
    let sample = AnyRecord::MachineSample(Record {
        owner,
        version,
        deleted: false,
        body: MachineSample::fixture(),
    });
    store.apply(&sample, owner).unwrap();
    let held = FactoryRecord {
        owner,
        version: held_version,
        body: FactoryBody::Held(MachineHeld {
            logins: vec!["softfac-bot".into()],
            skill: true,
            review: true,
            sandbox: Some(true),
            ..Default::default()
        }),
    };
    store.apply_factory(&held, owner).unwrap();
}

pub(super) async fn waiting() -> Vec<Served> {
    waiting_with(DIRECTOR).await
}

fn both() -> Value {
    json!({ "answers": [
                { "id": "F1", "kind": "settle", "text": "Keep the change as it is." },
                { "id": "F2", "kind": "fix", "text": "Add the slow test." },
            ] })
}

async fn show(machine: &Served) -> (u16, Value) {
    machine.post(&path("decision"), Some(json!({}))).await
}

async fn go_on(machine: &Served) -> (u16, Value) {
    machine.post(&path("answer"), Some(both())).await
}

async fn retry(machine: &Served) -> (u16, Value) {
    machine.post(&path("answer"), Some(json!({}))).await
}

pub(super) fn posts(machine: &Served) -> Vec<String> {
    machine
        .hub
        .director_calls()
        .into_iter()
        .filter_map(|call| match call {
            DirectorCall::Post {
                login,
                repo,
                issue,
                text,
            } => {
                assert_eq!(
                    (login.as_str(), repo.as_str(), issue),
                    (DIRECTOR, REPO, PR.into())
                );
                Some(text)
            }
            DirectorCall::MoveLabel { .. } => None,
        })
        .collect()
}

pub(super) fn resumes(machine: &Served) -> usize {
    machine
        .hub
        .calls()
        .iter()
        .filter(|(op, _)| *op == Op::RetryStuck)
        .count()
}

pub(super) fn is_ready(machine: &Served) -> bool {
    machine.hub.labels(REPO, ISSUE) == ["factory:ready"]
}

pub(super) fn stored(machine: &Served) -> bool {
    machine
        .store
        .lock()
        .unwrap()
        .run_answer(&run_id())
        .unwrap()
        .is_some()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_is_shown_with_all_a_person_needs_to_answer_it() {
    let fleet = waiting().await;
    let (status, shown) = show(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(
        shown,
        json!({
            "issue": 8,
            "issue_url": format!("https://github.com/{REPO}/issues/8"),
            "pr": 12,
            "pr_url": pull(),
            "questions": [
                {
                    "id": "F1",
                    "question": "Should the draft be kept for good?",
                    "site": "src/draft.rs:7",
                    "title": "The draft is lost.",
                    "reasoning": "The issue does not say how long.",
                    "objection": "The issue asks for one day.",
                    "choices": [
                        { "kind": "settle", "text": "Keep the change as it is.", "needs_text": false },
                        { "kind": "fix", "text": "Delete the draft after a day.", "needs_text": false },
                    ],
                    "lines": [
                        "settle F1: Keep the change as it is.",
                        "fix F1: Delete the draft after a day.",
                        "settle F1: <reason>",
                        "fix F1: <instruction>",
                    ],
                },
                {
                    "id": "F2",
                    "question": "Is the slow path worth a test?",
                    "choices": [{ "kind": "fix", "text": SEND_BACK, "needs_text": true }],
                    "lines": ["fix F2: <instruction>", "settle F2: <reason>"],
                },
            ],
            "decided": [
                { "id": "F3", "ruling": "wrong", "reason": "The test is there." },
            ],
            "report": "I dispute F1 and F2.",
        })
    );
    assert!(posts(&fleet[0]).is_empty());
}

fn recorded_cases() -> Vec<Value> {
    let shared: Value = serde_json::from_str(include_str!(
        "../../../../../../web/src/recorded_decision_cases.json"
    ))
    .unwrap();
    let cases = shared["cases"].as_array().unwrap().clone();
    assert_eq!(cases.len(), 4);
    cases
}

fn asked_in(case: &Value) -> Asked {
    let told = |field: &str| case[field].as_str().unwrap();
    let director = told("director");
    let disputed: Vec<String> = director
        .lines()
        .filter_map(|line| line.strip_prefix("FACTORY-RULING: "))
        .map(|line| line.split(' ').next().unwrap().to_string())
        .collect();
    let ruled = arbiter::rulings(director, &disputed);
    let said = case["told"]["report"].as_str().unwrap();
    Asked {
        questions: decision::questions(director, &ruled),
        decided: decision::decided(&ruled),
        about: decision::about(&ruled, &[told("finding").to_string()], said),
        report: decision::report(said),
        ..asked()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_board_shows_what_the_council_said_under_the_directors_reasons() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
    let mut asked = asked();
    asked.about[0].council = "The council did not agree.\n- opus: wrong".into();
    unsure_of(&fleet[0], &asked);
    let (status, shown) = show(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(
        shown["questions"][0]["reasoning"],
        format!(
            "{}\n\nThe council did not agree.\n- opus: wrong",
            asked.about[0].reasoning
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_board_is_told_what_the_shared_recorded_cases_say() {
    for case in recorded_cases() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
        unsure_of(&fleet[0], &asked_in(&case));
        let (status, shown) = show(&fleet[0]).await;
        assert_eq!(status, 200, "{shown}");
        for field in ["questions", "decided", "report"] {
            assert_eq!(
                shown[field], case["told"][field],
                "{} {field}",
                case["issue"]
            );
        }
        let names =
            |told: &Value| -> Vec<String> { told.as_object().unwrap().keys().cloned().collect() };
        assert_eq!(names(&shown), names(&case["told"]), "{}", case["issue"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_recorded_case_is_answered_from_the_board_and_resumed() {
    for case in recorded_cases() {
        let question = &case["told"]["questions"][0];
        let id = question["id"].as_str().unwrap();
        for choice in question["choices"].as_array().unwrap() {
            let kind = choice["kind"].as_str().unwrap();
            let text = match choice["needs_text"].as_bool().unwrap() {
                true => "Widen the change.",
                false => choice["text"].as_str().unwrap(),
            };
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
            unsure_of(&fleet[0], &asked_in(&case));
            let sent = json!({ "answers": [{ "id": id, "kind": kind, "text": text }] });
            let (status, shown) = fleet[0].post(&path("answer"), Some(sent)).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            let posts = posts(&fleet[0]);
            assert_eq!(posts.len(), 1, "{posts:?}");
            let line = format!("{kind} {id}: {text}");
            assert!(
                posts[0].lines().any(|posted| posted == line),
                "{line} in {posts:?}"
            );
            assert!(is_ready(&fleet[0]), "{id} {kind}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_is_stored_then_posted_as_the_director_then_resumes_the_run() {
    let fleet = waiting().await;
    let (status, shown) = go_on(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(shown["given"]["working"], false, "{shown}");
    assert_eq!(shown["given"].get("failed"), None, "{shown}");
    let posts = posts(&fleet[0]);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(is_answered_comment(&run_id(), &posts[0]), "{}", posts[0]);
    let lines: Vec<&str> = posts[0].lines().collect();
    assert!(
        lines.contains(&"settle F1: Keep the change as it is."),
        "{posts:?}"
    );
    assert!(lines.contains(&"fix F2: Add the slow test."), "{posts:?}");
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("settle "))
            .count(),
        1,
        "{posts:?}"
    );
    assert!(posts[0].contains(crate::factory::decision::NOT_EDITED));
    assert!(is_ready(&fleet[0]));
    let kept = fleet[0]
        .store
        .lock()
        .unwrap()
        .run_answer(&run_id())
        .unwrap()
        .unwrap();
    assert_eq!(kept.record.answers[0].kind, AnswerKind::Settle);
    assert_eq!(kept.record.answers[1].text, "Add the slow test.");
    assert!(kept.record.resumed && kept.record.posted.is_some());
    assert_eq!(
        shown["given"]["posted"].as_str().map(str::to_owned),
        kept.record.posted
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_issue_is_only_relabelled_and_never_edited() {
    let fleet = waiting().await;
    go_on(&fleet[0]).await;
    let writes: Vec<Op> = fleet[0]
        .hub
        .calls()
        .into_iter()
        .map(|(op, _)| op)
        .filter(|op| {
            matches!(
                op,
                Op::DirectorPost
                    | Op::DirectorMoveLabel
                    | Op::PostComment
                    | Op::RetryStuck
                    | Op::SetState
                    | Op::Assign
                    | Op::Unassign
            )
        })
        .collect();
    assert_eq!(writes, [Op::DirectorPost, Op::RetryStuck]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_post_says_so_and_a_retry_goes_on_without_the_answers() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::DirectorPost, 1);
    let (status, shown) = go_on(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
    assert_eq!(shown["given"]["failed"].get("unanswered"), None, "{shown}");
    assert!(!is_ready(&fleet[0]), "nothing resumes before the post");
    assert_eq!(resumes(&fleet[0]), 0);
    let (_, again) = show(&fleet[0]).await;
    assert_eq!(again["given"]["failed"]["part"], "post", "{again}");
    let (status, shown) = retry(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert!(is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_post_whose_answer_was_lost_is_found_and_not_made_twice() {
    let fleet = waiting().await;
    fleet[0].hub.lose(Op::DirectorPost, 1);
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
    assert_eq!(shown["given"]["failed"]["unanswered"], true, "{shown}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    let id = fleet[0].hub.comments_on(REPO, PR)[0].id;
    assert_eq!(
        shown["given"]["posted"],
        format!("{}#issuecomment-{id}", pull())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_resume_says_so_and_a_retry_resumes_without_posting_again() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::RetryStuck, 1);
    let (status, shown) = go_on(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
    assert!(shown["given"]["posted"].is_string(), "{shown}");
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert!(is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_whose_answer_was_lost_counts_as_done_on_a_retry() {
    let fleet = waiting().await;
    fleet[0].hub.lose(Op::RetryStuck, 1);
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
    assert_eq!(shown["given"]["failed"]["unanswered"], true, "{shown}");
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(posts(&fleet[0]).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_of_a_changed_issue_fails_and_says_what_to_do() {
    let fleet = waiting().await;
    the_issue(
        &fleet[0],
        "factory:stuck",
        &[("2026-12-02T00:00:00Z", "a-stranger")],
    );
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
    assert_eq!(
        shown["given"]["failed"]["reason"],
        "the text of issue #8 is not as an instructor approved it, or that cannot be \
                 told: review the issue text, then apply factory:ready on GitHub"
    );
    assert!(!is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_of_an_issue_a_person_took_off_the_factory_fails() {
    let fleet = waiting().await;
    fleet[0]
        .hub
        .set_labels(REPO, ISSUE, &["factory:needs-info"]);
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(
        shown["given"]["failed"],
        json!({
            "part": "resume",
            "reason": "issue #8 no longer carries factory:stuck: apply factory:ready on GitHub",
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_answer_is_told_the_question_is_answered_and_posts_nothing() {
    let fleet = waiting().await;
    go_on(&fleet[0]).await;
    let (status, answer) = go_on(&fleet[0]).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        answer["error"],
        format!(
            "the question of run {} is already answered, so nothing more was posted",
            run_id()
        )
    );
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert_eq!(resumes(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_answers_at_once_post_one() {
    let fleet = waiting().await;
    let (one, two) = tokio::join!(go_on(&fleet[0]), go_on(&fleet[0]));
    let mut both = [one.0, two.0];
    both.sort_unstable();
    assert_eq!(both, [200, 409], "{one:?} {two:?}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert_eq!(resumes(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retry_of_a_finished_answer_does_nothing_more() {
    let fleet = waiting().await;
    go_on(&fleet[0]).await;
    let (status, shown) = retry(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert_eq!(resumes(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retry_with_no_stored_answer_is_refused() {
    let fleet = waiting().await;
    let (status, answer) = retry(&fleet[0]).await;
    assert_eq!(status, 409, "{answer}");
    assert!(posts(&fleet[0]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_way_to_post_it_says_why_and_gives_the_lines_and_stores_nothing() {
    for director in ["", DIRECTOR] {
        let fleet = waiting_with(director).await;
        fleet[0].hub.set_director(None);
        let (_, shown) = show(&fleet[0]).await;
        let why = shown["cannot_post"].as_str().unwrap_or_default().to_owned();
        assert!(!why.is_empty(), "{director:?}: {shown}");
        assert_eq!(
            shown["questions"][0]["lines"][0],
            "settle F1: Keep the change as it is."
        );
        let (status, shown) = go_on(&fleet[0]).await;
        assert_eq!(status, 200, "{shown}");
        assert_eq!(shown["cannot_post"], why, "{shown}");
        assert!(!stored(&fleet[0]));
        assert!(posts(&fleet[0]).is_empty());
        assert_eq!(resumes(&fleet[0]), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blank_director_with_a_usable_connection_posts_the_boards_answer() {
    let fleet = waiting_with("").await;
    fleet[0].hub.set_director(Some(DIRECTOR));
    let (_, shown) = show(&fleet[0]).await;
    assert!(shown["cannot_post"].is_null(), "{shown}");
    let (status, shown) = go_on(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert!(shown["cannot_post"].is_null(), "{shown}");
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert!(stored(&fleet[0]));
    let posted = posts(&fleet[0]);
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert!(
        posted[0].contains("settle F1: Keep the change as it is."),
        "{posted:?}"
    );
    assert_eq!(resumes(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blank_director_board_can_not_post_once_its_only_reader_has_been_gone_too_long() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed("")).await;
    let served = &fleet[0];
    unsure(served);
    served.hub.set_director(Some(DIRECTOR));
    let reader = MachineId::random();
    reviews_as(served, reader);
    {
        let mut store = served.store.lock().unwrap();
        store
            .note_factory_link(reader, foundry_proto::messages::REVIEW_SETTLES_SINCE)
            .unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.push(foundry_proto::settings::Machine {
            id: reader,
            name: "reader".into(),
            address: String::new(),
            key: Hex::default(),
        });
        store.apply_settings(settings).unwrap();
    }
    let gone = crate::factory::gate::MACHINE_GONE_AFTER;
    let offline_for = |span| served.leases.found_unreachable([(reader, span)].into());
    offline_for(gone - Duration::from_secs(1));
    let (_, shown) = show(served).await;
    assert!(shown["cannot_post"].is_null(), "{shown}");
    offline_for(gone);
    let (_, shown) = show(served).await;
    let why = shown["cannot_post"].as_str().unwrap_or_default();
    assert!(why.contains("REVIEW_SETTLES_SINCE"), "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_login_that_instructs_the_factory_posts_nothing() {
    let fleet = waiting_with("softfac-bot").await;
    let (_, shown) = go_on(&fleet[0]).await;
    assert!(shown["cannot_post"].is_string(), "{shown}");
    assert!(!stored(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_that_leaves_a_question_open_is_refused_and_stores_nothing() {
    let fleet = waiting().await;
    for (answers, why) in [
        (
            json!([{ "id": "F1", "kind": "settle", "text": "Keep it." }]),
            "answer every open question: F2 has none",
        ),
        (
            json!([
                { "id": "F1", "kind": "settle", "text": "Keep it." },
                { "id": "F2", "kind": "fix", "text": " " },
            ]),
            "give the answer to F2 a text",
        ),
        (
            json!([
                { "id": "F1", "kind": "settle", "text": "Keep it." },
                { "id": "F3", "kind": "fix", "text": "Redo it." },
            ]),
            "F3 is not one open question of this run, answered once",
        ),
    ] {
        let (status, answer) = fleet[0]
            .post(&path("answer"), Some(json!({ "answers": answers })))
            .await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["error"], why);
        assert_eq!(answer["field"], "answers");
    }
    assert!(!stored(&fleet[0]));
    assert!(posts(&fleet[0]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_a_later_attempt_replaced_takes_no_answer() {
    let fleet = waiting().await;
    replaced(&fleet[0]);
    for (status, answer) in [show(&fleet[0]).await, go_on(&fleet[0]).await] {
        assert_eq!(status, 409, "{answer}");
        assert_eq!(
            answer["error"],
            format!(
                "run {} no longer waits for an answer, so nothing was posted",
                run_id()
            )
        );
    }
    assert!(!stored(&fleet[0]));
}

fn answer_stored(machine: &Served) {
    let given = |id: &str, kind, text: &str| GivenAnswer {
        id: id.into(),
        kind,
        text: text.into(),
    };
    machine
        .ledger(3)
        .run_answers()
        .answer(
            &run_id(),
            vec![
                given("F1", AnswerKind::Settle, "Keep it."),
                given("F2", AnswerKind::Fix, "Add it."),
            ],
        )
        .unwrap();
}

fn post_recorded(machine: &Served) {
    machine
        .ledger(3)
        .run_answers()
        .posted(&run_id(), "https://github.com/a/b/pull/12#issuecomment-1")
        .unwrap();
}

fn replaced(machine: &Served) {
    let later = RunId::new(REPO, ISSUE, 2).unwrap();
    let step = Step::Approved {
        at: APPROVED.into(),
    }
    .to_string();
    machine
        .ledger(3)
        .write(
            &later,
            &Event::StepChanged { step },
            &Cause::new(CauseStep::Gate, "test"),
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recorded_post_is_never_made_again_even_when_its_comment_is_gone() {
    let fleet = waiting().await;
    answer_stored(&fleet[0]);
    post_recorded(&fleet[0]);
    assert!(fleet[0].hub.comments_on(REPO, PR).is_empty());
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert!(posts(&fleet[0]).is_empty());
    assert_eq!(resumes(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stored_answer_of_a_run_that_went_on_is_not_posted() {
    let fleet = waiting().await;
    answer_stored(&fleet[0]);
    replaced(&fleet[0]);
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(
        shown["given"]["failed"],
        json!({
            "part": "post",
            "reason": format!(
                "run {} went on without this answer, so nothing was posted",
                run_id()
            ),
        }),
        "{shown}"
    );
    assert!(posts(&fleet[0]).is_empty());
    assert_eq!(resumes(&fleet[0]), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_posted_answer_of_a_run_that_went_on_counts_as_resumed_and_moves_no_label() {
    let fleet = waiting().await;
    answer_stored(&fleet[0]);
    post_recorded(&fleet[0]);
    replaced(&fleet[0]);
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(resumes(&fleet[0]), 0);
    assert!(!is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_directors_own_comment_with_the_marker_counts_as_the_post() {
    let given = [GivenAnswer {
        id: "F1".into(),
        kind: AnswerKind::Settle,
        text: "Keep it.".into(),
    }];
    let marked = decision::answered_comment(&run_id(), &given);
    for (author, body) in [
        ("a-stranger", marked.as_str()),
        (DIRECTOR, "settle F9: No."),
    ] {
        let fleet = waiting().await;
        fleet[0].hub.add_comment(REPO, PR, Some(author), body);
        let (_, shown) = go_on(&fleet[0]).await;
        assert_eq!(shown["given"]["resumed"], true, "{author}: {shown}");
        assert_eq!(posts(&fleet[0]).len(), 1, "{author}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_too_old_to_keep_an_answer_stops_it_before_it_is_stored() {
    let fleet = waiting().await;
    let other = MachineId::random();
    {
        let mut store = fleet[0].store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.push(foundry_proto::settings::Machine {
            id: other,
            name: "machine-behind".into(),
            address: "100.64.0.9".into(),
            key: Default::default(),
        });
        assert!(store.apply_settings(settings).unwrap());
    }
    let speaks = |protocol| {
        fleet[0]
            .store
            .lock()
            .unwrap()
            .note_factory_link(other, protocol)
            .unwrap();
    };
    speaks(RUN_ANSWER_SINCE - 1);
    let why = format!(
        "machine machine-behind speaks protocol {}, below {RUN_ANSWER_SINCE}, so an answer \
                 given here could be lost: update that machine",
        RUN_ANSWER_SINCE - 1
    );
    let (_, shown) = show(&fleet[0]).await;
    assert_eq!(shown["cannot_post"], why, "{shown}");
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["cannot_post"], why, "{shown}");
    assert!(!stored(&fleet[0]));
    assert!(posts(&fleet[0]).is_empty());
    speaks(RUN_ANSWER_SINCE);
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_posted_answer_never_asks_for_a_line_to_paste() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::RetryStuck, 1);
    go_on(&fleet[0]).await;
    fleet[0].hub.set_director(None);
    let (_, shown) = show(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
    assert_eq!(shown.get("cannot_post"), None, "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_login_the_config_names_an_instructor_posts_nothing() {
    let fleet = waiting().await;
    fleet[0].hub.put_file(
                REPO,
                ".dw/config.yml",
                HEAD,
                "factory:\n  instructors: [softfac-bot, para-director]\n  base: main\n  \
                 provision: []\n  gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  \
                 autonomy: pr\n",
            );
    let (_, before) = show(&fleet[0]).await;
    assert!(before["cannot_post"].is_string(), "{before}");
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["cannot_post"], before["cannot_post"], "{shown}");
    assert!(!stored(&fleet[0]));
    assert!(posts(&fleet[0]).is_empty());
}

const NEXT_DIRECTOR: &str = "next-director";

fn now_directed_by(machine: &Served, login: &str) {
    let mut store = machine.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    for factory in settings.project_factory.values_mut() {
        factory.director = login.into();
    }
    assert!(store.apply_settings(settings).unwrap());
    machine.hub.set_director(Some(login));
}

fn marked(machine: &Served) -> Vec<(Option<String>, u64)> {
    machine
        .hub
        .comments_on(REPO, PR)
        .into_iter()
        .filter(|comment| is_answered_comment(&run_id(), &comment.body))
        .map(|comment| (comment.author, comment.id))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_post_whose_reply_was_lost_is_found_after_the_director_login_changes() {
    let fleet = waiting().await;
    fleet[0].hub.lose(Op::DirectorPost, 1);
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
    now_directed_by(&fleet[0], NEXT_DIRECTOR);
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    let marked = marked(&fleet[0]);
    assert_eq!(marked.len(), 1, "{marked:?}");
    assert_eq!(marked[0].0.as_deref(), Some(DIRECTOR));
    let posted = shown["given"]["posted"].as_str().unwrap();
    assert!(
        posted.ends_with(&format!("#issuecomment-{}", marked[0].1)),
        "{posted}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_post_whose_reply_was_lost_is_found_by_its_words_as_github_shows_them() {
    for named in ["a_rollback_to_protocol_59_is_refused", HEAD] {
        let fleet = waiting().await;
        fleet[0].hub.lose(Op::DirectorPost, 1);
        let said = format!("Make {named} pass.");
        let answers = json!({ "answers": [
                    { "id": "F1", "kind": "settle", "text": "Keep the change as it is." },
                    { "id": "F2", "kind": "fix", "text": said },
                ] });
        let (_, shown) = fleet[0].post(&path("answer"), Some(answers)).await;
        assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
        let body = &fleet[0].hub.comments(REPO, PR)[0];
        assert!(body.contains("fix F2: Make ••• pass."), "{body}");
        let (_, shown) = retry(&fleet[0]).await;
        assert_eq!(shown["given"]["resumed"], true, "{shown}");
        assert_eq!(shown["given"]["answers"][1]["text"], said, "{shown}");
        let marked = marked(&fleet[0]);
        assert_eq!(marked.len(), 1, "{marked:?}");
        let posted = shown["given"]["posted"].as_str().unwrap();
        assert!(
            posted.ends_with(&format!("#issuecomment-{}", marked[0].1)),
            "{posted}"
        );
    }
}

fn config_reads(machine: &Served) -> usize {
    machine
        .hub
        .calls()
        .iter()
        .filter(|(op, _)| *op == Op::FileAt)
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_press_works_out_once_who_may_post() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::DirectorPost, 2);
    let (_, shown) = go_on(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
    assert_eq!(config_reads(&fleet[0]), 1);
    let (_, shown) = retry(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
    assert_eq!(config_reads(&fleet[0]), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_look_while_the_answer_is_being_sent_does_not_ask_who_may_post() {
    let fleet = waiting().await;
    let (arrived, release) = fleet[0].hub.hold(Op::DirectorPost);
    let (first, (before, looked, after)) = tokio::join!(go_on(&fleet[0]), async {
        arrived.await.unwrap();
        let before = config_reads(&fleet[0]);
        let looked = show(&fleet[0]).await;
        let after = config_reads(&fleet[0]);
        release.send(()).unwrap();
        (before, looked, after)
    });
    assert_eq!(looked.1["given"]["working"], true, "{}", looked.1);
    assert_eq!(after, before);
    assert_eq!(first.1["given"]["resumed"], true, "{}", first.1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_marked_comment_of_the_director_with_other_words_is_not_this_answers_post() {
    let fleet = waiting().await;
    let other = [GivenAnswer {
        id: "F1".into(),
        kind: AnswerKind::Settle,
        text: "Drop the change.".into(),
    }];
    fleet[0].hub.add_comment(
        REPO,
        PR,
        Some(DIRECTOR),
        &decision::answered_comment(&run_id(), &other),
    );
    let id = marked(&fleet[0])[0].1;
    for (_, shown) in [go_on(&fleet[0]).await, retry(&fleet[0]).await] {
        assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
        let reason = shown["given"]["failed"]["reason"].as_str().unwrap();
        assert!(reason.contains(&format!("#issuecomment-{id}")), "{reason}");
        assert!(posts(&fleet[0]).is_empty());
        assert_eq!(resumes(&fleet[0]), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stored_answer_that_can_no_longer_be_posted_gives_its_own_lines_to_paste() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::DirectorPost, 1);
    go_on(&fleet[0]).await;
    fleet[0].hub.set_director(None);
    for (status, shown) in [show(&fleet[0]).await, retry(&fleet[0]).await] {
        assert_eq!(status, 200, "{shown}");
        assert!(shown["cannot_post"].is_string(), "{shown}");
        assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
        assert_eq!(
            shown["given"]["lines"],
            json!([
                "settle F1: Keep the change as it is.",
                "fix F2: Add the slow test."
            ]),
            "{shown}"
        );
        assert!(posts(&fleet[0]).is_empty());
        assert_eq!(resumes(&fleet[0]), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_retry_while_the_first_is_posting_is_refused() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::DirectorPost, 1);
    go_on(&fleet[0]).await;
    assert!(posts(&fleet[0]).is_empty());
    let (arrived, release) = fleet[0].hub.hold(Op::DirectorPost);
    let (first, second) = tokio::join!(retry(&fleet[0]), async {
        arrived.await.unwrap();
        let second = retry(&fleet[0]).await;
        release.send(()).unwrap();
        second
    });
    assert_eq!(second.0, 409, "{}", second.1);
    assert_eq!(
        second.1["error"],
        format!(
            "the answer to run {} is already being sent, so nothing more was done",
            run_id()
        )
    );
    assert_eq!(first.1["given"]["resumed"], true, "{}", first.1);
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert_eq!(resumes(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fault_that_may_pass_before_the_post_keeps_the_answer_for_a_retry() {
    let config: fn(&Served) = |machine| machine.hub.fail(Op::FileAt, 1);
    let token: fn(&Served) = |machine| machine.hub.director_later(1);
    for (fault, says) in [(config, "could not be read"), (token, "no token")] {
        let fleet = waiting().await;
        fault(&fleet[0]);
        let (status, shown) = go_on(&fleet[0]).await;
        assert_eq!(status, 200, "{shown}");
        assert!(stored(&fleet[0]), "{says}");
        assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
        let reason = shown["given"]["failed"]["reason"].as_str().unwrap();
        assert!(reason.contains(says), "{reason}");
        assert_eq!(shown.get("cannot_post"), None, "{shown}");
        assert!(posts(&fleet[0]).is_empty());
        assert_eq!(resumes(&fleet[0]), 0);
        let (_, shown) = retry(&fleet[0]).await;
        assert_eq!(shown["given"]["resumed"], true, "{shown}");
        assert_eq!(posts(&fleet[0]).len(), 1);
        assert_eq!(resumes(&fleet[0]), 1);
    }
}

struct HeldFor(AtomicUsize);

impl Guard for HeldFor {
    fn check(&self) -> Result<u64, LeaseLost> {
        let left = |left: usize| left.checked_sub(1);
        match self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, left) {
            Ok(_) => Ok(3),
            Err(_) => Lost.check(),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lease_lost_at_any_step_stops_the_answer_before_that_steps_write() {
    for (checks, status, part, posted, resumed) in [
        (2, 409, Value::Null, 0, 0),
        (3, 200, json!("post"), 0, 0),
        (4, 200, json!("post"), 0, 0),
        (5, 200, json!("resume"), 1, 0),
        (6, 200, Value::Null, 1, 1),
    ] {
        let fleet = waiting().await;
        fleet[0].hold(
            LeaseState::Held { generation: 3 },
            Arc::new(HeldFor(AtomicUsize::new(checks))),
        );
        let (answered, shown) = go_on(&fleet[0]).await;
        assert_eq!(answered, status, "{checks}: {shown}");
        assert_eq!(shown["given"]["failed"]["part"], part, "{checks}: {shown}");
        assert_eq!(stored(&fleet[0]), status == 200, "{checks}");
        assert_eq!(posts(&fleet[0]).len(), posted, "{checks}");
        assert_eq!(resumes(&fleet[0]), resumed, "{checks}");
    }
}

struct NeverHeld;

impl Guard for NeverHeld {
    fn check(&self) -> Result<u64, LeaseLost> {
        Lost.check()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_that_lost_the_lease_stores_and_posts_nothing() {
    let fleet = waiting().await;
    fleet[0].hold(LeaseState::Held { generation: 3 }, Arc::new(NeverHeld));
    let (status, answer) = go_on(&fleet[0]).await;
    assert_eq!(status, 409, "{answer}");
    assert!(!stored(&fleet[0]));
    assert!(posts(&fleet[0]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_cut_off_by_a_restart_is_shown_as_failed_with_the_part_left() {
    let fleet = waiting().await;
    answer_stored(&fleet[0]);
    let (_, shown) = show(&fleet[0]).await;
    assert_eq!(
        shown["given"]["failed"],
        json!({ "part": "post", "reason": "Foundry stopped before it finished" })
    );
    post_recorded(&fleet[0]);
    let (_, shown) = show(&fleet[0]).await;
    assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_given_on_another_machine_is_carried_to_the_holder_of_the_lease() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
    unsure(&fleet[1]);
    fleet[1].write_status(holding(3, 4));
    until(|| fleet[0].statuses().len() == 1).await;
    let (status, shown) = show(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["pr"], 12);
    let (status, shown) = go_on(&fleet[0]).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["given"]["resumed"], true, "{shown}");
    assert_eq!(posts(&fleet[1]).len(), 1);
    assert!(posts(&fleet[0]).is_empty());
}
