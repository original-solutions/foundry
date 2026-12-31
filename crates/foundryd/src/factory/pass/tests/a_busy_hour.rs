use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::factory::github::gh::testing::{WALL0, fake_gh};
use crate::factory::github::{Budget, Budgets, GhCli, LoginBudget, budget_of};
use crate::factory::pass::testing::is_search;
use crate::factory::runs::testing::{any_issue_views, issue_views, pull_views};

const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

const BOUND: u64 = 500;

const UPDATE_CHECKS: u64 = 42;

const SEARCH_PAGE_COST: u64 = 2;

const POLL: Duration = Duration::from_secs(30);

const HOUR: Duration = Duration::from_secs(3600);

const MAX_RUNS: u32 = 11;

const SESSIONS: u32 = 10;

const BLOCKER: u64 = 1;

const CHANGING: u64 = 200;

const PR_OPEN: u64 = 300;

const PR_READS: usize = 12;
const BACKSTOP_READS: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ready {
    Text,
    Link,
    Clear,
}

struct Counted {
    hub: Arc<Hub>,
    gh: Arc<GhCli>,
    dir: PathBuf,
}

fn printing_gh(dir: &Path) -> PathBuf {
    fake_gh(
        dir,
        r#"d=$(dirname "$0")
if [ -f "$d/failed" ]; then cat "$d/answer" >&2; exit 1; fi
cat "$d/answer""#,
    )
}

fn priced(answer: &str) -> String {
    let mut value: Value = serde_json::from_str(answer).unwrap();
    value["data"]["rateLimit"] = json!({
        "cost": SEARCH_PAGE_COST,
        "remaining": 4000,
        "limit": 5000,
        "resetAt": "2026-11-28T12:00:00Z",
    });
    value.to_string()
}

impl crate::factory::github::Gh for Counted {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let answer = self.hub.gh(args);
        if budget_of(args) != Budget::Graphql {
            return answer;
        }
        let failed = self.dir.join("failed");
        let printed = match &answer {
            Ok(stdout) if is_search(args) => priced(stdout),
            Ok(stdout) => stdout.clone(),
            Err(error) => error.to_string(),
        };
        fs::write(self.dir.join("answer"), &printed).unwrap();
        if answer.is_err() {
            fs::write(&failed, "").unwrap();
        } else {
            let _ = fs::remove_file(&failed);
        }
        let counted = self.gh.gh(args);
        answer.and(counted)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.hub, repo)
    }
}

fn graphql_points(budget: &Mutex<LoginBudget>, searches: u64) -> u64 {
    let budget = budget.lock().unwrap();
    let calls: u64 = budget
        .counts
        .iter()
        .filter(|((kind, _), _)| *kind == Budget::Graphql)
        .map(|(_, n)| *n)
        .sum();
    budget.points + calls - searches
}

fn spent(budget: &Mutex<LoginBudget>) -> String {
    let budget = budget.lock().unwrap();
    format!(
        "{} points from rateLimit; {:?}",
        budget.points, budget.counts
    )
}

fn project(n: u128) -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x7100 + n))
}

fn view_of(rig: &Rig, building: &[u64]) -> StoreView {
    let mut view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), SESSIONS))
        .held(builder_machine(), builder_held());
    for n in building {
        let (workspace, session) = ids_of(*n);
        view = view
            .workspace(
                workspace_record(builder_machine(), workspace, &format!("fac/{n}-1"))
                    .with(|w| w.project = rig.project.id),
            )
            .session(
                session_record(builder_machine(), session, workspace, SessionState::Idle)
                    .at(2)
                    .with(|s| {
                        s.terminal = TerminalId(uuid::Uuid::from_u128(0x5_0000 + u128::from(*n)))
                    }),
            )
            .turn(SessionTurn {
                session,
                workspace,
                project: rig.project.id,
                turn: 1,
                prompts: 1,
                question: false,
            });
    }
    view.build()
}

fn ids_of(n: u64) -> (WorkspaceId, SessionId) {
    let n = u128::from(n);
    (
        WorkspaceId(uuid::Uuid::from_u128(0x3_0000 + n)),
        SessionId(uuid::Uuid::from_u128(0x4_0000 + n)),
    )
}

fn building_run(rig: &Rig, issue: u64) {
    let run = rig.run_in(issue, 1, State::Building);
    let (workspace, session) = ids_of(issue);
    let write = |event: Event| {
        rig.ledger
            .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
            .unwrap();
    };
    write(Event::StepChanged {
        step: format!("workspace-created {workspace}"),
    });
    write(Event::SessionLaunched {
        thread_id: session.to_string(),
        worktree: None,
        branch: Some(format!("fac/{issue}-1")),
        model_instance: None,
        model: None,
        model_options: None,
        resumed_from: None,
        base: Some("main".into()),
        title: Some(format!("Issue {issue}")),
    });
    write(Event::StepChanged {
        step: "turn-read 1".into(),
    });
    rig.hub.issue(issue, &["factory:building"]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
}

struct Fleet {
    rigs: Vec<Rig>,
    budget: Arc<Mutex<LoginBudget>>,
    clock: Arc<FakeClock>,
    ready: Vec<Vec<(u64, Ready)>>,
    building: Vec<Vec<u64>>,
    _dir: tempfile::TempDir,
}

impl Fleet {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = printing_gh(dir.path());
        let clock = Arc::new(FakeClock::new());
        let budget = Budgets::default().of(LOGIN);
        let gh = Arc::new(
            GhCli::new(LOGIN, TOKEN, clock.clone(), budget.clone())
                .with_program(program)
                .with_wall(Arc::new(|| WALL0)),
        );
        let book = Arc::new(Book::default());
        let mut rigs = Vec::new();
        let mut ready = Vec::new();
        for p in 0..3u64 {
            let mut rig = Rig::new();
            let id = project(u128::from(p));
            let settings = rig.shared.project_factory.remove(&project_id()).unwrap();
            rig.shared.project_factory.insert(id, settings);
            rig.project.id = id;
            rig.shared
                .limits
                .insert(builder_machine(), limits(SESSIONS));
            rig.fleet_settings(|f| {
                f.max_runs = MAX_RUNS;
                f.poll_seconds = 30;
            });
            rig.book = book.clone();
            rig.clock = clock.clone();
            let counted = Counted {
                hub: rig.hub.clone(),
                gh: gh.clone(),
                dir: dir.path().to_path_buf(),
            };
            rig.tracker = Hiding::new(Arc::new(counted), Arc::new(|text: &str| text.to_string()));
            rig.hub.issue(BLOCKER, &[]);
            rigs.push(rig);
            ready.push(Vec::new());
        }
        for i in 0..44u64 {
            let p = usize::try_from(i % 3).unwrap();
            let n = 100 + i;
            let kind = match i {
                0..10 => Ready::Text,
                10..15 => Ready::Link,
                _ => Ready::Clear,
            };
            let hub = &rigs[p].hub;
            hub.ready(n);
            match kind {
                Ready::Text => hub.edit(n, |issue| {
                    issue.body = format!("Do it.\n\n## Depends on\n\n- #{BLOCKER}\n");
                }),
                Ready::Link => hub.edit(n, |issue| issue.linked = vec![BLOCKER]),
                Ready::Clear => {}
            }
            ready[p].push((n, kind));
        }
        let mut building: Vec<Vec<u64>> = vec![Vec::new(); 3];
        for j in 0..10u64 {
            building[usize::try_from(j % 3).unwrap()].push(CHANGING + j);
        }
        for (rig, building) in rigs.iter_mut().zip(&building) {
            for n in building {
                building_run(rig, *n);
            }
            rig.view = view_of(rig, building);
        }
        stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::reviewed_pr_open(
            &mut rigs[0],
            PR_OPEN,
        );
        Self {
            rigs,
            budget,
            clock,
            ready,
            building,
            _dir: dir,
        }
    }

    fn hour(&mut self, mut between: impl FnMut(&Fleet, Duration)) -> Vec<PassReport> {
        let mut last = Vec::new();
        let mut at = Duration::ZERO;
        while at < HOUR {
            between(self, at);
            last.clear();
            for rig in &mut self.rigs {
                let report = rig.pass();
                assert_eq!(report.failed, None, "at {at:?}: {report:?}");
                assert!(report.claimed.is_empty(), "at {at:?}: {report:?}");
                last.push(report);
            }
            self.clock.advance(POLL);
            at += POLL;
        }
        last
    }

    fn total(&self, last: &[PassReport], changed: Option<u64>) -> u64 {
        for (p, rig) in self.rigs.iter().enumerate() {
            let calls = rig.hub.calls();
            let listings: Vec<&Vec<String>> = calls
                .iter()
                .filter(|args| args.len() > 1 && args[0] == "issue" && args[1] == "list")
                .collect();
            assert!(listings.is_empty(), "project {p} listed: {listings:?}");
            assert_eq!(
                issue_views(&calls, BLOCKER),
                0,
                "project {p} read a blocker with gh issue view"
            );
            assert_eq!(any_issue_views(&calls), 0, "project {p} ran gh issue view");
            assert_eq!(calls.iter().filter(|args| is_search(args)).count(), 60);
            let pr_reads = if p == 0 { PR_READS } else { 0 };
            assert_eq!(pull_views(&calls), pr_reads, "project {p}");
            for n in &self.building[p] {
                let reads = run_reads(rig, *n);
                if changed == Some(*n) {
                    assert!(
                        reads.0 > BACKSTOP_READS && reads.1 > BACKSTOP_READS,
                        "#{n}: {reads:?}"
                    );
                } else {
                    assert_eq!(reads, (BACKSTOP_READS, BACKSTOP_READS), "#{n}");
                }
            }
            for (n, kind) in &self.ready[p] {
                let reason = waiting_reason(&last[p], *n).unwrap_or_default();
                match kind {
                    Ready::Text => assert!(reason.contains("Depends on"), "#{n}: {reason}"),
                    Ready::Link => {
                        assert!(
                            reason.starts_with(&format!("blocked by #{BLOCKER}")),
                            "#{n}: {reason}"
                        );
                        assert!(!reason.contains("Depends on"), "#{n}: {reason}");
                    }
                    Ready::Clear => assert!(
                        reason.starts_with("no machine can take it now")
                            || reason.starts_with("waiting behind"),
                        "#{n}: {reason}"
                    ),
                }
            }
        }
        assert_eq!(self.rigs[0].book.runs_free(MAX_RUNS), 1);
        let searches = 3 * 60;
        let points = self.budget.lock().unwrap().points;
        assert_eq!(
            points,
            searches * SEARCH_PAGE_COST,
            "{}",
            spent(&self.budget)
        );
        graphql_points(&self.budget, searches) + UPDATE_CHECKS
    }
}

fn run_reads(rig: &Rig, issue: u64) -> (usize, usize) {
    let calls = rig.hub.calls();
    let timeline = calls
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("timelineItems")))
        .filter(|args| Hub::number_arg(args) == Some(issue))
        .count();
    let comments = format!("issues/{issue}/comments?since=");
    let activity = calls
        .iter()
        .filter(|args| args.iter().any(|a| a.contains(&comments)))
        .count();
    (timeline, activity)
}

#[test]
fn an_hour_with_no_issue_changing_spends_under_500_graphql_points() {
    let mut fleet = Fleet::new();
    let last = fleet.hour(|_, _| {});
    let total = fleet.total(&last, None);
    for rig in &fleet.rigs {
        assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    }
    assert!(total < BOUND, "{total} points: {}", spent(&fleet.budget));
}

#[test]
fn an_hour_with_one_building_issue_changing_every_ten_minutes_spends_under_500_points() {
    let mut fleet = Fleet::new();
    let mut changes = 0;
    let last = fleet.hour(|fleet, at| {
        if at > Duration::ZERO && at.as_secs() % 600 == 0 {
            changes += 1;
            let minute = at.as_secs() / 60;
            fleet.rigs[0].hub.edit(CHANGING, |issue| {
                issue.updated_at = format!("2026-10-04T11:{minute:02}:00Z");
            });
        }
    });
    assert_eq!(changes, 5);
    let total = fleet.total(&last, Some(CHANGING));
    assert_eq!(
        run_reads(&fleet.rigs[0], CHANGING),
        (1 + changes, 1 + changes)
    );
    assert!(total < BOUND, "{total} points: {}", spent(&fleet.budget));
}
