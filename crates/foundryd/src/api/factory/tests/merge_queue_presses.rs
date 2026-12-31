use std::sync::atomic::{AtomicUsize, Ordering};

use foundry_proto::factory::{MergeQueue, QueuePress, QueueRecord};
use foundry_proto::settings::{SettingKey, Stamp, StampKey};

use super::*;
use crate::factory::github::FakePull;
use crate::factory::github::fake::Op;
use crate::factory::ledger::events::Outcome;
use crate::factory::worker::{LeaseLost, Lost};

const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const MOVED: &str = "0123456789abcdef0123456789abcdef01234567";
const PR: u64 = 12;
const OUT: &str = "queue:out";

struct LostAfter {
    checks: AtomicUsize,
    allowed: usize,
}

impl Guard for LostAfter {
    fn check(&self) -> Result<u64, LeaseLost> {
        if self.checks.fetch_add(1, Ordering::SeqCst) >= self.allowed {
            return Lost.check();
        }
        Ok(3)
    }
}

fn queue_path() -> String {
    format!("/api/factory/runs/{}/queue", run_id())
}

fn again_path() -> String {
    format!("/api/projects/{}/merge-queue/try-again", project_id())
}

fn queued(merge_queue: MergeQueue) -> Option<ProjectFactory> {
    Some(ProjectFactory {
        merge_queue,
        ..on().unwrap()
    })
}

async fn machines(n: usize) -> Vec<Served> {
    fleet(
        n,
        &format!("https://github.com/{REPO}"),
        queued(MergeQueue::Press),
    )
    .await
}

fn held(machine: &Served, generation: u64) {
    machine.hold(
        LeaseState::Held { generation },
        Arc::new(AlwaysHeld(generation)),
    );
}

fn lost_after(machine: &Served, allowed: usize) {
    machine.hold(
        LeaseState::Held { generation: 3 },
        Arc::new(LostAfter {
            checks: AtomicUsize::new(0),
            allowed,
        }),
    );
}

fn write(machine: &Served, event: Event) {
    machine
        .ledger(3)
        .write(&run_id(), &event, &Cause::new(CauseStep::Pass, "test"))
        .unwrap();
}

fn step(machine: &Served, step: String) {
    write(machine, Event::StepChanged { step });
}

fn ready(machine: &Served, passed: Option<&str>) {
    building_run(machine, 3);
    if let Some(sha) = passed {
        machine
            .ledger(3)
            .write(
                &run_id(),
                &Event::StepChanged {
                    step: format!("gate-passed {sha} 1"),
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
    }
    write(
        machine,
        Event::PrOpened {
            pr: PR,
            url: format!("https://github.com/{REPO}/pull/{PR}"),
        },
    );
    write(
        machine,
        Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        },
    );
}

fn finished(machine: &Served) {
    write(
        machine,
        Event::Finished {
            outcome: Outcome::PrOpen,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
    );
}

fn pull_with(machine: &Served, sha: &str, labels: &[&str]) {
    machine
        .hub
        .put_pull(REPO, FakePull::new(PR, "fac/8-1", sha));
    machine.hub.put_pull_labels(REPO, PR, labels);
}

async fn one_ready(labels: &[&str]) -> Vec<Served> {
    let fleet = machines(1).await;
    held(&fleet[0], 3);
    ready(&fleet[0], Some(HEAD));
    pull_with(&fleet[0], HEAD, labels);
    fleet
}

fn add(head: &str, waives: &[&str]) -> Option<Value> {
    Some(json!({ "do": "add", "head": head, "waives": waives }))
}

fn next() -> Option<Value> {
    Some(json!({ "do": "next" }))
}

fn take_out() -> Option<Value> {
    Some(json!({ "do": "take-out" }))
}

fn record(machine: &Served) -> Option<QueueRecord> {
    machine
        .store
        .lock()
        .unwrap()
        .queue_record(project_id())
        .unwrap()
        .map(|held| held.record)
}

fn records(machine: &Served, owner: MachineId) -> Vec<(u64, QueueRecord)> {
    machine
        .store
        .lock()
        .unwrap()
        .factory_since(owner, 0, 1000)
        .unwrap()
        .into_iter()
        .filter_map(|held| match held.body {
            FactoryBody::Queue(record) => Some((held.version, record)),
            _ => None,
        })
        .collect()
}

fn press(head: &str, waives: &[&str]) -> QueuePress {
    QueuePress {
        run: run_id(),
        head: head.into(),
        waives: waives.iter().map(|key| key.to_string()).collect(),
    }
}

fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
}

fn label_writes(machine: &Served) -> Vec<(Op, String)> {
    machine.hub.writes()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_add_takes_the_label_off_and_stores_the_head_and_the_other_keys() {
    let fleet = one_ready(&[OUT, "bug"]).await;
    let holder = &fleet[0];
    let (status, answer) = holder
        .post(&queue_path(), add(HEAD, &["title", "taken-out"]))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["added"], json!(true), "{answer}");
    assert_eq!(holder.hub.pull_labels(REPO, PR), ["bug"]);
    assert_eq!(
        record(holder),
        Some(QueueRecord {
            presses: vec![press(HEAD, &["title"])],
            ..QueueRecord::new(project_id(), 3)
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_add_for_a_head_the_gate_did_not_pass_or_the_pull_left_is_409() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    let (status, answer) = holder.post(&queue_path(), add(MOVED, &[])).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        "the head sent is not the one the gate passed, so the pull request was not added to the merge queue"
    );

    pull_with(holder, MOVED, &[OUT]);
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("has moved past the head"),
        "{answer}"
    );

    let mut closed = FakePull::new(PR, "fac/8-1", HEAD);
    closed.pull.open = false;
    holder.hub.put_pull(REPO, closed);
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).contains("is not open"), "{answer}");

    assert_eq!(holder.hub.pull_labels(REPO, PR), [OUT]);
    assert_eq!(label_writes(holder), []);
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_add_for_a_run_with_no_gate_pass_is_409() {
    let fleet = machines(1).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready(holder, None);
    pull_with(holder, HEAD, &[]);
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_add_whose_label_stays_on_stores_nothing() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    holder.hub.fail(Op::SetPullLabel, 1);
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &["title"])).await;
    assert!(status >= 400, "{status} {answer}");
    assert!(
        error_of(&answer).ends_with(", so the pull request was not added to the merge queue"),
        "{answer}"
    );
    assert_eq!(holder.hub.pull_labels(REPO, PR), [OUT]);
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_that_holds_a_secret_is_refused_before_anything_is_done() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &[TOKEN])).await;
    assert_eq!(status, 400, "{answer}");
    assert!(!answer.to_string().contains(TOKEN), "{answer}");
    assert_eq!(label_writes(holder), []);
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_run_is_marked_next_once() {
    let fleet = one_ready(&[]).await;
    let holder = &fleet[0];
    let (status, answer) = holder.post(&queue_path(), next()).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        "the pull request is not waiting in the merge queue, so the pull request was not marked to merge next"
    );
    assert_eq!(record(holder), None);

    step(holder, format!("queue-joined {HEAD} press"));
    for already in [false, true] {
        let (status, answer) = holder.post(&queue_path(), next()).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["next"], json!(true), "{answer}");
        assert_eq!(answer["already"], json!(already), "{answer}");
        assert_eq!(record(holder).unwrap().next, [run_id()]);
    }

    finished(holder);
    let (status, answer) = holder.post(&queue_path(), next()).await;
    assert_eq!(status, 409, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_take_out_makes_the_label_when_the_repo_lacks_it_and_puts_it_on() {
    let fleet = one_ready(&["bug"]).await;
    let holder = &fleet[0];
    let (status, answer) = holder.post(&queue_path(), take_out()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["out"], json!(true), "{answer}");
    assert_eq!(
        label_writes(holder),
        [
            (Op::CreatePullLabel, OUT.to_owned()),
            (Op::SetPullLabel, format!("{PR} {OUT} true")),
        ]
    );
    assert_eq!(holder.hub.pull_labels(REPO, PR), ["bug", OUT]);

    pull_with(holder, HEAD, &[]);
    let (status, answer) = holder.post(&queue_path(), take_out()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        label_writes(holder).len(),
        3,
        "a label the repository has is not made again"
    );
    assert_eq!(holder.hub.pull_labels(REPO, PR), [OUT]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_take_out_github_refuses_is_not_done() {
    for op in [Op::PullLabelNames, Op::CreatePullLabel, Op::SetPullLabel] {
        let fleet = one_ready(&[]).await;
        let holder = &fleet[0];
        holder.hub.fail(op, 1);
        let (status, answer) = holder.post(&queue_path(), take_out()).await;
        assert!(status >= 400, "{op:?} {status} {answer}");
        assert!(
            error_of(&answer)
                .ends_with(", so the pull request was not taken out of the merge queue"),
            "{op:?} {answer}"
        );
        assert_eq!(holder.hub.pull_labels(REPO, PR), Vec::<String>::new());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_take_out_never_asks_the_issue_host() {
    let fleet = one_ready(&[]).await;
    let holder = &fleet[0];
    for op in [Op::LabelNames, Op::CreateLabel] {
        holder.hub.fail(op, 1);
    }
    let (status, answer) = holder.post(&queue_path(), take_out()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(holder.hub.pull_labels(REPO, PR), [OUT]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn try_again_is_stored_for_the_next_pass_to_take_once() {
    let fleet = machines(1).await;
    let holder = &fleet[0];
    held(holder, 3);
    let (status, answer) = holder.post(&again_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["asked"], json!(true), "{answer}");
    assert!(record(holder).unwrap().try_again);
    let queue = holder.ledger(3).queue_records();
    assert!(queue.take_try_again(project_id()).unwrap());
    assert!(!queue.take_try_again(project_id()).unwrap());

    let unknown = format!("/api/projects/{}/merge-queue/try-again", other_project());
    let (status, answer) = holder.post(&unknown, None).await;
    assert_eq!(status, 404, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_ask_is_409_while_the_projects_queue_is_off() {
    for factory in [queued(MergeQueue::Off), None] {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), factory).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready(holder, Some(HEAD));
        step(holder, format!("queue-joined {HEAD} press"));
        pull_with(holder, HEAD, &[OUT]);
        for (path, body, not_done) in [
            (
                queue_path(),
                add(HEAD, &[]),
                "was not added to the merge queue",
            ),
            (queue_path(), next(), "was not marked to merge next"),
            (
                queue_path(),
                take_out(),
                "was not taken out of the merge queue",
            ),
            (again_path(), None, "was not asked to try again"),
        ] {
            let (status, answer) = holder.post(&path, body).await;
            assert_eq!(status, 409, "{answer}");
            let said = error_of(&answer);
            assert!(
                said.starts_with("the merge queue of this project is off, so "),
                "{said}"
            );
            assert!(said.ends_with(not_done), "{said}");
        }
        assert_eq!(label_writes(holder), []);
        assert_eq!(record(holder), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_that_is_none_of_the_three_asks_is_400() {
    let fleet = one_ready(&[]).await;
    let holder = &fleet[0];
    for body in [
        None,
        Some(json!({})),
        Some(json!({ "do": "leave" })),
        Some(json!({ "do": "add" })),
    ] {
        let (status, answer) = holder.post(&queue_path(), body).await;
        assert_eq!(status, 400, "{answer}");
    }
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_done_when_the_secret_store_cannot_be_read() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    step(holder, format!("queue-joined {HEAD} press"));
    holder.secrets.readable(false);
    for (path, body) in [
        (queue_path(), add(HEAD, &[])),
        (queue_path(), next()),
        (queue_path(), take_out()),
        (again_path(), None),
    ] {
        let (status, answer) = holder.post(&path, body).await;
        assert_eq!(status, 503, "{answer}");
    }
    assert_eq!(label_writes(holder), []);
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lease_lost_before_the_write_leaves_everything_as_it_was() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    step(holder, format!("queue-joined {HEAD} press"));
    for (path, body, not_done) in [
        (
            queue_path(),
            add(HEAD, &[]),
            "was not added to the merge queue",
        ),
        (queue_path(), next(), "was not marked to merge next"),
        (
            queue_path(),
            take_out(),
            "was not taken out of the merge queue",
        ),
        (again_path(), None, "was not asked to try again"),
    ] {
        lost_after(holder, 1);
        let (status, answer) = holder.post(&path, body).await;
        assert_eq!(status, 409, "{answer}");
        let said = error_of(&answer);
        assert!(said.starts_with("the lease is lost"), "{said}");
        assert!(said.ends_with(not_done), "{said}");
    }
    assert_eq!(label_writes(holder), []);
    assert_eq!(record(holder), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lease_lost_between_the_two_writes_says_which_was_made() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    lost_after(holder, 2);
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
                error_of(&answer).ends_with(
                    "the press was not stored and the pull request was not added to the merge queue; its label queue:out is off"
                ),
                "{answer}"
            );
    assert_eq!(holder.hub.pull_labels(REPO, PR), Vec::<String>::new());
    assert_eq!(record(holder), None);

    lost_after(holder, 2);
    let (status, answer) = holder.post(&queue_path(), take_out()).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(holder.hub.pull_labels(REPO, PR), Vec::<String>::new());

    held(holder, 3);
    let (status, answer) = holder.post(&queue_path(), add(HEAD, &["title"])).await;
    assert_eq!(status, 200, "{answer}");
    lost_after(holder, 3);
    let (status, answer) = holder.post(&queue_path(), take_out()).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
                error_of(&answer).ends_with(
                    "the pull request's label queue:out is on, but its press and its mark to merge next were not removed; take it out again to remove them"
                ),
                "{answer}"
            );
    assert_eq!(holder.hub.pull_labels(REPO, PR), [OUT]);
    assert_eq!(record(holder).unwrap().presses, [press(HEAD, &["title"])]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_take_out_removes_the_runs_press_and_its_next_mark() {
    let fleet = one_ready(&[]).await;
    let holder = &fleet[0];
    step(holder, format!("queue-joined {HEAD} press"));
    for body in [add(HEAD, &["title"]), next()] {
        let (status, answer) = holder.post(&queue_path(), body).await;
        assert_eq!(status, 200, "{answer}");
    }
    let (status, answer) = holder.post(&queue_path(), take_out()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["out"], json!(true), "{answer}");
    assert_eq!(holder.hub.pull_labels(REPO, PR), [OUT]);
    assert_eq!(
        record(holder),
        Some(QueueRecord::new(project_id(), 3)),
        "a later add must not find what was pressed before"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_a_later_holder_wrote_refuses_every_ask_and_stays_as_it_is() {
    let fleet = one_ready(&[OUT]).await;
    let holder = &fleet[0];
    step(holder, format!("queue-joined {HEAD} press"));
    let later = MachineId::random();
    let theirs = QueueRecord {
        presses: vec![press(MOVED, &["body"])],
        ..QueueRecord::new(project_id(), 4)
    };
    let applied = holder
        .store
        .lock()
        .unwrap()
        .apply_factory(
            &FactoryRecord {
                owner: later,
                version: 1,
                body: FactoryBody::Queue(theirs.clone()),
            },
            later,
        )
        .unwrap();
    assert_eq!(applied, crate::store::Applied::Stored);
    for (path, body, said, labels) in [
        (
            queue_path(),
            add(HEAD, &[]),
            "the press was not stored and the pull request was not added to the merge queue; its label queue:out is off",
            &[][..],
        ),
        (queue_path(), next(), "was not marked to merge next", &[]),
        (again_path(), None, "was not asked to try again", &[]),
        (
            queue_path(),
            take_out(),
            "the pull request's label queue:out is on, but its press and its mark to merge next were not removed; take it out again to remove them",
            &[OUT],
        ),
    ] {
        let (status, answer) = holder.post(&path, body).await;
        assert_eq!(status, 409, "{answer}");
        assert!(error_of(&answer).ends_with(said), "{answer}");
        assert_eq!(holder.hub.pull_labels(REPO, PR), labels);
    }
    assert_eq!(record(holder), Some(theirs.clone()));
    assert_eq!(records(holder, later), [(1, theirs)]);
    assert_eq!(records(holder, holder.me), []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_try_again_for_one_project_is_stored_by_its_holder_not_another_projects() {
    let url = format!("https://github.com/{REPO}");
    let fleet = fleet_of(
        2,
        &[
            (project_id(), &url, queued(MergeQueue::Press)),
            (other_project(), &url, queued(MergeQueue::Press)),
        ],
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
    until(|| {
        first.statuses_of(other_project()).len() == 1 && second.statuses_of(project_id()).len() == 1
    })
    .await;

    let path = format!("/api/projects/{}/merge-queue/try-again", other_project());
    let (status, answer) = first.post(&path, None).await;
    assert_eq!(status, 200, "{answer}");
    let stored: Vec<QueueRecord> = records(second, second.me)
        .into_iter()
        .map(|(_, record)| record)
        .collect();
    assert_eq!(
        stored,
        [QueueRecord {
            try_again: true,
            stops: Vec::new(),
            ..QueueRecord::new(other_project(), 3)
        }]
    );
    assert_eq!(records(first, first.me), []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ask_elsewhere_is_carried_to_the_lease_holder() {
    let fleet = machines(2).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    for (path, body, said) in [
        (
            queue_path(),
            add(HEAD, &[]),
            "was not added to the merge queue",
        ),
        (queue_path(), next(), "was not marked to merge next"),
        (
            queue_path(),
            take_out(),
            "was not taken out of the merge queue",
        ),
        (again_path(), None, "was not asked to try again"),
    ] {
        let (status, answer) = second.post(&path, body).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            error_of(&answer).contains("no machine is known"),
            "{answer}"
        );
        assert!(error_of(&answer).contains(said), "{answer}");
    }

    held(first, 3);
    ready(first, Some(HEAD));
    step(first, format!("queue-joined {HEAD} press"));
    pull_with(first, HEAD, &[]);
    first.write_status(holding(3, 4));
    until(|| second.statuses_of(project_id()).len() == 1).await;
    for (path, body) in [
        (queue_path(), add(HEAD, &["title"])),
        (queue_path(), next()),
        (again_path(), None),
    ] {
        let (status, answer) = second.post(&path, body).await;
        assert_eq!(status, 200, "{answer}");
    }
    assert_eq!(
        record(first),
        Some(QueueRecord {
            next: vec![run_id()],
            presses: vec![press(HEAD, &["title"])],
            try_again: true,
            stops: Vec::new(),
            ..QueueRecord::new(project_id(), 3)
        })
    );
    let (status, answer) = second.post(&queue_path(), take_out()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        record(first),
        Some(QueueRecord {
            try_again: true,
            stops: Vec::new(),
            ..QueueRecord::new(project_id(), 3)
        })
    );
    assert_eq!(first.hub.pull_labels(REPO, PR), [OUT]);
    assert_eq!(label_writes(second), []);
    assert_eq!(records(second, second.me), []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_holder_reads_the_firsts_press_and_mark_and_writes_its_own_record() {
    let fleet = machines(2).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    held(first, 3);
    ready(first, Some(HEAD));
    step(first, format!("queue-joined {HEAD} press"));
    pull_with(first, HEAD, &[]);
    for body in [add(HEAD, &["title"]), next()] {
        let (status, answer) = first.post(&queue_path(), body).await;
        assert_eq!(status, 200, "{answer}");
    }
    let firsts = records(first, first.me);
    assert_eq!(firsts.len(), 1);
    until(|| records(second, first.me) == firsts).await;

    first.hold(
        LeaseState::HeldBy {
            machine: second.me,
            generation: 4,
        },
        Arc::new(Lost),
    );
    held(second, 4);
    let asked = QueueRecord {
        next: vec![run_id()],
        presses: vec![press(HEAD, &["title"])],
        ..QueueRecord::new(project_id(), 3)
    };
    assert_eq!(record(second), Some(asked.clone()));
    let (status, answer) = second.post(&again_path(), None).await;
    assert_eq!(status, 200, "{answer}");

    let seconds = records(second, second.me);
    assert_eq!(seconds.len(), 1);
    assert_eq!(
        seconds[0].1,
        QueueRecord {
            generation: 4,
            try_again: true,
            stops: Vec::new(),
            ..asked
        }
    );
    until(|| records(first, second.me) == seconds).await;
    assert_eq!(records(first, first.me), firsts);
    assert_eq!(records(second, first.me), firsts);
    assert_eq!(record(first), Some(seconds[0].1.clone()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settings_edit_that_does_not_name_the_queue_keeps_its_setting() {
    let stored = Some(ProjectFactory {
        release_manager: false,
        ..queued(MergeQueue::Auto).unwrap()
    });
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), stored).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": true, "login": "softfac-bot" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| factory_of(alone).is_some_and(|factory| factory.paused)).await;
    let kept = factory_of(alone).unwrap();
    assert_eq!(kept.merge_queue, MergeQueue::Auto);
    assert!(!kept.release_manager);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_sent_from_a_copy_behind_the_acting_machines_keeps_the_acting_machines_queue() {
    let fleet = machines(2).await;
    let (acting, behind) = (&fleet[0], &fleet[1]);
    until(|| behind.peers.online().contains(&acting.me)).await;
    assert_eq!(behind.coordinator.acting().await.unwrap(), acting.me);
    let mut newer = acting.settings();
    newer.seq += 1;
    let at = Stamp {
        seq: newer.seq,
        by: acting.me,
    };
    for key in [
        SettingKey::ProjectFactory(project_id()),
        SettingKey::ProjectQueue(project_id()),
    ] {
        newer.stamps.insert(StampKey::Setting(key), at);
    }
    let chosen = ProjectFactory {
        release_manager: false,
        ..queued(MergeQueue::Auto).unwrap()
    };
    newer.project_factory.insert(project_id(), chosen.clone());
    assert!(acting.store.lock().unwrap().apply_settings(newer).unwrap());
    assert_eq!(factory_of(behind), queued(MergeQueue::Press));

    let (status, answer) = behind
        .post(
            &project_path(),
            Some(json!({ "on": true, "paused": true, "logins": chosen.logins })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let kept = Some(ProjectFactory {
        paused: true,
        ..chosen
    });
    for machine in &fleet {
        until(|| factory_of(machine) == kept).await;
    }
}

mod queue_note {
    use foundry_proto::factory::QueueNoteState;

    use super::*;

    const NOTE: &str = "#12 first, please.";

    fn note_path() -> String {
        format!("/api/projects/{}/merge-queue/note", project_id())
    }

    fn ask(note: &str) -> Option<Value> {
        let reply = Stamp {
            seq: 4,
            by: foundry_proto::ids::MachineId(uuid::Uuid::from_u128(7)),
        };
        Some(json!({ "reply": reply, "index": 1, "note": note }))
    }

    async fn working(merge_queue: MergeQueue, release_manager: bool) -> Vec<Served> {
        let factory = queued(merge_queue).map(|factory| ProjectFactory {
            release_manager,
            ..factory
        });
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), factory).await;
        held(&fleet[0], 3);
        fleet
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_note_waits_in_the_queues_record_and_the_same_one_again_changes_nothing() {
        let fleet = working(MergeQueue::Press, true).await;
        let holder = &fleet[0];
        for _ in 0..2 {
            let (status, answer) = holder.post(&note_path(), ask(&"é".repeat(500))).await;
            assert_eq!((status, &answer["noted"]), (200, &json!(true)), "{answer}");
        }
        let note = record(holder).unwrap().note.unwrap();
        assert_eq!((note.index, note.state), (1, QueueNoteState::Waiting));
        assert_eq!(note.text, "é".repeat(500));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_longer_an_empty_and_an_unreadable_note_are_400_and_kept_nowhere() {
        let fleet = working(MergeQueue::Press, true).await;
        let holder = &fleet[0];
        for (body, why) in [
            (ask(&"é".repeat(501)), "a note is at most 500 characters"),
            (ask("  "), "the note is empty"),
            (Some(json!({ "note": NOTE })), "send reply, index and note"),
        ] {
            let (status, answer) = holder.post(&note_path(), body).await;
            assert_eq!(status, 400, "{answer}");
            assert_eq!(error_of(&answer), why);
        }
        assert_eq!(record(holder), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn with_the_queue_or_the_release_manager_off_a_note_is_409_with_that_reason() {
        for (queue, manager, why) in [
            (
                MergeQueue::Off,
                true,
                "the merge queue of this project is off, so the note was not passed on",
            ),
            (
                MergeQueue::Press,
                false,
                "the Release Manager is off for this project, so the note was not passed on",
            ),
        ] {
            let fleet = working(queue, manager).await;
            let (status, answer) = fleet[0].post(&note_path(), ask(NOTE)).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(error_of(&answer), why);
            assert_eq!(record(&fleet[0]), None);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn while_the_queue_is_paused_a_note_is_409_with_what_is_paused() {
        type Pause = fn(&mut SharedSettings, foundry_proto::ids::MachineId);
        let cases: [(SettingKey, Pause, &str); 4] = [
            (
                SettingKey::Factory,
                |shared, _| shared.factory.get_or_insert_default().paused = true,
                "the factory is paused",
            ),
            (
                SettingKey::ProjectFactory(project_id()),
                |shared, _| {
                    let factory = shared.project_factory.get_mut(&project_id());
                    factory.unwrap().paused = true;
                },
                "the factory is off or paused for this project",
            ),
            (
                SettingKey::ProjectFactory(project_id()),
                |shared, _| {
                    let factory = shared.project_factory.get_mut(&project_id());
                    factory.unwrap().on = false;
                },
                "the factory is off or paused for this project",
            ),
            (
                SettingKey::Factory,
                |shared, me| {
                    shared.paused.insert(me);
                },
                "the machine that runs this project's queue is paused",
            ),
        ];
        for (key, pause, why) in cases {
            let fleet = working(MergeQueue::Press, true).await;
            let holder = &fleet[0];
            let key = match why.contains("machine") {
                true => SettingKey::Paused(holder.me),
                false => key,
            };
            let mut paused = holder.settings();
            paused.seq += 1;
            let at = Stamp {
                seq: paused.seq,
                by: holder.me,
            };
            paused.stamps.insert(StampKey::Setting(key), at);
            pause(&mut paused, holder.me);
            assert!(holder.store.lock().unwrap().apply_settings(paused).unwrap());
            let (status, answer) = holder.post(&note_path(), ask(NOTE)).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                error_of(&answer),
                format!("{why}, so the note was not passed on")
            );
            assert_eq!(record(holder), None);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_note_pressed_elsewhere_is_carried_to_the_lease_holder() {
        let fleet = machines(2).await;
        let (first, second) = (&fleet[0], &fleet[1]);
        let (status, answer) = second.post(&note_path(), ask(NOTE)).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            error_of(&answer).contains("the note was not passed on"),
            "{answer}"
        );
        held(first, 3);
        first.write_status(holding(3, 4));
        until(|| second.statuses_of(project_id()).len() == 1).await;
        let (status, answer) = second.post(&note_path(), ask(NOTE)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(record(first).unwrap().note.unwrap().text, NOTE);
        assert_eq!(records(second, second.me), []);
    }
}
