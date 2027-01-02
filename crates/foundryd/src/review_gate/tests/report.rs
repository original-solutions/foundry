use super::super::finding::{Finding, Severity, Site, Told};
use super::super::report::text;
use super::super::rules::{Did, Held};
use super::super::run::{Raised, Reviewed};

fn held(id: &str, title: &str, severity: Severity, personas: &[&str]) -> Held {
    Held {
        id: id.to_owned(),
        finding: Finding {
            title: title.to_owned(),
            scenario: format!("how {title} goes wrong"),
            severity,
            fix: String::new(),
            sites: vec![Site::parse("src/a.rs:3-5").unwrap()],
            evidence: String::new(),
            ruled_out: String::new(),
            personas: personas.iter().map(|one| (*one).to_owned()).collect(),
            joined: Vec::new(),
        },
    }
}

fn did(held: &Held, what: &str) -> Did {
    Did {
        id: held.id.clone(),
        finding: held.finding.clone(),
        did: what.to_owned(),
        left: None,
    }
}

fn raised(id: &str, name: &str, findings: Vec<Held>) -> Raised {
    Raised {
        id: id.to_owned(),
        name: name.to_owned(),
        findings,
    }
}

fn reviewed() -> Reviewed {
    let one = held("n1", "the sum is wrong", Severity::Blocker, &["Security"]);
    let two = held("n2", "the sum is off", Severity::Action, &["Bug analyst"]);
    let old = held("f2", "the old one", Severity::Action, &["Security"]);
    let mut open = held(
        "f3",
        "the sum is wrong",
        Severity::Blocker,
        &["Security", "Bug analyst"],
    );
    open.finding.fix = "add one".to_owned();
    open.finding.joined = vec![Told {
        title: "the sum is off".to_owned(),
        scenario: "it is off by one".to_owned(),
    }];
    Reviewed {
        did: vec![
            did(&one, "kept as f3"),
            did(&two, "joined into f3"),
            did(&old, "fixed: the line is gone"),
        ],
        personas: vec![
            raised("security", "Security", vec![one]),
            raised("bug-analyst", "Bug analyst", vec![two]),
            raised("reliability", "Reliability", Vec::new()),
        ],
        checked: true,
        open: vec![open],
        fixed: vec![old],
        binary: vec!["logo.png".to_owned()],
        earlier: Vec::new(),
        whole: Some("the last reviewed head is gone".to_owned()),
        ran: String::new(),
        score: 2,
    }
}

#[test]
fn a_report_gives_each_persona_what_the_checker_did_the_open_findings_and_the_score() {
    assert_eq!(
        text(&reviewed()),
        "\
Security (security): 1
  n1 [blocker] the sum is wrong
    At: src/a.rs:3-5
    how the sum is wrong goes wrong
    The checker: kept as f3
Bug analyst (bug-analyst): 1
  n2 [action] the sum is off
    At: src/a.rs:3-5
    how the sum is off goes wrong
    The checker: joined into f3
Reliability (reliability): none
Earlier findings:
  f2 the old one - fixed: the line is gone

Open findings: 1
  f3 [blocker] the sum is wrong
    At: src/a.rs:3-5
    how the sum is wrong goes wrong
    Fix: add one
    From: Security, Bug analyst
    Also told as: the sum is off - it is off by one
Fixed: 1
  f2 the old one

Binary files, not reviewed: logo.png
The whole change was read as new: the last reviewed head is gone
Score: 2/5
"
    );
}

#[test]
fn a_report_with_nothing_found_says_the_checker_did_not_run() {
    let reviewed = Reviewed {
        personas: vec![raised("security", "Security", Vec::new())],
        checked: false,
        did: Vec::new(),
        open: Vec::new(),
        fixed: Vec::new(),
        binary: Vec::new(),
        earlier: Vec::new(),
        whole: None,
        ran: String::new(),
        score: 5,
    };

    assert_eq!(
        text(&reviewed),
        "\
Security (security): none
Open findings: none

The checker did not run: there was nothing to check.
Score: 5/5
"
    );
}

#[test]
fn a_report_gives_the_terminal_no_control_character() {
    let mut reviewed = reviewed();
    reviewed.open[0].finding.title = "a\u{1b}[2Jb\u{7}".to_owned();
    reviewed.open[0].finding.scenario = "one\ntwo\rthree".to_owned();

    let report = text(&reviewed);

    assert!(report.contains("a[2Jb\n"), "{report}");
    assert!(report.contains("    one\n    twothree\n"), "{report}");
    assert!(
        report.chars().all(|one| one == '\n' || !one.is_control()),
        "{report}"
    );
}
