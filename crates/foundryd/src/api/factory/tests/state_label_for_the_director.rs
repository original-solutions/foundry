use super::*;
use crate::factory::github::fake::FakeIssue;

const ISSUE: u64 = 8;

fn path() -> String {
    format!(
        "/api/projects/{}/issues/{ISSUE}/state-label",
        project_id().0
    )
}

fn held(machine: &Served, generation: u64) {
    machine.hold(
        LeaseState::Held { generation },
        Arc::new(AlwaysHeld(generation)),
    );
}

fn issue_with(machine: &Served, labels: &[&str]) {
    machine.hub.put_issue(
        REPO,
        ISSUE,
        FakeIssue {
            title: "t".into(),
            labels: labels.iter().map(|label| label.to_string()).collect(),
            ..FakeIssue::default()
        },
    );
}

fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
}

async fn holder() -> Vec<Served> {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    held(&fleet[0], 3);
    fleet
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_state_label_replaces_the_one_the_issue_carries() {
    let fleet = holder().await;
    issue_with(&fleet[0], &["bug", "factory:stuck"]);
    for label in ["factory:ready", "factory:proposed"] {
        let (status, answer) = fleet[0].post(&path(), Some(json!({"label": label}))).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["label"], json!(label));
        let mut now = fleet[0].hub.labels(REPO, ISSUE);
        now.sort();
        assert_eq!(now, ["bug", label]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_ready_and_proposed_are_taken() {
    let fleet = holder().await;
    issue_with(&fleet[0], &["factory:stuck"]);
    for body in [
        json!({"label": "factory:building"}),
        json!({"label": "factory:pr-open"}),
        json!({"label": "factory:stuck"}),
        json!({"label": "bug"}),
        json!({}),
    ] {
        let (status, answer) = fleet[0].post(&path(), Some(body.clone())).await;
        assert_eq!(status, 400, "{body} {answer}");
    }
    assert_eq!(fleet[0].hub.labels(REPO, ISSUE), ["factory:stuck"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_run_of_the_issue_refuses_the_label_and_names_the_run() {
    let fleet = holder().await;
    issue_with(&fleet[0], &["factory:proposed"]);
    building_run(&fleet[0], 3);
    let path = format!(
        "/api/projects/{}/issues/{}/state-label",
        project_id().0,
        run_id().issue()
    );
    let (status, answer) = fleet[0]
        .post(&path, Some(json!({"label": "factory:ready"})))
        .await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        format!(
            "run {} of the issue is live, so the label was not set",
            run_id()
        )
    );
    assert_eq!(fleet[0].hub.labels(REPO, ISSUE), ["factory:proposed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_issue_the_factory_has_just_taken_is_refused() {
    let fleet = holder().await;
    for label in ["factory:triage", "factory:building"] {
        issue_with(&fleet[0], &[label]);
        let (status, answer) = fleet[0]
            .post(&path(), Some(json!({"label": "factory:ready"})))
            .await;
        assert_eq!(status, 409, "{answer}");
        assert!(error_of(&answer).contains(label), "{answer}");
        assert_eq!(fleet[0].hub.labels(REPO, ISSUE), [label]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_set_while_the_secret_store_cannot_be_read() {
    let fleet = holder().await;
    issue_with(&fleet[0], &["factory:stuck"]);
    fleet[0].secrets.readable(false);
    let (status, answer) = fleet[0]
        .post(&path(), Some(json!({"label": "factory:ready"})))
        .await;
    assert_eq!(status, 503, "{answer}");
    assert_eq!(fleet[0].hub.labels(REPO, ISSUE), ["factory:stuck"]);
}
