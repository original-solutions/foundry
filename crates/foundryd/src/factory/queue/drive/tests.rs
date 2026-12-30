use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use foundry_proto::factory::{ProjectFactory, RunId, RunQueue, RunQueueState};
use serde_json::json;

use super::*;
use crate::factory::config::Review;
use crate::factory::github::fake::{FakeIssue, FakePull, Op, approval_history};
use crate::factory::github::read::{
    BranchRules, ChangedFile, ChecksRule, RefJob, RefRun, RulesetView, RunPull, WorkflowRun,
};
use crate::factory::github::{CheckState, CheckStatus};
use crate::factory::github::{Hiding, Poster, Tracker};
use crate::factory::ledger::events::{Event, Outcome};
use crate::factory::lifecycle::state::State;
use crate::factory::runs::testing::{LABELED_AT, LOGIN, REPO, Rig, clocked, project_id};
use crate::factory::worker::AlwaysHeld;

mod asking;
mod board_lines;
mod building;
mod carried_reviews;
mod cleaning;
mod failing;
mod from_end_to_end;
mod histories;
mod holding_the_tip;
mod holds;
mod joining;
mod landed_untested;
mod landing;
mod merging;
mod older_machine;
mod order;
mod ordering;
mod restarting;
mod sending_back;
mod turning_off;
mod unanswered;

const TIP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED: &str = "cccccccccccccccccccccccccccccccccccccccc";
const T0: u64 = 1_900_000_000_000;
const MINUTE: u64 = 60_000;
const RULESET: u64 = 7;
const COUNCIL: &str = r#"{"seats":[{"lens":"correctness","model":"opus","effort":"high","ready":true,"win":"high","risk":"low"},{"lens":"shipping_risk","model":"opus","effort":"high","ready":true,"win":"high","risk":"low"},{"lens":"intent","model":"opus","effort":"high","ready":true,"win":"high","risk":"low"}],"clean":true,"diff_facts":"3a3130303634342031303036343420313131313131312032323232323232204d007372632f6c69622e727300330931097372632f6c69622e727300"}"#;
const CONFIG: &str = "factory:\n  instructors: [tom]\n  base: main\n  provision: []\n  gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n  review: council\n  gate_in_ci: true\n  required_checks: [lint]\n";

fn me() -> MachineId {
    MachineId(uuid::Uuid::from_u128(1))
}

fn head(pr: u64) -> String {
    format!("{pr:b<40}")
}

fn lint(pr: u64) -> String {
    format!("https://github.com/{REPO}/actions/runs/{pr}/job/1")
}

fn issue_of(pr: u64) -> u64 {
    pr - 4
}

fn run_of(pr: u64, attempt: u32) -> RunId {
    RunId::new(REPO, issue_of(pr), attempt).unwrap()
}

struct Queue {
    rig: Rig,
    shared: SharedSettings,
    now: Arc<AtomicU64>,
    generation: u64,
    runs: AtomicU64,
    heads: RefCell<BTreeMap<u64, String>>,
    pulls: RefCell<BTreeSet<u64>>,
    only_tests: Cell<bool>,
    settings_change: Cell<Option<fn(&mut SharedSettings)>>,
    manager: ordering::Scripted,
}

impl Queue {
    fn new() -> Self {
        let mut rig = Rig::on_fake();
        let now = clocked(&mut rig);
        now.store(T0, Ordering::SeqCst);
        rig.config.review = Review::Council;
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into()];
        rig.settings.project.merge_queue = MergeQueue::Auto;
        rig.tracker = Hiding::new(rig.fake.clone(), Arc::new(|text: &str| text.to_owned()))
            .with_poster(Arc::new(|| {
                Ok(Poster {
                    login: LOGIN.into(),
                    token: "ghs_queue_poster_token".into(),
                })
            }))
            .with_council_poster(rig.fake.council_posting());
        let mut shared = SharedSettings::default();
        shared.project_factory.insert(
            project_id(),
            ProjectFactory {
                on: true,
                ..ProjectFactory::default()
            },
        );
        let queue = Self {
            rig,
            shared,
            now,
            generation: 1,
            runs: AtomicU64::new(100),
            heads: RefCell::default(),
            pulls: RefCell::default(),
            only_tests: Cell::new(false),
            settings_change: Cell::new(None),
            manager: ordering::Scripted::default(),
        };
        queue.main_is_at(TIP);
        queue.main_says(TIP, "success");
        queue.rig.fake.put_branch_rules(
            REPO,
            "main",
            BranchRules {
                rulesets: vec![RULESET],
                checks: vec![ChecksRule {
                    ruleset: RULESET,
                    contexts: vec!["lint".into()],
                    strict: false,
                }],
            },
        );
        queue.rig.fake.put_ruleset(
            REPO,
            RULESET,
            RulesetView {
                name: "main".into(),
                current_user_can_bypass: Some("never".into()),
            },
        );
        queue
    }

    fn with(pulls: &[u64]) -> Self {
        let queue = Self::new();
        for pull in pulls {
            queue.ready(*pull);
        }
        queue
    }

    fn main_is_at(&self, tip: &str) {
        self.rig.fake.set_tip(REPO, "main", tip);
        self.config_at(tip, CONFIG);
    }

    fn config_at(&self, tip: &str, text: &str) {
        self.rig.fake.put_file(REPO, ".dw/config.yml", tip, text);
    }

    fn main_says(&self, commit: &str, conclusion: &str) {
        self.run_said(commit, "main", conclusion);
    }

    fn run_said(&self, commit: &str, branch: &str, conclusion: &str) {
        let done = conclusion != "running";
        let status = if done { "completed" } else { "in_progress" };
        let id = self.runs.fetch_add(1, Ordering::SeqCst);
        self.rig.fake.put_ref_run(
            REPO,
            RefRun {
                id,
                workflow_id: 1,
                event: "push".into(),
                head_sha: commit.into(),
                head_branch: Some(branch.into()),
                same_repo: true,
                status: status.into(),
                html_url: run_url(branch),
            },
            vec![RefJob {
                name: "lint".into(),
                status: status.into(),
                conclusion: done.then(|| conclusion.to_owned()),
            }],
        );
    }

    fn ready(&self, pr: u64) -> RunId {
        self.opened(pr);
        self.passed(pr, 1)
    }

    fn opened(&self, pr: u64) {
        let branch = format!("fac/{}-1", issue_of(pr));
        let fake = &self.rig.fake;
        fake.put_issue(
            REPO,
            issue_of(pr),
            FakeIssue {
                title: "Make it faster".into(),
                body: "Do the thing.".into(),
                author: Some("tom".into()),
                labels: vec!["factory:pr-open".into()],
                history: approval_history(LABELED_AT, "tom", &[]),
                ..FakeIssue::default()
            },
        );
        let mut pull = FakePull::new(pr, &branch, &self.head(pr));
        pull.pull.is_draft = false;
        pull.closes = vec![issue_of(pr)];
        pull.files = vec![ChangedFile {
            filename: "src/lib.rs".into(),
            previous_filename: None,
        }];
        fake.put_pull(REPO, pull);
        self.pulls.borrow_mut().insert(pr);
        self.head_says(pr, CheckState::Passed);
        fake.put_workflow_run(
            REPO,
            &lint(pr),
            WorkflowRun {
                event: "pull_request".into(),
                head_sha: self.head(pr),
                pulls: vec![RunPull {
                    number: pr,
                    base_ref: "main".into(),
                }],
                head_branch: Some(branch),
                head_repo: Some(REPO.into()),
            },
        );
    }

    fn head(&self, pr: u64) -> String {
        let moved = self.heads.borrow().get(&pr).cloned();
        moved.unwrap_or_else(|| head(pr))
    }

    fn next_run_at(&self, pr: u64, head: &str) -> RunId {
        self.heads.borrow_mut().insert(pr, head.to_owned());
        self.opened(pr);
        self.next_run(pr)
    }

    fn head_says(&self, pr: u64, state: CheckState) {
        self.rig.fake.put_actions_checks(
            REPO,
            &self.head(pr),
            vec![CheckStatus {
                name: "lint".into(),
                state,
                conclusion: String::new(),
                url: Some(lint(pr)),
            }],
        );
    }

    fn passed(&self, pr: u64, attempt: u32) -> RunId {
        let run = run_of(pr, attempt);
        let head = self.head(pr);
        let branch = format!("fac/{}-1", issue_of(pr));
        let step = |text: String| self.rig.step(&run, &text);
        step(format!("approved {LABELED_AT}"));
        self.told(
            &run,
            "claimed",
            json!({"github_user": LOGIN, "machine": "00000000-0000-0000-0000-000000000002"}),
        );
        self.rig.moved(&run, State::Ready, State::Triage);
        step("workspace-created 00000000-0000-0000-0000-000000000a11".into());
        self.told(
            &run,
            "session_launched",
            json!({
                "base": "main", "branch": branch, "model": "opus", "model_instance": null,
                "model_options": null, "resumed_from": null,
                "thread_id": "00000000-0000-0000-0000-0000000005e5", "title": "Make it faster",
                "worktree": "00000000-0000-0000-0000-000000000a11",
            }),
        );
        self.rig.moved(&run, State::Triage, State::Building);
        self.told(
            &run,
            "pr_opened",
            json!({"pr": pr, "url": format!("https://github.com/{REPO}/pull/{pr}")}),
        );
        step("turn-read 1".into());
        self.reviewed(&run, pr, &head, 1);
        run
    }

    fn reviewed(&self, run: &RunId, pr: u64, head: &str, round: u32) {
        let (gate, council) = (2 * round - 1, 2 * round);
        let step = |text: String| self.rig.step(run, &text);
        step(format!("ci-waiting {round} {head} 1 0 main"));
        step(format!(
            "gate-session-requested {round} {gate} {head} main 00000000-0000-0000-0000-000000000002 [\"It works.\"]"
        ));
        step(format!(
            "gate-created {gate} 00000000-0000-0000-0000-000000000b0{round}"
        ));
        step(format!(
            "gate-session-started {gate} 00000000-0000-0000-0000-0000000006e{round}"
        ));
        step(format!("gate-receipt-passed {gate}"));
        self.told(run, "gate_command", json!({"attempt": round, "command": "required check lint", "duration_ms": 0, "exit_code": 0}));
        self.told(
            run,
            "gate_finished",
            json!({"attempt": round, "total_ms": 0}),
        );
        step(format!("gate-passed {head} {council}"));
        step(format!(
            "council-requested {round} {council} {head} 00000000-0000-0000-0000-000000000002 00000000-0000-0000-0000-000000000b0{round} {round}"
        ));
        step(format!("council-base {council} {TIP}"));
        step(format!("council-started {council}"));
        step(format!("council-ended {council} {COUNCIL}"));
        step(format!(
            r#"council-saved {pr} review {round} {head} {TIP} {{"clean":true,"open":[],"closed":[],"settled":[]}}"#
        ));
        step(format!("council-posted {council} {round}"));
        step(format!("gate-ready-marked {round}"));
        step("build-session-ended".into());
        self.rig.moved(run, State::Building, State::PrOpen);
    }

    fn told(&self, run: &RunId, name: &str, data: serde_json::Value) {
        let event = Event::from_parts(name, &data).unwrap_or_else(|| panic!("{name}: {data}"));
        self.rig.write(run, event);
    }

    fn ends(&self, run: &RunId) {
        self.rig.write(
            run,
            Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
    }

    fn try_pass(&self) -> Result<Board, RunError> {
        self.pass_asking(&self.manager)
    }

    fn pass_asking(&self, manager: &dyn Manager) -> Result<Board, RunError> {
        let done = drive(
            &self.rig.ctx(),
            &self.shared,
            me(),
            &|| Ok(self.newest()),
            manager,
        );
        for pr in self.pulls.borrow().iter() {
            if let Some(sha) = self.landed_as(*pr) {
                self.config_at(&sha, CONFIG);
            }
        }
        done
    }

    fn tests_only(&self, run: impl FnOnce()) {
        self.only_tests.set(true);
        run();
        self.only_tests.set(false);
    }

    fn pass(&self) -> Board {
        let board = self.try_pass().unwrap();
        assert_eq!(self.faults(), BTreeMap::new());
        board
    }

    fn faults(&self) -> BTreeMap<String, String> {
        self.rig.reads.lock().unwrap().queue.faults.clone()
    }

    fn passes(&self, count: usize) -> Board {
        (0..count).map(|_| self.pass()).last().unwrap()
    }

    fn steps_of(&self, run: &RunId) -> Vec<String> {
        self.rig
            .steps(run)
            .into_iter()
            .filter(|step| step.starts_with("queue-"))
            .collect()
    }

    fn run(&self, pr: u64) -> RunId {
        (1..6)
            .rev()
            .map(|attempt| run_of(pr, attempt))
            .find(|run| !self.rig.events(run).is_empty())
            .unwrap()
    }

    fn next_run(&self, pr: u64) -> RunId {
        let last = self.run(pr);
        self.ends(&last);
        self.passed(pr, last.attempt() + 1)
    }

    fn fails_on_the_tip(&self, pr: u64) {
        self.pass();
        self.candidate_says(pr, "failure");
        self.pass();
        self.candidate_says(pr, "failure");
        self.passes(2);
    }

    fn steps(&self, pr: u64) -> Vec<String> {
        self.steps_of(&self.run(pr))
    }

    fn words(&self, pr: u64) -> Vec<String> {
        self.steps(pr)
            .iter()
            .map(|step| step.split(' ').next().unwrap().to_owned())
            .collect()
    }

    fn last_step(&self, pr: u64) -> String {
        self.steps(pr).pop().unwrap_or_default()
    }

    fn card(&self, board: &Board, pr: u64) -> RunQueue {
        let card = board.runs.get(&self.run(pr));
        card.unwrap_or_else(|| panic!("#{pr} is not on {board:?}: {:?}", self.steps(pr)))
            .clone()
    }

    fn built(&self, pr: u64) -> Option<(u32, String, String, String)> {
        self.rig
            .events(&self.run(pr))
            .iter()
            .filter_map(Step::of)
            .filter_map(|step| match step {
                Step::QueueBuilt {
                    k,
                    commit,
                    tree,
                    on,
                    ..
                } => Some((k, commit, tree, on)),
                _ => None,
            })
            .next_back()
    }

    fn candidate_says(&self, pr: u64, conclusion: &str) -> String {
        let (k, commit, ..) = self
            .built(pr)
            .unwrap_or_else(|| panic!("#{pr} has no candidate: {:?}", self.steps(pr)));
        self.run_said(&commit, &candidate::branch(pr, k), conclusion);
        commit
    }

    fn calls(&self, op: Op) -> Vec<String> {
        self.rig
            .fake
            .calls()
            .into_iter()
            .filter(|(known, _)| *known == op)
            .map(|(_, line)| line)
            .collect()
    }

    fn refs(&self) -> Vec<String> {
        self.rig.fake.queue_refs(REPO).unwrap()
    }

    fn later(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    fn main_carries(&self, pr: u64) -> String {
        let landed = self.merges_at_its_candidate(pr);
        self.main_says(&landed, "success");
        self.ends(&run_of(pr, 1));
        landed
    }

    fn restart(&mut self) {
        self.generation += 1;
        self.rig.ledger = self.rig.ledger.at(self.generation);
        self.rig.guard = Box::new(AlwaysHeld(self.generation));
        self.rig.reads = Arc::default();
        self.manager.forgets();
    }

    fn press(&self, pr: u64, waives: &[&str]) {
        self.press_run(&self.run(pr), pr, waives);
    }

    fn press_run(&self, run: &RunId, pr: u64, waives: &[&str]) {
        let records = self.rig.ledger.queue_records();
        let waives = waives.iter().map(|key| (*key).to_owned()).collect();
        let press = records.press(run.clone(), self.head(pr), waives).unwrap();
        records.add(project_id(), press).unwrap();
    }

    fn newest(&self) -> Arc<SharedSettings> {
        let mut shared = self.shared.clone();
        if let Some(factory) = shared.project_factory.get_mut(&project_id()) {
            factory.merge_queue = match self.only_tests.get() {
                true => MergeQueue::Off,
                false => self.rig.settings.project.merge_queue,
            };
        }
        if let Some(change) = self.settings_change.take() {
            change(&mut shared);
        }
        Arc::new(shared)
    }

    fn landed_as(&self, pr: u64) -> Option<String> {
        self.rig.fake.quietly(|| {
            let pull = self.rig.fake.pull_to_merge(REPO, pr).ok()?;
            pull.merged.then_some(pull.merge_commit_sha).flatten()
        })
    }

    fn merges_at_its_candidate(&self, pr: u64) -> String {
        use crate::factory::github::SquashMerge;
        if let Some(sha) = self.landed_as(pr) {
            return sha;
        }
        let merged = self
            .rig
            .fake
            .squash_merge(REPO, pr, &head(pr), "m")
            .unwrap();
        let SquashMerge::Merged { sha } = merged else {
            panic!("{merged:?}")
        };
        self.config_at(&sha, CONFIG);
        sha
    }
}

fn run_url(branch: &str) -> String {
    format!(
        "https://github.com/{REPO}/actions/runs/{}",
        branch.replace('/', "-")
    )
}

fn keys(card: &RunQueue) -> Vec<&str> {
    card.holds.iter().map(|hold| hold.key.as_str()).collect()
}
