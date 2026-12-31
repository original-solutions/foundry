use super::*;

const HEAD: &str = "6dcb09b5b57875f334f61aebed695e2e4193db5e";

fn rules_call() -> Vec<String> {
    args(&[
        "api",
        "repos/rawphp/softfac/rules/branches/release%2F2.0?per_page=100",
        "--paginate",
    ])
}

fn status_checks(id: u64, contexts: &[&str], strict: bool) -> Value {
    json!({
        "type": "required_status_checks",
        "ruleset_source_type": "Repository",
        "ruleset_source": REPO,
        "ruleset_id": id,
        "parameters": {
            "strict_required_status_checks_policy": strict,
            "do_not_enforce_on_create": false,
            "required_status_checks": contexts
                .iter()
                .map(|context| json!({"context": context, "integration_id": ACTIONS_APP_ID}))
                .collect::<Vec<_>>(),
        },
    })
}

fn other_rule(id: u64) -> Value {
    json!({
        "type": "deletion",
        "ruleset_source_type": "Organization",
        "ruleset_source": "rawphp",
        "ruleset_id": id,
    })
}

#[test]
fn branch_rules_gives_each_status_check_rule_and_every_ruleset_on_every_page() {
    let fake = FakeTracker::new();
    fake.on(
        rules_call(),
        Answer::ok(format!(
            "{}\n{}",
            json!([other_rule(9), status_checks(42, &["gate", "web"], true)]),
            json!([other_rule(42), status_checks(43, &[], false)]),
        )),
    );
    let got = branch_rules(&fake, REPO, "release/2.0").unwrap();
    assert_eq!(
        got,
        BranchRules {
            rulesets: vec![9, 42, 43],
            checks: vec![
                ChecksRule {
                    ruleset: 42,
                    contexts: names(&["gate", "web"]),
                    strict: true,
                },
                ChecksRule {
                    ruleset: 43,
                    contexts: vec![],
                    strict: false,
                },
            ],
        }
    );
    assert_eq!(fake.calls(), vec![rules_call()]);
}

#[test]
fn a_branch_with_no_rules_has_none_and_an_unreadable_rule_is_an_error() {
    let none = FakeTracker::answering([Answer::ok("[]")]);
    assert_eq!(
        branch_rules(&none, REPO, "main").unwrap(),
        BranchRules::default()
    );
    for bad in [
        json!([{"type": "required_status_checks", "ruleset_id": 1}]),
        json!([{"type": "deletion"}]),
        json!({"message": "x"}),
    ] {
        let fake = FakeTracker::answering([Answer::ok(bad.to_string())]);
        let error = branch_rules(&fake, REPO, "main").unwrap_err();
        assert!(is_parse(&error), "{bad}: {error}");
    }
    let fake = FakeTracker::answering([]);
    branch_rules(&fake, REPO, "a//b").unwrap_err();
    assert_eq!(fake.calls(), Vec::<Vec<String>>::new());
}

#[test]
fn a_private_repo_whose_plan_has_no_rulesets_has_no_rules_and_any_other_refusal_is_an_error() {
    for stderr in [
        "gh: Upgrade to GitHub Pro or make this repository public to enable this feature. (HTTP 403)",
        "gh: Upgrade to GitHub Team or make this repository public to enable this feature. (HTTP 403)\n",
    ] {
        let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
        assert_eq!(
            branch_rules(&fake, REPO, "main").unwrap(),
            BranchRules::default(),
            "{stderr}"
        );
    }
    for stderr in [
        "gh: Resource not accessible by integration (HTTP 403)",
        "gh: Upgrade to GitHub Pro to see this. (HTTP 403)",
        "gh: Upgrade to GitHub Pro or make this repository public to enable this feature. (HTTP 500)",
        "gh: API rate limit exceeded (HTTP 403)",
        "gh: Not Found (HTTP 404)",
    ] {
        let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
        assert!(branch_rules(&fake, REPO, "main").is_err(), "{stderr}");
    }
}

#[test]
fn a_ruleset_gives_its_name_and_whether_the_login_can_bypass_it() {
    let recorded = json!({
        "id": 42,
        "name": "main is protected",
        "target": "branch",
        "source_type": "Repository",
        "source": REPO,
        "enforcement": "active",
        "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
        "rules": [{"type": "deletion"}],
        "current_user_can_bypass": "never",
    });
    let mut silent = recorded.clone();
    silent
        .as_object_mut()
        .unwrap()
        .remove("current_user_can_bypass");
    for (reply, bypass) in [(recorded, Some("never")), (silent, None)] {
        let fake = FakeTracker::answering([Answer::ok(reply.to_string())]);
        assert_eq!(
            ruleset(&fake, REPO, 42).unwrap(),
            RulesetView {
                name: "main is protected".into(),
                current_user_can_bypass: bypass.map(str::to_owned),
            }
        );
        assert_eq!(
            fake.calls(),
            vec![args(&["api", "repos/rawphp/softfac/rulesets/42"])]
        );
    }
}

fn pull(mergeable: Value) -> Value {
    json!({
        "number": 7,
        "state": "open",
        "draft": false,
        "merged": false,
        "merged_by": null,
        "merge_commit_sha": "e5bd3914e2e596debea16f433f57875b5b90bcd6",
        "mergeable": mergeable,
        "mergeable_state": "clean",
        "user": {"login": "octo-factory[bot]", "id": 1, "type": "Bot"},
        "head": {"ref": "fac/7-1", "sha": HEAD, "repo": {"full_name": REPO}},
        "base": {"ref": "main", "sha": BASE_SHA, "repo": {"full_name": REPO}},
    })
}

#[test]
fn a_pull_to_merge_gives_what_the_merge_rule_asks_of_it() {
    for (reported, mergeable) in [
        (json!(true), Mergeable::Mergeable),
        (json!(false), Mergeable::Conflicting),
        (Value::Null, Mergeable::Unknown),
    ] {
        let fake = FakeTracker::answering([Answer::ok(pull(reported).to_string())]);
        assert_eq!(
            pull_to_merge(&fake, REPO, 7).unwrap(),
            PullToMerge {
                author: Some(Actor {
                    typename: Some("Bot".into()),
                    login: "octo-factory[bot]".into(),
                }),
                open: true,
                draft: false,
                merged: false,
                merged_by: None,
                merge_commit_sha: Some("e5bd3914e2e596debea16f433f57875b5b90bcd6".into()),
                head_sha: HEAD.into(),
                head_repo: Some(REPO.into()),
                base_ref: "main".into(),
                mergeable,
            }
        );
        assert_eq!(
            fake.calls(),
            vec![args(&["api", "repos/rawphp/softfac/pulls/7"])]
        );
    }
}

#[test]
fn a_merged_pull_says_who_merged_it_and_a_deleted_fork_and_author_are_none() {
    let mut merged = pull(Value::Null);
    merged["state"] = json!("closed");
    merged["merged"] = json!(true);
    merged["merged_by"] = json!({"login": "alice", "type": "User"});
    merged["user"] = Value::Null;
    merged["head"]["repo"] = Value::Null;
    let fake = FakeTracker::answering([Answer::ok(merged.to_string())]);
    let got = pull_to_merge(&fake, REPO, 7).unwrap();
    assert!(got.merged && !got.open);
    assert_eq!(
        got.merged_by,
        Some(Actor {
            typename: Some("User".into()),
            login: "alice".into(),
        })
    );
    assert_eq!((got.author, got.head_repo), (None, None));
}

#[test]
fn a_checks_workflow_run_gives_its_event_head_and_pull_requests() {
    const LINK: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/501";
    let fake = FakeTracker::new();
    let call = args(&["api", "repos/rawphp/softfac/actions/runs/77"]);
    fake.on(
        call.clone(),
        Answer::ok(
            json!({
                "id": 77,
                "event": "pull_request",
                "status": "completed",
                "head_sha": HEAD,
                "head_branch": "fac/7-1",
                "head_repository": {"id": 1, "full_name": REPO},
                "pull_requests": [{
                    "id": 5,
                    "number": 7,
                    "head": {"ref": "fac/7-1", "sha": HEAD},
                    "base": {"ref": "main", "sha": BASE_SHA},
                }],
            })
            .to_string(),
        ),
    );
    assert_eq!(
        workflow_run(&fake, REPO, LINK).unwrap(),
        WorkflowRun {
            event: "pull_request".into(),
            head_sha: HEAD.into(),
            head_branch: Some("fac/7-1".into()),
            head_repo: Some(REPO.into()),
            pulls: vec![RunPull {
                number: 7,
                base_ref: "main".into(),
            }],
        }
    );
    assert_eq!(fake.calls(), vec![call]);
    for elsewhere in [
        "https://github.com/rawphp/other/actions/runs/77/job/501",
        "https://example.com/rawphp/softfac/actions/runs/77/job/501",
        "https://github.com/rawphp/softfac/runs/77",
    ] {
        let none = FakeTracker::answering([]);
        workflow_run(&none, REPO, elsewhere).unwrap_err();
        assert_eq!(none.calls(), Vec::<Vec<String>>::new());
    }
}

fn head_answer(pull: Value) -> FakeTracker {
    let fake = FakeTracker::new();
    fake.on(
        issue_query_args(REPO, PULL_HEAD_QUERY, 7).unwrap(),
        Answer::ok(json!({"data": {"repository": {"pullRequest": pull}}}).to_string()),
    );
    fake
}

#[test]
fn a_pull_requests_head_says_whether_it_was_retargeted_or_shares_its_branch() {
    let head = |moved: Value, pulls: Value| {
        let fake = head_answer(json!({
            "headRefName": "fac/7-1",
            "timelineItems": {"nodes": moved},
            "headRef": {"associatedPullRequests": {"nodes": pulls}},
        }));
        pull_head(&fake, REPO, 7).unwrap()
    };
    let moved = json!([{"__typename": "BaseRefChangedEvent"}]);
    for (moved, pulls, retargeted, shared) in [
        (json!([]), json!([{"number": 7}]), false, false),
        (moved, json!([{"number": 7}]), true, false),
        (
            json!([]),
            json!([{"number": 7}, {"number": 9}]),
            false,
            true,
        ),
    ] {
        let expected = PullHead {
            branch: "fac/7-1".into(),
            retargeted,
            shared,
            gone: false,
        };
        assert_eq!(head(moved, pulls), expected);
    }
}

#[test]
fn a_pull_request_whose_branch_was_deleted_says_so_and_a_missing_one_is_an_error() {
    let deleted =
        json!({"headRefName": "fac/7-1", "timelineItems": {"nodes": []}, "headRef": null});
    let expected = PullHead {
        branch: "fac/7-1".into(),
        retargeted: false,
        shared: false,
        gone: true,
    };
    assert_eq!(pull_head(&head_answer(deleted), REPO, 7).unwrap(), expected);
    pull_head(&head_answer(Value::Null), REPO, 7).unwrap_err();
}

fn state_call(query: &str, after: Option<&str>) -> Vec<String> {
    let mut call = issue_query_args(REPO, query, 7).unwrap();
    if let Some(after) = after {
        call.push("-f".into());
        call.push(format!("after={after}"));
    }
    call
}

fn state_page(list: &str, nodes: Value, next: Option<&str>) -> Answer {
    Answer::ok(
        json!({"data": {"repository": {"pullRequest": {(list): {
            "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
            "nodes": nodes,
        }}}}})
        .to_string(),
    )
}

fn threads(resolved: &[bool], next: Option<&str>) -> Answer {
    let nodes: Vec<Value> = resolved.iter().map(|r| json!({"isResolved": r})).collect();
    state_page("reviewThreads", json!(nodes), next)
}

fn reviews(states: &[(&str, &str)], next: Option<&str>) -> Answer {
    let nodes: Vec<Value> = states
        .iter()
        .map(|(login, state)| json!({"state": state, "author": {"login": login}}))
        .collect();
    state_page("latestOpinionatedReviews", json!(nodes), next)
}

#[test]
fn the_review_state_counts_threads_on_every_page_and_names_each_latest_review() {
    let fake = FakeTracker::new();
    fake.on(
        state_call(THREADS_QUERY, None),
        threads(&[true, false], Some("c1")),
    );
    fake.on(
        state_call(THREADS_QUERY, Some("c1")),
        threads(&[false, true], None),
    );
    fake.on(
        state_call(LATEST_REVIEWS_QUERY, None),
        reviews(&[("alice", "APPROVED")], Some("r1")),
    );
    fake.on(
        state_call(LATEST_REVIEWS_QUERY, Some("r1")),
        reviews(&[("bob", "CHANGES_REQUESTED")], None),
    );
    let got = review_state(&fake, REPO, 7, &[]).unwrap();
    assert_eq!(got.threads, vec![true, false, false, true]);
    assert_eq!(got.unresolved_threads(), 2);
    assert_eq!(
        got.reviews,
        vec![
            LatestReview {
                reviewer: Some("alice".into()),
                state: "APPROVED".into(),
            },
            LatestReview {
                reviewer: Some("bob".into()),
                state: "CHANGES_REQUESTED".into(),
            },
        ]
    );
    assert_eq!(got.changes_requested(), 1);
    assert_eq!(fake.calls().len(), 4);
}

#[test]
fn a_review_state_cut_short_is_an_error_never_a_clean_one() {
    let gone = json!({"data": {"repository": {"pullRequest": null}}}).to_string();
    let stuck_page = || threads(&[true], Some("c1"));
    let no_cursor = json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
        "pageInfo": {"hasNextPage": true, "endCursor": null}, "nodes": [],
    }}}}})
    .to_string();
    for answers in [
        vec![Answer::ok(gone)],
        vec![stuck_page(), stuck_page()],
        vec![Answer::ok(no_cursor)],
        vec![threads(&[true], Some("c1")), Answer::fail(1, "boom")],
        vec![threads(&[true], None), Answer::fail(1, "boom")],
    ] {
        let fake = FakeTracker::answering(answers);
        review_state(&fake, REPO, 7, &[]).unwrap_err();
    }
}

mod review_gate_threads {
    use super::*;

    const EPOCH: &str = "4f305767081b242b7f0f311d77fb88ebdb3282eb";
    const APP: &str = "foundry-by-original-solutions";

    fn own_bots() -> Vec<String> {
        vec![format!("{APP}[bot]")]
    }

    fn finding(severity: &str, more: &[&str]) -> String {
        let mut parts = vec![
            format!("<!-- review-gate-v2:finding {EPOCH} f1 -->"),
            format!("**The warning repeats on every pass** · {severity}"),
            "Scenario: GitHub keeps refusing the delete.".to_owned(),
            "Fix: Warn only when the text changes.".to_owned(),
        ];
        parts.extend(more.iter().map(|part| (*part).to_owned()));
        parts.join("\n\n")
    }

    fn marked(marker: &str) -> String {
        format!("{marker}\n\n**A title** · nit\n\nScenario: x")
    }

    fn comments(total: u64, typename: &str, body: &str) -> Value {
        by(total, &json!({"__typename": typename, "login": APP}), body)
    }

    fn by(total: u64, author: &Value, body: &str) -> Value {
        json!({"totalCount": total, "nodes": [{"body": body, "author": author}]})
    }

    fn open(comments: Value) -> Value {
        json!({"isResolved": false, "comments": comments})
    }

    fn bot(body: &str) -> Value {
        open(comments(1, "Bot", body))
    }

    fn read(nodes: Vec<Value>) -> ReviewState {
        read_with(nodes, &own_bots())
    }

    fn read_with(nodes: Vec<Value>, bots: &[String]) -> ReviewState {
        let fake = FakeTracker::new();
        fake.on(
            state_call(THREADS_QUERY, None),
            state_page("reviewThreads", json!(nodes), None),
        );
        fake.on(state_call(LATEST_REVIEWS_QUERY, None), reviews(&[], None));
        review_state(&fake, REPO, 7, bots).unwrap()
    }

    fn assert_blocks(node: Value) {
        let got = read(vec![node.clone()]);
        assert_eq!(got.threads, [false], "{node}");
        assert_eq!(got.unresolved_threads(), 1, "{node}");
    }

    fn assert_does_not_block(node: Value) {
        let got = read(vec![node.clone()]);
        assert_eq!(got.threads, [true], "{node}");
        assert_eq!(got.unresolved_threads(), 0, "{node}");
    }

    #[test]
    fn the_query_asks_for_the_first_comment_its_author_and_how_many_there_are() {
        assert!(THREADS_QUERY.contains(
                    "nodes { isResolved comments(first: 1) { totalCount nodes { body author { __typename login } } } }"
                ));
    }

    #[test]
    fn nit_fixed_and_settled_findings_leave_no_unresolved_thread() {
        let got = read(vec![
            bot(&finding("nit", &[])),
            bot(&finding("action", &["fixed in 4f30576"])),
            bot(&finding("blocker", &["settled: the caller checks it"])),
        ]);
        assert_eq!(got.threads, [true, true, true]);
        assert_eq!(got.unresolved_threads(), 0);
    }

    #[test]
    fn a_fix_or_a_settlement_counts_in_any_paragraph_after_the_title() {
        for paragraph in [
            "fixed in 4f30576",
            &format!("fixed in {EPOCH}"),
            "  fixed in 4f30576  ",
            "settled:",
            "settled: a person said so\non the pull request",
        ] {
            for severity in ["action", "blocker"] {
                assert_does_not_block(bot(&finding(severity, &[paragraph])));
                assert_does_not_block(bot(&finding(severity, &[paragraph, "Also: a"])));
            }
        }
    }

    #[test]
    fn space_around_the_marker_and_the_title_does_not_matter() {
        let marker = format!("<!-- review-gate-v2:finding {EPOCH} f1 -->");
        for body in [
            format!("\n\n  {marker}  \n\n\n\n**A title** · nit  \n\nScenario: x"),
            format!("{marker}\n**A title** · nit\n\nScenario: x"),
            finding("nit", &[]).replace('\n', "\r\n"),
            finding("action", &["fixed in 4f30576"]).replace('\n', "\r\n"),
        ] {
            assert_does_not_block(bot(&body));
        }
    }

    #[test]
    fn a_thread_that_is_no_review_gate_finding_blocks() {
        for body in [
            "",
            "Please rename this · nit",
            "Please rename this\n\nA title · nit\n\nfixed in 4f30576",
            "settled: we talked about it",
        ] {
            assert_blocks(bot(body));
            assert_blocks(open(comments(1, "User", body)));
        }
    }

    #[test]
    fn an_open_action_or_blocker_blocks() {
        for severity in ["action", "blocker"] {
            for more in [
                &[][..],
                &["fixed in 4f3057"],
                &["fixed in 4F30576"],
                &["fixed in main123"],
                &[&format!("fixed in {EPOCH}0")],
                &["fixed in 4f30576 or so"],
                &["It was fixed in 4f30576"],
                &["Not settled: ask again"],
                &["Another line · nit"],
            ] {
                assert_blocks(bot(&finding(severity, more)));
            }
            assert_blocks(bot(
                &finding(severity, &["Also · nit"]).replace('\n', "\r\n")
            ));
        }
    }

    #[test]
    fn a_title_that_reads_as_a_fix_or_a_settlement_blocks() {
        for title in ["fixed in 4f30576", "settled: **A title** · action"] {
            let marker = format!("<!-- review-gate-v2:finding {EPOCH} f1 -->");
            assert_blocks(bot(&format!("{marker}\n\n{title}\n\nScenario: x")));
        }
    }

    #[test]
    fn a_marker_that_is_not_exact_or_not_first_blocks() {
        for marker in [
            String::new(),
            "<!-- review-gate-v2:finding -->".to_owned(),
            format!("<!-- review-gate-v2:finding {EPOCH} -->"),
            format!("<!-- review-gate-v2:finding {EPOCH}  -->"),
            format!("<!-- review-gate-v2:finding {EPOCH} f1 f2 -->"),
            format!("<!-- review-gate-v2:finding {EPOCH} f\t1 -->"),
            format!("<!-- review-gate-v2:finding {EPOCH} f>1 -->"),
            format!("<!-- review-gate-v2:finding {} f1 -->", &EPOCH[1..]),
            format!("<!-- review-gate-v2:finding {EPOCH}0 f1 -->"),
            format!(
                "<!-- review-gate-v2:finding {} f1 -->",
                EPOCH.to_uppercase()
            ),
            format!("<!-- review-gate-v2:finding g{} f1 -->", &EPOCH[1..]),
            format!("<!-- review-gate-v2:state {EPOCH} f1 -->"),
            format!("<!-- review-gate-v2:finding {EPOCH} f1 --> and more"),
            format!("> <!-- review-gate-v2:finding {EPOCH} f1 -->"),
            format!("Look:\n\n<!-- review-gate-v2:finding {EPOCH} f1 -->"),
        ] {
            assert_blocks(bot(&marked(&marker)));
        }
        assert_blocks(bot(&format!("<!-- review-gate-v2:finding {EPOCH} f1 -->")));
    }

    fn passing_bodies() -> [String; 3] {
        [
            finding("nit", &[]),
            finding("action", &["fixed in 4f30576"]),
            finding("action", &["settled: known"]),
        ]
    }

    #[test]
    fn a_reply_blocks() {
        for body in passing_bodies() {
            for total in [0, 2, 3] {
                assert_blocks(open(comments(total, "Bot", &body)));
            }
        }
    }

    #[test]
    fn a_finding_whose_author_is_not_a_bot_blocks() {
        for body in passing_bodies() {
            for typename in ["User", "Mannequin", "Organization", "bot", ""] {
                assert_blocks(open(comments(1, typename, &body)));
            }
            for author in [Value::Null, json!({}), json!({"login": APP}), json!("Bot")] {
                assert_blocks(open(
                    json!({"totalCount": 1, "nodes": [{"body": body, "author": author}]}),
                ));
            }
            assert_blocks(open(json!({"totalCount": 1, "nodes": [{"body": body}]})));
        }
    }

    #[test]
    fn a_finding_by_another_bot_blocks() {
        for body in passing_bodies() {
            for login in [
                "github-actions".to_owned(),
                "copilot-pull-request-reviewer".to_owned(),
                "review-gate".to_owned(),
                format!("{APP}-2"),
                format!("not-{APP}"),
                APP[1..].to_owned(),
                "[bot]".to_owned(),
                String::new(),
            ] {
                let author = json!({"__typename": "Bot", "login": login});
                assert_blocks(open(by(1, &author, &body)));
            }
            for author in [
                json!({"__typename": "Bot"}),
                json!({"__typename": "Bot", "login": null}),
                json!({"__typename": "Bot", "login": 7}),
            ] {
                assert_blocks(open(by(1, &author, &body)));
            }
        }
    }

    #[test]
    fn a_finding_blocks_when_the_projects_app_is_not_known() {
        for body in passing_bodies() {
            for bots in [vec![], vec![String::new()], vec!["[bot]".to_owned()]] {
                let got = read_with(vec![bot(&body)], &bots);
                assert_eq!(got.threads, [false], "{bots:?}");
            }
        }
    }

    #[test]
    fn a_finding_by_any_of_the_projects_apps_does_not_block() {
        let bots = ["other[bot]".to_owned(), format!("{APP}[bot]")];
        for body in passing_bodies() {
            for login in [APP.to_owned(), APP.to_uppercase(), format!("{APP}[bot]")] {
                let author = json!({"__typename": "Bot", "login": login});
                let got = read_with(vec![open(by(1, &author, &body))], &bots);
                assert_eq!(got.threads, [true], "{login}");
            }
        }
    }

    #[test]
    fn comments_that_are_missing_empty_or_malformed_block_and_the_rest_is_still_read() {
        let author = json!({"__typename": "Bot", "login": APP});
        let node = json!({"body": finding("nit", &[]), "author": author});
        for broken in [
            Value::Null,
            json!({}),
            json!([]),
            json!("one"),
            json!({"totalCount": 1}),
            json!({"totalCount": 1, "nodes": []}),
            json!({"totalCount": 1, "nodes": null}),
            json!({"totalCount": 1, "nodes": [null]}),
            json!({"totalCount": 1, "nodes": [{"author": author}]}),
            json!({"totalCount": 1, "nodes": [{"body": null, "author": author}]}),
            json!({"nodes": [node]}),
            json!({"totalCount": null, "nodes": [node]}),
            json!({"totalCount": "1", "nodes": [node]}),
        ] {
            assert_blocks(open(broken.clone()));
            let resolved = json!({"isResolved": true, "comments": broken});
            assert_eq!(read(vec![resolved]).threads, [true]);
        }
        assert_blocks(json!({"isResolved": false}));
    }

    #[test]
    fn one_blocking_thread_among_passing_ones_still_counts() {
        let got = read(vec![
            bot(&finding("nit", &[])),
            bot(&finding("action", &[])),
            open(comments(1, "User", "Why?")),
            json!({"isResolved": true, "comments": comments(4, "User", "Done")}),
        ]);
        assert_eq!(got.threads, [true, false, false, true]);
        assert_eq!(got.unresolved_threads(), 2);
    }
}
