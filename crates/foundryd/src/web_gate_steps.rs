use std::path::PathBuf;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::settings::CouncilLens;

use crate::factory::ledger::steps::{
    CouncilEnd, CouncilKind, CouncilSeatEnd, QueuedKind, Ruled, Ruling, Step,
};

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_gate_steps";

fn steps() -> Vec<Step> {
    let head = || "a".repeat(40);
    let next = || "b".repeat(40);
    let base = || "c".repeat(40);
    let review = |attempt, k, target: &str| Step::ReviewSessionRequested {
        attempt,
        k,
        head: head(),
        target: target.into(),
        workspace: "w1".into(),
    };
    let waiting = |attempt| Step::CiWaiting {
        attempt,
        head: next(),
        generation: 21,
        ms: 22,
        base: base(),
    };
    let gate = |k| Step::GateRequested {
        attempt: 1,
        k,
        head: head(),
        base: base(),
        target: "m1".into(),
    };
    let session = |attempt, k, head, criteria: &[&str]| Step::GateSessionRequested {
        attempt,
        k,
        head,
        base: base(),
        target: "m1".into(),
        criteria: criteria.iter().map(|one| (*one).to_owned()).collect(),
    };
    vec![
        Step::GateQueued {
            attempt: 1,
            kind: QueuedKind::Gate,
            ms: 23,
        },
        gate(11),
        Step::GateCouldNotRun {
            attempt: 1,
            k: 11,
            failures: 2,
            wait: "24".into(),
            reason: "the disk is full".into(),
        },
        gate(12),
        Step::GateEnded { k: 12, code: 0 },
        session(1, 13, head(), &["It saves the body", "It keeps two lines"]),
        Step::GateSessionRetried {
            attempt: 1,
            k: 13,
            failures: 3,
            reason: "the session stopped early".into(),
        },
        Step::GateSessionStarted {
            k: 13,
            session: "s1".into(),
        },
        Step::GateReceiptPassed { k: 13 },
        Step::ReviewRequested {
            attempt: 1,
            k: 14,
            head: head(),
            target: "m1".into(),
        },
        Step::ReviewCouldNotRun {
            attempt: 1,
            k: 14,
            failures: 4,
            wait: "25".into(),
            reason: "claude did not answer".into(),
        },
        review(1, 15, "m2"),
        Step::ReviewSaved {
            k: 15,
            status: "open".into(),
            round: 6,
            score: "3".into(),
            head: head(),
            blockers: 1,
            actions: 2,
            settled: 5,
            comment: "https://github.com/o/r/pull/9#issuecomment-31".into(),
            ids: vec!["f1".into(), "f2".into(), "f3".into()],
        },
        Step::RulingRequested {
            k: 1,
            head: head(),
            machine: "m2".into(),
            ids: vec!["f1".into(), "f2".into(), "f3".into()],
        },
        Step::RulingSaved {
            k: 1,
            comment: None,
            rulings: vec![Ruling {
                id: "f1".into(),
                ruling: Ruled::Wrong,
                reason: "a test pins it".into(),
            }],
        },
        Step::GateFailing {
            attempt: 1,
            kind: "review".into(),
        },
        Step::GateQueued {
            attempt: 2,
            kind: QueuedKind::Review,
            ms: 28,
        },
        Step::RulingSecretWaiting { k: 2 },
        Step::RulingGateRequested {
            attempt: 2,
            k: 16,
            head: head(),
            target: "m3".into(),
            from: 1,
        },
        Step::GatePassed { sha: head(), n: 7 },
        Step::ChecksWaiting {
            generation: 26,
            ms: 27,
        },
        review(2, 17, "m3"),
        Step::ReviewPassed { k: 17 },
        Step::CouncilRequested {
            attempt: 2,
            k: 18,
            head: head(),
            target: "m4".into(),
            workspace: "w1".into(),
            review: 8,
        },
        Step::CouncilMissing {
            kind: CouncilKind::Review,
            k: 18,
            missing: vec![CouncilAbsent {
                provider: foundry_proto::factory::Provider::Grok,
                reason: "not signed in".into(),
            }],
        },
        Step::CouncilSeats {
            kind: CouncilKind::Review,
            k: 18,
            seats: CouncilLens::ALL
                .into_iter()
                .map(|lens| crate::factory::worker::CouncilSeatStart {
                    provider: foundry_proto::factory::Provider::Claude,
                    lens,
                    model: "opus".into(),
                    effort: "high".into(),
                    account: None,
                    added: None,
                })
                .collect(),
        },
        Step::CouncilMissing {
            kind: CouncilKind::Review,
            k: 18,
            missing: Vec::new(),
        },
        Step::CouncilEnded {
            k: 18,
            end: CouncilEnd {
                seats: CouncilLens::ALL
                    .into_iter()
                    .map(|lens| CouncilSeatEnd {
                        lens,
                        model: "opus".into(),
                        effort: "high".into(),
                        ready: true,
                        win: None,
                        risk: None,
                    })
                    .collect(),
                clean: true,
                diff_facts: None,
                diff_facts_failed: String::new(),
            },
        },
        Step::CouncilSaved {
            pr: 9,
            kind: CouncilKind::Review,
            review: 8,
            head: head(),
            base: base(),
            clean: true,
            open: Vec::new(),
            closed: vec!["c1".into()],
            settled: Vec::new(),
        },
        Step::CouncilPosted { k: 18, comment: 32 },
        Step::GateHeadMoved {
            attempt: 2,
            head: next(),
        },
        waiting(3),
        session(3, 19, next(), &["It saves the body"]),
        Step::GateReceiptFailed { k: 19 },
        Step::ReviewRequested {
            attempt: 3,
            k: 20,
            head: next(),
            target: "m1".into(),
        },
        Step::ReviewDropped { k: 20 },
        Step::GateFailing {
            attempt: 3,
            kind: "receipt".into(),
        },
        Step::TurnRead { n: 2 },
        waiting(4),
        Step::GateMovedWhilePending {
            attempt: 4,
            head: head(),
        },
        waiting(5),
        Step::ReviewCarried {
            attempt: 5,
            reviewed: head(),
            head: next(),
        },
        Step::GateReadyMarked { attempt: 5 },
    ]
}

#[test]
fn the_committed_gate_steps_are_what_the_daemon_writes() {
    let texts: Vec<String> = steps().iter().map(Step::to_string).collect();
    for (step, text) in steps().iter().zip(&texts) {
        assert_eq!(&Step::parse(text), step, "{text}");
    }
    let expected = format!("{}\n", serde_json::to_string_pretty(&texts).unwrap());
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/generated/gate-steps.json");
    if std::env::var_os("FOUNDRY_BLESS").is_some_and(|v| v == "1") {
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    let file = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        file == expected,
        "web/src/generated/gate-steps.json is out of date with the steps the daemon writes; regenerate it with: {REGENERATE}, then make web/src/flow/gateLog.ts read them"
    );
}
