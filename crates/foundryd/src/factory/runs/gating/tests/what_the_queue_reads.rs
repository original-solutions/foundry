use super::council::{AC, BOT, Flow, begin, begin_attempt, passed, publish};
use super::review_sessions::review_session::{Flow as Gated, result};
use super::*;
use crate::factory::config::Review;
use crate::factory::github::fake::{FakeIssue, Op, approval_history};
use crate::factory::github::read::{
    BranchRules, CheckState, CheckStatus, ChecksRule, LatestReview, MergedPull, RulesetView,
    RunPull, WorkflowRun,
};
use crate::factory::github::{FakeGitHub, Tracker};
use crate::factory::ledger::steps::{Ruled, Ruling};
use crate::factory::merged_hold::{self, Judged};
use crate::factory::queue::entry::{Answer, Asked, Facts, Mode, judge, project, read};
use crate::factory::worker::ReviewState;

const PR: u64 = 12;
const RULESET: u64 = 7;
const LINT: &str = "https://github.com/rawphp/softfac/actions/runs/1/job/1";
const TEST: &str = "https://github.com/rawphp/softfac/actions/runs/2/job/2";
const NEEDS: &str = "criterion: It works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\nreason: needs a person: a person opens the page\n";

fn config(more: &str) -> String {
    format!(
        "factory:\n  instructors: [foundry-director]\n  base: main\n  provision: []\n  gate: [cargo test]\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  gate_in_ci: true\n  required_checks: [lint, test]\n  autonomy: pr\n{more}"
    )
}

fn on_file(fake: &FakeGitHub, more: &str) {
    fake.put_file(REPO, ".dw/config.yml", BASE_TIP, &config(more));
}

fn checks(fake: &FakeGitHub, lint: CheckState) {
    let status = |name: &str, state, url: &str| CheckStatus {
        name: name.into(),
        state,
        conclusion: String::new(),
        url: Some(url.into()),
    };
    fake.put_actions_checks(
        REPO,
        HEAD,
        vec![
            status("lint", lint, LINT),
            status("test", CheckState::Passed, TEST),
        ],
    );
}

fn on_github(fake: &FakeGitHub, review: &str) {
    fake.add_repo(REPO, "main");
    fake.set_tip(REPO, "main", BASE_TIP);
    on_file(fake, &format!("  review: {review}\n"));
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
    for url in [LINT, TEST] {
        fake.put_workflow_run(
            REPO,
            url,
            WorkflowRun {
                event: "pull_request".into(),
                head_sha: HEAD.into(),
                pulls: vec![RunPull {
                    number: PR,
                    base_ref: "main".into(),
                }],
                head_branch: Some(BRANCH.into()),
                head_repo: Some(REPO.into()),
            },
        );
    }
    checks(fake, CheckState::Passed);
}

fn councilled() -> Flow {
    let mut flow = begin(Review::Council);
    assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
    on_github(&flow.rig.fake, "council");
    flow
}

fn facts(rig: &Rig, run: &RunId) -> Facts {
    let ctx = rig.ctx();
    let project = project(&*rig.fake, REPO).unwrap();
    let issue = rig.ledger.issue_events(REPO, run.issue()).unwrap();
    read(
        &*rig.fake,
        &project,
        &Asked {
            issue_open: false,
            identity: &ctx.project.identity(),
            repo: REPO,
            pr: PR,
            run,
            issue_events: &issue,
        },
    )
}

fn auto(flow: &Flow) -> Answer {
    judge(&facts(&flow.rig, &flow.run), Mode::Auto, None)
}

fn out(why: &str) -> Answer {
    Answer::Out { why: why.into() }
}

fn keys(answer: Answer) -> Vec<String> {
    match answer {
        Answer::In => vec![],
        Answer::Held { holds } => holds.into_iter().map(|hold| hold.key).collect(),
        Answer::Out { why } => panic!("out: {why}"),
    }
}

#[test]
fn a_pull_request_the_council_passed_is_in() {
    assert_eq!(auto(&councilled()), Answer::In);
}

#[test]
fn a_head_the_configured_review_did_not_pass_is_out() {
    let flow = councilled();
    on_file(&flow.rig.fake, "  review: review-gate\n");
    assert_eq!(
        auto(&flow),
        out("the project's review has not passed the head")
    );
    on_file(&flow.rig.fake, "  review: off\n");
    assert_eq!(keys(auto(&flow)), ["review-off"]);
}

#[test]
fn a_head_review_gate_passed_is_read_with_a_shadow_and_without_one() {
    let mut flow = Gated::ci();
    flow.started_with(NEEDS);
    let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
    assert_eq!(step, GateStep::Passed { pr: PR });
    flow.rig.fake.put_issue(
        REPO,
        8,
        FakeIssue {
            body: AC.into(),
            ..FakeIssue::default()
        },
    );
    publish(&mut flow.rig, HEAD);
    flow.rig.fake.mark_pr_ready(REPO, PR).unwrap();
    for review in ["review-gate", "shadow"] {
        on_github(&flow.rig.fake, review);
        let found = facts(&flow.rig, &flow.run);
        assert_eq!(judge(&found, Mode::Auto, None), Answer::In, "{review}");
    }
    on_file(&flow.rig.fake, "  review: council\n");
    assert_eq!(
        judge(&facts(&flow.rig, &flow.run), Mode::Auto, None),
        out("the project's review has not passed the head")
    );
}

#[test]
fn what_github_says_of_the_pull_request_now_puts_it_out() {
    type Change = fn(&FakeGitHub);
    let cases: Vec<(Change, &str)> = vec![
        (
            |fake| checks(fake, CheckState::Failed),
            "the required check lint failed",
        ),
        (
            |fake| checks(fake, CheckState::Pending),
            "the required check lint has not finished",
        ),
        (
            |fake| fake.fail(Op::ActionsChecks, 1),
            "the required checks could not be read",
        ),
        (
            |fake| fake.fail(Op::PullToMerge, 1),
            "the pull request could not be read",
        ),
        (
            |fake| fake.fail(Op::Issue, 1),
            "the issue could not be read",
        ),
        (
            |fake| fake.set_closed(REPO, ISSUE, true),
            "the issue is closed",
        ),
        (
            |fake| fake.fail(Op::ReviewState, 1),
            "the pull request's reviews could not be read",
        ),
        (
            |fake| {
                fake.put_review_state(
                    REPO,
                    PR,
                    crate::factory::github::read::ReviewState {
                        threads: vec![true],
                        reviews: vec![LatestReview {
                            reviewer: Some("tom".into()),
                            state: "CHANGES_REQUESTED".into(),
                        }],
                    },
                );
            },
            "a review requests changes",
        ),
    ];
    for (change, why) in cases {
        let flow = councilled();
        change(&flow.rig.fake);
        assert_eq!(auto(&flow), out(why));
    }
}

#[test]
fn the_first_read_github_fails_is_kept_beside_the_facts() {
    for op in [
        Op::ActionsChecks,
        Op::PullToMerge,
        Op::Issue,
        Op::ReviewState,
    ] {
        let flow = councilled();
        assert_eq!(facts(&flow.rig, &flow.run).fault(), None);
        flow.rig.fake.fail(op, 1);
        assert!(facts(&flow.rig, &flow.run).fault().is_some(), "{op:?}");
    }
}

#[test]
fn a_conflict_round_that_waits_puts_it_out() {
    let flow = councilled();
    flow.rig.step(&flow.run, &Step::ConflictsAsked.to_string());
    assert_eq!(
        auto(&flow),
        out("a round of feedback or a conflict is waiting")
    );
}

#[test]
fn a_head_pushed_after_the_gate_is_out() {
    let flow = councilled();
    let mut pull = flow.rig.fake.pull_request(REPO, PR).unwrap().unwrap();
    pull.head_sha = super::council::NEXT.into();
    flow.rig.fake.set_pull(REPO, pull);
    assert_eq!(auto(&flow), out("the head is not the one the gate passed"));
}

#[test]
fn the_next_pull_request_of_an_issue_an_instructor_edited_after_the_first_merged_is_in() {
    const EARLIER: u64 = 11;
    const FIRST_READY: &str = "2026-10-04T10:00:00Z";
    const MERGED: &str = "2026-10-04T11:00:00Z";
    const EDITED: &str = "2026-10-04T12:00:00Z";
    const READY_AGAIN: &str = "2026-10-04T13:00:00Z";
    let instructors = ["foundry-director".to_owned()];
    let rig = Rig::on_fake();
    rig.write(
        &run_id(1),
        Event::PrOpened {
            pr: EARLIER,
            url: format!("https://github.com/{REPO}/pull/{EARLIER}"),
        },
    );
    rig.fake.merge_at(REPO, EARLIER, "fac/8-1", MERGED);
    let mut flow = begin_attempt(rig, 2, Review::Council);
    assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
    on_github(&flow.rig.fake, "council");
    let history = |edits: &[(&str, &str)]| {
        let mut history = approval_history(FIRST_READY, "tom", edits);
        let again = approval_history(READY_AGAIN, "tom", &[]).timeline_items;
        history.timeline_items.total_count += again.total_count;
        history.timeline_items.nodes.extend(again.nodes);
        flow.rig.fake.set_history(REPO, ISSUE, history);
    };
    let merged_hold = || {
        let rig = &flow.rig;
        merged_hold::judge(&rig.ledger, &*rig.fake, REPO, ISSUE, &instructors).unwrap()
    };

    history(&[]);
    assert_eq!(
        merged_hold(),
        Judged::Held(MergedPull {
            number: EARLIER,
            merged_at: MERGED.into(),
        })
    );
    assert_eq!(auto(&flow), Answer::In);

    history(&[(EDITED, "foundry-director")]);
    assert_eq!(merged_hold(), Judged::Clear);
    assert_eq!(auto(&flow), Answer::In);
}

mod what_no_longer_waits_for_a_person {
    use super::*;
    use crate::factory::github::read::{Feedback, FeedbackKind};

    const TOLD: &str = "foundry-director";
    const READY: &str = "2026-10-04T10:00:00Z";
    const LATER: &str = "2026-10-04T12:00:00Z";

    type Change = fn(&Flow);

    fn wrote(kind: FeedbackKind, id: &str, body: &str) -> Feedback {
        Feedback {
            id: id.into(),
            author: TOLD.into(),
            kind,
            created_at: LATER.into(),
            body: body.into(),
            inline: vec![],
            inline_unread: 0,
        }
    }

    fn decision() -> Feedback {
        let body = "<!-- foundry-decision 8-1 -->\nThe finding does not stand.";
        wrote(FeedbackKind::PrComment, "pr-comment:4", body)
    }

    const CHANGES: [(&str, Change); 10] = [
        ("a person's decision", |flow| {
            flow.rig.fake.set_feedback(REPO, PR, vec![decision()]);
        }),
        (
            "an instructor's comments and review, and a decision",
            |flow| {
                let approved = FeedbackKind::Review {
                    state: "APPROVED".into(),
                };
                let written = vec![
                    wrote(FeedbackKind::PrComment, "pr-comment:1", "Looks odd."),
                    wrote(approved, "review:2", "Read it."),
                    wrote(
                        FeedbackKind::IssueComment,
                        "issue-comment:3",
                        "One more thing.",
                    ),
                    decision(),
                ];
                flow.rig.fake.set_feedback(REPO, PR, written);
            },
        ),
        ("edits of the issue after its first ready", |flow| {
            let edits = [(LATER, TOLD), ("2026-10-04T13:00:00Z", TOLD)];
            let history = approval_history(READY, "tom", &edits);
            flow.rig.fake.set_history(REPO, ISSUE, history);
        }),
        ("a history with no first ready", |flow| {
            let mut history = approval_history(READY, "tom", &[]);
            history.timeline_items.total_count = 0;
            history.timeline_items.nodes.clear();
            flow.rig.fake.set_history(REPO, ISSUE, history);
        }),
        ("a protected path", |flow| {
            let protects = "  review: council\n  merge: { protected: [src] }\n";
            on_file(&flow.rig.fake, protects);
        }),
        ("a problem in the merge block", |flow| {
            on_file(&flow.rig.fake, "  review: council\n  merge: 5\n");
        }),
        ("a criterion that needs a person", |flow| {
            let needs = r#"gate-receipt-needs-person 1 [{"criterion":"It works.","what":"a person opens the page"}]"#;
            flow.rig.step(&flow.run, needs);
        }),
        ("a receipt that cannot be read", |flow| {
            flow.rig
                .step(&flow.run, "gate-receipt-needs-person 1 not json");
        }),
        ("a finding a ruling settled", |flow| {
            let ruling = Step::RulingSaved {
                k: 1,
                comment: Some("1".into()),
                rulings: vec![Ruling {
                    id: "c1".into(),
                    ruling: Ruled::Wrong,
                    reason: "not a bug".into(),
                }],
            };
            flow.rig.step(&flow.run, &ruling.to_string());
        }),
        ("open review threads", |flow| {
            flow.rig.fake.put_review_state(
                REPO,
                PR,
                crate::factory::github::read::ReviewState {
                    threads: vec![true, false],
                    reviews: Vec::new(),
                },
            );
        }),
    ];

    #[test]
    fn each_alone_leaves_it_in() {
        for (what, change) in CHANGES {
            let flow = councilled();
            change(&flow);
            assert_eq!(auto(&flow), Answer::In, "{what}");
        }
    }

    #[test]
    fn all_together_leave_it_in_and_under_press_it_waits_only_for_the_press() {
        let flow = councilled();
        for (_, change) in CHANGES {
            change(&flow);
        }
        assert_eq!(auto(&flow), Answer::In);
        let found = facts(&flow.rig, &flow.run);
        assert_eq!(keys(judge(&found, Mode::Press, None)), ["press"]);
    }

    #[test]
    fn a_ruling_in_an_earlier_run_of_the_same_pull_request_leaves_it_in() {
        let flow = begin(Review::Council);
        CHANGES[8].1(&flow);
        let mut flow = flow.second_run(HEAD);
        assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: PR });
        on_github(&flow.rig.fake, "council");
        assert_eq!(auto(&flow), Answer::In);
    }
}

#[test]
fn the_review_threads_are_read_with_the_projects_own_app() {
    for bot in [None, Some(BOT.to_owned())] {
        let mut flow = councilled();
        flow.rig.project.bot.clone_from(&bot);
        facts(&flow.rig, &flow.run);
        let own: Vec<String> = bot.into_iter().collect();
        assert_eq!(flow.rig.fake.review_bots(), [own]);
    }
}
