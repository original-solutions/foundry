use super::state_label_for_the_director::{error_of, held, holder};
use super::*;
use crate::factory::github::fake::{FakeIssue, FakePull, Op};
use crate::factory::github::{Blocker, IssueHost};
use crate::factory::ledger::events::Outcome;

const ISSUE: u64 = 8;
const KEY: &str = "4-machine-0-1";
const MARKER: &str = "<!-- foundry-director-act 4-machine-0-1 -->";

fn path(route: &str) -> String {
    format!("/api/projects/{}/issues/{ISSUE}/{route}", project_id().0)
}

fn put(machine: &Served, issue: u64, labels: &[&str], body: &str) {
    machine.hub.put_issue(
        REPO,
        issue,
        FakeIssue {
            title: "t".into(),
            body: body.into(),
            labels: labels.iter().map(|label| label.to_string()).collect(),
            ..FakeIssue::default()
        },
    );
}

async fn one() -> Vec<Served> {
    let fleet = holder().await;
    put(&fleet[0], ISSUE, &["factory:stuck"], "");
    put(&fleet[0], 12, &[], "");
    fleet
}

async fn comments(machine: &Served, text: &str) -> (u16, Value) {
    machine
        .post(
            &path("director-comment"),
            Some(json!({"key": KEY, "text": text})),
        )
        .await
}

async fn closes(machine: &Served, ask: Value) -> (u16, Value) {
    let mut ask = ask;
    ask["key"] = json!(KEY);
    machine.post(&path("director-close"), Some(ask)).await
}

fn duplicate() -> Value {
    json!({"reason": "duplicate", "other": format!("{REPO}#12")})
}

fn closed(machine: &Served) -> bool {
    machine.hub.issue_labels(REPO, &[ISSUE.into()]).unwrap()[&ISSUE.into()].closed
}

fn said(machine: &Served) -> Vec<String> {
    machine.hub.comments(REPO, ISSUE)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comment_is_posted_with_its_marker_and_says_who_wrote_it() {
    let fleet = one().await;
    let (status, answer) = comments(&fleet[0], "Use the queue, not a timer.").await;
    assert_eq!(status, 200, "{answer}");
    let posted = said(&fleet[0]);
    assert_eq!(posted.len(), 1);
    assert!(
        posted[0].starts_with("The factory's Director wrote this comment for a person's message."),
        "{}",
        posted[0]
    );
    assert!(posted[0].contains("Use the queue, not a timer."));
    assert_eq!(posted[0].lines().last(), Some(MARKER));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comment_pressed_again_is_posted_once() {
    let fleet = one().await;
    for _ in 0..2 {
        assert_eq!(comments(&fleet[0], "Once.").await.0, 200);
    }
    assert_eq!(said(&fleet[0]).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_persons_copy_of_the_marker_does_not_stop_the_comment() {
    let fleet = one().await;
    fleet[0]
        .hub
        .add_comment(REPO, ISSUE, Some("mallory"), &format!("x\n\n{MARKER}"));
    assert_eq!(comments(&fleet[0], "Mine.").await.0, 200);
    assert_eq!(said(&fleet[0]).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comment_with_no_text_or_a_key_that_could_end_the_marker_is_refused() {
    let fleet = one().await;
    for body in [
        json!({"key": KEY, "text": "  "}),
        json!({"key": KEY}),
        json!({"key": "", "text": "x"}),
        json!({"key": "1 --> <b>", "text": "x"}),
    ] {
        let (status, answer) = fleet[0]
            .post(&path("director-comment"), Some(body.clone()))
            .await;
        assert_eq!(status, 400, "{body} {answer}");
    }
    assert!(said(&fleet[0]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comment_on_an_issue_github_does_not_have_is_refused() {
    let fleet = holder().await;
    let (status, answer) = comments(&fleet[0], "x").await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        answer["error"],
        json!("issue #8 is not on GitHub, so the comment was not posted")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_comments_with_its_reason_and_then_closes_as_not_planned() {
    for (ask, words) in [
        (duplicate(), "Reason: it is a duplicate of REPO#12."),
        (
            json!({"reason": "replaced", "other": format!("{REPO}#12"), "why": "It covers both."}),
            "Reason: it is replaced by REPO#12.",
        ),
        (
            json!({"reason": "not_needed", "why": "The page is gone."}),
            "Reason: it is not needed. The page is gone.",
        ),
    ] {
        let words = words.replace("REPO", REPO);
        let fleet = one().await;
        let (status, answer) = closes(&fleet[0], ask).await;
        assert_eq!(status, 200, "{answer}");
        assert!(closed(&fleet[0]));
        let posted = said(&fleet[0]);
        assert_eq!(posted.len(), 1);
        assert!(posted[0].contains(&words), "{}", posted[0]);
        assert_eq!(posted[0].lines().last(), Some(MARKER));
        let order: Vec<Op> = fleet[0]
            .hub
            .writes()
            .into_iter()
            .map(|(op, _)| op)
            .filter(|op| matches!(op, Op::CreateIssueComment | Op::CloseNotPlanned))
            .collect();
        assert_eq!(order, [Op::CreateIssueComment, Op::CloseNotPlanned]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_that_does_not_say_what_its_reason_needs_is_refused() {
    let fleet = one().await;
    for ask in [
        json!({"reason": "duplicate"}),
        json!({"reason": "replaced", "why": "x"}),
        json!({"reason": "duplicate", "other": "the newer one"}),
        json!({"reason": "duplicate", "other": format!("{REPO}#{ISSUE}")}),
        json!({"reason": "not_needed"}),
        json!({"reason": "not_needed", "why": " "}),
        json!({"reason": "completed", "why": "x"}),
        json!({"why": "x"}),
    ] {
        let (status, answer) = closes(&fleet[0], ask.clone()).await;
        assert_eq!(status, 400, "{ask} {answer}");
    }
    assert!(!closed(&fleet[0]));
    assert!(said(&fleet[0]).is_empty());
}

async fn refused(machine: &Served, ask: Value, why: &str) {
    let (status, answer) = closes(machine, ask).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["error"], json!(why));
    assert!(said(machine).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_naming_an_issue_that_does_not_exist_is_refused() {
    let fleet = one().await;
    refused(
        &fleet[0],
        json!({"reason": "duplicate", "other": format!("{REPO}#99")}),
        &format!("{REPO}#99 is not on GitHub, so the issue was not closed"),
    )
    .await;
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_may_name_a_pull_request() {
    let fleet = one().await;
    fleet[0].hub.put_pull(REPO, FakePull::new(40, "b", "c"));
    let (status, answer) = closes(
        &fleet[0],
        json!({"reason": "replaced", "other": format!("{REPO}#40")}),
    )
    .await;
    assert_eq!(status, 200, "{answer}");
    assert!(closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_is_refused_while_a_run_of_the_issue_is_live() {
    let fleet = one().await;
    building_run(&fleet[0], 3);
    refused(
        &fleet[0],
        duplicate(),
        &format!(
            "run {} of the issue is live, so the issue was not closed: stop the run first",
            run_id()
        ),
    )
    .await;
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_is_refused_while_a_run_was_just_taken() {
    let fleet = one().await;
    put(&fleet[0], ISSUE, &["factory:triage"], "");
    refused(
        &fleet[0],
        duplicate(),
        "the issue carries factory:triage, so a run of it is live and the issue was not closed: only a building run can be stopped, so ask again once the run is building or has ended",
    )
    .await;
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_is_refused_while_a_pull_request_that_closes_it_is_open() {
    let fleet = one().await;
    let mut pull = FakePull::new(41, "b", "c");
    pull.closes = vec![ISSUE];
    fleet[0].hub.put_pull(REPO, pull);
    refused(
        &fleet[0],
        duplicate(),
        "pull request 41 of the issue is open, so the issue was not closed: a person closes the pull request first",
    )
    .await;
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_is_refused_while_an_ended_runs_pull_request_is_open() {
    let fleet = one().await;
    building_run(&fleet[0], 3);
    let cause = Cause::new(CauseStep::Gate, "test");
    let ledger = fleet[0].ledger(3);
    let opened = Event::PrOpened {
        pr: 42,
        url: format!("https://github.com/{REPO}/pull/42"),
    };
    ledger.write(&run_id(), &opened, &cause).unwrap();
    ledger
        .finish(&run_id(), Outcome::Stuck, None, None, &cause, None)
        .unwrap();
    fleet[0].hub.put_pull(REPO, FakePull::new(42, "b", "c"));
    refused(
        &fleet[0],
        duplicate(),
        "pull request 42 of the issue is open, so the issue was not closed: a person closes the pull request first",
    )
    .await;
    assert!(!closed(&fleet[0]));
    let mut shut = FakePull::new(42, "b", "c");
    shut.pull.open = false;
    fleet[0].hub.put_pull(REPO, shut);
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 200, "{answer}");
    assert!(closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_is_refused_while_a_pull_request_a_run_left_is_open() {
    let fleet = one().await;
    building_run(&fleet[0], 3);
    let cause = Cause::new(CauseStep::Gate, "test");
    let ledger = fleet[0].ledger(3);
    let left = Event::PrLeft {
        pr: 43,
        url: format!("https://github.com/{REPO}/pull/43"),
    };
    ledger.write(&run_id(), &left, &cause).unwrap();
    ledger
        .finish(&run_id(), Outcome::Stuck, None, None, &cause, None)
        .unwrap();
    fleet[0].hub.put_pull(REPO, FakePull::new(43, "b", "c"));
    refused(
        &fleet[0],
        duplicate(),
        "pull request 43 of the issue is open, so the issue was not closed: a person closes the pull request first",
    )
    .await;
    assert!(!closed(&fleet[0]));
}

fn moved(machine: &Served, from: State, to: State) {
    machine
        .ledger(3)
        .write(
            &run_id(),
            &Event::StateChanged { from, to },
            &Cause::new(CauseStep::Pass, "test"),
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_of_a_run_at_its_pull_request_never_says_to_stop_the_run() {
    let fleet = one().await;
    building_run(&fleet[0], 3);
    moved(&fleet[0], State::Building, State::PrOpen);
    let mut pull = FakePull::new(41, "b", "c");
    pull.closes = vec![ISSUE];
    fleet[0].hub.put_pull(REPO, pull.clone());
    refused(
        &fleet[0],
        duplicate(),
        "pull request 41 of the issue is open, so the issue was not closed: a person closes the pull request first",
    )
    .await;
    pull.pull.open = false;
    fleet[0].hub.put_pull(REPO, pull);
    refused(
        &fleet[0],
        duplicate(),
        &format!(
            "run {} of the issue is live, so the issue was not closed: the run ends once the factory sees its pull request merged or closed, so ask again then",
            run_id()
        ),
    )
    .await;
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_of_a_run_that_is_not_building_says_when_to_ask_again() {
    let fleet = one().await;
    building_run(&fleet[0], 3);
    moved(&fleet[0], State::Building, State::Triage);
    refused(
        &fleet[0],
        duplicate(),
        &format!(
            "run {} of the issue is live, so the issue was not closed: only a building run can be stopped, so ask again once the run is building or has ended",
            run_id()
        ),
    )
    .await;
}

fn run_starts_before(machine: &Served, op: Op) {
    let ledger = machine.ledger(3);
    machine.hub.before(op, move |_| {
        let claimed = Event::Claimed {
            machine: "machine-0".into(),
            github_user: "softfac-bot".into(),
        };
        ledger
            .write(&run_id(), &claimed, &Cause::new(CauseStep::Pass, "claimed"))
            .unwrap();
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_starts_during_a_close_stops_it_before_the_comment() {
    let fleet = one().await;
    run_starts_before(&fleet[0], Op::Snapshot);
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("of the issue is live"),
        "{answer}"
    );
    assert!(said(&fleet[0]).is_empty());
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_starts_after_the_comment_keeps_the_issue_open() {
    let fleet = one().await;
    run_starts_before(&fleet[0], Op::CreateIssueComment);
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("of the issue is live"),
        "{answer}"
    );
    assert!(error_of(&answer).ends_with("The reason was already posted as a comment."));
    assert_eq!(said(&fleet[0]).len(), 1);
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_the_pass_sets_during_a_close_stops_it() {
    for (op, comments) in [(Op::Snapshot, 0), (Op::CreateIssueComment, 1)] {
        let fleet = one().await;
        fleet[0].hub.before(op, |hub| {
            hub.set_state(REPO, ISSUE.into(), State::Building).unwrap();
        });
        let (status, answer) = closes(&fleet[0], duplicate()).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            error_of(&answer).starts_with(
                "the issue carries factory:building, so a run of it is live and the issue was not closed: stop the run first"
            ),
            "{answer}"
        );
        assert_eq!(said(&fleet[0]).len(), comments);
        assert!(!closed(&fleet[0]));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_without_the_lease_carries_both_calls_to_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    held(holder, 3);
    holder.write_status(holding(3, 4));
    for machine in [holder, other] {
        put(machine, ISSUE, &["factory:stuck"], "");
        put(machine, 12, &[], "");
    }
    until(|| other.statuses().len() == 1).await;
    let (status, answer) = comments(other, "Use the queue.").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(said(holder).len(), 1);
    let mut ask = duplicate();
    ask["key"] = json!("4-machine-0-2");
    let (status, answer) = other.post(&path("director-close"), Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(said(holder).len(), 2);
    assert!(closed(holder));
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
    assert!(said(other).is_empty());
    assert_eq!(
        holder.heard.lock().unwrap().clone(),
        ["director-comment", "director-close"].map(|route| (
            path(route),
            true,
            Some("application/json".to_owned())
        ))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_of_an_issue_a_person_closed_is_refused() {
    let fleet = one().await;
    fleet[0].hub.set_closed(REPO, ISSUE, true);
    refused(&fleet[0], duplicate(), "issue #8 is already closed").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_lists_the_open_issues_it_was_blocking() {
    let fleet = one().await;
    let waits = Blocker {
        repo: REPO.into(),
        number: ISSUE.into(),
        readable: true,
    };
    let named = "## Depends on\n\n- #8\n";
    for (issue, closed, body) in [
        (20, false, named),
        (21, true, named),
        (24, false, ""),
        (25, true, ""),
    ] {
        fleet[0].hub.put_issue(
            REPO,
            issue,
            FakeIssue {
                title: "t".into(),
                labels: vec!["factory:ready".into()],
                body: body.into(),
                blocked_by: vec![waits.clone()],
                closed,
                ..FakeIssue::default()
            },
        );
    }
    put(
        &fleet[0],
        22,
        &["factory:ready"],
        &format!("## Depends on\n\n- {REPO}#8\n"),
    );
    put(
        &fleet[0],
        23,
        &["factory:ready"],
        "## Depends on\n\n- #12\n- other/repo#8\n",
    );
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["releases"],
        json!([
            format!("{REPO}#20"),
            format!("{REPO}#22"),
            format!("{REPO}#24")
        ])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_taken_over_after_its_comment_posts_no_second_and_closes() {
    let fleet = one().await;
    fleet[0].hub.fail(Op::CloseNotPlanned, 1);
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert!(status >= 500, "{status} {answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("the reason was posted as a comment"),
        "{answer}"
    );
    assert_eq!(said(&fleet[0]).len(), 1);
    assert!(!closed(&fleet[0]));
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(said(&fleet[0]).len(), 1);
    assert!(closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_pressed_again_once_closed_is_done() {
    let fleet = one().await;
    for _ in 0..2 {
        let (status, answer) = closes(&fleet[0], duplicate()).await;
        assert_eq!(status, 200, "{answer}");
    }
    assert_eq!(said(&fleet[0]).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_refused_after_its_comment_says_the_comment_was_posted() {
    let fleet = one().await;
    fleet[0].hub.fail(Op::CloseNotPlanned, 1);
    closes(&fleet[0], duplicate()).await;
    building_run(&fleet[0], 3);
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 409);
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .ends_with("The reason was already posted as a comment."),
        "{answer}"
    );
    assert!(!closed(&fleet[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pull_request_opened_during_a_close_stops_it() {
    for (op, comments) in [(Op::Snapshot, 0), (Op::CreateIssueComment, 1)] {
        let fleet = one().await;
        fleet[0].hub.before(op, |hub| {
            let mut pull = FakePull::new(41, "b", "c");
            pull.closes = vec![ISSUE];
            hub.put_pull(REPO, pull);
        });
        let (status, answer) = closes(&fleet[0], duplicate()).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            error_of(&answer).starts_with("pull request 41 of the issue is open"),
            "{answer}"
        );
        assert_eq!(
            error_of(&answer).ends_with("The reason was already posted as a comment."),
            comments == 1,
            "{answer}"
        );
        assert_eq!(said(&fleet[0]).len(), comments);
        assert!(!closed(&fleet[0]));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_github_fails_after_the_comment_says_the_comment_was_posted() {
    for op in [Op::IssueLabels, Op::OpenPullRequestsClosing] {
        let fleet = one().await;
        fleet[0]
            .hub
            .before(Op::CreateIssueComment, move |hub| hub.fail(op, 1));
        let (status, answer) = closes(&fleet[0], duplicate()).await;
        assert!(status >= 400, "{answer}");
        assert!(
            error_of(&answer)
                .contains("the reason was posted as a comment, but the issue was not closed"),
            "{answer}"
        );
        assert_eq!(said(&fleet[0]).len(), 1);
        assert!(!closed(&fleet[0]));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_whose_lease_went_after_its_status_answers_no_lease() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    put(&fleet[0], ISSUE, &["factory:stuck"], "");
    fleet[0].write_status(holding(1, 1));
    let (status, answer) = closes(&fleet[0], duplicate()).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["reason"], "no_lease");
    assert!(error_of(&answer).contains("no longer does"), "{answer}");
    assert_eq!(fleet[0].hub.calls(), []);
}
