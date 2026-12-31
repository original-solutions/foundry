use std::collections::BTreeSet;

use serde::Deserialize;

use super::*;

fn key(text: &str) -> IssueKey {
    text.parse().expect(text)
}

#[test]
fn is_written_as_a_number_or_a_prefix_a_dash_and_a_number() {
    for text in [
        "0",
        "123",
        "18446744073709551615",
        "ISS-123",
        "I-1",
        "A1B2C3D4E5-7",
        "ABCDEFGHIJ-18446744073709551615",
    ] {
        assert_eq!(key(text).to_string(), text);
    }
    assert_eq!(key("123"), IssueKey::from(123));
    assert_eq!(key("ISS-123"), IssueKey::new("ISS", 123).unwrap());
    assert_eq!(key("ISS-123").prefix(), Some("ISS"));
    assert_eq!(key("ISS-123").number(), 123);
    assert_eq!(key("123").prefix(), None);
}

#[test]
fn is_shown_to_a_person_with_a_hash_only_when_it_has_no_prefix() {
    assert_eq!(key("123").shown(), "#123");
    assert_eq!(format!("{:#}", key("123")), "#123");
    assert_eq!(key("ISS-123").shown(), "ISS-123");
    assert_eq!(format!("{:#}", key("ISS-123")), "ISS-123");
    assert_eq!(key("123").in_repo("acme/app"), "acme/app#123");
    assert_eq!(key("ISS-123").in_repo("acme/app"), "acme/app ISS-123");
}

#[test]
fn is_read_only_in_the_form_it_is_written_in() {
    for text in [
        "",
        "-",
        "iss-1",
        "Iss-1",
        "iSS-1",
        "ISS-01",
        "ISS-+1",
        "ISS1",
        "ISS",
        "ISS-",
        "ISS--1",
        "ISS-1-1",
        "ISS_1",
        "ISS-18446744073709551616",
        "-1",
        "+1",
        "01",
        "#1",
        "1ISS-1",
        "1-1",
        "É-1",
        "ABCDEFGHIJK-1",
        " ISS-1",
        "ISS-1 ",
        "ISS-1\n",
    ] {
        assert!(text.parse::<IssueKey>().is_err(), "{text:?}");
    }
    for prefix in ["", "iss", "1S", "ABCDEFGHIJK", "I-S"] {
        assert!(IssueKey::new(prefix, 1).is_err(), "{prefix:?}");
    }
}

#[test]
fn is_a_github_number_only_without_a_prefix() {
    assert_eq!(key("123").plain(), Some(123));
    assert_eq!(key("ISS-123").plain(), None);
    assert!(key("123") == 123);
    assert!(key("ISS-123") != 123);
}

#[test]
fn is_shown_with_a_hash_only_without_a_prefix() {
    assert_eq!(key("123").shown(), "#123");
    assert_eq!(key("ISS-123").shown(), "ISS-123");
}

#[test]
fn is_todays_number_in_json_without_a_prefix_and_a_string_with_one() {
    assert_eq!(serde_json::to_string(&key("123")).unwrap(), "123");
    assert_eq!(
        serde_json::to_string(&key("ISS-123")).unwrap(),
        "\"ISS-123\""
    );
    for text in ["0", "123", "18446744073709551615", "ISS-123"] {
        let json = serde_json::to_string(&key(text)).unwrap();
        assert_eq!(serde_json::from_str::<IssueKey>(&json).unwrap(), key(text));
        let value = serde_json::to_value(key(text)).unwrap();
        assert_eq!(
            serde_json::from_value::<IssueKey>(value).unwrap(),
            key(text)
        );
    }
    for json in [
        "\"123\"",
        "\"iss-1\"",
        "\"ISS-01\"",
        "-1",
        "1.5",
        "null",
        "[]",
    ] {
        assert!(serde_json::from_str::<IssueKey>(json).is_err(), "{json}");
    }
}

#[test]
fn sorts_and_groups_by_the_whole_key() {
    let keys = ["ISS-1", "ABC-1", "1", "10", "2", "ISS-10", "ISS-2", "1"];
    let sorted: Vec<String> = keys
        .iter()
        .map(|text| key(text))
        .collect::<BTreeSet<_>>()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        sorted,
        ["1", "2", "10", "ABC-1", "ISS-1", "ISS-2", "ISS-10"]
    );
}

#[test]
fn names_a_run_that_reads_back_the_same() {
    let id = RunId::new("Acme/Widgets", key("ISS-123"), 2).unwrap();
    assert_eq!(id.to_string(), "acme__widgets__ISS-123__2");
    assert_eq!(run("acme__widgets__ISS-123__2"), id);
    assert_eq!((id.repo(), id.attempt()), ("acme/widgets", 2));
    assert_eq!(id.issue(), key("ISS-123"));
    assert_round_trip(&id);
    for text in [
        "acme__widgets__iss-123__2",
        "acme__widgets__ISS-0123__2",
        "acme__widgets__ISS123__2",
        "acme__widgets__-123__2",
        "acme__ISS-123__2",
    ] {
        assert!(text.parse::<RunId>().is_err(), "{text}");
    }
}

#[test]
fn is_never_taken_from_the_end_of_a_repos_name() {
    for (text, repo, issue) in [
        ("acme__widgets-123__8__1", "acme/widgets-123", "8"),
        ("acme__iss-123__8__1", "acme/iss-123", "8"),
        ("acme__iss-123__ISS-8__1", "acme/iss-123", "ISS-8"),
        ("acme__a__iss-1__8__1", "acme/a__iss-1", "8"),
    ] {
        let id = run(text);
        assert_eq!((id.repo(), id.issue()), (repo, key(issue)));
        assert_eq!(id.to_string(), text);
    }
}

#[test]
fn of_a_run_is_in_its_parts_as_the_web_reads_them() {
    let parts = |text: &str| serde_json::to_value(run(text).parts()).unwrap()["issue"].clone();
    assert_eq!(parts("acme__widgets__123__2"), serde_json::json!(123));
    assert_eq!(
        parts("acme__widgets__ISS-123__2"),
        serde_json::json!("ISS-123")
    );
}

mod in_a_record_a_build_from_before_reads {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct OldWaiting {
        issue: u64,
    }

    fn waiting(issue: IssueKey) -> String {
        serde_json::to_string(&Waiting {
            issue,
            title: "t".into(),
            reason: "r".into(),
            run: None,
            high_priority: false,
            postponed: false,
            blocked_by: Vec::new(),
            blockers_read: false,
            director: None,
        })
        .unwrap()
    }

    fn old_run_id(text: &str) -> Option<(String, u64, u32)> {
        let (_, rest) = text.split_once("__")?;
        let (rest, attempt) = rest.rsplit_once("__")?;
        let (name, issue) = rest.rsplit_once("__")?;
        Some((name.into(), issue.parse().ok()?, attempt.parse().ok()?))
    }

    #[test]
    fn is_the_same_number_without_a_prefix() {
        let old: OldWaiting = serde_json::from_str(&waiting(key("123"))).unwrap();
        assert_eq!(old.issue, 123);
        assert_eq!(
            old_run_id("acme__widgets__123__2"),
            Some(("widgets".into(), 123, 2))
        );
    }

    #[test]
    fn is_refused_with_a_prefix() {
        assert!(serde_json::from_str::<OldWaiting>(&waiting(key("ISS-123"))).is_err());
        assert_eq!(old_run_id("acme__widgets__ISS-123__2"), None);
    }

    #[derive(Debug, Deserialize)]
    struct OldBlocker {
        number: u64,
    }

    #[derive(Debug, Deserialize)]
    struct OldEvent {
        issue: Option<u64>,
    }

    #[test]
    fn is_so_in_a_foreign_claim_a_blocker_and_a_director_event() {
        let claim = |issue| {
            serde_json::to_string(&ForeignClaim {
                issue,
                title: "t".into(),
                state: "building".into(),
            })
            .unwrap()
        };
        let blocker = |number| serde_json::to_string(&IssueRef { repo: None, number }).unwrap();
        let event = |issue| {
            serde_json::to_string(&DirectorEvent {
                place: Stamp::default(),
                at: "2026-12-31T00:00:00Z".into(),
                project: None,
                issue: Some(issue),
                run: None,
                event: crate::director_thread::DirectorEventKind::DraftMade,
                text: "t".into(),
                work: None,
            })
            .unwrap()
        };

        let old: OldWaiting = serde_json::from_str(&claim(key("123"))).unwrap();
        assert_eq!(old.issue, 123);
        let old: OldBlocker = serde_json::from_str(&blocker(key("123"))).unwrap();
        assert_eq!(old.number, 123);
        let old: OldEvent = serde_json::from_str(&event(key("123"))).unwrap();
        assert_eq!(old.issue, Some(123));

        assert!(serde_json::from_str::<OldWaiting>(&claim(key("ISS-123"))).is_err());
        assert!(serde_json::from_str::<OldBlocker>(&blocker(key("ISS-123"))).is_err());
        assert!(serde_json::from_str::<OldEvent>(&event(key("ISS-123"))).is_err());

        let read: ForeignClaim = serde_json::from_str(&claim(key("ISS-123"))).unwrap();
        assert_eq!(read.issue, key("ISS-123"));
        let read: IssueRef = serde_json::from_str(&blocker(key("ISS-123"))).unwrap();
        assert_eq!(read.number, key("ISS-123"));
        let read: DirectorEvent = serde_json::from_str(&event(key("ISS-123"))).unwrap();
        assert_eq!(read.issue, Some(key("ISS-123")));
    }
}
