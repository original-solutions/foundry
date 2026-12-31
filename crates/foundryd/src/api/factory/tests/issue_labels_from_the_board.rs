use super::*;
use crate::factory::github::fake::{FakeIssue, Op};
use crate::factory::github::{OtherKind, Retried, TrackerError};
use crate::factory::pass::{POSTPONED, PRIORITY_HIGH};
use foundry_proto::factory::IssueKey;

const ISSUE: u64 = 8;

fn path() -> String {
    format!("/api/projects/{}/issues/{ISSUE}/labels", project_id().0)
}

fn held(machine: &Served, generation: u64) {
    machine.hold(
        LeaseState::Held { generation },
        Arc::new(AlwaysHeld(generation)),
    );
}

fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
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

fn labels(machine: &Served) -> Vec<String> {
    machine.hub.labels(REPO, ISSUE)
}

struct Refusing {
    hub: Arc<FakeGitHub>,
    refuses: &'static str,
    error: fn() -> TrackerError,
    races: bool,
}

impl Refusing {
    fn hub(&self) -> &FakeGitHub {
        &self.hub
    }
}

impl IssueHost for Refusing {
    crate::factory::github::forward_tracker!(hub => ISSUES except set_issue_label, create_label);

    fn retry_stuck(
        &self,
        repo: &str,
        issue: IssueKey,
        approved_at: &str,
    ) -> Result<Retried, TrackerError> {
        IssueHost::retry_stuck(self.hub(), repo, issue.into(), approved_at)
    }

    fn set_issue_label(
        &self,
        repo: &str,
        issue: IssueKey,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError> {
        if label == self.refuses {
            return Err((self.error)());
        }
        IssueHost::set_issue_label(self.hub(), repo, issue.into(), label, on)
    }

    fn create_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), TrackerError> {
        if self.races {
            self.hub.put_repo_label(repo, name);
        }
        IssueHost::create_label(self.hub(), repo, name, color, description)
    }
}

impl CodeHost for Refusing {
    crate::factory::github::forward_tracker!(hub => CODE except merge_pull_request);

    fn merge_pull_request(
        &self,
        repo: &str,
        pull: u64,
        sha: &str,
        may_send: &mut dyn FnMut() -> bool,
    ) -> Result<bool, TrackerError> {
        CodeHost::merge_pull_request(self.hub(), repo, pull, sha, may_send)
    }
}

fn refusing(machine: &Served, refuses: &'static str, error: fn() -> TrackerError) {
    let tracker = Arc::new(Refusing {
        hub: machine.hub.clone(),
        refuses,
        error,
        races: false,
    });
    *machine.tracker.lock().unwrap() = Some(tracker.into());
}

fn racing(machine: &Served) {
    let tracker = Arc::new(Refusing {
        hub: machine.hub.clone(),
        refuses: "",
        error: || TrackerError::Other {
            kind: OtherKind::Failed,
            message: "unused".to_owned(),
        },
        races: true,
    });
    *machine.tracker.lock().unwrap() = Some(tracker.into());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_holder_adds_and_removes_priority_high_and_postponed() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);

    let (status, answer) = holder
        .post(&path(), Some(json!({"priority": "high"})))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "priority:high"]);
    let (status, answer) = holder
        .post(&path(), Some(json!({"priority": "normal"})))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug"]);
    let (status, answer) = holder.post(&path(), Some(json!({"postponed": true}))).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "postponed"]);
    let (status, answer) = holder
        .post(&path(), Some(json!({"postponed": false})))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug"]);
    assert_eq!(holder.hub.label_writes(REPO), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_fields_in_one_body_make_both_changes() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["priority:high"]);
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "normal", "postponed": true})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["postponed"]);
    assert_eq!(holder.hub.label_writes(REPO), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adding_a_label_the_issue_has_or_removing_one_it_lacks_is_200_and_writes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["priority:high"]);
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": false})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["priority:high"]);
    assert_eq!(holder.hub.label_writes(REPO), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_with_neither_field_or_another_value_is_400_and_writes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    for body in [
        Some(json!({})),
        Some(json!({"priority": "urgent"})),
        Some(json!({"postponed": "yes"})),
        Some(json!("not an object")),
        None,
    ] {
        let (status, answer) = holder.post(&path(), body.clone()).await;
        assert_eq!(status, 400, "{body:?}: {answer}");
    }
    assert_eq!(labels(holder), ["bug"]);
    assert_eq!(holder.hub.label_writes(REPO), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_not_in_settings_is_404() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    let unknown = format!(
        "/api/projects/{}/issues/{ISSUE}/labels",
        uuid::Uuid::from_u128(0x99)
    );
    let (status, answer) = holder
        .post(&unknown, Some(json!({"postponed": true})))
        .await;
    assert_eq!(status, 404, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_to_a_machine_that_is_not_the_holder_is_carried_to_the_holder_with_its_body() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    held(holder, 3);
    holder.write_status(holding(3, 4));
    issue_with(holder, &["bug"]);
    issue_with(other, &["bug"]);
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = other
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": true})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
    assert_eq!(labels(other), ["bug"]);
    assert_eq!(
        holder.heard.lock().unwrap().clone(),
        [(path(), true, Some("application/json".to_owned()))],
        "the holder heard the call carried, as JSON"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_whose_lease_another_holds_carries_the_call_to_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    held(holder, 3);
    holder.write_status(holding(3, 4));
    other.hold(
        LeaseState::HeldBy {
            machine: holder.me,
            generation: 3,
        },
        Arc::new(AlwaysHeld(3)),
    );
    issue_with(holder, &["bug"]);
    issue_with(other, &["bug"]);
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = other.post(&path(), Some(json!({"priority": "high"}))).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "priority:high"]);
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
    assert_eq!(labels(other), ["bug"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_already_carried_or_with_no_holder_is_409() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    issue_with(first, &["bug"]);
    issue_with(second, &["bug"]);
    let (status, answer) = second.post(&path(), Some(json!({"postponed": true}))).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("no machine is known to hold the lease"),
        "{answer}"
    );
    held(second, 1);
    second.write_status(holding(1, 1));
    until(|| first.statuses().len() == 1).await;
    let (status, body) = first
        .send(
            "POST",
            &path(),
            Some(json!({"postponed": true})),
            &[(CARRIED, "1")],
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("lease"), "{body}");
    assert_eq!(first.hub.calls(), []);
    assert_eq!(labels(second), ["bug"], "the carried call went no further");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tracker_refusal_is_answered_as_a_merges_is_with_the_token_hidden() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    refusing(holder, POSTPONED, || TrackerError::Other {
        kind: OtherKind::Failed,
        message: format!("gh issue edit refused for credential {TOKEN}"),
    });
    let (status, body) = holder
        .send("POST", &path(), Some(json!({"postponed": true})), &[])
        .await;
    assert_eq!(status, 502, "{body}");
    assert!(!body.contains(TOKEN), "{body}");
    assert!(
        body.contains("gh issue edit refused for credential ***"),
        "{body}"
    );
    assert_eq!(labels(holder), ["bug"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_postponed_write_after_the_priority_change_names_the_change_made() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    refusing(holder, POSTPONED, || TrackerError::Other {
        kind: OtherKind::Failed,
        message: "gh issue edit refused".to_owned(),
    });
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": true})),
        )
        .await;
    assert_eq!(status, 502, "{answer}");
    assert_eq!(
        error_of(&answer),
        "gh issue edit refused, so postponed was not added; the issue has \
                 priority:high, as asked"
    );
    assert_eq!(labels(holder), ["bug", "priority:high"]);
    assert_eq!(holder.hub.label_writes(REPO), 1);

    issue_with(holder, &["bug", "priority:high"]);
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "normal", "postponed": false})),
        )
        .await;
    assert_eq!(status, 502, "{answer}");
    assert!(
        error_of(&answer).ends_with(
            ", so postponed was not removed; the issue does not have priority:high, \
                     as asked"
        ),
        "{answer}"
    );
    assert_eq!(labels(holder), ["bug"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_secret_store_is_503_and_writes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    holder.secrets.readable(false);
    let (status, answer) = holder.post(&path(), Some(json!({"postponed": true}))).await;
    assert_eq!(status, 503, "{answer}");
    assert!(
        error_of(&answer).starts_with("the secret store could not be read, so nothing was done"),
        "{answer}"
    );
    assert_eq!(holder.hub.calls(), []);
    assert_eq!(labels(holder), ["bug"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repo_that_lacks_a_label_being_added_gets_it_created_first() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": true})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
    assert_eq!(holder.hub.repo_labels(REPO), ["priority:high", "postponed"]);
    assert_eq!(
        holder
            .hub
            .writes()
            .into_iter()
            .filter(|(op, _)| *op == Op::CreateLabel)
            .count(),
        2
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_the_repo_has_in_any_case_or_one_being_removed_is_not_created() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    holder.hub.put_repo_label(REPO, "Postponed");
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "normal", "postponed": true})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "postponed"]);
    assert_eq!(holder.hub.repo_labels(REPO), ["Postponed"]);
    assert!(
        !holder
            .hub
            .calls()
            .iter()
            .any(|(op, _)| *op == Op::CreateLabel),
        "{:?}",
        holder.hub.calls()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_holding_another_project_on_the_same_repo_carries_the_call() {
    let url = format!("https://github.com/{REPO}");
    let fleet = fleet_of(
        2,
        &[(project_id(), &url, on()), (other_project(), &url, on())],
    )
    .await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    held(holder, 3);
    holder.write_status(holding(3, 4));
    other.hold_of(
        other_project(),
        REPO,
        LeaseState::Held { generation: 3 },
        Arc::new(AlwaysHeld(3)),
    );
    issue_with(holder, &["bug"]);
    issue_with(other, &["bug"]);
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = other.post(&path(), Some(json!({"postponed": true}))).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "postponed"]);
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
    assert_eq!(labels(other), ["bug"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_priority_write_is_answered_with_the_trackers_reason_alone() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    refusing(holder, PRIORITY_HIGH, || TrackerError::Other {
        kind: OtherKind::Failed,
        message: "gh issue edit refused".to_owned(),
    });
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": true})),
        )
        .await;
    assert_eq!(status, 502, "{answer}");
    assert_eq!(error_of(&answer), "gh issue edit refused");
    assert_eq!(labels(holder), ["bug"]);
    assert_eq!(holder.hub.label_writes(REPO), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unchanged_priority_and_a_refused_postponed_removal_claim_no_change() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug", "priority:high", "postponed"]);
    refusing(holder, POSTPONED, || TrackerError::Other {
        kind: OtherKind::Failed,
        message: "gh issue edit refused".to_owned(),
    });
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": false})),
        )
        .await;
    assert_eq!(status, 502, "{answer}");
    assert_eq!(
        error_of(&answer),
        "gh issue edit refused, so postponed was not removed; the issue has \
                 priority:high, as asked"
    );
    assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
    assert_eq!(holder.hub.label_writes(REPO), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_another_call_created_after_the_list_is_used_as_it_is() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    racing(holder);
    let (status, answer) = holder
        .post(
            &path(),
            Some(json!({"priority": "high", "postponed": true})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
    assert_eq!(holder.hub.repo_labels(REPO), ["priority:high", "postponed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_for_one_project_is_carried_to_its_holder_not_another_projects() {
    let url = format!("https://github.com/{REPO}");
    let fleet = fleet_of(
        2,
        &[(project_id(), &url, on()), (other_project(), &url, on())],
    )
    .await;
    let (first, second) = (&fleet[0], &fleet[1]);
    held(first, 3);
    first.write_status(holding(3, 4));
    second.hold_of(
        other_project(),
        REPO,
        LeaseState::Held { generation: 3 },
        Arc::new(AlwaysHeld(3)),
    );
    second.write_status(FactoryStatus {
        project: other_project(),
        ..holding(3, 4)
    });
    issue_with(first, &["bug"]);
    issue_with(second, &["bug"]);
    until(|| {
        first.statuses_of(other_project()).len() == 1 && second.statuses_of(project_id()).len() == 1
    })
    .await;

    let (status, answer) = first
        .post(
            &format!("/api/projects/{}/issues/{ISSUE}/labels", other_project().0),
            Some(json!({"postponed": true})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(labels(second), ["bug", "postponed"]);
    assert_eq!(
        first.hub.calls(),
        [],
        "only the project's holder calls GitHub"
    );
    assert_eq!(labels(first), ["bug"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_holder_with_no_github_credential_is_409_and_writes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    issue_with(holder, &["bug"]);
    *holder.tracker.lock().unwrap() = None;
    let (status, answer) = holder.post(&path(), Some(json!({"postponed": true}))).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        format!("this machine holds no GitHub credential for {REPO}, so the labels were not set")
    );
    assert_eq!(holder.hub.calls(), []);
    assert_eq!(labels(holder), ["bug"]);
}
