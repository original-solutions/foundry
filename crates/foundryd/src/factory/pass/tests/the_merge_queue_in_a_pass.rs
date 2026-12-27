use super::a_council_pass_the_factory_may_merge::council_passed;
use super::*;
use crate::factory::github::fake::{FakeGitHub, FakeIssue, FakePull, Op, approval_history};
use crate::factory::github::read::{
    BranchRules, ChangedFile, CheckState, CheckStatus, ChecksRule, RefJob, RefRun, RulesetView,
    RunPull, WorkflowRun,
};
use crate::factory::github::{Commenting, Hiding, Poster, Posting};
use foundry_proto::factory::{MergeQueue, RunQueueState};

const ISSUE: u64 = 8;
const PR: u64 = 12;
const RULESET: u64 = 7;
const TIP: &str = "89abcdef0123456789abcdef0123456789abcdef";
const OTHER_REPO: &str = "rawphp/other";
const OFF_UNDER_PR: &[&str] = &[
    "DefaultBranch",
    "BranchTip main",
    "FileAt .dw/config.yml 89abcdef0123456789abcdef0123456789abcdef",
    "Snapshot",
    "DefaultBranch",
    "BranchTip main",
    "PullRequest 12",
    "PrFeedback 12 <time> <time> tom",
    "ActivitySince 8 <time> tom",
    "DefaultBranch",
    "BranchTip main",
];
const OFF_UNDER_MERGE: &[&str] = &[
    "DefaultBranch",
    "BranchTip main",
    "FileAt .dw/config.yml 89abcdef0123456789abcdef0123456789abcdef",
    "Snapshot",
    "DefaultBranch",
    "BranchTip main",
    "DefaultBranch",
    "BranchTip main",
    "FileAt .dw/config.yml 89abcdef0123456789abcdef0123456789abcdef",
    "BranchRules main",
    "ActionsChecks 0123456789abcdef0123456789abcdef01234567",
    "PullHead 12",
    "WorkflowRun https://github.com/rawphp/softfac/actions/runs/1/job/1",
    "Ruleset 7",
    "ReviewState 12",
    "TypedComments 12",
    "PullToMerge 12",
    "PullRequest 12",
    "PrFeedback 12 <time> <time> tom",
    "ActivitySince 8 <time> tom",
    "DefaultBranch",
    "BranchTip main",
];
const CHECK: &str = "https://github.com/rawphp/softfac/actions/runs/1/job/1";

fn council_config(autonomy: &str) -> String {
    let council = format!(
        "autonomy: {autonomy}\n  review: council\n  gate_in_ci: true\n  required_checks: [test]"
    );
    CONFIG.replace("autonomy: pr", &council)
}

fn github(autonomy: &str) -> FakeGitHub {
    let fake = FakeGitHub::new(LOGIN, crate::factory::ledger::testing::shown());
    for repo in [REPO, OTHER_REPO] {
        fake.add_repo(repo, "main");
        fake.set_tip(repo, "main", TIP);
        fake.put_file(repo, ".dw/config.yml", TIP, &council_config(autonomy));
    }
    fake.put_ref_run(
        REPO,
        RefRun {
            id: 100,
            workflow_id: 1,
            event: "push".into(),
            head_sha: TIP.into(),
            head_branch: Some("main".into()),
            same_repo: true,
            status: "completed".into(),
            html_url: "https://github.com/rawphp/softfac/actions/runs/100".into(),
        },
        vec![RefJob {
            name: "test".into(),
            status: "completed".into(),
            conclusion: Some("success".into()),
        }],
    );
    fake.put_branch_rules(
        REPO,
        "main",
        BranchRules {
            rulesets: vec![RULESET],
            checks: vec![ChecksRule {
                ruleset: RULESET,
                contexts: vec!["test".into()],
                strict: false,
            }],
        },
    );
    fake.put_ruleset(
        REPO,
        RULESET,
        RulesetView {
            name: "main".into(),
            current_user_can_bypass: Some("never".into()),
        },
    );
    fake.put_issue(
        REPO,
        ISSUE,
        FakeIssue {
            title: "Make it faster".into(),
            body: "Do the thing.".into(),
            author: Some("tom".into()),
            assignees: vec![LOGIN.into()],
            labels: vec!["factory:pr-open".into()],
            history: approval_history(LABELED_AT, "tom", &[]),
            ..FakeIssue::default()
        },
    );
    let mut pull = FakePull::new(PR, "fac/8-1", SHA);
    pull.pull.is_draft = false;
    pull.closes = vec![ISSUE];
    pull.files = vec![ChangedFile {
        filename: "src/lib.rs".into(),
        previous_filename: None,
    }];
    fake.put_pull(REPO, pull);
    fake.put_actions_checks(
        REPO,
        SHA,
        vec![CheckStatus {
            name: "test".into(),
            state: CheckState::Passed,
            conclusion: String::new(),
            url: Some(CHECK.into()),
        }],
    );
    fake.put_workflow_run(
        REPO,
        CHECK,
        WorkflowRun {
            event: "pull_request".into(),
            head_sha: SHA.into(),
            pulls: vec![RunPull {
                number: PR,
                base_ref: "main".into(),
            }],
            head_branch: Some("fac/8-1".into()),
            head_repo: Some(REPO.into()),
        },
    );
    fake
}

fn every_machine_is_up_to_date(rig: &Rig) {
    let mut ledger = rig.ledger.lock();
    for machine in &rig.shared.machines {
        ledger
            .note_factory_link(machine.id, foundry_proto::messages::MERGE_QUEUE_SINCE)
            .unwrap();
    }
}

struct Fleet {
    rig: Rig,
    run: RunId,
    fake: Arc<FakeGitHub>,
}

impl Fleet {
    fn with(queue: MergeQueue) -> Self {
        Self::under("pr", queue)
    }

    fn under(autonomy: &str, queue: MergeQueue) -> Self {
        let (mut rig, run) = council_passed(autonomy, None);
        rig.shared.limits.insert(me(), limits(8));
        rig.project_settings(|factory| factory.merge_queue = queue);
        every_machine_is_up_to_date(&rig);
        Self {
            rig,
            run,
            fake: Arc::new(github(autonomy)),
        }
    }

    fn pass(&mut self) -> PassReport {
        pass_on(&mut self.rig, &*self.fake)
    }

    fn calls(&self) -> Vec<String> {
        said(self.fake.calls())
    }

    fn steps(&self) -> Vec<String> {
        self.rig
            .ledger
            .read(&self.run)
            .unwrap()
            .into_iter()
            .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn queue_steps(&self) -> Vec<String> {
        self.steps()
            .into_iter()
            .filter(|step| step.starts_with("queue-"))
            .collect()
    }
}

fn said(calls: Vec<(Op, String)>) -> Vec<String> {
    calls
        .into_iter()
        .map(|(op, args)| {
            let args: Vec<&str> = args
                .split(' ')
                .map(|arg| match arg.parse::<jiff::Timestamp>() {
                    Ok(_) => "<time>",
                    Err(_) => arg,
                })
                .collect();
            format!("{op:?} {}", args.join(" ")).trim_end().to_owned()
        })
        .collect()
}

fn pass_on(rig: &mut Rig, tracker: &dyn Commenting) -> PassReport {
    let world = World {
        director: "",
        credential: None,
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

fn calls_of_three_passes(autonomy: &str, queue: MergeQueue) -> Vec<String> {
    let mut fleet = Fleet::under(autonomy, queue);
    for _ in 0..3 {
        let report = fleet.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }
    fleet.calls()
}

#[test]
fn with_the_queue_off_a_pass_makes_the_calls_it_made_before_there_was_a_queue() {
    assert_eq!(calls_of_three_passes("pr", MergeQueue::Off), OFF_UNDER_PR);
    assert_eq!(
        calls_of_three_passes("merge", MergeQueue::Off),
        OFF_UNDER_MERGE
    );
    let on = calls_of_three_passes("pr", MergeQueue::Auto);
    assert!(on.len() > OFF_UNDER_PR.len(), "{on:#?}");
}

#[test]
fn a_pass_puts_the_queues_place_and_line_in_the_status_it_writes() {
    let shown = |queue: MergeQueue, paused: bool| {
        let mut fleet = Fleet::with(queue);
        fleet.rig.fleet_settings(|factory| factory.paused = paused);
        let report = fleet.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let status = fleet.rig.status();
        let live = status
            .runs
            .iter()
            .find(|live| live.run == fleet.run)
            .unwrap_or_else(|| panic!("{status:?}"));
        let line = status.queue.clone().and_then(|queue| queue.line);
        (live.queue.clone(), status.queue.is_some(), line, fleet)
    };
    let (card, said, _, _) = shown(MergeQueue::Off, false);
    assert_eq!((card, said), (None, false));

    let (card, _, _, fleet) = shown(MergeQueue::Auto, false);
    let card = card.unwrap();
    assert_eq!(card.state, RunQueueState::Testing, "{card:?}");
    assert_eq!((card.head.as_str(), card.place), (SHA, Some(1)));
    let made: Vec<Op> = fleet.fake.writes().into_iter().map(|(op, _)| op).collect();
    assert_eq!(
        made,
        [
            Op::CreateQueueRef,
            Op::MergeIntoQueueRef,
            Op::CommitTree,
            Op::CreateQueueRef,
            Op::DeleteQueueRef
        ]
    );

    let (_, _, line, fleet) = shown(MergeQueue::Auto, true);
    assert_eq!(line.as_deref(), Some("Paused"));
    assert_eq!(fleet.fake.writes(), []);
}

#[test]
fn a_queue_call_github_fails_leaves_the_rest_of_the_pass_as_it_was() {
    for op in [Op::BranchRules, Op::CreateQueueRef, Op::MergeIntoQueueRef] {
        let mut fleet = Fleet::with(MergeQueue::Auto);
        fleet.fake.fail(op, 1);
        let report = fleet.pass();
        assert_eq!(report.failed, None, "{op:?}: {report:?}");
        let status = fleet.rig.status();
        assert!(
            status.runs.iter().any(|live| live.run == fleet.run),
            "{op:?}: {status:?}"
        );
        let report = fleet.pass();
        assert_eq!(report.failed, None, "{op:?}: {report:?}");
        let steps = fleet.queue_steps();
        assert!(
            steps.iter().any(|step| step.starts_with("queue-built ")),
            "{op:?}: {steps:?}"
        );
    }
}

#[test]
fn a_queue_call_github_is_slow_to_answer_does_not_hold_up_another_projects_pass() {
    let mut slow = Fleet::with(MergeQueue::Auto);
    let (mut arrived, release) = slow.fake.hold(Op::MergeIntoQueueRef);
    let mut other = Rig::new();
    other.store = slow.rig.store.clone();
    other.ledger = Ledger::new(
        slow.rig.store.clone(),
        me(),
        1,
        crate::factory::ledger::testing::shown(),
    );
    other.book = slow.rig.book.clone();
    other.project.id = other_project();
    other.project.repo = OTHER_REPO.into();
    let settings = slow.rig.shared.project_factory[&project_id()].clone();
    other
        .shared
        .project_factory
        .insert(other_project(), settings);
    let elsewhere = github("pr");
    let (ended, finished) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let slow_pass = scope.spawn(|| slow.pass());
        let reached = std::iter::repeat_with(|| {
            std::thread::sleep(Duration::from_millis(10));
            arrived.try_recv().is_ok()
        })
        .take(2000)
        .any(|reached| reached);
        scope.spawn(|| ended.send(pass_on(&mut other, &elsewhere)).is_ok());
        let quick = finished.recv_timeout(Duration::from_secs(20));
        let waiting = !slow_pass.is_finished();
        let released = release.send(());
        assert!(reached, "the queue made its call");
        released.unwrap();
        let slow_report = slow_pass.join().unwrap();
        let quick = quick.expect("the other project's pass ends while the queue's call waits");
        assert_eq!(quick.failed, None, "{quick:?}");
        assert!(waiting, "the slow project's pass waited for its call");
        assert_eq!(slow_report.failed, None, "{slow_report:?}");
    });
    let statuses = slow
        .rig
        .store
        .lock()
        .unwrap()
        .statuses(other_project())
        .unwrap();
    assert_eq!(statuses.len(), 1);
}

mod sending {
    use super::*;

    fn passed() -> Fleet {
        let mut fleet = Fleet::with(MergeQueue::Auto);
        let mut stored = fleet.rig.shared.clone();
        stored.seq = 1;
        let kept = fleet.rig.store.lock().unwrap().apply_settings(stored);
        assert!(kept.unwrap());
        fleet.pass();
        let steps = fleet.queue_steps();
        let built = steps.iter().find(|step| step.starts_with("queue-built "));
        let built = built.unwrap_or_else(|| panic!("nothing was built: {steps:?}"));
        let commit = built.split(' ').nth(3).unwrap();
        fleet.fake.put_ref_run(
            REPO,
            RefRun {
                id: 101,
                workflow_id: 1,
                event: "push".into(),
                head_sha: commit.into(),
                head_branch: Some("foundry-queue/12-1".into()),
                same_repo: true,
                status: "completed".into(),
                html_url: "https://github.com/rawphp/softfac/actions/runs/101".into(),
            },
            vec![RefJob {
                name: "test".into(),
                status: "completed".into(),
                conclusion: Some("success".into()),
            }],
        );
        fleet
    }

    fn sends(fleet: &Fleet) -> usize {
        let calls = fleet.fake.calls();
        calls
            .iter()
            .filter(|(op, _)| *op == Op::SquashMerge)
            .count()
    }

    fn sent_steps(fleet: &Fleet) -> usize {
        let steps = fleet.steps();
        steps
            .iter()
            .filter(|step| step.starts_with("merge-sent "))
            .count()
    }

    #[test]
    fn a_pass_sends_the_candidate_that_passed_once() {
        let mut fleet = passed();
        fleet.pass();
        assert_eq!((sends(&fleet), sent_steps(&fleet)), (1, 1));
        let steps = fleet.steps();
        assert!(
            steps.iter().any(|step| step.starts_with("merge-recorded ")),
            "{steps:?}"
        );
        fleet.pass();
        assert_eq!((sends(&fleet), sent_steps(&fleet)), (1, 1));
    }

    #[test]
    fn a_pass_reads_the_newest_settings_before_it_sends() {
        let mut fleet = passed();
        let store = fleet.rig.store.clone();
        fleet.fake.before(Op::BranchRules, move |_| {
            let mut store = store.lock().unwrap();
            let mut next = store.settings_shared().unwrap().as_ref().clone();
            next.project_factory
                .get_mut(&project_id())
                .unwrap()
                .merge_queue = MergeQueue::Off;
            next.seq += 1;
            assert!(store.apply_settings(next).unwrap());
        });
        fleet.pass();
        let store = fleet.rig.store.lock().unwrap().settings_shared().unwrap();
        assert!(store.project_factory[&project_id()].merge_queue.is_off());
        assert_eq!((sends(&fleet), sent_steps(&fleet)), (0, 0));
    }

    fn posting_pass(fleet: &mut Fleet) {
        let poster: Posting = Arc::new(|| {
            Ok(Poster {
                login: "softfac-bot".into(),
                token: "ghs_poster".into(),
            })
        });
        let tracker = Hiding::new(fleet.fake.clone(), Arc::new(|text: &str| text.to_owned()))
            .with_poster(poster)
            .with_council_poster(fleet.fake.council_posting());
        let report = pass_on(&mut fleet.rig, &tracker);
        assert_eq!(report.failed, None, "{report:?}");
    }

    fn posts(fleet: &Fleet) -> usize {
        let calls = fleet.fake.calls();
        calls
            .iter()
            .filter(|(op, _)| *op == Op::CouncilPost)
            .count()
    }

    fn turns_the_queue_off(fleet: &mut Fleet) {
        let mut store = fleet.rig.store.lock().unwrap();
        let mut next = store.settings_shared().unwrap().as_ref().clone();
        let factory = next.project_factory.get_mut(&project_id()).unwrap();
        factory.merge_queue = MergeQueue::Off;
        next.seq += 1;
        assert!(store.apply_settings(next.clone()).unwrap());
        drop(store);
        fleet.rig.shared = next;
    }

    #[test]
    fn a_merge_comment_that_fails_is_tried_once_a_pass_for_six_passes() {
        for off in [false, true] {
            let mut fleet = passed();
            fleet.fake.fail(Op::CouncilPost, 50);
            let mut tried = Vec::new();
            for pass in 0..9 {
                let before = posts(&fleet);
                posting_pass(&mut fleet);
                tried.push(posts(&fleet) - before);
                if off && pass == 0 {
                    turns_the_queue_off(&mut fleet);
                }
            }
            assert_eq!(tried, [1, 1, 1, 1, 1, 1, 0, 0, 0], "off: {off}");
            assert_eq!((sends(&fleet), sent_steps(&fleet)), (1, 1), "off: {off}");
        }
    }

    #[test]
    fn a_merge_comment_github_takes_on_the_sixth_pass_is_posted_once() {
        let mut fleet = passed();
        fleet.fake.fail(Op::CouncilPost, 5);
        for _ in 0..5 {
            posting_pass(&mut fleet);
        }
        let commented = |fleet: &Fleet| {
            let steps = fleet.steps();
            let said = steps.iter().filter(|s| s.starts_with("merge-commented "));
            said.count()
        };
        assert_eq!((posts(&fleet), commented(&fleet)), (5, 0));
        for _ in 0..3 {
            posting_pass(&mut fleet);
        }
        assert_eq!((posts(&fleet), commented(&fleet)), (6, 1));
    }
}
