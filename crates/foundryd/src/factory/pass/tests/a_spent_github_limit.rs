use super::*;
use crate::factory::github::gh::testing::{WALL0, calls_in, limit, limiting_gh};
use crate::factory::github::{Budget, Budgets, Gh, GhCli, budget_of};
use crate::factory::runs::testing::whole_issue_read;

const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

struct Routed {
    hub: Arc<Hub>,
    gh: Arc<GhCli>,
    to_gh: fn(&[String]) -> bool,
}

impl crate::factory::github::Gh for Routed {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if (self.to_gh)(args) {
            self.gh.gh(args)
        } else {
            self.hub.gh(args)
        }
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.gh, repo)
            + crate::factory::github::Gh::label_writes(&*self.hub, repo)
    }
}

fn rig_on_gh(dir: &std::path::Path, to_gh: fn(&[String]) -> bool) -> (Rig, Arc<GhCli>) {
    let mut rig = Rig::new();
    let gh = Arc::new(
        GhCli::new(
            LOGIN,
            TOKEN,
            Arc::new(FakeClock::new()),
            Budgets::default().of(LOGIN),
        )
        .with_program(limiting_gh(dir))
        .with_wall(Arc::new(|| WALL0)),
    );
    let routed = Routed {
        hub: rig.hub.clone(),
        gh: gh.clone(),
        to_gh,
    };
    rig.tracker = Hiding::new(Arc::new(routed), Arc::new(|text: &str| text.to_string()));
    (rig, gh)
}

fn every_call(_: &[String]) -> bool {
    true
}

fn graphql_calls(args: &[String]) -> bool {
    budget_of(args) == Budget::Graphql
}

fn ten_passes_inside_the_pause(
    mut rig: Rig,
    dir: &std::path::Path,
    budget: &str,
    start: impl FnOnce(),
) {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    start();
    assert_eq!(calls_in(dir), 1);
    let reason = format!("GitHub's {budget} limit for {LOGIN} is spent until ");
    for _ in 0..10 {
        let report = rig.pass();
        let failed = report.failed.unwrap_or_default();
        assert!(failed.contains(&reason), "{failed}");
    }
    let text = logged.text();
    assert_eq!(logged.warnings().len(), 1, "{text}");
    assert!(!text.contains("the pass ended"), "{text}");
    assert!(!text.contains(TOKEN), "{text}");
    assert_eq!(calls_in(dir), 1, "a refused call starts no gh");
    let status = rig.status();
    let idle = status.idle.unwrap_or_default();
    assert!(idle.contains(&reason), "{idle}");
    assert!(idle.contains("is spent until"), "{idle}");
    assert!(!idle.contains(TOKEN), "{idle}");
    assert_eq!(rig.memo.failures, 10);
}

#[test]
fn ten_passes_inside_one_pause_write_one_warning_and_call_gh_once() {
    let dir = tempfile::tempdir().unwrap();
    let (rig, gh) = rig_on_gh(dir.path(), every_call);
    limit(dir.path(), "rest", true);
    ten_passes_inside_the_pause(rig, dir.path(), "REST", || {
        assert!(gh.gh(&["api".to_string(), "user".to_string()]).is_err());
    });
}

#[test]
fn a_graphql_pause_ends_each_pass_at_its_first_graphql_call_with_one_warning() {
    let dir = tempfile::tempdir().unwrap();
    let (rig, gh) = rig_on_gh(dir.path(), graphql_calls);
    limit(dir.path(), "graphql", true);
    ten_passes_inside_the_pause(rig, dir.path(), "GraphQL", || {
        assert!(gh.gh(&["issue".to_string(), "list".to_string()]).is_err());
    });
}

#[test]
fn a_refusal_inside_a_claim_ends_the_pass_with_one_warning() {
    let dir = tempfile::tempdir().unwrap();
    let (rig, gh) = rig_on_gh(dir.path(), whole_issue_read);
    rig.hub.ready(5);
    limit(dir.path(), "graphql", true);
    ten_passes_inside_the_pause(rig, dir.path(), "GraphQL", || {
        assert!(
            gh.gh(&["issue".to_string(), "view".to_string(), "1".to_string()])
                .is_err()
        );
    });
}

#[test]
fn a_rate_limit_answer_from_github_still_ends_the_pass_with_its_warning() {
    let dir = tempfile::tempdir().unwrap();
    let (mut rig, _gh) = rig_on_gh(dir.path(), every_call);
    limit(dir.path(), "rest", true);
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let report = rig.pass();
    assert!(report.failed.is_some());
    let ended: Vec<String> = logged
        .warnings()
        .into_iter()
        .filter(|line| line.contains("the pass ended"))
        .collect();
    assert_eq!(ended.len(), 1, "{}", logged.text());
    assert!(ended[0].contains("hit GitHub's rate limit"), "{}", ended[0]);
}

mod run_notes_and_gate_detail {
    use super::*;

    #[test]
    fn a_spent_limit_on_the_first_pass_makes_the_factory_idle_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut rig, gh) = rig_on_gh(dir.path(), every_call);
        limit(dir.path(), "rest", true);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        assert!(gh.gh(&["api".to_string(), "user".to_string()]).is_err());
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert_eq!(rig.memo.failures, 1);
        let idle = rig.status().idle.unwrap_or_default();
        assert!(idle.contains("is spent until"), "{idle}");
        assert!(!idle.contains(TOKEN), "{idle}");
    }
}
