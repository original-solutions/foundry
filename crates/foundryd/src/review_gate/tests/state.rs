use super::super::finding::{Earlier, Severity, Site, State, Told};
use super::super::rules::{Did, Held, How, Left};
use super::super::run::{Raised, Reviewed};
use super::super::state::{Past, RoundLine, Unread, blocks_without, read};
use super::{earlier, finding, site};
use crate::factory::review::{POSTED_HANDED_OFF, POSTED_MARKER, POSTED_STATE, POSTED_STATE_END};
use crate::factory::review::{last_state_block, posted_pass};
use crate::review_gate::tests::posted::{comments, pr_2659, pr_2735};
use crate::review_prompts::Prompts;

const HEAD: &str = "4f1c2d3e5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d";

pub(super) fn blocks(past: &Past) -> String {
    blocks_without(past, 0)
}

pub(super) fn review(before: &Past) -> Reviewed {
    Reviewed {
        personas: vec![Raised {
            id: "security".to_owned(),
            name: "Security".to_owned(),
            findings: Vec::new(),
        }],
        checked: true,
        did: Vec::new(),
        open: before
            .findings
            .iter()
            .filter(|one| one.earlier.state == State::Open)
            .map(|one| Held {
                id: one.earlier.id.clone(),
                finding: one.earlier.finding.clone(),
            })
            .collect(),
        fixed: Vec::new(),
        binary: Vec::new(),
        earlier: before.earlier(),
        whole: None,
        ran: "what ran".to_owned(),
        score: 5,
    }
}

pub(super) fn held(id: &str, severity: Severity, at: &[&str]) -> Held {
    let mut finding = finding(id, severity, at);
    finding.title = format!("title of {id}");
    finding.personas = vec!["Security".to_owned(), "Bug analyst".to_owned()];
    Held {
        id: id.to_owned(),
        finding,
    }
}

fn of(body: &str) -> Past {
    read(body).expect("a state that reads")
}

fn posted(past: &Past) -> String {
    format!("{POSTED_MARKER}\nwords\n\n{}", blocks(past))
}

fn python(state: &serde_json::Value) -> String {
    let state = crate::base64::encode(state.to_string().as_bytes());
    format!("{POSTED_MARKER}\n\n{POSTED_STATE}{state}{POSTED_STATE_END}\n")
}

fn states(past: &Past) -> Vec<(&str, State)> {
    past.findings
        .iter()
        .map(|one| (one.earlier.id.as_str(), one.earlier.state))
        .collect()
}

#[test]
fn a_real_comment_with_open_fixed_and_settled_findings_reads() {
    let past = of(&pr_2735()[0].body);

    assert_eq!((past.round, past.score), (3, Some(5)));
    assert_eq!(past.head, "06ff416602ad0f243ce3021b649ee53e752d0718");
    assert_eq!(past.epoch, "67977334e002f7551124d41d2b4837b93f4143fe");
    assert_eq!(past.last_comment, 8_237_987_736);
    assert_eq!(
        states(&past),
        [
            ("f1", State::Settled),
            ("f2", State::Fixed),
            ("f3", State::Open),
            ("f4", State::Open)
        ]
    );
    let first = &past.findings[0];
    assert!(
        first
            .reason
            .starts_with("@foundry-arbiter: The gap is real")
    );
    assert_eq!(first.earlier.finding.severity, Severity::Action);
    assert_eq!(first.earlier.finding.sites.len(), 2);
    assert_eq!(past.findings[2].earlier.finding.severity, Severity::Nit);
    assert!(!past.findings[2].earlier.finding.scenario.is_empty());
    assert!(!past.findings[2].earlier.finding.fix.is_empty());
    assert!(!past.findings[2].class.is_empty());
}

#[test]
fn a_real_comment_from_before_the_score_was_recorded_reads() {
    let past = of(&pr_2659()[0].body);

    assert_eq!((past.round, past.score), (5, None));
    assert_eq!(past.findings.len(), 24);
    assert_eq!(past.rounds.len(), 5);
    assert!(past.rounds.iter().all(|line| line.score.is_none()));
}

#[test]
fn the_next_review_goes_on_from_a_real_comment_with_the_same_ids() {
    let past = of(&pr_2735()[0].body);
    let mut reviewed = review(&past);
    let gone = reviewed.open.remove(1);
    reviewed.fixed.push(gone);
    reviewed
        .open
        .push(held("f5", Severity::Action, &["src/a.rs:4-6"]));

    let next = of(&posted(&past.after(HEAD, &reviewed, &Prompts::built_in())));

    assert_eq!(
        states(&next),
        [
            ("f1", State::Settled),
            ("f2", State::Fixed),
            ("f3", State::Open),
            ("f4", State::Fixed),
            ("f5", State::Open)
        ]
    );
    assert_eq!((next.round, next.score), (4, Some(4)));
    assert_eq!(next.epoch, past.epoch);
    assert_eq!(next.head, HEAD);
    assert_eq!(next.findings[0], past.findings[0]);
    assert_eq!(next.findings[2].class, past.findings[2].class);
    assert_eq!(next.findings[2].domain, past.findings[2].domain);
    assert_eq!(
        next.rounds[2..],
        [
            RoundLine {
                round: 3,
                score: Some(5),
                found: None,
                fixed: None
            },
            RoundLine {
                round: 4,
                score: Some(4),
                found: Some(1),
                fixed: Some(1)
            }
        ]
    );
}

#[test]
fn what_is_written_reads_back_the_same() {
    let mut joined = held("f1", Severity::Blocker, &["src/a.rs:4-6", "src/b.rs:9"]);
    joined.finding.joined = vec![Told {
        title: "the other".to_owned(),
        scenario: "told apart".to_owned(),
    }];
    let reviewed = Reviewed {
        open: vec![joined],
        ..review(&Past::default())
    };
    let mut first = Past::default().after(HEAD, &reviewed, &Prompts::built_in());
    assert_eq!(first.ran, "what ran");
    first.last_comment = 12;
    first.findings[0].earlier.state = State::Settled;
    first.last_review = Some("2027-01-01T10:00:00Z".to_owned());
    first.findings[0].reason = "@one: no".to_owned();
    first.findings[0].earlier.finding.fix.clear();
    first.findings[0].earlier.changed = vec![site("src/a.rs:4-6")];

    assert_eq!(of(&posted(&first)), first);
}

#[test]
fn a_new_finding_is_written_as_the_python_program_writes_one() {
    let reviewed = Reviewed {
        open: vec![held("f1", Severity::Nit, &["src/a.rs:4-6"])],
        ..review(&Past::default())
    };
    let first = Past::default().after(HEAD, &reviewed, &Prompts::built_in());

    let body = posted(&first);
    let block = crate::base64::decode(last_state_block(&body).unwrap()).unwrap();
    let block: serde_json::Value = serde_json::from_slice(&block).unwrap();

    assert_eq!(
        block,
        serde_json::json!({
            "round": 1,
            "head": HEAD,
            "tool_version": "0.1.0",
            "score": 5,
            "status": "done",
            "findings": [{
                "id": "f1",
                "title": "title of f1",
                "class": "security",
                "domain": "other",
                "severity": "nit",
                "status": "open",
                "sites": [{"file": "src/a.rs", "line": 4}],
                "scenario": "how f1 happens",
                "fix": "fix f1",
                "settled_reason": null,
                "other_classes": ["bug-analyst"]
            }],
            "reopened": [],
            "thread_epoch": HEAD
        })
    );
}

#[test]
fn a_key_every_real_block_holds_is_in_ours() {
    let real = pr_2735().remove(0).body;
    let keys = |body: &str| -> (Vec<String>, Vec<String>) {
        let block = crate::base64::decode(last_state_block(body).unwrap()).unwrap();
        let block: serde_json::Value = serde_json::from_slice(&block).unwrap();
        let of = |value: &serde_json::Value| value.as_object().unwrap().keys().cloned().collect();
        (of(&block), of(&block["findings"][2]))
    };

    assert_eq!(keys(&posted(&of(&real))).0, keys(&real).0);
    for key in keys(&real).1 {
        assert!(keys(&posted(&of(&real))).1.contains(&key), "{key}");
    }
}

#[test]
fn only_five_of_five_on_the_same_head_passes_the_factorys_reader() {
    let cases = [
        (None, 5),
        (Some(Severity::Nit), 5),
        (Some(Severity::Action), 4),
        (Some(Severity::Blocker), 2),
    ];
    for (severity, score) in cases {
        let reviewed = Reviewed {
            open: severity
                .map(|severity| held("f1", severity, &["src/a.rs:4"]))
                .into_iter()
                .collect(),
            ..review(&Past::default())
        };
        let past = Past::default().after(HEAD, &reviewed, &Prompts::built_in());
        assert_eq!(past.score, Some(score), "{severity:?}");

        let there = comments(&[(1, "the-app[bot]", &posted(&past))]);
        let pass = posted_pass(&there, "the-app[bot]", HEAD);
        assert_eq!(pass.is_ok(), score == 5, "{severity:?}: {pass:?}");
        assert!(posted_pass(&there, "the-app[bot]", &"0".repeat(40)).is_err());
        assert!(posted_pass(&there, "someone", HEAD).is_err());
    }
}

#[test]
fn a_settled_finding_whose_lines_changed_stays_unsettled_in_the_next_state() {
    let past = of(&pr_2735()[0].body);
    let mut reviewed = review(&past);
    reviewed.earlier[0].changed = vec![site("src/a.rs:1")];

    let next = of(&posted(&past.after(HEAD, &reviewed, &Prompts::built_in())));

    assert!(past.findings[0].earlier.settled());
    assert!(!next.findings[0].earlier.settled());
}

#[test]
fn a_settled_finding_raised_again_is_open_under_its_id_without_its_reason() {
    let past = of(&pr_2735()[0].body);
    let mut reviewed = review(&past);
    reviewed
        .open
        .push(held("f1", Severity::Action, &["src/a.rs:1"]));

    let next = past.after(HEAD, &reviewed, &Prompts::built_in());

    assert_eq!(next.findings.len(), 4);
    assert_eq!(next.findings[0].earlier.state, State::Open);
    assert_eq!(next.findings[0].reason, "");
    assert_eq!(next.rounds.last().unwrap().found, Some(0));
}

#[test]
fn a_finding_joined_to_another_is_no_longer_open() {
    let past = of(&pr_2735()[0].body);
    let mut reviewed = review(&past);
    let gone = reviewed.open.remove(1);
    reviewed.did.push(Did {
        id: "f4".to_owned(),
        finding: gone.finding,
        did: "joined to f3".to_owned(),
        left: Some(Left {
            how: How::Joined,
            into: "f3".to_owned(),
            why: String::new(),
            quotes: Vec::new(),
        }),
    });

    let next = past.after(HEAD, &reviewed, &Prompts::built_in());

    assert_eq!(next.findings[3].earlier.state, State::Fixed);
}

#[test]
fn a_moved_earlier_finding_keeps_its_new_place() {
    let past = of(&pr_2735()[0].body);
    let mut reviewed = review(&past);
    let moved: Vec<Site> = vec![site("src/moved.rs:8-9")];
    reviewed.earlier[1].finding.sites.clone_from(&moved);

    let next = past.after(HEAD, &reviewed, &Prompts::built_in());

    assert_eq!(next.findings[1].earlier.finding.sites, moved);
}

#[test]
fn extras_from_another_round_are_not_used() {
    let reviewed = Reviewed {
        open: vec![held("f1", Severity::Action, &["src/a.rs:4-6"])],
        ..review(&Past::default())
    };
    let first = Past::default().after(HEAD, &reviewed, &Prompts::built_in());
    let second = first.after(HEAD, &review(&first), &Prompts::built_in());
    let old = blocks(&first);
    let new = blocks(&second);
    let body = format!(
        "{POSTED_MARKER}\n{}\n{}\n",
        old.lines().next().unwrap(),
        new.lines().nth(1).unwrap()
    );

    let past = of(&body);

    assert_eq!(past.findings[0].earlier.finding.sites, [site("src/a.rs:4")]);
    assert_eq!(past.rounds[0].score, None);
}

#[test]
fn a_comment_with_no_readable_state_says_which_kind_it_is() {
    let handed = format!("{POSTED_MARKER}\n{POSTED_HANDED_OFF}\n");
    assert_eq!(read(&handed), Err(Unread::HandedOff));

    let twice = earlier("f1", State::Open, Severity::Nit, &["a.rs:1"]);
    let row = |one: &Earlier, file: &str| {
        serde_json::json!({
            "id": one.id, "title": "t", "class": "c", "domain": "d", "severity": "nit",
            "status": "open", "sites": [{"file": file, "line": 1}], "scenario": "s",
            "settled_reason": null
        })
    };
    let state = |findings: Vec<serde_json::Value>| {
        python(&serde_json::json!({"round": 1, "head": HEAD, "findings": findings}))
    };
    assert!(read(&state(vec![row(&twice, "a.rs")])).is_ok());
    for body in [
        "someone's words".to_owned(),
        format!("{POSTED_MARKER}\n"),
        format!("{POSTED_MARKER}\n{POSTED_STATE}!!{POSTED_STATE_END}"),
        python(&serde_json::json!({"round": "one"})),
        state(vec![row(&twice, "a.rs"), row(&twice, "a.rs")]),
        state(vec![row(&twice, "../../etc/passwd")]),
    ] {
        assert!(matches!(read(&body), Err(Unread::Corrupt(_))), "{body}");
    }
}

#[test]
fn a_finding_the_python_program_wrote_with_no_site_goes_on_under_its_id() {
    let row = |id: &str, status: &str| {
        serde_json::json!({
            "id": id, "title": "t", "class": "c", "domain": "d", "severity": "nit",
            "status": status, "sites": [], "scenario": "s", "settled_reason": null
        })
    };
    let findings = vec![row("f1", "open"), row("f2", "fixed"), row("f3", "settled")];
    let past = of(&python(
        &serde_json::json!({"round": 1, "head": HEAD, "findings": findings}),
    ));
    let was = [
        ("f1", State::Open),
        ("f2", State::Fixed),
        ("f3", State::Settled),
    ];
    assert_eq!(states(&past), was);

    let next = of(&posted(&past.after(
        HEAD,
        &review(&past),
        &Prompts::built_in(),
    )));

    assert_eq!(states(&next), was);
    assert_eq!(next.round, 2);
}
