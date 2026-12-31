use foundry_proto::director_thread::DirectorActionState;
use foundry_proto::factory::IssueKey;

use super::answered_on_the_board::{is_ready, posts, resumes, stored, the_issue, waiting};
use super::resume_route::{ask_of, ready, runs_allowed};
use super::state_label_for_the_director::{approved, holder};
use super::*;
use crate::factory::director_thread::acts::testing::acted_on;
use crate::factory::github::fake::Op;

async fn does(machine: &Served, item: Value) -> DirectorActionState {
    acted_on(machine.store.clone(), machine.me, machine.addr, item).await
}

fn answers() -> Value {
    json!({ "do": "answer", "run": run_id(), "answers": [
        { "id": "F1", "kind": "fix", "text": "Delete the draft after a day." },
        { "id": "F2", "kind": "fix", "text": "Add the slow test." },
    ] })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_asks_the_run_to_go_on_with_the_directors_words() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    ready(&fleet[0]);
    runs_allowed(&fleet[0], 2);
    let item = json!({ "do": "resume", "run": run_id(), "message": "try the other way" });
    assert_eq!(does(&fleet[0], item).await, DirectorActionState::Done);
    let ask = ask_of(&fleet[0]).expect("the ask is written");
    assert_eq!(ask.message.as_deref(), Some("try the other way"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answers_to_a_runs_questions_are_posted_and_start_the_next_attempt() {
    let fleet = waiting().await;
    assert_eq!(does(&fleet[0], answers()).await, DirectorActionState::Done);
    let posted = posts(&fleet[0]);
    assert_eq!(posted.len(), 1);
    assert!(posted[0].contains("Add the slow test."), "{posted:?}");
    assert_eq!(resumes(&fleet[0]), 1);
    assert!(is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answers_the_route_could_not_post_are_refused_with_its_reason() {
    let fleet = waiting().await;
    fleet[0].hub.fail(Op::DirectorPost, 1);
    let DirectorActionState::Refused { reason } = does(&fleet[0], answers()).await else {
        panic!("the answer was not refused");
    };
    assert!(reason.contains("injected failure"), "{reason}");
    assert!(stored(&fleet[0]), "the route keeps the answers for a retry");
    assert!(posts(&fleet[0]).is_empty());
    assert!(!is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answers_whose_label_move_got_no_answer_are_not_known() {
    let fleet = waiting().await;
    fleet[0].hub.lose(Op::RetryStuck, 1);
    let DirectorActionState::Unknown { reason } = does(&fleet[0], answers()).await else {
        panic!("the label move's result was taken as known");
    };
    assert!(reason.contains("answer lost"), "{reason}");
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert!(is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answers_posted_on_a_run_whose_issue_text_changed_are_not_known_and_say_they_are_public() {
    let fleet = waiting().await;
    the_issue(
        &fleet[0],
        "factory:stuck",
        &[("2026-12-02T00:00:00Z", "a-stranger")],
    );
    let DirectorActionState::Unknown { reason } = does(&fleet[0], answers()).await else {
        panic!("answers already public were taken as refused");
    };
    assert!(
        reason.starts_with("The answers were posted on the pull request, but "),
        "{reason}"
    );
    assert!(
        reason.contains("is not as an instructor approved it"),
        "{reason}"
    );
    assert_eq!(posts(&fleet[0]).len(), 1);
    assert!(!is_ready(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_is_asked_of_the_live_run() {
    let fleet = holder().await;
    building_run(&fleet[0], 3);
    let item = json!({ "do": "stop", "run": run_id() });
    assert_eq!(does(&fleet[0], item).await, DirectorActionState::Done);
    assert_eq!(stops_held(&fleet[0]), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_moves_the_issue() {
    let fleet = holder().await;
    approved(&fleet[0], &[]);
    let issue = run_id().issue();
    let item = json!({
        "do": "label", "repo": REPO, "issue": issue, "label": "factory:ready",
    });
    assert_eq!(does(&fleet[0], item).await, DirectorActionState::Done);
    assert!(is_ready_beside_bug(&fleet[0], issue));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_the_route_refuses_is_refused_word_for_word() {
    let fleet = holder().await;
    approved(&fleet[0], &[("2026-12-02T00:00:00Z", "a-stranger")]);
    let issue = run_id().issue();
    let item = json!({
        "do": "label", "repo": REPO, "issue": issue, "label": "factory:ready",
    });
    assert_eq!(
        does(&fleet[0], item).await,
        DirectorActionState::Refused {
            reason: format!(
                "the text of issue {issue} is not as an instructor approved it, or that cannot be \
                 told, so the label was not set: read the issue, then add factory:ready to it on \
                 GitHub"
            )
        }
    );
    assert!(!is_ready_beside_bug(&fleet[0], issue));
}

fn is_ready_beside_bug(machine: &Served, issue: IssueKey) -> bool {
    let mut labels = machine.hub.labels(REPO, issue);
    labels.sort();
    labels == ["bug", "factory:ready"]
}
