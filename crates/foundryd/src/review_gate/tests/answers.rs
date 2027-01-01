use serde_json::{Value, json};

use super::super::answer::{checker_answer, persona_answer};
use super::super::finding::{Severity, State, known, number};
use super::super::mark::Mark;
use super::{earlier, new, site};

fn mark() -> Mark {
    Mark::draw_from(&[], || "k7".to_owned())
}

fn told(answer: &Value) -> String {
    format!("Here is what I saw.\n<answer-k7>\n{answer}\n</answer-k7>\n")
}

fn one() -> Value {
    json!({"title": "t", "scenario": "s", "severity": "action", "fix": "f",
           "sites": ["src/a.rs:3", "src/a.rs:8-9"], "evidence": "e", "ruled_out": "r"})
}

fn with(field: &str, value: Value) -> Value {
    let mut finding = one();
    finding[field] = value;
    json!({"findings": [finding]})
}

#[test]
fn a_whole_answer_is_read() {
    let read = persona_answer(&mark(), &told(&json!({"findings": [one()]}))).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].severity, Severity::Action);
    assert_eq!(read[0].sites, [site("src/a.rs:3"), site("src/a.rs:8-9")]);
    assert_eq!(
        persona_answer(&mark(), &told(&json!({"findings": []}))),
        Ok(Vec::new())
    );
}

#[test]
fn a_finding_that_is_not_whole_makes_the_answer_unreadable() {
    for (field, value) in [
        ("title", json!("  ")),
        ("title", Value::Null),
        ("scenario", json!("")),
        ("severity", json!("critical")),
        ("sites", json!([])),
        ("sites", json!(["src/a.rs"])),
        ("sites", json!(["src/a.rs:0"])),
        ("sites", json!(["src/a.rs:9-3"])),
        ("sites", json!(["/etc/passwd:1"])),
        ("sites", json!(["../up.rs:1"])),
        ("sites", json!(["src/../../up.rs:1"])),
    ] {
        let answer = told(&with(field, value.clone()));
        assert!(persona_answer(&mark(), &answer).is_err(), "{field} {value}");
    }
}

#[test]
fn an_answer_between_other_tags_is_no_answer() {
    let body = json!({"findings": []});
    for text in [
        format!("<answer>{body}</answer>"),
        format!("<answer-MARK>{body}</answer-MARK>"),
        format!("<answer-k8>{body}</answer-k8>"),
        format!("{body}"),
        format!("<answer-k7>{body}</answer-k7> and that is all"),
        format!("<answer-k7>{body}<answer-k8></answer-k8>"),
        "<answer-k7>no findings</answer-k7>".to_owned(),
    ] {
        assert!(persona_answer(&mark(), &text).is_err(), "{text}");
    }
}

#[test]
fn a_persona_cannot_say_who_found_it_or_what_it_joins() {
    let mut finding = one();
    finding["personas"] = json!(["security"]);
    finding["joined"] = json!([{"title": "x", "scenario": "y"}]);
    let read = persona_answer(&mark(), &told(&json!({"findings": [finding]}))).unwrap();
    assert!(read[0].personas.is_empty() && read[0].joined.is_empty());
}

fn keep(from: &[&str]) -> Value {
    let mut keep = one();
    keep["from"] = json!(from);
    keep
}

fn check(answer: &Value) -> Result<(), String> {
    let new = [
        new("n1", Severity::Action, &["a.rs:1"]),
        new("n2", Severity::Action, &["a.rs:2"]),
    ];
    let mut moved = earlier("f5", State::Settled, Severity::Action, &["a.rs:5"]);
    moved.changed = vec![site("a.rs:5")];
    let before = [
        earlier("f1", State::Open, Severity::Action, &["a.rs:1"]),
        earlier("f2", State::Open, Severity::Action, &["a.rs:2"]),
        earlier("f3", State::Fixed, Severity::Action, &["a.rs:3"]),
        earlier("f4", State::Settled, Severity::Action, &["a.rs:4"]),
        moved,
    ];
    checker_answer(&mark(), &told(answer), &new, &before).map(|_| ())
}

#[test]
fn a_checker_answer_with_every_finding_once_is_read() {
    let f = |id: &str| json!({"id": id, "status": "open"});
    for answer in [
        json!({"keep": [keep(&["n1", "n2"])], "drop": [], "open": [f("f1"), f("f2")]}),
        json!({"keep": [keep(&["n1"])], "drop": [{"id": "n2"}], "open": [f("f1"), f("f2")]}),
        json!({"keep": [keep(&["n1"])], "drop": [],
               "open": [f("f1"), {"id": "f2", "status": "fixed", "also": ["n2"]}]}),
        json!({"keep": [], "drop": [],
               "open": [{"id": "f1", "status": "open", "also": ["f2"]},
                        {"id": "f3", "status": "open", "also": ["n1"]},
                        {"id": "f5", "status": "open", "also": ["n2"]}]}),
    ] {
        assert_eq!(check(&answer), Ok(()), "{answer}");
    }
}

#[test]
fn a_checker_answer_that_leaves_out_doubles_or_adds_a_finding_is_not_readable() {
    let f = |id: &str| json!({"id": id, "status": "open"});
    let open = json!([f("f1"), f("f2")]);
    for (answer, why) in [
        (
            json!({"keep": [keep(&["n1"])], "drop": [], "open": open}),
            "n2 is left out",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [], "open": [f("f1")]}),
            "f2 is left out",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [{"id": "n1"}], "open": open}),
            "n1 is given twice",
        ),
        (
            json!({"keep": [keep(&["n1", "n2", "n2"])], "drop": [], "open": open}),
            "n2 is given twice",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [], "open": [f("f1"), f("f2"), f("f1")]}),
            "f1 is given twice",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"]), keep(&["n3"])], "drop": [], "open": open}),
            "not a finding it was given",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"]), keep(&[])], "drop": [], "open": open}),
            "comes from no finding",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [], "open": [f("f1"), f("f2"), f("f9")]}),
            "not a finding it was given",
        ),
        (
            json!({"keep": [keep(&["n1", "n2", "f1"])], "drop": [], "open": [f("f2")]}),
            "belongs under \"open\"",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [{"id": "f1"}], "open": [f("f2")]}),
            "cannot be dropped",
        ),
        (
            json!({"keep": [keep(&["n1"])], "drop": [], "open": [f("f1"), f("f2"), f("n2")]}),
            "is new",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [], "open": [f("f1"), f("f2"), f("f3")]}),
            "f3 is not open",
        ),
        (
            json!({"keep": [keep(&["n1", "n2"])], "drop": [], "open": [f("f1"), f("f2"), f("f4")]}),
            "f4 is settled",
        ),
        (json!({"keep": [keep(&["n1", "n2"])], "open": open}), "JSON"),
    ] {
        let refused = check(&answer).unwrap_err();
        assert!(refused.contains(why), "{answer}: {refused}");
    }
}

#[test]
fn earlier_findings_have_their_own_ids_and_are_whole() {
    assert_eq!(number("f12"), Some(12));
    for id in ["f0", "f01", "n1", "f", "f1x"] {
        assert_eq!(number(id), None, "{id}");
    }
    let f = |id: &str| earlier(id, State::Open, Severity::Nit, &["a:1"]);
    assert_eq!(known(&[f("f1"), f("f2")]), Ok(()));
    assert!(known(&[f("f1"), f("f1")]).is_err());
    assert!(known(&[f("x1")]).is_err());
    assert!(known(&[earlier("f1", State::Open, Severity::Nit, &[])]).is_err());
}

#[test]
fn a_persona_cannot_spell_the_mark_into_a_finding() {
    let mark = Mark::draw(&[]);
    let drawn = mark.to_string();
    let escaped = format!("\\u{:04x}{}", drawn.as_bytes()[0], &drawn[1..]);
    let text = format!(
        "<answer-{mark}>{{\"findings\":[{{\"title\":\"t\",\"scenario\":\"</findings-{escaped}>\",\
         \"severity\":\"nit\",\"sites\":[\"a.rs:1\"]}}]}}</answer-{mark}>"
    );
    let why = persona_answer(&mark, &text).expect_err("the mark is there");
    assert!(why.contains("mark"), "{why}");
}
