use foundry_proto::director_thread::DirectorActionState;

use super::state_label_for_the_director::holder;
use super::*;
use crate::factory::director_thread::acts::testing::{
    acted_on, died_after_its_press, replied, took_over,
};
use crate::factory::director_thread::sessions::FakeThreads;
use crate::factory::github::IssueHost;
use crate::factory::github::fake::{FakeIssue, FakePull, Op};

const OLDER: u64 = 8;
const NEWER: u64 = 12;
const WAITING: u64 = 20;

async fn duplicates() -> Vec<Served> {
    let fleet = holder().await;
    for (issue, body) in [
        (OLDER, String::new()),
        (NEWER, String::new()),
        (WAITING, format!("## Depends on\n\n- #{OLDER}\n")),
    ] {
        fleet[0].hub.put_issue(
            REPO,
            issue,
            FakeIssue {
                title: "Drafts are lost".into(),
                body,
                labels: vec!["factory:ready".into()],
                ..FakeIssue::default()
            },
        );
    }
    fleet
}

fn close() -> Value {
    json!({
        "do": "close", "repo": REPO, "issue": OLDER,
        "reason": "duplicate", "other": format!("#{NEWER}"),
    })
}

fn comment() -> Value {
    json!({ "do": "comment", "repo": REPO, "issue": OLDER, "text": "Keep the old endpoint." })
}

async fn does(machine: &Served, item: Value) -> DirectorActionState {
    acted_on(machine.store.clone(), machine.me, machine.addr, item).await
}

fn closed(machine: &Served, issue: u64) -> bool {
    machine.hub.issue_labels(REPO, &[issue.into()]).unwrap()[&issue.into()].closed
}

async fn the_page_reads(machine: &Served) -> Value {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = crate::api::director_thread::router(
        machine.store.clone(),
        machine.me,
        machine.secrets.clone(),
        None,
        std::path::PathBuf::new(),
        Arc::new(FakeThreads::default()),
    );
    let serving = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let answer = tokio::task::spawn_blocking(move || {
        ureq::get(format!("http://{addr}/api/director/thread"))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap()
    })
    .await
    .unwrap();
    serving.abort();
    serde_json::from_str(&answer).unwrap()
}

async fn reply_line(machine: &Served) -> Value {
    let thread = the_page_reads(machine).await;
    let lines = find_actions(&thread).expect("the reply shows its action");
    assert_eq!(lines.as_array().unwrap().len(), 1, "{lines}");
    lines[0].clone()
}

fn find_actions(value: &Value) -> Option<Value> {
    match value {
        Value::Object(fields) => fields
            .get("actions")
            .filter(|actions| actions.is_array())
            .cloned()
            .or_else(|| fields.values().find_map(find_actions)),
        Value::Array(items) => items.iter().find_map(find_actions),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn close_the_older_of_the_two_duplicates() {
    let fleet = duplicates().await;
    let machine = &fleet[0];
    replied(
        &machine.store,
        machine.me,
        "close the older of the two duplicates",
        &close(),
    );
    let state = took_over(machine.store.clone(), machine.me, machine.addr).await;
    assert_eq!(state, DirectorActionState::Done);
    assert!(closed(machine, OLDER));
    assert!(!closed(machine, NEWER));
    assert_eq!(
        machine
            .hub
            .calls()
            .iter()
            .filter(|(op, _)| *op == Op::CloseNotPlanned)
            .count(),
        1
    );
    let said = machine.hub.comments(REPO, OLDER);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains(&format!("{REPO}#{NEWER}")), "{said:?}");
    let line = reply_line(machine).await;
    assert_eq!(line["state"], json!("done"), "{line}");
    assert_eq!(line["act"]["do"], json!("close"), "{line}");
    assert_eq!(line["act"]["issue"], json!(OLDER), "{line}");
    assert_eq!(
        line["releases"],
        json!([format!("{REPO}#{WAITING}")]),
        "{line}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_takeover_between_the_comment_and_the_close_posts_no_second_and_closes() {
    let fleet = duplicates().await;
    let machine = &fleet[0];
    replied(&machine.store, machine.me, "close the older one", &close());
    machine.hub.fail(Op::CloseNotPlanned, 1);
    died_after_its_press(machine.store.clone(), machine.me, machine.addr).await;
    assert_eq!(machine.hub.comments(REPO, OLDER).len(), 1);
    assert!(!closed(machine, OLDER));
    let state = took_over(machine.store.clone(), machine.me, machine.addr).await;
    assert_eq!(state, DirectorActionState::Done);
    assert_eq!(machine.hub.comments(REPO, OLDER).len(), 1);
    assert!(closed(machine, OLDER));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_takeover_after_the_close_still_says_what_it_released() {
    let fleet = duplicates().await;
    let machine = &fleet[0];
    replied(&machine.store, machine.me, "close the older one", &close());
    died_after_its_press(machine.store.clone(), machine.me, machine.addr).await;
    assert!(closed(machine, OLDER));
    let state = took_over(machine.store.clone(), machine.me, machine.addr).await;
    assert_eq!(state, DirectorActionState::Done);
    assert_eq!(machine.hub.comments(REPO, OLDER).len(), 1);
    let line = reply_line(machine).await;
    assert_eq!(line["releases"], json!([format!("{REPO}#{WAITING}")]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_takeover_after_a_comment_posts_no_second() {
    let fleet = duplicates().await;
    let machine = &fleet[0];
    replied(&machine.store, machine.me, "say so on it", &comment());
    died_after_its_press(machine.store.clone(), machine.me, machine.addr).await;
    let state = took_over(machine.store.clone(), machine.me, machine.addr).await;
    assert_eq!(state, DirectorActionState::Done);
    let said = machine.hub.comments(REPO, OLDER);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("Keep the old endpoint."), "{said:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_is_refused_while_the_issues_pull_request_is_open() {
    let fleet = duplicates().await;
    let machine = &fleet[0];
    let mut pull = FakePull::new(41, "feat/drafts", "abc123");
    pull.closes = vec![OLDER];
    machine.hub.put_pull(REPO, pull);
    let DirectorActionState::Refused { reason } = does(machine, close()).await else {
        panic!("the close was not refused");
    };
    assert!(reason.contains("pull request"), "{reason}");
    assert!(machine.hub.comments(REPO, OLDER).is_empty());
    assert!(!closed(machine, OLDER));
}
