use super::*;
use crate::factory::gate::tests::out_of_memory::Counted;

const OOM_TAIL: &str = "$ cargo test\nerror: could not compile `app`\nsetup: the machine killed a process for lack of memory while cargo test ran\nsetup failed: cargo test exited 101\n";
const REASON: &str = "the gate's machine ran out of memory while `cargo test` ran, and killed a process that may not be the command's";

const OUTPUT: &str = "error: could not compile `app`\nsetup: the machine killed a process for lack of memory while cargo test ran";

fn stuck_text(reason: &str) -> String {
    format!(
        "the gate could not run: {reason}\n\nThe output of the last command that failed:\n\n{OUTPUT}"
    )
}

fn out_of_memory_on_record(rig: &mut Rig, run: &RunId, steps: &[String]) {
    place(rig, run, 1, 1);
    rig.write(
        run,
        Event::GateCleanupFailed {
            dir: gate::name(run, 1),
            error: OOM_TAIL.into(),
        },
    );
    rig.step(run, "gate-ended 1 101");
    for step in steps {
        rig.step(run, step);
    }
    show(rig, run, SessionState::Idle, 1, &[exited(1, 101)]);
}

fn nothing_sent_back(rig: &Rig, run: &RunId) {
    assert_eq!(sends(rig), vec![]);
    assert_eq!(event_count(rig, run, "gate_sent_back"), 0);
    assert_eq!(event_count(rig, run, "gate_command"), 0);
    assert_eq!(event_count(rig, run, "gate_finished"), 0);
}

fn passes_until_placed(rig: &mut Rig, run: &RunId, k: u32) -> u32 {
    show(rig, run, SessionState::Idle, 1, &[]);
    rig.worker.on_create(Ok(gate_ws(k)));
    for pass in 1..=20 {
        match go(rig, run) {
            GateStep::BackingOff { .. } => {}
            GateStep::Running => {
                show(rig, run, SessionState::Idle, 1, &[running(k)]);
                return pass;
            }
            other => panic!("gate {k} was not placed: {other:?}"),
        }
    }
    panic!("gate {k} was never placed");
}

#[test]
fn a_gate_whose_machine_ran_out_of_memory_could_not_run_and_is_tried_again() {
    let (mut rig, run, _hub) = built();
    rig.config.limits.gate_retries = 0;
    assert_eq!(
        gated(&mut rig, &run, 101, OOM_TAIL),
        GateStep::BackingOff { passes_left: 1 }
    );
    assert!(has_step(
        &rig,
        &run,
        &format!("gate-could-not-run 1 1 1 1 {REASON}")
    ));
    nothing_sent_back(&rig, &run);

    assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
    assert_eq!(archived(&rig), vec![gate_ws(1)]);
    assert_eq!(passes_until_placed(&mut rig, &run, 2), 1);
    assert!(has_step(&rig, &run, &format!("gate-requested 1 2 {HEAD}")));
    assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);

    let step = ends(&mut rig, &run, 1, 2, 101, FAIL_TAIL);
    assert_stuck(
        &rig,
        &run,
        &step,
        "gate-retries-used-up",
        "the gate failed after 1 attempt: `cargo test` failed (exit code 101)",
    );
}

#[test]
fn a_gate_that_passes_after_one_whose_machine_ran_out_of_memory_passes() {
    let (mut rig, run, _hub) = built();
    gated(&mut rig, &run, 101, OOM_TAIL);
    passes_until_placed(&mut rig, &run, 2);
    assert_eq!(
        ends(&mut rig, &run, 1, 2, 0, PASS_TAIL),
        GateStep::Passed { pr: 12 }
    );
    assert_eq!(event_count(&rig, &run, "gate_sent_back"), 0);
}

#[test]
fn what_the_real_setup_prints_when_the_count_rises_is_what_the_gate_reads() {
    let counted = Counted::at(4);
    let command = format!("{}; exit 101", counted.rises_to(5));
    let (tail, code) = counted.run_in("/bin/sh", "", &[&command]).unwrap();
    let (mut rig, run, _hub) = built();
    rig.config.gate = vec![command.clone()];
    assert_eq!(
        gated(&mut rig, &run, code, &tail),
        GateStep::BackingOff { passes_left: 1 },
        "{tail:?}"
    );
    assert!(has_step(
        &rig,
        &run,
        &format!(
            "gate-could-not-run 1 1 1 1 the gate's machine ran out of memory while `{command}` ran, and killed a process that may not be the command's"
        )
    ));
    nothing_sent_back(&rig, &run);
}

#[test]
fn the_fifth_gate_whose_machine_ran_out_of_memory_makes_the_run_stuck() {
    let (mut rig, run, _hub) = built();
    rig.config.limits.gate_retries = 0;
    let mut waits = vec![];
    let mut step = gated(&mut rig, &run, 101, OOM_TAIL);
    for k in 2..=5 {
        waits.push(passes_until_placed(&mut rig, &run, k));
        step = ends(&mut rig, &run, 1, k, 101, OOM_TAIL);
    }
    assert_eq!(waits, [2, 3, 5, 9]);
    assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 5);
    nothing_sent_back(&rig, &run);
    let GateStep::Stuck { reason } = &step else {
        panic!("expected a stuck run, got {step:?}");
    };
    assert_eq!(*reason, stuck_text(REASON));
    assert!(has_step(
        &rig,
        &run,
        &format!("stuck-detail {}", stuck_text(REASON))
    ));
    let comments = rig.sim.comments();
    assert!(
        comments
            .iter()
            .any(|comment| comment.contains("the gate could not run")),
        "{comments:?}"
    );
    assert!(
        comments
            .iter()
            .all(|comment| !comment.contains("could not compile")),
        "{comments:?}"
    );
    let finish = rig.events(&run).pop().unwrap();
    assert_eq!(finish.cause.unwrap()["reason"], "gate-could-not-run");
}

#[test]
fn a_memory_line_for_a_command_that_is_not_the_one_that_failed_is_a_gate_failure() {
    let (mut rig, run, _hub) = built();
    rig.config.provision = vec!["npm ci".into()];
    let tail = "$ npm ci\nsetup: the machine killed a process for lack of memory while npm ci ran\n$ cargo test\nthread panicked: boom\nsetup failed: cargo test exited 101\n";
    assert_eq!(
        gated(&mut rig, &run, 101, tail),
        GateStep::SentBack { attempt: 1 }
    );
    assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 0);
    assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
}

#[test]
fn a_memory_line_in_a_gate_that_exited_0_is_a_pass() {
    let (mut rig, run, _hub) = built();
    let tail = "$ cargo test\nsetup: the machine killed a process for lack of memory while cargo test ran\nsetup failed: cargo test exited 0\nrunning 3 tests\n";
    assert_eq!(gated(&mut rig, &run, 0, tail), GateStep::Passed { pr: 12 });
    assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 0);
}

#[test]
fn a_command_stopped_at_its_time_limit_is_a_gate_failure_whatever_the_count_did() {
    let limit = gate::COMMAND_LIMIT.as_secs();
    for ending in [
        format!("ran past {limit} s and was stopped"),
        "exited 124".to_string(),
    ] {
        let (mut rig, run, _hub) = built();
        let tail = format!(
            "$ cargo test\nsetup: the machine killed a process for lack of memory while cargo test ran\nsetup failed: cargo test {ending}\n"
        );
        assert_eq!(
            gated(&mut rig, &run, 124, &tail),
            GateStep::SentBack { attempt: 1 },
            "{ending}"
        );
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 0, "{ending}");
    }
}

#[test]
fn a_restart_between_the_output_and_the_next_step_gives_one_gate_that_could_not_run() {
    for recorded in 0..=2 {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.write(
            &run,
            Event::GateCleanupFailed {
                dir: gate::name(&run, 1),
                error: OOM_TAIL.into(),
            },
        );
        if recorded > 0 {
            rig.step(&run, "gate-ended 1 101");
        }
        if recorded > 1 {
            rig.step(&run, &format!("gate-could-not-run 1 1 1 1 {REASON}"));
        }
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        if recorded < 2 {
            assert_eq!(
                go(&rig, &run),
                GateStep::BackingOff { passes_left: 1 },
                "{recorded} steps recorded"
            );
        }
        assert_eq!(
            go(&rig, &run),
            GateStep::BackingOff { passes_left: 0 },
            "{recorded} steps recorded"
        );
        assert_eq!(archived(&rig), vec![gate_ws(1)], "{recorded}");
        passes_until_placed(&mut rig, &run, 2);
        assert_eq!(
            rig.steps(&run)
                .iter()
                .filter(|step| step.starts_with("gate-could-not-run "))
                .cloned()
                .collect::<Vec<_>>(),
            [format!("gate-could-not-run 1 1 1 1 {REASON}")],
            "{recorded} steps recorded"
        );
        nothing_sent_back(&rig, &run);
    }
}

#[test]
fn a_secret_in_the_command_that_ran_out_of_memory_is_hidden_in_the_reason() {
    let (mut rig, run, hub) = built();
    let command = "cargo test --token hunter2";
    rig.config.gate = vec![command.into()];
    let tail = OOM_TAIL.replace("cargo test", command);
    place(&mut rig, &run, 1, 1);
    rig.tracker = Hiding::new(
        hub.clone(),
        Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
    );
    show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
    rig.worker.on_tail(Ok(tail));
    assert!(try_go(&rig, &run).is_err());
    assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 0);

    rig.tracker = Hiding::new(
        hub.clone(),
        Arc::new(|text: &str| text.replace("hunter2", "***")),
    );
    assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
    assert!(has_step(
        &rig,
        &run,
        "gate-could-not-run 1 1 1 1 the gate's machine ran out of memory while `cargo test --token ***` ran, and killed a process that may not be the command's"
    ));
    nothing_sent_back(&rig, &run);
}

#[test]
fn a_restart_after_the_fifth_failure_keeps_the_failed_commands_output_in_the_stuck_text() {
    let memory = vec![format!("gate-could-not-run 1 1 5 - {REASON}")];
    let then_disk = vec![
        format!("gate-could-not-run 1 1 4 8 {REASON}"),
        "gate-could-not-run 1 0 5 - disk full".to_owned(),
    ];
    for (steps, last) in [(memory, REASON), (then_disk, "disk full")] {
        let (mut rig, run, _hub) = built();
        out_of_memory_on_record(&mut rig, &run, &steps);
        assert_eq!(
            go(&rig, &run),
            GateStep::Stuck {
                reason: stuck_text(last)
            }
        );

        let (mut rig, run, _hub) = built();
        out_of_memory_on_record(&mut rig, &run, &steps);
        assert_eq!(
            interrupted(&rig.ctx(), &run, &rig.events(&run)).unwrap(),
            Interrupted::Stuck {
                reason: stuck_text(last)
            }
        );
    }
}

#[test]
fn a_secret_in_the_output_of_the_failed_command_is_hidden_in_the_stuck_text() {
    let (mut rig, run, hub) = built();
    out_of_memory_on_record(
        &mut rig,
        &run,
        &[format!("gate-could-not-run 1 1 5 - {REASON}")],
    );
    rig.tracker = Hiding::new(
        hub.clone(),
        Arc::new(|text: &str| text.replace("could not compile", "***")),
    );
    assert_eq!(
        go(&rig, &run),
        GateStep::Stuck {
            reason: stuck_text(REASON).replace("could not compile", "***")
        }
    );
}

#[test]
fn a_provision_command_that_failed_for_lack_of_memory_could_not_run() {
    let (mut rig, run, _hub) = built();
    rig.config.provision = vec!["npm ci".into()];
    let tail = "$ npm ci\nKilled\nsetup: the machine killed a process for lack of memory while npm ci ran\nsetup failed: npm ci exited 1\n";
    assert_eq!(
        gated(&mut rig, &run, 1, tail),
        GateStep::BackingOff { passes_left: 1 }
    );
    assert!(has_step(
        &rig,
        &run,
        "gate-could-not-run 1 1 1 1 the gate's machine ran out of memory while `npm ci` ran, and killed a process that may not be the command's"
    ));
    nothing_sent_back(&rig, &run);
}

#[test]
fn a_verdict_that_memory_cannot_change_is_archived_before_its_output_is_read() {
    for (code, tail) in [(0, PASS_TAIL), (124, FAIL_TAIL)] {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
        );
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, code)]);
        rig.worker.on_tail(Ok(tail.into()));
        let _ = try_go(&rig, &run);
        assert_eq!(archived(&rig), vec![gate_ws(1)], "exit {code}");
    }
}
