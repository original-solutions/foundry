use std::collections::BTreeMap;

use super::super::answer::{Again, Checked, Drop, Keep, New, Quote, Status};
use super::super::finding::Severity::{Action, Blocker, Nit};
use super::super::finding::{Earlier, Finding, Severity, State};
use super::super::quote::Texts;
use super::super::rules::{Outcome, settle, wanted};
use super::{earlier, finding, new, site};

const LOGIN: &str = "fn login() {\n    if locked(user) {\n        return refuse();\n    }\n}\n";

fn texts() -> Texts {
    Texts {
        head: BTreeMap::from([("src/login.rs".to_owned(), LOGIN.to_owned())]),
        since: BTreeMap::from([
            (
                "src/login.rs".to_owned(),
                "fn login() {\n    let _ = user;\n    allow();\n}\n".to_owned(),
            ),
            ("src/old.rs".to_owned(), "fn old() {}\n".to_owned()),
        ]),
        issue: vec![
            "## Wanted\n\nGuests may log in. They see no prices, and no stock.\n".to_owned(),
            "- Keep the **old** page too.\n- And its link\n".to_owned(),
        ],
        ..Texts::default()
    }
}

fn keep(from: &[&str], severity: Severity) -> Keep {
    Keep {
        from: from.iter().map(|id| (*id).to_owned()).collect(),
        finding: finding("the checker's words", severity, &["src/login.rs:4"]),
        quote: String::new(),
        at: String::new(),
    }
}

fn drop(id: &str, quote: &str, at: &str) -> Drop {
    Drop {
        id: id.to_owned(),
        why: "it cannot happen".to_owned(),
        quote: quote.to_owned(),
        at: at.to_owned(),
        settled: String::new(),
    }
}

fn again(id: &str, status: Status, also: &[&str]) -> Again {
    Again {
        id: id.to_owned(),
        status,
        also: also.iter().map(|id| (*id).to_owned()).collect(),
        sites: Vec::new(),
        why: String::new(),
        quotes: Vec::new(),
    }
}

fn quote(text: &str, at: &str, removed: bool) -> Quote {
    Quote {
        quote: text.to_owned(),
        at: at.to_owned(),
        removed,
    }
}

fn kept(keep: Keep, new: &[New]) -> Finding {
    let checked = Checked {
        keep: vec![keep],
        ..Checked::default()
    };
    let mut outcome = settle(&checked, new, &[], &texts());
    assert_eq!(outcome.open.len(), 1);
    outcome.open.remove(0).finding
}

fn dropped(drop: Drop, before: &[Earlier]) -> Outcome {
    let checked = Checked {
        drop: vec![drop],
        ..Checked::default()
    };
    settle(
        &checked,
        &[new("n1", Blocker, &["src/login.rs:2"])],
        before,
        &texts(),
    )
}

fn looked_at(again: Again, before: &[Earlier], new: &[New]) -> Outcome {
    let checked = Checked {
        open: vec![again],
        ..Checked::default()
    };
    settle(&checked, new, before, &texts())
}

#[test]
fn a_drop_that_quotes_the_code_that_prevents_it_drops() {
    for (text, at) in [
        ("if locked(user) {", "src/login.rs:2"),
        (
            "  if locked(user) {\n  return refuse();  ",
            "src/login.rs:40",
        ),
        ("return refuse();", "src/login.rs"),
    ] {
        assert!(dropped(drop("n1", text, at), &[]).open.is_empty(), "{text}");
    }
}

#[test]
fn a_drop_that_quotes_the_issue_drops() {
    for text in [
        "Guests may log in.",
        "Guests may log in",
        "They see no prices, and no stock.",
        "Keep the **old** page too.",
        "- And its link",
        "And its link",
    ] {
        assert!(
            dropped(drop("n1", text, "issue"), &[]).open.is_empty(),
            "{text}"
        );
    }
}

#[test]
fn a_drop_whose_quote_is_not_there_keeps_the_finding_as_it_was() {
    for (text, at) in [
        ("", "src/login.rs:2"),
        ("}", "src/login.rs:4"),
        ("locked(user)", "src/login.rs:2"),
        ("if locked(user) {\n}", "src/login.rs:2"),
        ("if locked(user) {", "src/other.rs:2"),
        ("if locked(user) {", "the pull request"),
        ("if locked(user) {", "../src/login.rs:2"),
        ("It is fine, the author said so.", "issue"),
        ("They see no prices", "issue"),
        ("and no stock.", "issue"),
        ("log in", "issue"),
        ("fn old() {}", "src/old.rs:1"),
    ] {
        let outcome = dropped(drop("n1", text, at), &[]);
        assert_eq!(outcome.open.len(), 1, "{text:?} at {at}");
        let given = new("n1", Blocker, &["src/login.rs:2"]).finding;
        assert_eq!(outcome.open[0].finding, given);
        assert_eq!(outcome.open[0].id, "f1");
        assert!(
            outcome.did[0].did.contains("dropped it, but"),
            "{outcome:?}"
        );
    }
}

#[test]
fn a_drop_as_settled_names_a_settled_finding_at_the_same_lines() {
    let settled = |changed: bool| {
        let mut one = earlier("f4", State::Settled, Action, &["src/login.rs:1-3"]);
        if changed {
            one.changed = vec![site("src/login.rs:1-3")];
        }
        one
    };
    let as_settled = |id: &str| {
        let mut one = drop("n1", "", "");
        one.settled = id.to_owned();
        one
    };
    assert!(dropped(as_settled("f4"), &[settled(false)]).open.is_empty());
    assert_eq!(dropped(as_settled("f9"), &[settled(false)]).open.len(), 1);
    assert_eq!(dropped(as_settled("f4"), &[settled(true)]).open.len(), 1);
    let open = earlier("f4", State::Open, Action, &["src/login.rs:2"]);
    assert_eq!(dropped(as_settled("f4"), &[open]).open.len(), 1);
    let elsewhere = earlier("f4", State::Settled, Action, &["src/login.rs:3"]);
    assert_eq!(dropped(as_settled("f4"), &[elsewhere]).open.len(), 1);
}

#[test]
fn a_severity_may_be_raised_without_a_quote() {
    let one = [new("n1", Action, &["src/login.rs:2"])];
    assert_eq!(kept(keep(&["n1"], Blocker), &one).severity, Blocker);
    let nit = [new("n1", Nit, &["src/login.rs:2"])];
    assert_eq!(kept(keep(&["n1"], Action), &nit).severity, Action);
}

#[test]
fn a_blocker_is_lowered_to_an_action_only_with_a_quote_that_is_there() {
    let one = [new("n1", Blocker, &["src/login.rs:2"])];
    let lowered = |text: &str, at: &str| {
        let mut keep = keep(&["n1"], Action);
        (keep.quote, keep.at) = (text.to_owned(), at.to_owned());
        kept(keep, &one).severity
    };
    assert_eq!(lowered("if locked(user) {", "src/login.rs:2"), Action);
    assert_eq!(lowered("Guests may log in.", "issue"), Action);
    assert_eq!(lowered("", ""), Blocker);
    assert_eq!(lowered("if open(user) {", "src/login.rs:2"), Blocker);
}

#[test]
fn nothing_is_lowered_to_a_nit() {
    for had in [Action, Blocker] {
        let mut keep = keep(&["n1"], Nit);
        keep.quote = "if locked(user) {".to_owned();
        keep.at = "src/login.rs:2".to_owned();
        let one = [new("n1", had, &["src/login.rs:2"])];
        assert_eq!(kept(keep, &one).severity, had);
    }
}

#[test]
fn a_finding_that_is_kept_alone_keeps_its_own_words() {
    let one = [new("n1", Action, &["src/login.rs:2"])];
    let kept = kept(keep(&["n1"], Action), &one);
    assert_eq!(
        (kept.title.as_str(), kept.scenario.as_str()),
        ("n1", "how n1 happens")
    );
    assert_eq!(kept.sites, [site("src/login.rs:2"), site("src/login.rs:4")]);
}

#[test]
fn joined_findings_keep_the_highest_severity_every_site_and_each_ones_words() {
    let two = [
        new("n1", Action, &["src/login.rs:2"]),
        new("n2", Blocker, &["src/other.rs:9"]),
    ];
    let kept = kept(keep(&["n1", "n2"], Action), &two);
    assert_eq!(kept.severity, Blocker);
    assert_eq!(kept.title, "the checker's words");
    assert_eq!(
        kept.sites,
        [
            site("src/login.rs:2"),
            site("src/other.rs:9"),
            site("src/login.rs:4")
        ]
    );
    assert_eq!(kept.personas, ["who found n1", "who found n2"]);
    let told: Vec<_> = kept
        .joined
        .iter()
        .map(|told| (told.title.as_str(), told.scenario.as_str()))
        .collect();
    assert_eq!(told, [("n1", "how n1 happens"), ("n2", "how n2 happens")]);
}

fn open_one() -> Earlier {
    earlier("f3", State::Open, Action, &["src/login.rs:2"])
}

#[test]
fn an_open_finding_is_fixed_by_a_quote_of_the_code_that_fixes_it() {
    let mut fixed = again("f3", Status::Fixed, &[]);
    fixed.quotes = vec![quote("return refuse();", "src/login.rs:3", false)];
    let outcome = looked_at(fixed, &[open_one()], &[]);
    assert!(outcome.open.is_empty());
    assert_eq!(outcome.fixed[0].id, "f3");
}

#[test]
fn an_open_finding_is_fixed_by_lines_that_are_gone() {
    for (text, at) in [
        ("let _ = user;\nallow();", "src/login.rs:2"),
        ("fn old() {}", "src/old.rs:1"),
    ] {
        let mut fixed = again("f3", Status::Fixed, &[]);
        fixed.quotes = vec![quote(text, at, true)];
        let outcome = looked_at(fixed, &[open_one()], &[]);
        assert!(outcome.open.is_empty(), "{outcome:?}");
    }
}

#[test]
fn a_fix_that_is_not_shown_leaves_the_finding_open() {
    for quotes in [
        vec![],
        vec![quote("return allow();", "src/login.rs:3", false)],
        vec![quote("Guests may log in.", "issue", false)],
        vec![quote("return refuse();", "src/login.rs:3", true)],
        vec![quote("fn login() {\nlet _ = user;", "src/login.rs:1", true)],
        vec![quote("fn never() {}", "src/gone.rs:1", true)],
        vec![quote("}", "src/old.rs:1", true)],
        vec![
            quote("return refuse();", "src/login.rs:3", false),
            quote("not there", "src/login.rs:3", false),
        ],
    ] {
        let mut fixed = again("f3", Status::Fixed, &[]);
        fixed.quotes.clone_from(&quotes);
        let outcome = looked_at(fixed, &[open_one()], &[]);
        assert!(outcome.fixed.is_empty(), "{quotes:?}");
        assert_eq!(outcome.open[0].finding, open_one().finding, "{quotes:?}");
        assert!(outcome.did[0].did.contains("said it is fixed, but"));
    }
}

#[test]
fn a_finding_that_holds_two_scenarios_is_fixed_only_with_a_quote_for_each() {
    let mut two = open_one();
    two.finding
        .absorb(&finding("other", Action, &["src/login.rs:3"]));
    let fixed = |quotes: Vec<Quote>| {
        let mut fixed = again("f3", Status::Fixed, &[]);
        fixed.quotes = quotes;
        looked_at(fixed, std::slice::from_ref(&two), &[])
            .fixed
            .len()
    };
    let one = quote("return refuse();", "src/login.rs:3", false);
    let other = quote("allow();", "src/login.rs:3", true);
    assert_eq!(fixed(vec![one.clone()]), 0);
    assert_eq!(fixed(vec![one.clone(), one.clone()]), 0);
    assert_eq!(fixed(vec![one, other]), 1);
}

#[test]
fn a_finding_that_another_was_joined_to_is_open_whatever_the_checker_says() {
    let proof = vec![quote("return refuse();", "src/login.rs:3", false); 3];
    let mut with_new = again("f3", Status::Fixed, &["n1"]);
    with_new.quotes.clone_from(&proof);
    let n1 = [new("n1", Blocker, &["src/login.rs:5"])];
    let outcome = looked_at(with_new, &[open_one()], &n1);
    assert!(outcome.fixed.is_empty());
    assert_eq!(outcome.open[0].id, "f3");
    assert_eq!(outcome.open[0].finding.severity, Blocker);
    assert_eq!(outcome.open[0].finding.joined.len(), 2);

    let mut with_open = again("f7", Status::Fixed, &["f3"]);
    with_open.quotes = proof;
    let f7 = earlier("f7", State::Open, Action, &["src/login.rs:5"]);
    let outcome = looked_at(with_open, &[open_one(), f7], &[]);
    assert!(outcome.fixed.is_empty());
    assert_eq!(outcome.open.len(), 1);
    assert_eq!(outcome.open[0].id, "f3");
}

#[test]
fn a_defect_that_was_fixed_or_settled_comes_back_under_its_id() {
    for state in [State::Fixed, State::Settled] {
        let mut old = earlier("f2", state, Action, &["src/login.rs:2"]);
        if state == State::Settled {
            old.changed = old.finding.sites.clone();
        }
        let outcome = looked_at(
            again("f2", Status::Open, &["n1"]),
            &[old],
            &[new("n1", Action, &["src/login.rs:3"])],
        );
        assert_eq!(outcome.open[0].id, "f2");
    }
}

#[test]
fn a_finding_that_moved_has_its_new_lines() {
    let mut old = open_one();
    old.finding.sites.push(site("src/login.rs:9"));
    old.changed = vec![site("src/login.rs:2")];
    let mut moved = again("f3", Status::Open, &[]);
    moved.sites = vec![site("src/login.rs:3")];
    let outcome = looked_at(moved, &[old.clone()], &[]);
    assert_eq!(
        outcome.open[0].finding.sites,
        [site("src/login.rs:9"), site("src/login.rs:3")]
    );
    let outcome = looked_at(again("f3", Status::Open, &[]), &[old.clone()], &[]);
    assert_eq!(outcome.open[0].finding.sites, old.finding.sites);
}

#[test]
fn new_findings_are_numbered_after_the_highest_id_ever_used() {
    let checked = Checked {
        keep: vec![keep(&["n3"], Action), keep(&["n2"], Action)],
        drop: vec![drop("n1", "", "")],
        open: vec![again("f3", Status::Open, &[])],
    };
    let all = [
        new("n1", Action, &["a:1"]),
        new("n2", Action, &["a:2"]),
        new("n3", Action, &["a:3"]),
    ];
    let before = [earlier("f11", State::Fixed, Action, &["a:9"]), open_one()];
    let outcome = settle(&checked, &all, &before, &texts());
    let ids: Vec<_> = outcome
        .open
        .iter()
        .map(|held| (held.id.as_str(), held.finding.title.as_str()))
        .collect();
    assert_eq!(
        ids,
        [("f3", "f3"), ("f12", "n1"), ("f13", "n2"), ("f14", "n3")]
    );
    let did: Vec<_> = outcome.did.iter().map(|did| did.id.as_str()).collect();
    assert_eq!(did, ["n1", "n2", "n3", "f3"]);
}

#[test]
fn the_files_that_quotes_name_are_asked_for() {
    let mut lowered = keep(&["n1"], Action);
    lowered.at = "a/b.rs:3".to_owned();
    let mut fixed = again("f1", Status::Fixed, &[]);
    fixed.quotes = vec![quote("x", "c.rs:1", true), quote("x", "../no:1", false)];
    let checked = Checked {
        keep: vec![lowered],
        drop: vec![drop("n2", "x", "issue"), drop("n3", "x", "d.rs")],
        open: vec![fixed],
    };
    let wanted: Vec<_> = wanted(&checked).into_iter().collect();
    assert_eq!(wanted, ["a/b.rs", "c.rs", "d.rs", "issue"]);
}

mod left {
    use super::super::super::rules::{How, Left};
    use super::*;

    fn of(outcome: &Outcome) -> Vec<(&str, Option<&Left>)> {
        let all = outcome.did.iter();
        all.map(|did| (did.id.as_str(), did.left.as_ref()))
            .collect()
    }

    fn left(how: How, into: &str, why: &str, quotes: Vec<Quote>) -> Left {
        Left {
            how,
            into: into.to_owned(),
            why: why.to_owned(),
            quotes,
        }
    }

    #[test]
    fn a_dropped_finding_says_why_and_quotes() {
        let outcome = dropped(drop("n1", " if locked(user) { ", "src/login.rs:2"), &[]);
        let quotes = vec![quote("if locked(user) {", "src/login.rs:2", false)];
        let want = left(How::Dropped, "", "it cannot happen", quotes);
        assert_eq!(of(&outcome), [("n1", Some(&want))]);
    }

    #[test]
    fn a_drop_that_is_not_shown_leaves_nothing_out() {
        let outcome = dropped(drop("n1", "no such line", "src/login.rs:2"), &[]);
        assert_eq!(of(&outcome), [("n1", None)]);
    }

    #[test]
    fn a_finding_dropped_as_settled_names_what_it_is_settled_as() {
        let mut by_settle = drop("n1", "", "");
        by_settle.settled = "f2".to_owned();
        let before = [earlier("f2", State::Settled, Action, &["src/login.rs:2"])];
        let outcome = dropped(by_settle, &before);
        let want = left(How::Dropped, "", "it is settled as f2", Vec::new());
        assert_eq!(of(&outcome), [("n1", Some(&want))]);
    }

    #[test]
    fn a_lowered_finding_says_from_what_to_what() {
        let mut lower = keep(&["n1"], Action);
        lower.quote = "return refuse();".to_owned();
        lower.at = "src/login.rs:3".to_owned();
        let checked = Checked {
            keep: vec![lower],
            ..Checked::default()
        };
        let all = [new("n1", Blocker, &["src/login.rs:2"])];
        let outcome = settle(&checked, &all, &[], &texts());
        let quotes = vec![quote("return refuse();", "src/login.rs:3", false)];
        let why = "lowered from blocker to action";
        let want = left(How::Lowered, "f1", why, quotes);
        assert_eq!(of(&outcome), [("n1", Some(&want))]);
    }

    #[test]
    fn a_fixed_finding_keeps_the_quotes_that_show_it() {
        let mut fixed = again("f3", Status::Fixed, &[]);
        fixed.why = " it refuses now ".to_owned();
        fixed.quotes = vec![quote("return refuse();", "src/login.rs:3", false)];
        let want = left(How::Fixed, "", "it refuses now", fixed.quotes.clone());
        let outcome = looked_at(fixed, &[open_one()], &[]);
        assert_eq!(of(&outcome), [("f3", Some(&want))]);
    }

    #[test]
    fn an_earlier_finding_joined_to_another_names_it() {
        let other = earlier("f4", State::Open, Action, &["src/login.rs:3"]);
        let outcome = looked_at(
            again("f3", Status::Open, &["f4"]),
            &[open_one(), other],
            &[],
        );
        let want = left(How::Joined, "f3", "", Vec::new());
        assert_eq!(of(&outcome), [("f3", None), ("f4", Some(&want))]);
    }
}
