use super::*;
use crate::factory::github::fake::{FakeIssue, approval_history};
use crate::factory::ledger::events::Outcome;
use crate::factory::ledger::steps::Step;

const ISSUE: u64 = 8;
const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const APPROVED: &str = "2026-12-01T00:00:00Z";
const AFTER: &str = "2026-12-02T00:00:00Z";
const LATER: &str = "2026-12-03T00:00:00Z";
const INSTRUCTORS: &str = "factory:\n  instructors: [softfac-bot]\n  base: main\n  \
                           provision: []\n  gate: [cargo test]\n  \
                           limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

fn path() -> String {
    format!(
        "/api/projects/{}/issues/{ISSUE}/state-label",
        project_id().0
    )
}

pub(super) fn held(machine: &Served, generation: u64) {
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

fn issue_edited(machine: &Served, label: &str, edits: &[(&str, &str)]) {
    machine.hub.put_issue(
        REPO,
        ISSUE,
        FakeIssue {
            title: "t".into(),
            labels: vec!["bug".into(), label.into()],
            history: approval_history(APPROVED, "softfac-bot", edits),
            ..FakeIssue::default()
        },
    );
}

fn ended_run(machine: &Served, approved: Option<&str>) {
    building_run(machine, 3);
    ends(machine, &run_id(), approved);
}

fn ended_again(machine: &Served, approved: Option<&str>) {
    let run = RunId::new(REPO, ISSUE, 2).unwrap();
    let claimed = Event::Claimed {
        machine: "machine-0".into(),
        github_user: "softfac-bot".into(),
    };
    machine
        .ledger(3)
        .write(&run, &claimed, &Cause::new(CauseStep::Pass, "claimed"))
        .unwrap();
    ends(machine, &run, approved);
}

fn ends(machine: &Served, run: &RunId, approved: Option<&str>) {
    let cause = Cause::new(CauseStep::Gate, "test");
    if let Some(at) = approved {
        let step = Step::Approved { at: at.into() }.to_string();
        machine
            .ledger(3)
            .write(run, &Event::StepChanged { step }, &cause)
            .unwrap();
    }
    machine
        .ledger(3)
        .finish(run, Outcome::Stuck, None, None, &cause, None)
        .unwrap();
}

fn configured(machine: &Served) {
    machine.hub.set_tip(REPO, "main", HEAD);
    machine
        .hub
        .put_file(REPO, ".dw/config.yml", HEAD, INSTRUCTORS);
}

pub(super) fn approved(machine: &Served, edits: &[(&str, &str)]) {
    configured(machine);
    issue_edited(machine, "factory:stuck", edits);
    ended_run(machine, Some(APPROVED));
}

async fn asks(machine: &Served, label: &str) -> (u16, Value) {
    machine.post(&path(), Some(json!({"label": label}))).await
}

pub(super) fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
}

pub(super) async fn holder() -> Vec<Served> {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    held(&fleet[0], 3);
    fleet
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_state_label_replaces_the_one_the_issue_carries() {
    let fleet = holder().await;
    approved(&fleet[0], &[(AFTER, "softfac-bot")]);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ready_is_refused_when_the_text_is_not_as_an_instructor_approved_it() {
    let fleet = holder().await;
    approved(&fleet[0], &[(AFTER, "a-stranger")]);
    let (status, answer) = asks(&fleet[0], "factory:ready").await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        "the text of issue 8 is not as an instructor approved it, or that cannot be told, so the \
         label was not set: read the issue, then add factory:ready to it on GitHub"
    );
    assert_eq!(fleet[0].hub.labels(REPO, ISSUE), ["bug", "factory:stuck"]);
    let (status, answer) = asks(&fleet[0], "factory:proposed").await;
    assert_eq!(status, 200, "proposed approves nothing: {answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_newest_approval_of_the_issues_runs_is_the_one_checked() {
    for (first, second, status) in [
        (APPROVED, Some(LATER), 200),
        (LATER, None, 200),
        (LATER, Some(APPROVED), 409),
        (APPROVED, None, 409),
    ] {
        let fleet = holder().await;
        configured(&fleet[0]);
        issue_edited(&fleet[0], "factory:stuck", &[(AFTER, "a-stranger")]);
        ended_run(&fleet[0], Some(first));
        ended_again(&fleet[0], second);
        let (answered, answer) = asks(&fleet[0], "factory:ready").await;
        assert_eq!(answered, status, "{first} {second:?} {answer}");
        if status == 409 {
            assert!(
                error_of(&answer).contains("is not as an instructor approved it"),
                "{answer}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ready_is_refused_when_no_approval_of_the_issue_is_recorded() {
    for ended in [false, true] {
        let fleet = holder().await;
        configured(&fleet[0]);
        issue_edited(&fleet[0], "factory:proposed", &[]);
        if ended {
            ended_run(&fleet[0], None);
        }
        let (status, answer) = asks(&fleet[0], "factory:ready").await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(
            error_of(&answer),
            "no approval of the text of issue 8 is recorded, so the label was not set: read the \
             issue, then add factory:ready to it on GitHub"
        );
        assert_eq!(
            fleet[0].hub.labels(REPO, ISSUE),
            ["bug", "factory:proposed"]
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ready_is_refused_when_the_config_names_no_instructors() {
    let fleet = holder().await;
    fleet[0].hub.set_tip(REPO, "main", HEAD);
    issue_edited(&fleet[0], "factory:stuck", &[]);
    ended_run(&fleet[0], Some(APPROVED));
    let (status, answer) = asks(&fleet[0], "factory:ready").await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).ends_with(
            "so the text of issue 8 cannot be checked against its approval and the label was not set"
        ),
        "{answer}"
    );
    assert_eq!(fleet[0].hub.labels(REPO, ISSUE), ["bug", "factory:stuck"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_or_missing_issue_is_refused() {
    let fleet = holder().await;
    for label in ["factory:ready", "factory:proposed"] {
        let (status, answer) = asks(&fleet[0], label).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(
            error_of(&answer),
            "issue 8 is not on GitHub, so the label was not set"
        );
    }
    approved(&fleet[0], &[]);
    fleet[0].hub.set_closed(REPO, ISSUE, true);
    for label in ["factory:ready", "factory:proposed"] {
        let (status, answer) = asks(&fleet[0], label).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(
            error_of(&answer),
            "issue 8 is closed, so the label was not set"
        );
    }
    assert_eq!(fleet[0].hub.labels(REPO, ISSUE), ["bug", "factory:stuck"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_without_the_lease_carries_the_call_to_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    held(holder, 3);
    holder.write_status(holding(3, 4));
    issue_with(holder, &["factory:stuck"]);
    issue_with(other, &["factory:stuck"]);
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = asks(other, "factory:proposed").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["label"], json!("factory:proposed"));
    assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:proposed"]);
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
    assert_eq!(other.hub.labels(REPO, ISSUE), ["factory:stuck"]);
    assert_eq!(
        holder.heard.lock().unwrap().clone(),
        [(path(), true, Some("application/json".to_owned()))],
        "the holder heard the call carried, as JSON"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_already_carried_or_with_no_holder_is_409() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    issue_with(first, &["factory:stuck"]);
    issue_with(second, &["factory:stuck"]);
    let (status, answer) = asks(second, "factory:proposed").await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("no machine is known to hold the lease"),
        "{answer}"
    );
    assert_eq!(answer["reason"], "no_lease");
    held(second, 1);
    second.write_status(holding(1, 1));
    until(|| first.statuses().len() == 1).await;
    let (status, body) = first
        .send(
            "POST",
            &path(),
            Some(json!({"label": "factory:proposed"})),
            &[(CARRIED, "1")],
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("lease"), "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(answer["reason"], "no_lease");
    assert_eq!(first.hub.calls(), []);
    assert_eq!(
        second.hub.labels(REPO, ISSUE),
        ["factory:stuck"],
        "the carried call went no further"
    );
}
