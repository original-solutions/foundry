use super::carried_reviews::resolved_in_a_round;
use super::direct::github_says;
use super::*;
use crate::factory::github::read::Mergeable;
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::ledger::steps::QueueSentBack;
use crate::factory::queue::entry::ROUND_WAITING;
use crate::factory::queue_records::OUT_LABEL;

const MINUTE: u64 = 60_000;

fn red(pr: u64) -> Queue {
    let queue = Queue::with(&[pr]);
    github_says(&queue, pr, Mergeable::Mergeable);
    queue.head_says(pr, CheckState::Failed);
    queue
}

fn minutes(queue: &Queue, n: u64) -> Board {
    let mut board = queue.pass();
    for _ in 1..n {
        queue.later(MINUTE);
        board = queue.pass();
    }
    queue.later(MINUTE);
    board
}

fn reruns(queue: &Queue) -> usize {
    queue.calls(Op::RerunFailedJobs).len()
}

fn sent_back(queue: &Queue, pr: u64) -> Vec<(String, QueueSentBack)> {
    let steps = queue.rig.events(&queue.run(pr));
    steps
        .iter()
        .filter_map(Step::of)
        .filter_map(|step| match step {
            Step::QueueSentBack { head, why } => Some((head, why)),
            _ => None,
        })
        .collect()
}

fn asks(queue: &Queue, pr: u64) -> usize {
    let steps = queue.rig.steps(&queue.run(pr));
    steps
        .iter()
        .filter(|step| step.as_str() == "resolve-conflicts-asked")
        .count()
}

#[test]
fn the_first_failure_is_recorded_and_run_again_once_and_the_card_says_so() {
    let queue = red(12);
    let board = queue.pass();
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Out);
    assert!(card.checks_failed);
    assert_eq!(reruns(&queue), 1);
    let step = queue.last_step(12);
    assert!(
        step.starts_with(&format!("queue-checks-rerun {} ", head(12))),
        "{step}"
    );
    let board = minutes(&queue, 6);
    assert!(!queue.card(&board, 12).checks_failed);
    assert_eq!(reruns(&queue), 1);
    assert_eq!(sent_back(&queue, 12), []);
}

#[test]
fn a_failure_after_the_rerun_is_sent_back_with_each_checks_result_and_link() {
    let queue = red(12);
    queue.pass();
    queue.later(MINUTE);
    queue.head_says(12, CheckState::Failed);
    queue.pass();
    assert_eq!(asks(&queue, 12), 0);
    queue.later(2 * MINUTE);
    let board = queue.pass();
    let card = queue.card(&board, 12);
    assert_eq!(card.why.as_deref(), Some(ROUND_WAITING));
    assert!(!card.checks_failed);
    minutes(&queue, 4);
    let names = format!("lint (failure, {})", lint(12));
    assert_eq!(
        sent_back(&queue, 12),
        [(head(12), QueueSentBack::Checks { names, run: None })]
    );
    assert_eq!((reruns(&queue), asks(&queue, 12)), (1, 1));
}

#[test]
fn a_restart_after_either_step_repeats_neither() {
    let mut queue = red(12);
    queue.pass();
    queue.restart();
    queue.head_says(12, CheckState::Failed);
    minutes(&queue, 4);
    assert_eq!((reruns(&queue), asks(&queue, 12)), (1, 1));
    queue.restart();
    minutes(&queue, 4);
    assert_eq!((reruns(&queue), asks(&queue, 12)), (1, 1));
    assert_eq!(sent_back(&queue, 12).len(), 1);
}

#[test]
fn a_rerun_recorded_by_a_coordinator_that_then_went_away_is_not_asked_again() {
    let queue = red(12);
    let step = Step::QueueChecksRerun {
        head: head(12),
        ms: queue.rig.ledger.now_ms(),
    };
    queue.rig.step(&queue.run(12), &step.to_string());
    minutes(&queue, 4);
    assert_eq!((reruns(&queue), asks(&queue, 12)), (0, 1));
}

#[test]
fn a_rerun_github_refuses_ends_with_a_session_and_not_a_failed_pass() {
    let queue = red(12);
    queue.rig.fake.fail(Op::RerunFailedJobs, 1);
    minutes(&queue, 5);
    assert_eq!((reruns(&queue), asks(&queue, 12)), (1, 1));
}

#[test]
fn nothing_happens_by_itself_under_press_or_when_the_pull_request_cannot_be_repaired() {
    type Change = fn(&mut Queue);
    let changes: [(&str, Change, bool); 6] = [
        (
            "press",
            |q| q.rig.settings.project.merge_queue = MergeQueue::Press,
            true,
        ),
        (
            "paused",
            |q| {
                let factory = q.shared.project_factory.get_mut(&project_id());
                factory.unwrap().paused = true;
            },
            false,
        ),
        (
            "the fleet paused",
            |q| q.rig.settings.fleet.paused = true,
            false,
        ),
        (
            "conflicts",
            |q| github_says(q, 12, Mergeable::Conflicting),
            true,
        ),
        (
            "not worked out",
            |q| github_says(q, 12, Mergeable::Unknown),
            true,
        ),
        (
            "taken out",
            |q| {
                q.rig
                    .fake
                    .set_pull_label(REPO, 12, OUT_LABEL, true)
                    .unwrap();
            },
            false,
        ),
    ];
    for (name, change, offered) in changes {
        let mut queue = red(12);
        change(&mut queue);
        let board = minutes(&queue, 6);
        assert_eq!((reruns(&queue), asks(&queue, 12)), (0, 0), "{name}");
        if offered {
            assert!(queue.card(&board, 12).checks_failed, "{name}");
        }
    }
}

#[test]
fn a_failed_check_is_run_again_only_when_the_rest_of_its_workflow_run_has_ended() {
    let queue = red(12);
    let job = |name: &str, state: CheckState| CheckStatus {
        name: name.into(),
        state,
        conclusion: String::new(),
        url: Some(lint(12)),
    };
    let says = |other: CheckState| {
        let jobs = vec![job("lint", CheckState::Failed), job("slow", other)];
        queue.rig.fake.put_actions_checks(REPO, &head(12), jobs);
    };
    says(CheckState::Pending);
    let board = minutes(&queue, 4);
    assert!(queue.card(&board, 12).checks_failed);
    assert_eq!((reruns(&queue), asks(&queue, 12)), (0, 0));
    says(CheckState::Passed);
    minutes(&queue, 1);
    assert_eq!((reruns(&queue), asks(&queue, 12)), (1, 0));
}

#[test]
fn a_check_that_is_still_running_or_missing_is_not_a_failed_one() {
    for state in [CheckState::Pending, CheckState::Missing] {
        let queue = red(12);
        queue.head_says(12, state);
        let board = minutes(&queue, 4);
        assert!(!queue.card(&board, 12).checks_failed, "{state:?}");
        assert_eq!((reruns(&queue), asks(&queue, 12)), (0, 0), "{state:?}");
    }
}

fn after_rounds(by: &[CauseStep]) -> Queue {
    let queue = red(12);
    let run = queue.run(12);
    for (n, by) in by.iter().enumerate() {
        let step = Step::QueueSentBack {
            head: n.to_string().repeat(40),
            why: QueueSentBack::Checks {
                names: "lint".into(),
                run: None,
            },
        };
        let event = Event::StepChanged {
            step: step.to_string(),
        };
        let cause = Cause::new(*by, "fix-checks");
        queue.rig.ledger.write(&run, &event, &cause).unwrap();
    }
    let now = "e".repeat(40);
    resolved_in_a_round(&queue, &format!("review-carried 2 {} {now}", head(12)));
    github_says(&queue, 12, Mergeable::Mergeable);
    queue.head_says(12, CheckState::Failed);
    queue
}

#[test]
fn rounds_it_starts_by_itself_stop_at_the_projects_gate_retries_and_the_buttons_stay() {
    use CauseStep::{Operator, Pass};
    for (by, started) in [
        (&[Pass, Pass][..], 0),
        (&[Pass, Operator], 1),
        (&[Operator, Operator, Operator], 1),
    ] {
        let queue = after_rounds(by);
        assert_eq!(queue.rig.config.limits.gate_retries, 2);
        queue.pass();
        assert_eq!((reruns(&queue), asks(&queue, 12)), (1, 0), "{by:?}");
        queue.head_says(12, CheckState::Failed);
        queue.later(2 * MINUTE);
        let board = minutes(&queue, 3);
        assert_eq!((reruns(&queue), asks(&queue, 12)), (1, started), "{by:?}");
        assert_eq!(queue.card(&board, 12).checks_failed, started == 0, "{by:?}");
    }
}
