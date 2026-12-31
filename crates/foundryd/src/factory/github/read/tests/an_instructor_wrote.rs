use super::*;

const READY_AT: &str = "2026-10-04T10:00:00Z";
const BEFORE: &str = "2026-10-04T09:00:00Z";
const AFTER: &str = "2026-10-04T11:00:00Z";
const LISTS: [&str; 4] = [
    "repos/rawphp/softfac/pulls/7/reviews?per_page=100",
    "repos/rawphp/softfac/pulls/7/comments?per_page=100",
    "repos/rawphp/softfac/issues/7/comments?per_page=100",
    "repos/rawphp/softfac/issues/6/comments?per_page=100",
];
const REVIEWS: usize = 0;
const INLINE: usize = 1;
const ON_THE_PR: usize = 2;
const ON_THE_ISSUE: usize = 3;

fn list_call(path: &str) -> Vec<String> {
    args(&["api", path, "--paginate"])
}

fn labelled(events: &[Value]) -> String {
    approval_reply(events, events.len(), None, &[])
}

fn never_edited() -> String {
    labelled(&[ready_on(READY_AT, "tom")])
}

fn row(login: &str) -> Value {
    row_at(login, AFTER)
}

fn row_at(login: &str, at: &str) -> Value {
    json!({"user": {"login": login}, "created_at": at, "updated_at": at, "body": "rename it"})
}

fn review(login: &str, state: &str, body: Value) -> Value {
    json!({"user": {"login": login}, "state": state, "body": body})
}

fn scripted(lists: [String; 4], history: String) -> FakeTracker {
    let fake = FakeTracker::new();
    for (path, rows) in LISTS.iter().zip(lists) {
        fake.on(list_call(path), Answer::ok(rows));
    }
    fake.on(approval_call(), Answer::ok(history));
    fake
}

fn read(fake: &FakeTracker) -> Result<InstructorWords, TrackerError> {
    instructor_wrote(fake, REPO, 6, 7, &names(&["tom", "rawphp"]))
}

fn wrote(fake: &FakeTracker) -> bool {
    match read(fake).unwrap() {
        InstructorWords::Nothing => false,
        InstructorWords::Written => true,
        InstructorWords::ReadyNotShown => panic!("the first factory:ready is not shown"),
    }
}

fn nothing_in_any_list() -> [String; 4] {
    [(); 4].map(|()| "[]".to_string())
}

fn wrote_in(list: usize, rows: &[Value]) -> bool {
    let mut lists = nothing_in_any_list();
    lists[list] = rest_reply(rows);
    wrote(&scripted(lists, never_edited()))
}

fn on_the_issue(rows: &[Value], events: &[Value], total: usize) -> InstructorWords {
    let mut lists = nothing_in_any_list();
    lists[ON_THE_ISSUE] = rest_reply(rows);
    let history = approval_reply(events, total, None, &[]);
    read(&scripted(lists, history)).unwrap()
}

fn wrote_in_the_body(last: Option<Edit>, newest_first: &[Edit], total: usize) -> bool {
    let ready = [ready_on(READY_AT, "tom")];
    let history = approval_reply_raw(&ready, 1, last, newest_first, total);
    wrote(&scripted(nothing_in_any_list(), history))
}

fn edited_by(oldest_first: &[Edit]) -> bool {
    let last = oldest_first.last().copied();
    wrote_in_the_body(last, &newest_first(oldest_first), oldest_first.len())
}

#[test]
fn a_pull_request_and_an_issue_nobody_wrote_on_are_clean_after_every_list_is_read() {
    let fake = scripted(nothing_in_any_list(), never_edited());
    assert_eq!(read(&fake).unwrap(), InstructorWords::Nothing);
    let mut calls: Vec<Vec<String>> = LISTS.iter().map(|path| list_call(path)).collect();
    calls.push(approval_call());
    assert_eq!(fake.calls(), calls);
}

#[test]
fn an_instructors_comment_holds_wherever_it_is_and_on_the_pull_request_at_any_time() {
    for list in [INLINE, ON_THE_PR, ON_THE_ISSUE] {
        assert!(wrote_in(list, &[row("tom")]), "{list}");
        assert!(wrote_in(list, &[row("RawPHP")]), "{list}");
    }
    for list in [INLINE, ON_THE_PR] {
        assert!(wrote_in(list, &[row_at("tom", BEFORE)]), "{list}");
    }
}

#[test]
fn a_comment_on_the_issue_holds_from_the_second_it_was_first_set_to_ready() {
    assert!(!wrote_in(ON_THE_ISSUE, &[row_at("tom", BEFORE)]));
    assert!(wrote_in(ON_THE_ISSUE, &[row_at("tom", READY_AT)]));
    let undated = json!({"user": {"login": "tom"}, "body": "rename it"});
    assert!(wrote_in(ON_THE_ISSUE, &[undated]));
}

#[test]
fn setting_the_issue_to_ready_again_hides_nothing_written_since_the_first_time() {
    let mut events = vec![
        ready_on(READY_AT, "tom"),
        ready_off("2026-10-04T10:30:00Z", bot("foundry")),
        ready_on("2026-10-04T12:00:00Z", "tom"),
    ];
    let between = [row_at("tom", AFTER)];
    for _ in 0..2 {
        let said = on_the_issue(&between, &events, events.len());
        assert_eq!(said, InstructorWords::Written);
        let early = on_the_issue(&[row_at("tom", BEFORE)], &events, events.len());
        assert_eq!(early, InstructorWords::Nothing);
        events.reverse();
    }
}

#[test]
fn an_issue_whose_first_ready_github_does_not_show_is_never_a_clean_answer() {
    let other = label_event("LabeledEvent", READY_AT, "tom", "bug");
    for events in [
        vec![],
        vec![other.clone()],
        vec![ready_off(READY_AT, "tom")],
        vec![rename_event(BEFORE, "stranger")],
    ] {
        let said = on_the_issue(&[], &events, events.len());
        assert_eq!(said, InstructorWords::ReadyNotShown, "{events:?}");
    }
    let ready = ready_on(READY_AT, "tom");
    let hidden = on_the_issue(&[], std::slice::from_ref(&ready), 2);
    assert_eq!(hidden, InstructorWords::ReadyNotShown);
    let mut events = vec![ready];
    events.resize(HISTORY_PAGE - 1, other.clone());
    let whole = on_the_issue(&[], &events, HISTORY_PAGE - 1);
    assert_eq!(whole, InstructorWords::Nothing);
    events.push(other);
    let full = on_the_issue(&[], &events, HISTORY_PAGE);
    assert_eq!(full, InstructorWords::ReadyNotShown);
}

#[test]
fn a_comment_edited_after_it_was_written_holds_by_its_author_whoever_edited_it() {
    let mut edited = row("tom");
    edited["updated_at"] = json!(AFTER);
    edited["body"] = json!("do not merge");
    for list in [INLINE, ON_THE_PR, ON_THE_ISSUE] {
        assert!(wrote_in(list, &[edited.clone()]), "{list}");
    }
}

#[test]
fn an_instructors_comment_that_carries_a_factory_marker_holds() {
    let mut marked = row("tom");
    marked["body"] = json!(format!("fine\n\n{MARKER}"));
    for list in [INLINE, ON_THE_PR, ON_THE_ISSUE] {
        assert!(wrote_in(list, &[marked.clone()]), "{list}");
    }
    let marked = review("tom", "COMMENTED", json!(format!("fine\n\n{MARKER}")));
    assert!(wrote_in(REVIEWS, &[marked]));
}

#[test]
fn what_the_app_an_outsider_or_a_deleted_account_wrote_holds_nothing() {
    let deleted = json!({"user": null, "body": "gone", "state": "COMMENTED"});
    for list in [REVIEWS, INLINE, ON_THE_PR, ON_THE_ISSUE] {
        let mut by_others = vec![row("foundry[bot]"), row("tom[bot]"), row("stranger")];
        by_others.push(deleted.clone());
        assert!(!wrote_in(list, &by_others), "{list}");
    }
    let requested = review("foundry[bot]", "CHANGES_REQUESTED", json!("no"));
    assert!(!wrote_in(REVIEWS, &[requested]));
}

#[test]
fn an_instructors_review_holds_in_every_state_but_an_approval_that_says_nothing() {
    for bare in [json!(""), json!("  \n"), Value::Null] {
        assert!(!wrote_in(REVIEWS, &[review("tom", "APPROVED", bare)]));
    }
    assert!(wrote_in(
        REVIEWS,
        &[review("tom", "APPROVED", json!("LGTM"))]
    ));
    for state in ["CHANGES_REQUESTED", "COMMENTED", "DISMISSED", "PENDING"] {
        for body in [json!(""), json!("rename it")] {
            assert!(wrote_in(REVIEWS, &[review("tom", state, body)]), "{state}");
        }
    }
    let stateless = json!({"user": {"login": "tom"}, "body": ""});
    assert!(wrote_in(REVIEWS, &[stateless]));
}

#[test]
fn an_approval_that_says_nothing_holds_with_an_inline_comment_of_an_instructors() {
    let bare = rest_reply(&[review("tom", "APPROVED", json!(""))]);
    let inline = |login: &str| rest_reply(&[row(login)]);
    let empty = || "[]".to_string();
    let with = |inline: String| {
        let lists = [bare.clone(), inline, empty(), empty()];
        wrote(&scripted(lists, never_edited()))
    };
    assert!(with(inline("tom")));
    assert!(!with(inline("stranger")));
}

#[test]
fn a_comment_on_a_later_page_holds() {
    for list in [REVIEWS, INLINE, ON_THE_PR, ON_THE_ISSUE] {
        let first = rest_reply(&[row("stranger")]);
        let second = rest_reply(&[review("tom", "COMMENTED", json!("rename it"))]);
        let mut lists = nothing_in_any_list();
        lists[list] = format!("{first}{second}");
        assert!(wrote(&scripted(lists, never_edited())), "{list}");
    }
}

#[test]
fn an_issue_comment_written_before_the_issue_was_ready_and_edited_after_it_holds() {
    let mut edited = row("tom");
    edited["created_at"] = json!("2020-01-01T00:00:00Z");
    edited["updated_at"] = json!(AFTER);
    assert!(wrote_in(ON_THE_ISSUE, &[edited]));
}

#[test]
fn a_body_an_instructor_edited_since_the_issue_was_ready_holds_whoever_wrote_it_or_edited_it_last()
{
    let created = e(CREATED, "stranger");
    let ours = e(AFTER, "tom");
    let app = e("2026-10-04T11:30:00Z", bot("foundry"));
    assert!(edited_by(&[created, ours]));
    assert!(edited_by(&[created, ours, app]));
    assert!(edited_by(&[created, e(READY_AT, "tom")]));
}

#[test]
fn a_body_edited_before_the_issue_was_ready_or_by_others_since_holds_nothing() {
    let created = e(CREATED, "tom");
    assert!(!edited_by(&[created]));
    assert!(!edited_by(&[created, e(BEFORE, "tom")]));
    assert!(!edited_by(&[created, e(AFTER, "stranger")]));
    assert!(!edited_by(&[created, e(AFTER, bot("tom"))]));
}

#[test]
fn a_body_whose_edits_since_the_issue_was_ready_cannot_all_be_read_holds() {
    let stranger = e(AFTER, "stranger");
    let early = e(BEFORE, "stranger");
    assert!(wrote_in_the_body(Some(stranger), &[stranger], 2));
    assert!(!wrote_in_the_body(Some(stranger), &[stranger, early], 3));
    assert!(wrote_in_the_body(Some(stranger), &[], 0));
    let stale = e("2026-10-04T11:30:00Z", "stranger");
    assert!(wrote_in_the_body(Some(stale), &[stranger, early], 2));
    assert!(edited_by(&[e(CREATED, "tom"), e(AFTER, NOBODY)]));
}

#[test]
fn a_title_an_instructor_renamed_since_the_issue_was_ready_holds() {
    let renamed = |at: &str, who: Who<'static>| {
        let mut events = [ready_on(READY_AT, "tom"), rename_event(at, who)];
        events.sort_by_key(|event| event["createdAt"].to_string());
        wrote(&scripted(nothing_in_any_list(), labelled(&events)))
    };
    assert!(renamed(AFTER, "tom".into()));
    assert!(renamed(READY_AT, "RawPHP".into()));
    assert!(renamed(AFTER, NOBODY));
    assert!(!renamed(BEFORE, "tom".into()));
    assert!(!renamed(AFTER, "stranger".into()));
    assert!(!renamed(AFTER, bot("tom")));
}

#[test]
fn a_list_or_a_history_that_cannot_be_read_is_an_error_and_never_a_clean_answer() {
    for missing in 0..=LISTS.len() {
        let fake = FakeTracker::new();
        for (at, path) in LISTS.iter().enumerate() {
            if at != missing {
                fake.on(list_call(path), Answer::ok("[]"));
            }
        }
        if missing != LISTS.len() {
            fake.on(approval_call(), Answer::ok(never_edited()));
        }
        read(&fake).unwrap_err();
    }
    let mut lists = nothing_in_any_list();
    lists[ON_THE_ISSUE] = rest_reply(&[row_at("tom", "yesterday")]);
    read(&scripted(lists, never_edited())).unwrap_err();
}
