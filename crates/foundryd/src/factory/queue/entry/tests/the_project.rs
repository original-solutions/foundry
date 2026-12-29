use std::sync::Arc;

use super::super::*;
use crate::factory::github::FakeGitHub;
use crate::factory::github::fake::Op;
use crate::factory::github::read::{BranchRules, ChecksRule, RulesetView};

const REPO: &str = "rawphp/softfac";
const TIP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RULESET: u64 = 7;

fn on_file(more: &str) -> String {
    format!(
        "factory:\n  instructors: [tom]\n  base: main\n  provision: []\n  gate: [cargo test]\n  limits: {{ minutes: 90, gate_retries: 2 }}\n{more}"
    )
}

fn rules(contexts: &[&str], strict: bool) -> BranchRules {
    BranchRules {
        rulesets: vec![RULESET],
        checks: vec![ChecksRule {
            ruleset: RULESET,
            contexts: contexts.iter().map(|name| (*name).to_owned()).collect(),
            strict,
        }],
    }
}

fn bypass(fake: &FakeGitHub, says: Option<&str>) {
    fake.put_ruleset(
        REPO,
        RULESET,
        RulesetView {
            name: "main".into(),
            current_user_can_bypass: says.map(str::to_owned),
        },
    );
}

fn good() -> FakeGitHub {
    let fake = FakeGitHub::new("softfac-bot", Arc::new(|text: &str| text.to_owned()));
    fake.add_repo(REPO, "main");
    fake.set_tip(REPO, "main", TIP);
    fake.put_file(
        REPO,
        ".dw/config.yml",
        TIP,
        &on_file(
            "  autonomy: pr\n  review: council\n  gate_in_ci: true\n  required_checks: [lint]\n",
        ),
    );
    fake.put_branch_rules(REPO, "main", rules(&["test"], false));
    bypass(&fake, Some("never"));
    fake
}

fn why(fake: &FakeGitHub) -> String {
    let stopped = project(fake, REPO).expect_err("the project has a reason");
    assert_eq!(stopped.fault, None);
    stopped.why
}

#[test]
fn a_project_that_meets_its_conditions_gives_its_checks_and_its_config_at_the_tip() {
    let found = project(&good(), REPO).unwrap();
    assert_eq!(found.branch, "main");
    let checks: BTreeSet<&str> = found.checks.iter().map(String::as_str).collect();
    assert_eq!(checks, BTreeSet::from(["lint", "test"]));
    assert_eq!(found.config.review, Review::Council);
}

#[test]
fn a_project_with_no_required_check_says_so() {
    let fake = good();
    fake.put_branch_rules(REPO, "main", rules(&[], false));
    fake.put_file(
        REPO,
        ".dw/config.yml",
        TIP,
        &on_file("  autonomy: pr\n  review: council\n"),
    );
    assert_eq!(
        why(&fake),
        "no required check is set for the default branch"
    );
}

#[test]
fn a_project_with_no_ruleset_runs_on_the_checks_its_config_requires() {
    let fake = good();
    fake.put_branch_rules(REPO, "main", BranchRules::default());
    let checks = project(&fake, REPO).unwrap().checks;
    assert_eq!(checks, ["lint"]);
}

#[test]
fn a_ruleset_the_merging_login_can_bypass_or_that_does_not_say_is_the_reason() {
    let fake = good();
    for says in ["always", "pull_requests_only"] {
        bypass(&fake, Some(says));
        assert_eq!(
            why(&fake),
            "the ruleset main can be bypassed by the merging login"
        );
    }
    bypass(&fake, None);
    assert_eq!(
        why(&fake),
        "the ruleset main does not say whether the merging login can bypass it"
    );
}

#[test]
fn a_ruleset_that_requires_up_to_date_branches_is_the_reason() {
    let fake = good();
    fake.put_branch_rules(REPO, "main", rules(&["test"], true));
    assert_eq!(
        why(&fake),
        "a ruleset on the default branch requires branches to be up to date"
    );
}

#[test]
fn an_autonomy_other_than_pr_is_the_reason_whatever_else_the_file_says() {
    let fake = good();
    for more in [
        "  review: council\n  autonomy: merge\n",
        "  review: shadow\n  autonomy: merge\n",
        "  review: council\n  autonomy: merge\n  merge: 5\n",
    ] {
        fake.put_file(REPO, ".dw/config.yml", TIP, &on_file(more));
        assert_eq!(why(&fake), "`factory.autonomy` is not `pr`", "{more}");
    }
}

#[test]
fn a_merge_block_with_a_problem_does_not_stop_the_project() {
    let fake = good();
    fake.put_file(
        REPO,
        ".dw/config.yml",
        TIP,
        &on_file("  autonomy: pr\n  review: council\n  merge: 5\n"),
    );
    assert!(!project(&fake, REPO).unwrap().config.merge_notes.is_empty());
}

#[test]
fn a_project_with_no_ruleset_is_checked_by_the_names_its_config_requires() {
    let fake = good();
    fake.put_branch_rules(REPO, "main", BranchRules::default());
    assert_eq!(project(&fake, REPO).unwrap().checks, ["lint"]);
}

#[test]
fn what_cannot_be_read_of_the_project_is_the_reason_beside_githubs_own_error() {
    for (op, unread) in [
        (Op::DefaultBranch, "the default branch could not be read"),
        (Op::BranchTip, "the default branch's tip could not be read"),
        (
            Op::FileAt,
            "the default branch's `.dw/config.yml` could not be read",
        ),
        (
            Op::BranchRules,
            "the default branch's rules could not be read",
        ),
        (Op::Ruleset, "the rulesets could not be read"),
    ] {
        let fake = good();
        fake.fail(op, 1);
        let stopped = project(&fake, REPO).unwrap_err();
        assert_eq!(stopped.why, unread);
        assert!(stopped.fault.is_some(), "{unread}");
    }
}

#[test]
fn a_config_that_does_not_load_or_is_missing_says_what_is_wrong_with_it() {
    let fake = good();
    fake.put_file(REPO, ".dw/config.yml", TIP, "factory: 5\n");
    let stopped = project(&fake, REPO).unwrap_err();
    let said = "the .dw/config.yml on main does not load: ";
    assert!(stopped.why.starts_with(said), "{}", stopped.why);
    assert!(stopped.why.contains("factory"), "{}", stopped.why);
    assert!(stopped.why.len() > said.len(), "{}", stopped.why);
    assert_eq!(stopped.fault, None);
    let fake = good();
    fake.set_tip(REPO, "main", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    let stopped = project(&fake, REPO).unwrap_err();
    assert_eq!(stopped.why, "the .dw/config.yml on main is missing");
    assert_eq!(stopped.fault, None);
}
