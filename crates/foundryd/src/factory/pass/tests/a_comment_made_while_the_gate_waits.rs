use std::sync::atomic::AtomicU64;

use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::github::read::{Activity, BodyEdit, Comment};
use crate::wall::system_ms;

pub(super) struct Honouring {
    hub: Arc<Hub>,
    pub(super) comments: Mutex<Vec<Comment>>,
    pub(super) body_edit: Mutex<Option<BodyEdit>>,
    pub(super) reads: AtomicUsize,
}

impl Honouring {
    pub(super) fn over(hub: Arc<Hub>) -> Self {
        Self {
            hub,
            comments: Mutex::default(),
            body_edit: Mutex::default(),
            reads: AtomicUsize::new(0),
        }
    }

    fn hub(&self) -> &Hub {
        &self.hub
    }
}

impl crate::factory::github::IssueHost for Honouring {
    crate::factory::github::forward_tracker!(hub => ISSUES except activity_since);
    crate::factory::github::forward_tracker!(hub => retry_stuck);

    fn activity_since(
        &self,
        _: &str,
        _: IssueKey,
        since: &str,
        _: &[String],
    ) -> Result<Activity, crate::factory::github::TrackerError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let comments = self
            .comments
            .lock()
            .unwrap()
            .iter()
            .filter(|comment| comment.created_at.as_str() > since)
            .cloned()
            .collect();
        Ok(Activity {
            comments,
            body_edit: self
                .body_edit
                .lock()
                .unwrap()
                .clone()
                .filter(|edit| edit.edited_at.as_str() > since),
            dropped: vec![],
        })
    }
}

impl crate::factory::github::CodeHost for Honouring {
    crate::factory::github::forward_tracker!(hub => CODE except pr_feedback, mark_pr_ready, mark_pr_draft);

    fn mark_pr_ready(&self, _: &str, _: u64) -> Result<(), crate::factory::github::TrackerError> {
        Ok(())
    }

    fn mark_pr_draft(&self, _: &str, _: u64) -> Result<(), crate::factory::github::TrackerError> {
        Ok(())
    }

    fn pr_feedback(
        &self,
        _: &str,
        _: u64,
        since: &str,
        floor: &str,
        _: &[String],
    ) -> Result<Vec<crate::factory::github::read::Feedback>, crate::factory::github::TrackerError>
    {
        assert!(!since.is_empty() && !floor.is_empty());
        Ok(vec![])
    }
}

impl crate::factory::github::Commenting for Honouring {
    fn hide(&self, text: &str) -> String {
        text.to_owned()
    }
}

pub(super) fn pass_with(rig: &mut Rig, tracker: &Honouring) -> PassReport {
    let world = World {
        director: "",
        credential: None,
        app_to_install: None,
        app_lacks_actions: false,
        project: &rig.project,
        lease: &rig.lease,
        guard: rig.guard.as_ref(),
        tracker,
        worker: &rig.worker,
        view: &rig.view,
        ledger: &rig.ledger,
        store: &rig.store,
        me: me(),
        sending: &rig.sending,
        shared: &rig.shared,
        book: &rig.book,
        clock: &*rig.clock,
        pool: &rig.pool,
        zone: &rig.zone,
    };
    run(&world, &mut rig.memo)
}

pub(super) fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, s)| s.clone())
        .collect()
}

pub(super) fn github_time(ms: u64) -> String {
    let text = crate::factory::ledger::format_ts(ms);
    format!("{}Z", &text[..19])
}

fn write_at(rig: &Rig, run: &RunId, event: Event) {
    rig.ledger
        .write(run, &event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

pub(super) fn events_named(rig: &Rig, run: &RunId, name: &str) -> Vec<serde_json::Value> {
    rig.store
        .lock()
        .unwrap()
        .run_events(run)
        .unwrap()
        .into_iter()
        .filter(|event| event.event == name)
        .map(|event| event.data)
        .collect()
}

fn assert_not_forwarded(rig: &Rig, run: &RunId) {
    assert!(events_named(rig, run, "comment_forwarded").is_empty());
    let steps: Vec<String> = events_named(rig, run, "step_changed")
        .iter()
        .filter_map(|data| data["step"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !steps.iter().any(|step| step.contains("forward-comment")),
        "{steps:?}"
    );
}

#[test]
fn is_read_by_the_first_pr_open_read_once_the_gate_has_passed() {
    let t0 = system_ms();
    let now = Arc::new(AtomicU64::new(t0));
    let mut rig = Rig::new();
    let wall = now.clone();
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(move || wall.load(Ordering::SeqCst)));
    rig.fleet_settings(|f| f.max_gates = 1);
    rig.book.seed(
        other_project(),
        Held {
            runs: 0,
            gates: 1,
            ..Held::default()
        },
    );
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    let tracker = Honouring::over(rig.hub.clone());

    now.store(t0 + 10_000, Ordering::SeqCst);
    let report = pass_with(&mut rig, &tracker);
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        said_of(&report, &run)
            .iter()
            .any(|s| s.contains("gate: Queued")),
        "{report:?}"
    );
    assert_eq!(events_named(&rig, &run, "pr_opened").len(), 1);

    let comment_at = t0 + 40_000;
    tracker.comments.lock().unwrap().push(Comment {
        id: "9001".into(),
        author: "tom".into(),
        created_at: github_time(comment_at),
        body: "please use a better name".into(),
    });
    rig.hub
        .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
    rig.clock.advance(crate::factory::pass::SNAPSHOT_EVERY);
    now.store(t0 + 50_000, Ordering::SeqCst);
    let report = pass_with(&mut rig, &tracker);
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        said_of(&report, &run)
            .iter()
            .any(|s| s.contains("gate: Queued")),
        "{report:?}"
    );
    assert_not_forwarded(&rig, &run);

    rig.book.seed(
        other_project(),
        Held {
            runs: 0,
            gates: 0,
            ..Held::default()
        },
    );
    now.store(t0 + 90_000, Ordering::SeqCst);
    let report = pass_with(&mut rig, &tracker);
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(
        said.iter()
            .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
        "{report:?}"
    );
    assert_not_forwarded(&rig, &run);

    now.store(t0 + 95_000, Ordering::SeqCst);
    write_at(
        &rig,
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        },
    );
    now.store(t0 + 100_000, Ordering::SeqCst);
    for step in [
        format!("gate-passed {SHA} 1"),
        "gate-archiving 1".to_string(),
        "gate-archived 1".to_string(),
        "build-session-ended".to_string(),
        "build-archiving".to_string(),
        "build-archived".to_string(),
        "gate-results-posted".to_string(),
    ] {
        write_at(&rig, &run, Event::StepChanged { step });
    }
    write_at(
        &rig,
        &run,
        Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        },
    );
    rig.hub
        .edit(5, |issue| issue.labels = vec!["factory:pr-open".into()]);

    now.store(t0 + 110_000, Ordering::SeqCst);
    let report = pass_with(&mut rig, &tracker);
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        said_of(&report, &run)
            .iter()
            .any(|s| s.starts_with("feedback: Decided")),
        "{report:?}"
    );
    let decisions = events_named(&rig, &run, "feedback_relaunching");
    assert!(!decisions.is_empty(), "{report:?}");
    for decision in &decisions {
        assert_eq!(decision["items"], serde_json::json!(["issue-comment:9001"]));
    }
}
