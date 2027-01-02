use foundry_proto::factory::MergeQueue;

use super::*;
use crate::factory::github::fake::Op;
use crate::factory::github::read::{CheckState, CheckStatus};
use crate::factory::github::{BranchRules, ChecksRule, FakePull, RulesetView};
use crate::factory::ledger::events::Outcome;

const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const MOVED: &str = "0123456789abcdef0123456789abcdef01234567";
const TIP: &str = "c0ffee0123456789abcdef0123456789abcdef01";
const PR: u64 = 12;
const RULESET: u64 = 7;
const RED_RUN: u64 = 71;
const OTHER_HEAD_RUN: u64 = 72;
const ROUTES: [&str; 2] = ["rerun-checks", "fix-checks"];

fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
}

fn lines(machine: &Served) -> usize {
    let store = machine.store.lock().unwrap();
    store.run_events(&run_id()).unwrap().len()
}

fn path(route: &str) -> String {
    format!("/api/factory/runs/{}/{route}", run_id())
}

fn queued(merge_queue: MergeQueue) -> Option<ProjectFactory> {
    Some(ProjectFactory {
        merge_queue,
        ..on().unwrap()
    })
}

async fn machines(n: usize, merge_queue: MergeQueue) -> Vec<Served> {
    let url = format!("https://github.com/{REPO}");
    fleet(n, &url, queued(merge_queue)).await
}

fn held(machine: &Served, generation: u64) {
    let guard = Arc::new(AlwaysHeld(generation));
    machine.hold(LeaseState::Held { generation }, guard);
}

fn write(machine: &Served, event: Event) {
    let cause = Cause::new(CauseStep::Pass, "test");
    machine.ledger(3).write(&run_id(), &event, &cause).unwrap();
}

fn waiting_run(machine: &Served) {
    building_run(machine, 3);
    write(
        machine,
        Event::SessionLaunched {
            thread_id: "00000000-0000-0000-0000-0000000005e6".into(),
            worktree: Some("/tmp/fac-8-1".into()),
            branch: Some("fac/8-1".into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: None,
        },
    );
    let passed = Event::StepChanged {
        step: format!("gate-passed {HEAD} 1"),
    };
    let gate = Cause::new(CauseStep::Gate, "gate-passed").attempt(1);
    machine.ledger(3).write(&run_id(), &passed, &gate).unwrap();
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

fn link(run: u64) -> String {
    format!("https://github.com/{REPO}/actions/runs/{run}/job/1")
}

fn says(machine: &Served, sha: &str, run: u64, state: CheckState) {
    let check = CheckStatus {
        name: "lint".into(),
        state,
        conclusion: String::new(),
        url: Some(link(run)),
    };
    machine.hub.put_actions_checks(REPO, sha, vec![check]);
}

fn on_github(machine: &Served, head: &str) {
    let hub = &machine.hub;
    let yaml = "factory:\n  instructors: [tom]\n  base: main\n  provision: [cargo fetch]\n  gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";
    hub.set_tip(REPO, "main", TIP);
    hub.put_file(REPO, ".dw/config.yml", TIP, yaml);
    let rules = BranchRules {
        rulesets: vec![RULESET],
        checks: vec![ChecksRule {
            ruleset: RULESET,
            contexts: vec!["lint".into()],
            strict: false,
        }],
    };
    hub.put_branch_rules(REPO, "main", rules);
    let ruleset = RulesetView {
        name: "main".into(),
        current_user_can_bypass: Some("never".into()),
    };
    hub.put_ruleset(REPO, RULESET, ruleset);
    hub.put_pull(REPO, FakePull::new(PR, "fac/8-1", head));
    says(machine, HEAD, RED_RUN, CheckState::Failed);
    says(machine, MOVED, OTHER_HEAD_RUN, CheckState::Failed);
}

async fn red(n: usize) -> Vec<Served> {
    let fleet = machines(n, MergeQueue::Press).await;
    held(&fleet[0], 3);
    waiting_run(&fleet[0]);
    on_github(&fleet[0], HEAD);
    fleet
}

fn steps(machine: &Served) -> Vec<String> {
    let events = machine.store.lock().unwrap().run_events(&run_id()).unwrap();
    events
        .iter()
        .filter_map(|event| event.data["step"].as_str().map(str::to_owned))
        .collect()
}

fn with_prefix(machine: &Served, prefix: &str) -> Vec<String> {
    let mut steps = steps(machine);
    steps.retain(|step| step.starts_with(prefix));
    steps
}

fn rerun(machine: &Served) -> Vec<String> {
    let calls = machine.hub.calls();
    calls
        .into_iter()
        .filter(|(op, _)| *op == Op::RerunFailedJobs)
        .map(|(_, runs)| runs)
        .collect()
}

#[track_caller]
fn refused(machine: &Served, (status, answer): (u16, Value), why: &str) {
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).starts_with(why), "{answer}");
    assert_eq!(rerun(machine), Vec::<String>::new(), "{why}");
    assert!(with_prefix(machine, "queue-").is_empty(), "{why}");
    assert!(with_prefix(machine, "resolve-").is_empty(), "{why}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rerun_is_recorded_then_asked_for_the_failed_runs_of_the_gated_head_only() {
    let fleet = red(1).await;
    let holder = &fleet[0];
    let (status, answer) = holder.post(&path("rerun-checks"), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["asked"], json!(true), "{answer}");
    assert_eq!(rerun(holder), [RED_RUN.to_string()]);
    let recorded = with_prefix(holder, "queue-checks-rerun ");
    assert_eq!(recorded.len(), 1);
    assert!(recorded[0].contains(HEAD), "{recorded:?}");
    let (status, answer) = holder.post(&path("rerun-checks"), None).await;
    assert_eq!(status, 409, "the checks run again: {answer}");
    assert_eq!(rerun(holder).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rerun_is_refused_while_another_job_of_the_failed_run_is_going() {
    let fleet = red(1).await;
    let holder = &fleet[0];
    let job = |name: &str, state: CheckState| CheckStatus {
        name: name.into(),
        state,
        conclusion: String::new(),
        url: Some(link(RED_RUN)),
    };
    let jobs = vec![
        job("lint", CheckState::Failed),
        job("slow", CheckState::Pending),
    ];
    holder.hub.put_actions_checks(REPO, HEAD, jobs);
    let answer = holder.post(&path("rerun-checks"), None).await;
    let why = "the workflow run of a failed check has not ended yet";
    refused(holder, answer, why);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rerun_github_refuses_answers_with_its_reason() {
    let fleet = red(1).await;
    let holder = &fleet[0];
    holder.hub.fail(Op::RerunFailedJobs, 1);
    let (status, answer) = holder.post(&path("rerun-checks"), None).await;
    assert!(status >= 400, "{answer}");
    let error = error_of(&answer);
    assert!(
        error.ends_with("so the checks were not run again"),
        "{error}"
    );
    assert!(
        error.len() > "so the checks were not run again".len() + 5,
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fix_writes_why_and_asks_for_one_round_and_a_second_press_writes_nothing() {
    let fleet = red(1).await;
    let holder = &fleet[0];
    let before = lines(holder);
    for _ in 0..2 {
        let (status, answer) = holder.post(&path("fix-checks"), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["asked"], json!(true), "{answer}");
        assert_eq!(lines(holder), before + 2);
    }
    let all = steps(holder);
    assert_eq!(
        all[all.len() - 2..],
        [
            format!(
                "queue-sent-back {HEAD} checks lint (failure, {})",
                link(RED_RUN)
            ),
            "resolve-conflicts-asked".to_owned(),
        ]
    );
    assert_eq!(rerun(holder), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_press_is_refused_when_the_run_is_not_waiting_its_head_moved_or_nothing_failed() {
    for route in ROUTES {
        let fleet = machines(1, MergeQueue::Press).await;
        let holder = &fleet[0];
        held(holder, 3);
        on_github(holder, HEAD);
        building_run(holder, 3);
        let answer = holder.post(&path(route), None).await;
        refused(holder, answer, "this run is not waiting for merge");

        let fleet = red(1).await;
        let holder = &fleet[0];
        holder
            .hub
            .put_pull(REPO, FakePull::new(PR, "fac/8-1", MOVED));
        let answer = holder.post(&path(route), None).await;
        refused(holder, answer, "the pull request has moved past the head");

        let fleet = red(1).await;
        let holder = &fleet[0];
        for state in [CheckState::Passed, CheckState::Pending] {
            says(holder, HEAD, RED_RUN, state);
            let answer = holder.post(&path(route), None).await;
            refused(holder, answer, "no required check has failed on this head");
        }

        says(holder, HEAD, RED_RUN, CheckState::Failed);
        write(
            holder,
            Event::Finished {
                outcome: Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
        let answer = holder.post(&path(route), None).await;
        refused(holder, answer, "this run is not waiting for merge");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_press_on_a_project_whose_queue_is_off_is_refused() {
    for route in ROUTES {
        let fleet = machines(1, MergeQueue::Off).await;
        let holder = &fleet[0];
        held(holder, 3);
        waiting_run(holder);
        on_github(holder, HEAD);
        let answer = holder.post(&path(route), None).await;
        refused(holder, answer, "the project's merge queue is off");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_press_on_a_machine_that_is_not_the_holder_is_carried_to_it_once() {
    for (route, step) in [
        ("rerun-checks", "queue-checks-rerun "),
        ("fix-checks", "queue-sent-back "),
    ] {
        let fleet = red(2).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        holder.write_status(holding(3, 4));
        until(|| other.statuses().len() == 1).await;
        let carried = [(CARRIED, "1")];
        let (status, body) = other.send("POST", &path(route), None, &carried).await;
        assert_eq!(status, 409, "{body}");
        assert!(with_prefix(holder, step).is_empty());
        let (status, answer) = other.post(&path(route), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["asked"], json!(true), "{answer}");
        assert_eq!(with_prefix(holder, step).len(), 1);
        assert_eq!(rerun(other), Vec::<String>::new());
    }
}
