use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::{
    gate_results_posted, pass_reviewed, reviewed_pr_open,
};
use super::*;
use crate::factory::council::Comment;
use crate::factory::council::{Risk, Win};
use crate::factory::github::write::SquashMerge;
use crate::factory::github::{
    Actor, CodeHost, Commenting, InstructorWords, IssueHost, TrackerError, forward_tracker, read,
};
use crate::factory::ledger::steps::{
    CouncilEnd, CouncilKind, CouncilSeatEnd, MergeHeld, ReadResult, Step,
};
use foundry_proto::factory::MergeQueue;
use foundry_proto::settings::{CouncilGate, CouncilLens};

const LOST: &str = "could not be read after its merge was sent";

pub(super) fn council_passed(autonomy: &str, last: impl Into<Option<Step>>) -> (Rig, RunId) {
    council_passed_by("review: council", autonomy, last)
}

fn council_passed_by(asks: &str, autonomy: &str, last: impl Into<Option<Step>>) -> (Rig, RunId) {
    council_passed_after(asks, autonomy, last, reviewed_pr_open, true)
}

pub(super) fn council_passed_on_a_machine(autonomy: &str) -> (Rig, RunId) {
    council_passed_after(
        "review: council",
        autonomy,
        None,
        gate_results_posted,
        false,
    )
}

fn council_passed_after(
    asks: &str,
    autonomy: &str,
    last: impl Into<Option<Step>>,
    before: fn(&mut Rig, u64) -> RunId,
    in_ci: bool,
) -> (Rig, RunId) {
    let mut rig = Rig::new();
    let council =
        format!("autonomy: {autonomy}\n  {asks}\n  gate_in_ci: true\n  required_checks: [test]");
    rig.hub.lock().config = CONFIG.replace("autonomy: pr", &council);
    let run = before(&mut rig, 8);
    let seat = |lens: CouncilLens| CouncilSeatEnd {
        lens,
        model: "opus".into(),
        effort: "high".into(),
        ready: true,
        win: Some(Win::High),
        risk: Some(Risk::Low),
    };
    let one_small_change =
        b":100644 100644 1111111 2222222 M\x00src/lib.rs\x003\t1\tsrc/lib.rs\x00"
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
    let end = CouncilEnd {
        seats: CouncilLens::ALL.into_iter().map(seat).collect(),
        clean: true,
        diff_facts: Some(one_small_change),
        diff_facts_failed: String::new(),
    };
    let tip = rig.hub.lock().head.clone();
    let steps = [
        Step::GateSessionRequested {
            attempt: 1,
            k: 1,
            head: SHA.into(),
            base: tip.clone(),
            target: builder_machine().to_string(),
            criteria: vec!["1".into()],
        },
        Step::GateReceiptPassed { k: 1 },
        Step::CiWaiting {
            attempt: 1,
            head: SHA.into(),
            generation: 1,
            ms: 0,
            base: "main".into(),
        },
        Step::CouncilRequested {
            attempt: 1,
            k: 2,
            head: SHA.into(),
            target: builder_machine().to_string(),
            workspace: uuid::Uuid::from_u128(0xc0).to_string(),
            review: 1,
        },
        Step::CouncilStarted { k: 2 },
        Step::council_ended(2, end),
        Step::CouncilSaved {
            pr: 12,
            kind: CouncilKind::Review,
            review: 1,
            head: SHA.into(),
            base: tip,
            clean: true,
            open: vec![],
            closed: vec![],
            settled: vec![],
        },
        Step::CouncilPosted { k: 2, comment: 1 },
        Step::GateReadyMarked { attempt: 1 },
    ];
    let gated_here = |step: &Step| in_ci || !matches!(step, Step::CiWaiting { .. });
    for step in steps.into_iter().filter(gated_here).chain(last.into()) {
        let event = Event::StepChanged {
            step: step.to_string(),
        };
        rig.ledger
            .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    }
    (rig, run)
}

fn lines(report: &PassReport) -> Vec<String> {
    report.runs.iter().map(|line| format!("{line:?}")).collect()
}

#[test]
fn a_pass_takes_the_merge_step_before_the_feedback_of_a_run_the_factory_may_merge() {
    let sent = || Step::MergeSent { head: SHA.into() };
    let (mut rig, _) = council_passed("merge", sent());
    pass_reviewed(&mut rig);
    let merging = lines(&pass_reviewed(&mut rig));
    assert_eq!(
        merging.iter().filter(|line| line.contains(LOST)).count(),
        1,
        "{merging:?}"
    );
    assert!(
        !merging.iter().any(|line| line.contains("feedback:")),
        "{merging:?}"
    );
    let (mut rig, _) = council_passed("pr", sent());
    pass_reviewed(&mut rig);
    let not_merging = lines(&pass_reviewed(&mut rig));
    assert!(
        not_merging.iter().any(|line| line.contains("feedback:")),
        "{not_merging:?}"
    );
    assert!(
        !not_merging.iter().any(|line| line.contains(LOST)),
        "{not_merging:?}"
    );
}

#[test]
fn a_pass_finishes_a_merge_sent_before_the_projects_queue_was_on() {
    for autonomy in ["merge", "pr"] {
        let sent = Step::MergeSent { head: SHA.into() };
        let (mut rig, _) = council_passed(autonomy, sent);
        rig.project_settings(|factory| factory.merge_queue = MergeQueue::Press);
        store_settings(&rig);
        pass_reviewed(&mut rig);
        let said = lines(&pass_reviewed(&mut rig));
        let read = said.iter().filter(|line| line.contains(LOST)).count();
        assert_eq!(read, 1, "{autonomy}: {said:?}");
    }
}

struct AllHolds {
    hub: Arc<Hub>,
    store: Arc<Mutex<Store>>,
    during_the_pass: Option<fn(&mut SharedSettings)>,
    merges: Mutex<Vec<String>>,
}

impl AllHolds {
    fn hub(&self) -> &Hub {
        &self.hub
    }
}

impl IssueHost for AllHolds {
    forward_tracker!(hub => ISSUES except activity_since);
    forward_tracker!(hub => retry_stuck);

    fn activity_since(
        &self,
        _: &str,
        _: IssueKey,
        _: &str,
        _: &[String],
    ) -> Result<read::Activity, TrackerError> {
        Ok(read::Activity {
            comments: vec![],
            body_edit: None,
            dropped: vec![],
        })
    }
}

impl CodeHost for AllHolds {
    forward_tracker!(hub => CODE except pr_feedback, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, typed_comments);

    fn pr_feedback(
        &self,
        _: &str,
        _: u64,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<Vec<read::Feedback>, TrackerError> {
        Ok(vec![])
    }

    fn instructor_wrote(
        &self,
        _: &str,
        _: IssueKey,
        _: u64,
        _: &[String],
    ) -> Result<InstructorWords, TrackerError> {
        Ok(InstructorWords::Nothing)
    }

    fn typed_comments(&self, _: &str, _: u64) -> Result<Vec<Comment>, TrackerError> {
        Ok(vec![])
    }

    fn branch_rules(&self, _: &str, _: &str) -> Result<read::BranchRules, TrackerError> {
        if let Some(change) = self.during_the_pass {
            stored(&self.store, change);
        }
        Ok(read::BranchRules {
            rulesets: vec![7],
            checks: vec![read::ChecksRule {
                ruleset: 7,
                contexts: vec!["test".into()],
                strict: true,
            }],
        })
    }

    fn ruleset(&self, _: &str, _: u64) -> Result<read::RulesetView, TrackerError> {
        Ok(read::RulesetView {
            name: "main".into(),
            current_user_can_bypass: Some("never".into()),
        })
    }

    fn actions_checks(
        &self,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<Vec<read::CheckStatus>, TrackerError> {
        Ok(vec![read::CheckStatus {
            name: "test".into(),
            state: read::CheckState::Passed,
            conclusion: String::new(),
            url: Some("https://github.com/rawphp/softfac/actions/runs/1/job/1".into()),
        }])
    }

    fn workflow_run(&self, _: &str, _: &str) -> Result<read::WorkflowRun, TrackerError> {
        Ok(read::WorkflowRun {
            event: "pull_request".into(),
            head_sha: SHA.into(),
            head_branch: Some("fac/8-1".into()),
            head_repo: Some(REPO.into()),
            pulls: vec![read::RunPull {
                number: 12,
                base_ref: "main".into(),
            }],
        })
    }

    fn pull_head(&self, _: &str, _: u64) -> Result<read::PullHead, TrackerError> {
        Ok(read::PullHead {
            branch: "fac/8-1".into(),
            retargeted: false,
            shared: false,
            gone: false,
        })
    }

    fn pull_to_merge(&self, _: &str, _: u64) -> Result<read::PullToMerge, TrackerError> {
        Ok(read::PullToMerge {
            author: Some(Actor {
                typename: Some("User".into()),
                login: LOGIN.into(),
            }),
            open: true,
            draft: false,
            merged: false,
            merged_by: None,
            merge_commit_sha: None,
            head_sha: SHA.into(),
            head_repo: Some(REPO.into()),
            base_ref: "main".into(),
            mergeable: read::Mergeable::Mergeable,
        })
    }

    fn review_state(
        &self,
        _: &str,
        _: u64,
        _: &[String],
    ) -> Result<read::ReviewState, TrackerError> {
        Ok(read::ReviewState::default())
    }

    fn squash_message(&self, _: &str, _: u64) -> Result<String, TrackerError> {
        Ok("* Make it faster".into())
    }

    fn squash_merge(
        &self,
        _: &str,
        pr: u64,
        head: &str,
        _: &str,
    ) -> Result<SquashMerge, TrackerError> {
        self.merges.lock().unwrap().push(format!("{pr} {head}"));
        Ok(SquashMerge::Merged {
            sha: "5151515151515151515151515151515151515151".into(),
        })
    }
}

impl Commenting for AllHolds {
    fn hide(&self, text: &str) -> String {
        text.to_owned()
    }
}

fn stored(store: &Arc<Mutex<Store>>, change: fn(&mut SharedSettings)) {
    let mut store = store.lock().unwrap();
    let mut next = store.settings_shared().unwrap().as_ref().clone();
    change(&mut next);
    next.seq += 1;
    store.apply_settings(next).unwrap();
}

fn store_settings(rig: &Rig) {
    let mut first = rig.shared.clone();
    first.seq = 1;
    first.limits.remove(&me());
    rig.store.lock().unwrap().apply_settings(first).unwrap();
}

fn merges_when(during_the_pass: Option<fn(&mut SharedSettings)>) -> (Vec<String>, Vec<String>) {
    merges_of("review: council", None, during_the_pass)
}

fn merges_of(
    asks: &str,
    gate: Option<CouncilGate>,
    during_the_pass: Option<fn(&mut SharedSettings)>,
) -> (Vec<String>, Vec<String>) {
    let (mut rig, live) = council_passed_by(asks, "merge", None);
    rig.project_settings(|factory| {
        factory.on = true;
        factory.council_gate = gate;
    });
    store_settings(&rig);
    let tracker = AllHolds {
        hub: rig.hub.clone(),
        store: rig.store.clone(),
        during_the_pass,
        merges: Mutex::new(Vec::new()),
    };
    let world = World {
        director: "",
        credential: None,
        app_to_install: None,
        app_lacks_actions: false,
        project: &rig.project,
        lease: &rig.lease,
        guard: rig.guard.as_ref(),
        tracker: &tracker,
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
    for _ in 0..2 {
        let report = run(&world, &mut rig.memo);
        assert_eq!(report.failed, None, "{report:?}");
    }
    let steps = rig
        .ledger
        .read(&live)
        .unwrap()
        .into_iter()
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .filter(|step| step.starts_with("merge-"))
        .collect();
    (tracker.merges.into_inner().unwrap(), steps)
}

mod the_council_gate {
    use super::*;

    #[test]
    fn a_stored_decides_reviews_with_the_council_and_sends_no_merge() {
        let (merges, steps) = merges_of("review: council", Some(CouncilGate::Decides), None);
        assert_eq!(merges, [format!("12 {SHA}")], "{steps:?}");
        let (merges, steps) = merges_of("review_gate: true", Some(CouncilGate::Decides), None);
        assert!(merges.is_empty(), "{merges:?}");
        assert!(steps.is_empty(), "{steps:?}");
    }
}

#[test]
fn a_pass_reads_the_pauses_the_store_holds_at_the_send() {
    let (merges, steps) = merges_when(None);
    assert_eq!(merges, [format!("12 {SHA}")], "{steps:?}");
    let pauses: [fn(&mut SharedSettings); 3] = [
        |shared| {
            shared.project_factory.get_mut(&project_id()).unwrap().on = false;
        },
        |shared| shared.factory.as_mut().unwrap().paused = true,
        |shared| {
            shared
                .project_factory
                .get_mut(&project_id())
                .unwrap()
                .paused = true;
        },
    ];
    for pause in pauses {
        let (merges, steps) = merges_when(Some(pause));
        assert!(merges.is_empty(), "{merges:?}");
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert!(
            steps[0].starts_with(&format!("merge-waiting {SHA} ")),
            "{steps:?}"
        );
    }
}

#[test]
fn the_live_run_says_why_it_was_not_merged_only_while_the_repository_merges() {
    let words = "Not merged by the factory: a seat rated the risk high.";
    for (autonomy, note) in [("merge", Some(words)), ("pr", None)] {
        let held = MergeHeld::Condition {
            condition: 2,
            words: words.into(),
        };
        let (mut rig, run) = council_passed(
            autonomy,
            Step::MergeHeld {
                head: SHA.into(),
                held,
            },
        );
        pass_reviewed(&mut rig);
        let status = rig.status();
        let live = status.runs.iter().find(|live| live.run == run).unwrap();
        assert_eq!(live.merge_note.as_deref(), note, "{autonomy}");
    }
}

#[test]
fn the_live_run_stops_saying_it_waits_to_merge_once_the_wait_is_over() {
    let note = |rig: &Rig, run: &RunId| {
        let status = rig.status();
        let live = status.runs.iter().find(|live| live.run == *run).unwrap();
        live.merge_note.clone()
    };
    let waiting = Step::MergeWaiting {
        head: SHA.into(),
        wait: "the required check test".into(),
    };
    let (mut rig, run) = council_passed("merge", waiting);
    rig.fleet_settings(|fleet| fleet.max_runs = 1);
    let taken = Held {
        runs: 1,
        ..Held::default()
    };
    assert!(rig.book.begin(rig.book.ticket(other_project()), taken));
    pass_reviewed(&mut rig);
    let words = "The factory will merge this once the required check test clears.";
    assert_eq!(note(&rig, &run).as_deref(), Some(words));
    let found = Step::FeedbackRead {
        generation: 1,
        ms: 0,
        result: Some(ReadResult::Found),
    };
    let event = Event::StepChanged {
        step: found.to_string(),
    };
    rig.ledger
        .write(&run, &event, &Cause::new(CauseStep::Watch, "test"))
        .unwrap();
    pass_reviewed(&mut rig);
    assert_eq!(rig.status().feedback_waiting.len(), 1);
    assert_eq!(note(&rig, &run), None);
}
