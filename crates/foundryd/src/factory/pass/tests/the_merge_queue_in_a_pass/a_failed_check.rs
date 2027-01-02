use super::*;
use crate::factory::worker::Call;
use std::sync::atomic::{AtomicU64, Ordering};

const MINUTE: u64 = 60_000;
const START_MS: u64 = 1_790_000_000_000;
const WORKFLOW: &str = ".github/workflows/check.yml";

struct Stopped {
    fleet: Fleet,
    now: Arc<AtomicU64>,
}

fn check(state: CheckState, conclusion: &str) -> CheckStatus {
    CheckStatus {
        name: "test".into(),
        state,
        conclusion: conclusion.into(),
        url: Some(CHECK.into()),
    }
}

impl Stopped {
    fn new() -> Self {
        let now = Arc::new(AtomicU64::new(START_MS));
        let (mut rig, run) = council_passed_on_a_machine("pr");
        let wall = now.clone();
        rig.ledger = rig
            .ledger
            .clone()
            .with_wall(Arc::new(move || wall.load(Ordering::SeqCst)));
        rig.shared.limits.insert(me(), limits(8));
        rig.project_settings(|factory| factory.merge_queue = MergeQueue::Auto);
        every_machine_is_up_to_date(&rig);
        let mut stored = rig.shared.clone();
        stored.seq = 1;
        let kept = rig.store.lock().unwrap().apply_settings(stored);
        assert!(kept.unwrap());
        let fake = github("pr");
        let mut pull = FakePull::new(PR, "fac/8-1", SHA);
        pull.pull.is_draft = false;
        pull.closes = vec![ISSUE];
        pull.files = vec![ChangedFile {
            filename: WORKFLOW.into(),
            previous_filename: None,
        }];
        fake.put_pull(REPO, pull);
        fake.set_labels(REPO, ISSUE, &["factory:building"]);
        fake.put_actions_checks(REPO, SHA, vec![check(CheckState::Failed, "failure")]);
        let fake = Arc::new(fake);
        Self {
            fleet: Fleet { rig, run, fake },
            now,
        }
    }

    fn passes(&mut self, count: usize) {
        for _ in 0..count {
            let report = self.fleet.pass();
            assert_eq!(report.failed, None, "{report:?}");
            self.now.fetch_add(MINUTE, Ordering::SeqCst);
        }
    }

    fn github_says(&self, state: CheckState, conclusion: &str) {
        self.fleet
            .fake
            .put_actions_checks(REPO, SHA, vec![check(state, conclusion)]);
    }

    fn reruns(&self) -> usize {
        let calls = self.fleet.calls();
        let reruns = calls.iter().filter(|call| call.contains("RerunFailedJobs"));
        reruns.count()
    }

    fn sessions(&self) -> usize {
        self.fleet.rig.worker.inner.started_runs().len()
    }

    fn merged(&self) -> bool {
        let steps = self.fleet.steps();
        steps.iter().any(|step| step.starts_with("merge-recorded "))
    }
}

#[test]
fn a_failed_check_that_passes_when_it_is_run_again_merges_with_no_press_and_no_session() {
    let mut stopped = Stopped::new();
    stopped.passes(6);
    assert_eq!(stopped.reruns(), 1, "{:#?}", stopped.fleet.steps());
    assert!(!stopped.merged());
    stopped.github_says(CheckState::Passed, "success");
    stopped.passes(6);
    assert!(stopped.merged(), "{:#?}", stopped.fleet.steps());
    assert_eq!((stopped.reruns(), stopped.sessions()), (1, 0));
}

#[test]
fn a_check_that_fails_again_ends_with_a_session_on_the_pull_requests_branch() {
    let mut stopped = Stopped::new();
    stopped.passes(6);
    assert_eq!(
        (stopped.reruns(), stopped.sessions()),
        (1, 0),
        "{:#?}",
        stopped.fleet.steps()
    );
    stopped.github_says(CheckState::Failed, "failure");
    stopped.passes(8);
    assert_eq!(
        (stopped.reruns(), stopped.sessions(), stopped.merged()),
        (1, 1, false),
        "{:#?}",
        stopped.fleet.steps()
    );
    let created = stopped.fleet.rig.worker.inner.calls();
    let branches: Vec<&Call> = created
        .iter()
        .filter(|call| matches!(call, Call::Create { .. }))
        .collect();
    assert_eq!(branches.len(), 1, "{created:#?}");
    assert!(format!("{branches:?}").contains("fac/8-1"), "{branches:?}");
}
