use super::*;

const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

fn queued(kind: &str) -> Line {
    step(12 * MINUTE, &format!("gate-queued 1 {kind} 1000"))
}

fn over(ms: u64, reason: &str) -> Line {
    with_cause(
        step(ms, "machine-wait-over"),
        json!({"step": "advance", "reason": reason}),
    )
}

fn at_work(ms: u64) -> Line {
    over(ms, "session-at-work")
}

fn queued_then(then: Vec<Line>) -> Seen {
    let to_queue = vec![
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(0, "triage", "building"),
        line(
            10 * MINUTE,
            "pr_opened",
            json!({"pr": 12, "url": "https://github.com/rawphp/softfac/pull/12"}),
        ),
        queued("gate"),
    ];
    seen_of(&plus(&to_queue, then))
}

#[test]
fn time_in_the_gate_queue_is_not_worked_and_the_time_before_it_is() {
    for kind in ["gate", "review", "council"] {
        let seen = seen_of(&[
            line(0, "claimed", json!({})),
            moved(0, "ready", "triage"),
            moved(0, "triage", "building"),
            queued(kind),
        ]);
        assert_eq!(seen.worked_ms, 12 * MINUTE, "{kind}");
        assert_eq!(seen.working_since, None, "{kind}");
        assert_eq!(
            worked_ms_at(&seen, 5000 * MINUTE, &[]),
            12 * MINUTE,
            "{kind}"
        );
    }
}

#[test]
fn work_that_starts_again_after_the_queue_counts() {
    for then in [
        line(
            50 * MINUTE,
            "gate_sent_back",
            json!({"attempt": 1, "run_ordinal": 1}),
        ),
        step(50 * MINUTE, "gate-sending 1 1"),
        step(50 * MINUTE, "send-typed forward-comment c1"),
        launched(50 * MINUTE),
    ] {
        let seen = queued_then(vec![then]);
        assert_eq!(seen.worked_ms, 12 * MINUTE);
        assert_eq!(seen.working_since, Some(50 * MINUTE));
        assert_eq!(worked_ms_at(&seen, 57 * MINUTE, &[]), 19 * MINUTE);
    }
}

fn exits() -> [String; 7] {
    let id = "00000000-0000-0000-0000-0000000006a7";
    [
        format!("gate-requested 1 1 {HEAD} {HEAD} target"),
        format!("gate-session-requested 1 1 {HEAD} {HEAD} target"),
        format!("ruling-gate-requested 2 1 {HEAD} target 1"),
        format!("review-requested 1 1 {HEAD} target"),
        format!("review-session-requested 1 1 {HEAD} target {id}"),
        format!("council-requested 1 1 {HEAD} target {id} 1"),
        format!("gate-created 1 {id}"),
    ]
}

#[test]
fn a_slot_that_frees_ends_the_wait_and_the_time_after_it_counts() {
    for exit in exits() {
        for (before, worked) in [
            (vec![], 12),
            (
                vec![at_work(30 * MINUTE), step(35 * MINUTE, "turn-read 2")],
                17,
            ),
        ] {
            let mut then = before;
            then.push(step(50 * MINUTE, &exit));
            then.push(step(51 * MINUTE, "turn-read 3"));
            let seen = queued_then(then);
            assert_eq!(seen.worked_ms, worked * MINUTE, "{exit}");
            assert_eq!(seen.working_since, Some(50 * MINUTE), "{exit}");
            assert!(!seen.gate_queue_holds, "{exit}");
        }
    }
}

#[test]
fn a_slot_given_after_the_place_in_the_queue_is_written_again_still_counts() {
    for exit in exits() {
        let seen = queued_then(vec![
            step(20 * MINUTE, "gate-queued 1 gate 2000"),
            step(50 * MINUTE, &exit),
        ]);
        assert_eq!(seen.worked_ms, 12 * MINUTE, "{exit}");
        assert_eq!(seen.working_since, Some(50 * MINUTE), "{exit}");
    }
}

#[test]
fn a_slot_given_while_the_session_is_at_work_leaves_its_clock_running() {
    for exit in exits() {
        let seen = queued_then(vec![
            at_work(30 * MINUTE),
            step(50 * MINUTE, &exit),
            step(51 * MINUTE, "turn-read 2"),
        ]);
        assert_eq!(seen.worked_ms, 12 * MINUTE, "{exit}");
        assert_eq!(seen.working_since, Some(30 * MINUTE), "{exit}");
    }
}

#[test]
fn a_gate_that_moves_on_after_its_slot_is_given_keeps_the_clock_running() {
    for (first, next) in exits().iter().flat_map(|a| exits().map(|b| (a.clone(), b))) {
        let seen = queued_then(vec![step(50 * MINUTE, &first), step(55 * MINUTE, &next)]);
        assert_eq!(seen.worked_ms, 12 * MINUTE, "{first}, {next}");
        assert_eq!(seen.working_since, Some(50 * MINUTE), "{first}, {next}");
    }
}

#[test]
fn a_gate_that_never_queued_leaves_the_clock_running() {
    for exit in exits() {
        let seen = seen_of(&[
            line(0, "claimed", json!({})),
            moved(0, "ready", "triage"),
            moved(0, "triage", "building"),
            step(12 * MINUTE, &exit),
        ]);
        assert_eq!(seen.worked_ms, 0, "{exit}");
        assert_eq!(seen.working_since, Some(0), "{exit}");
    }
}

#[test]
fn a_slot_that_frees_leaves_a_clock_held_before_the_queue_held() {
    for exit in exits() {
        for (before, worked) in [(vec![], 10), (vec![at_work(30 * MINUTE)], 30)] {
            let mut lines = vec![
                line(0, "claimed", json!({})),
                moved(0, "ready", "triage"),
                moved(0, "triage", "building"),
                step(10 * MINUTE, &format!("gate-passed {HEAD} 1")),
                queued("review"),
            ];
            lines.extend(before);
            lines.push(step(50 * MINUTE, &exit));
            let seen = seen_of(&lines);
            assert_eq!(seen.worked_ms, worked * MINUTE, "{exit}");
            assert_eq!(seen.working_since, None, "{exit}");
            assert!(!seen.gate_queue_holds, "{exit}");
        }
    }
}

#[test]
fn a_session_seen_at_work_in_the_queue_counts_until_its_turn_is_read() {
    for reason in ["session-at-work", "session-ended"] {
        let back = queued_then(vec![over(50 * MINUTE, reason)]);
        assert_eq!(back.working_since, Some(50 * MINUTE), "{reason}");
    }

    let read = queued_then(vec![at_work(50 * MINUTE), step(55 * MINUTE, "turn-read 2")]);
    assert_eq!(read.worked_ms, 17 * MINUTE);
    assert_eq!(read.working_since, None);

    let again = queued_then(vec![
        at_work(50 * MINUTE),
        step(55 * MINUTE, "turn-read 2"),
        at_work(80 * MINUTE),
    ]);
    assert_eq!(again.worked_ms, 17 * MINUTE);
    assert_eq!(again.working_since, Some(80 * MINUTE));
}

#[test]
fn a_wait_for_a_machine_that_ends_in_the_queue_leaves_the_clock_held() {
    for reason in ["machine-wait-over", "hears-again"] {
        let seen = queued_then(vec![over(50 * MINUTE, reason)]);
        assert_eq!(seen.worked_ms, 12 * MINUTE, "{reason}");
        assert_eq!(seen.working_since, None, "{reason}");
    }
}

#[test]
fn a_session_at_work_starts_only_the_clock_the_queue_holds() {
    for hold in [
        step(20 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
        line(
            20 * MINUTE,
            "gate_checkout",
            json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": ""}),
        ),
        step(20 * MINUTE, &format!("gate-passed {HEAD} 1")),
        moved(20 * MINUTE, "building", "pr-open"),
    ] {
        let seen = queued_then(vec![hold, at_work(50 * MINUTE)]);
        assert_eq!(seen.worked_ms, 12 * MINUTE);
        assert_eq!(seen.working_since, None);
    }
}

#[test]
fn a_gate_that_left_the_queue_for_its_host_counts_until_it_is_queued_again() {
    let left = || {
        vec![
            step(
                20 * MINUTE,
                &format!("gate-requested 1 1 {HEAD} {HEAD} vims"),
            ),
            step(30 * MINUTE, "gate-queued 1 gate 1000"),
            over(50 * MINUTE, "gate-queue-left"),
            step(55 * MINUTE, "turn-read 2"),
        ]
    };
    let seen = queued_then(left());
    assert_eq!(seen.worked_ms, 22 * MINUTE);
    assert_eq!(worked_ms_at(&seen, 60 * MINUTE, &[]), 32 * MINUTE);
    assert!(seen.clock_runs() && !seen.gate_queue_holds);

    let seen = queued_then(plus(
        &left(),
        vec![step(70 * MINUTE, "gate-queued 1 gate 1000")],
    ));
    assert_eq!(worked_ms_at(&seen, 900 * MINUTE, &[]), 42 * MINUTE);
    assert!(!seen.clock_runs() && seen.gate_queue_holds);
}

#[test]
fn a_gate_queued_again_after_the_session_came_back_holds_the_clock_again() {
    let again = || {
        vec![
            at_work(50 * MINUTE),
            step(60 * MINUTE, "gate-queued 1 gate 1000"),
        ]
    };
    let seen = queued_then(again());
    assert_eq!(worked_ms_at(&seen, 900 * MINUTE, &[]), 22 * MINUTE);
    assert!(!seen.clock_runs() && seen.gate_queue_holds);

    let seen = queued_then(plus(&again(), vec![over(70 * MINUTE, "gate-queue-left")]));
    assert_eq!(worked_ms_at(&seen, 75 * MINUTE, &[]), 27 * MINUTE);
}

#[test]
fn a_clock_held_before_the_queue_stays_held_when_the_gate_leaves_it() {
    for between in [
        vec![],
        vec![
            at_work(50 * MINUTE),
            step(60 * MINUTE, "gate-queued 1 gate 1000"),
        ],
    ] {
        let worked = 10 + 10 * u64::from(!between.is_empty());
        let mut events = vec![
            line(0, "claimed", json!({})),
            moved(0, "ready", "triage"),
            moved(0, "triage", "building"),
            step(10 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
            queued("gate"),
        ];
        events.extend(between);
        events.push(over(70 * MINUTE, "gate-queue-left"));
        let seen = seen_of(&events);
        assert_eq!(worked_ms_at(&seen, 900 * MINUTE, &[]), worked * MINUTE);
        assert!(!seen.clock_runs() && !seen.gate_queue_holds);
    }
}

#[test]
fn the_clock_does_not_run_for_the_queue_once_the_run_is_not_building() {
    let seen = queued_then(vec![
        moved(15 * MINUTE, "building", "pr-open"),
        step(
            18 * MINUTE,
            &format!("gate-session-requested 1 1 {HEAD} {HEAD} target"),
        ),
        step(20 * MINUTE, "gate-session-started 1 session"),
    ]);
    assert!(seen.working_since.is_some());
    assert!(!seen.clock_runs());
}

#[test]
fn a_gate_queued_while_the_run_is_not_building_holds_no_clock() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(0, "triage", "building"),
        moved(10 * MINUTE, "building", "pr-open"),
        queued("gate"),
        at_work(50 * MINUTE),
    ]);
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, None);
    assert!(!seen.gate_queue_holds);
}
