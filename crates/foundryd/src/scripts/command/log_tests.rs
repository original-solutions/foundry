use foundry_proto::units::EpochMs;
use serde_json::json;

use super::log;
use crate::factory::ledger::testing::run;
use crate::scripts::starts::{Ended, Outcome, Start, begin, end};

const MINUTE: u64 = 60_000;
const NOON: u64 = 1_798_804_800_000;

fn started(home: &std::path::Path, issue: u64, ended: Option<(Outcome, &str)>) {
    let start = Start {
        version: "1.2.0".into(),
        digest: "d1".into(),
        run: run(issue),
        event: "build.pull_request".into(),
        event_id: format!("{}/m/{issue}", run(issue)),
        at: EpochMs(NOON + issue * MINUTE),
        ended: None,
    };
    let path = begin(home, "preview-link", &start).unwrap();
    if let Some((outcome, log)) = ended {
        let ended = Ended {
            at: EpochMs(NOON + issue * MINUTE + 1_500),
            outcome,
            log: log.into(),
        };
        end(&path, &start, ended).unwrap();
    }
}

fn printed(home: &std::path::Path, name: &str) -> Result<String, String> {
    let mut out = Vec::new();
    log(home, name, &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

#[test]
fn each_start_is_printed_with_what_started_it_its_answer_and_its_log_newest_last() {
    let home = tempfile::tempdir().unwrap();
    let answer = json!({ "message": "the preview is up" });
    started(home.path(), 1, Some((Outcome::Answered(answer), "built\n")));
    let failed = Outcome::Failed("it exited with 1".into());
    started(home.path(), 2, Some((failed, "no such branch")));
    started(home.path(), 3, Some((Outcome::Stopped, "")));
    started(home.path(), 4, None);
    let of = |issue: u64, rest: &str| {
        format!(
            "2027-01-01T12:0{issue}:00Z  build.pull_request of {}  version 1.2.0 (d1)\n{rest}\n",
            run(issue)
        )
    };
    assert_eq!(
        printed(home.path(), "preview-link").unwrap(),
        [
            of(
                1,
                "answered after 1.5 s: {\"message\":\"the preview is up\"}\n  built"
            ),
            of(2, "failed after 1.5 s: it exited with 1\n  no such branch"),
            of(3, "stopped by Foundry after 1.5 s"),
            of(4, "still running"),
        ]
        .join("\n")
    );
}

#[test]
fn a_log_cannot_write_control_characters_on_the_terminal() {
    let home = tempfile::tempdir().unwrap();
    let failed = Outcome::Failed("bad \u{1b}[2J".into());
    let log = "a\tb\u{1b}]0;owned\u{7}\rc\u{9b}";
    started(home.path(), 1, Some((failed, log)));
    let printed = printed(home.path(), "preview-link").unwrap();
    assert!(printed.contains("  a\tb"), "{printed:?}");
    assert!(
        !printed
            .chars()
            .any(|one| one.is_control() && !matches!(one, '\n' | '\t')),
        "{printed:?}"
    );
}

#[test]
fn a_script_that_was_never_started_here_and_a_name_that_is_a_path_are_refused() {
    let home = tempfile::tempdir().unwrap();
    started(home.path(), 1, None);
    let absolute = home.path().join("script-starts/preview-link");
    for name in [
        "ticket-note",
        "../script-starts/preview-link",
        absolute.to_str().unwrap(),
        "",
    ] {
        assert_eq!(
            printed(home.path(), name).unwrap_err(),
            "no script of that name was started on this machine",
            "{name}"
        );
    }
}
