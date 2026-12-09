//! A Vims run's gate (P2c, V6, V12, V14, "How a run maps": `create`, one commit, and "Source
//! key"): a fresh workspace made with `--egress closed` from the round's gate key, a read-only
//! grant that is gone before the commit is checked out, then the coordinator's `provision` and
//! `gate`, and the workspace removed when the gate ends. Replies to the gate's own calls are
//! scripted by their keys and operation ids, so no test depends on the order of the calls.

use super::*;
use crate::factory::gate as fleet_gate;
use crate::factory::vims::gate as vims_gate;

const HEAD: &str = "3333333333333333333333333333333333333333";
const CONNECTIONS: &str = r#"[{"id":"conn_slack","provider":"slack"},{"id":"conn_gh","provider":"github","name":"GitHub"},{"id":"conn_gh2","provider":"github"}]"#;
fn gate_template() -> String {
    real::template(
        "widgets-gate",
        Some("golden:gate9"),
        &[("acme/widgets", "/workspace/gated")],
        None,
    )
}

const WORD: &str = "ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC";
const LINK: &str = "https://github.com/acme/widgets/pull/9";

fn gate_id(k: u32) -> WorkspaceId {
    workspace_id(&run(), Role::Gate(k))
}

fn gate_terminal(k: u32) -> TerminalId {
    setup_terminal(&run(), Role::Gate(k))
}

/// The coordinator's commands for a gate: the default branch's `provision` then its `gate`, as
/// `factory::gate::request` gives them, which the rig's config is (`cargo fetch`, then `make`).
fn commands() -> Vec<String> {
    vec!["cargo fetch".into(), "make".into()]
}

/// The coordinator's request for the `k`-th gate of the run on `sha`, with `commands`.
fn gate_request(k: u32, sha: &str, commands: Vec<String>) -> CreateWorkspace {
    CreateWorkspace {
        setup: Setup::Commands {
            commands,
            limit_secs: 1800,
        },
        ..request(
            &format!("fac/7-1-g{k}"),
            Checkout::Commit { sha: sha.into() },
        )
    }
}

fn running(id: &str) -> String {
    format!(r#"{{"id":"{id}","status":"running"}}"#)
}

fn exited(id: &str, code: i32) -> String {
    format!(r#"{{"id":"{id}","status":"succeeded","exitCode":{code}}}"#)
}

fn key_of(k: u32, step: &str) -> String {
    format!("foundry:acme__widgets__7__1:g{k}:{step}:1")
}

/// The build of the round, set up, so the record holds its gate key.
fn round(rig: &Rig) {
    rig.script_build(3);
    rig.create_build().unwrap();
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
    }
    assert_eq!(rig.state.setup(build_id()), SetupState::Done);
}

/// Everything gate `k` needs from Vims, each step answered by its key or its operation: the
/// template read for the checkout's path, the connections, the closed create, the grant and its
/// removal, and one operation for each step that runs a command, finished with the exit code
/// `codes` gives that step (0 when it gives none).
fn script_gate(rig: &Rig, k: u32, codes: &[(&str, i32)]) {
    script_gate_with(rig, k, codes, &[CONNECTIONS; 6]);
}

/// [`script_gate`] with the answers of `connection list`, in the order they are asked.
fn script_gate_with(rig: &Rig, k: u32, codes: &[(&str, i32)], connections: &[&str]) {
    rig.on("templates show", &template());
    for list in connections {
        rig.on("connection list", list);
    }
    let new = format!("op_g{k}new");
    rig.fake.when(
        "new",
        &key_of(k, "create"),
        Reply::ok(format!(
            r#"{{"id":"{new}","status":"running","workspaceId":"wsp_g{k}"}}"#
        )),
    );
    rig.fake.when(
        "operation show",
        &new,
        Reply::ok(format!(
            r#"{{"id":"{new}","status":"succeeded","workspaceId":"wsp_g{k}"}}"#
        )),
    );
    rig.fake.when(
        "workspace turn-grant put",
        &key_of(k, "grant"),
        Reply::ok("{}"),
    );
    rig.fake.when(
        "workspace turn-grant rm",
        &key_of(k, "ungrant"),
        Reply::ok("{}"),
    );
    for step in ["fetch", "checkout", "provision:1", "gate:1"] {
        let op = format!("op_g{k}_{}", step.replace(':', ""));
        let code = codes
            .iter()
            .find(|(named, _)| *named == step)
            .map_or(0, |(_, code)| *code);
        rig.fake
            .when("exec", &key_of(k, step), Reply::ok(running(&op)));
        rig.fake
            .when("operation show", &op, Reply::ok(exited(&op, code)));
    }
}

/// Advances gate `k` until its setup has settled, at most `passes` times.
fn settle(rig: &Rig, k: u32, passes: usize) -> SetupState {
    for _ in 0..passes {
        if rig.state.setup(gate_id(k)) != SetupState::Running {
            break;
        }
        rig.worker().advance(gate_id(k)).unwrap();
    }
    rig.state.setup(gate_id(k))
}

/// The keyed calls made of gate `k`, as `<command> <step>`, in order.
fn gate_steps(rig: &Rig, k: u32) -> Vec<String> {
    let prefix = format!("foundry:acme__widgets__7__1:g{k}:");
    rig.fake
        .calls()
        .iter()
        .filter_map(|c| {
            let step = c.key()?.strip_prefix(&prefix)?;
            let step = step.rsplit_once(':').map_or(step, |(step, _)| step);
            Some(format!("{} {step}", c.command()))
        })
        .collect()
}

fn call_keyed(rig: &Rig, key: &str) -> Call {
    rig.fake
        .calls()
        .into_iter()
        .find(|c| c.key() == Some(key))
        .unwrap_or_else(|| panic!("no call keyed {key}"))
}

/// The command a call runs with `bash -lc`.
fn command_run(call: &Call) -> String {
    call.argv().last().unwrap().clone()
}

fn gate_entry(rig: &Rig, k: u32) -> VimsWorkspace {
    rig.record()
        .into_iter()
        .find(|w| w.role == Role::Gate(k))
        .expect("the gate's record")
}

#[test]
fn a_round_s_first_create_records_the_build_template_s_key_as_its_gate_key_when_none_is_named() {
    let rig = Rig::new();
    round(&rig);
    let entry = rig.entry();
    assert_eq!(entry.source, "golden:abc123");
    assert_eq!(entry.gate_source.as_deref(), Some("golden:abc123"));
    // Written with the build's own key, before its create was sent.
    let (_, held) = rig
        .spy
        .seen
        .lock()
        .unwrap()
        .iter()
        .find(|(call, _)| call.command() == "new")
        .cloned()
        .unwrap();
    assert_eq!(
        held.and_then(|held| held.gate_source).as_deref(),
        Some("golden:abc123")
    );
}

/// A worker whose project names a gate template.
fn with_gate_template(rig: &Rig) -> VimsWorker<'_> {
    with_gate_template_state(rig, rig.state.clone())
}

/// [`with_gate_template`] with a state of its own: a coordinator that was killed and started
/// again.
fn with_gate_template_state(rig: &Rig, state: Arc<VimsState>) -> VimsWorker<'_> {
    let mut scope = Rig::scope();
    scope.options.gate_template = "widgets-gate".into();
    VimsWorker::read(
        Some(rig.spy.clone()),
        state,
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        scope,
    )
    .unwrap()
}

#[test]
fn a_round_s_gate_key_is_the_gate_template_s_and_its_gates_are_made_from_it_and_checked_out_at_its_path()
 {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake
        .when("templates show", "widgets-gate", Reply::ok(gate_template()));
    with_gate_template(&rig)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let entry = rig.entry();
    assert_eq!(entry.source, "golden:abc123");
    assert_eq!(entry.gate_source.as_deref(), Some("golden:gate9"));
    // Both keys were in the record before the round's first create.
    let news: Vec<_> = rig
        .spy
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(call, _)| call.command() == "new")
        .cloned()
        .collect();
    assert_eq!(
        news[0].1.as_ref().unwrap().gate_source.as_deref(),
        Some("golden:gate9")
    );

    // The template moves after the round began: the gate is made from the key on record, and
    // its checkout's path is the gate template's.
    rig.fake.when(
        "templates show",
        "widgets-gate",
        Reply::ok(gate_template().replace("golden:gate9", "golden:moved")),
    );
    script_gate(&rig, 1, &[]);
    with_gate_template(&rig)
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let new = call_keyed(&rig, &key_of(1, "create"));
    assert_eq!(new.argv()[1], "golden:gate9");
    assert_eq!(gate_entry(&rig, 1).source, "golden:gate9");
    for _ in 0..2 {
        with_gate_template(&rig).advance(gate_id(1)).unwrap();
    }
    let fetch = call_keyed(&rig, &key_of(1, "fetch")).argv();
    let at = fetch.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(fetch[at + 1], "workspace/gated");
}

#[test]
fn a_gate_is_made_closed_granted_fetched_ungranted_and_checked_out_with_no_branch_before_its_commands()
 {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    let id = rig
        .worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(id, gate_id(1));
    assert_eq!(settle(&rig, 1, 10), SetupState::Done);
    assert_eq!(
        gate_steps(&rig, 1),
        [
            "new create",
            "workspace turn-grant put grant",
            "exec fetch",
            "workspace turn-grant rm ungrant",
            "exec checkout",
            "exec provision:1",
            "exec gate:1",
        ]
    );
    // A fresh workspace with closed egress, from the round's gate key.
    let new = call_keyed(&rig, &key_of(1, "create")).argv();
    assert_eq!(
        new[..5],
        ["new", "golden:abc123", "--no-wait", "--egress", "closed"]
    );
    // The grant: read-only, on the first GitHub connection, for the gate, for 10 minutes; its
    // removal names the same.
    let grant = call_keyed(&rig, &key_of(1, "grant")).argv();
    assert_eq!(
        grant[..12],
        [
            "workspace",
            "turn-grant",
            "put",
            "wsp_g1",
            "--turn",
            "gate",
            "--read-only",
            "conn_gh",
            "--for",
            "10m",
            "--idempotency-key",
            &key_of(1, "grant"),
        ]
    );
    let ungrant = call_keyed(&rig, &key_of(1, "ungrant")).argv();
    assert_eq!(
        ungrant[..7],
        [
            "workspace",
            "turn-grant",
            "rm",
            "wsp_g1",
            "--turn",
            "gate",
            "conn_gh"
        ]
    );
    // The head commit fetched, then checked out with no branch; hooks off and every name after
    // `--`.
    let fetch = command_run(&call_keyed(&rig, &key_of(1, "fetch")));
    assert_eq!(
        fetch,
        format!("git -c core.hooksPath=/dev/null fetch --quiet --no-tags -- origin '{HEAD}'")
    );
    let checkout = command_run(&call_keyed(&rig, &key_of(1, "checkout")));
    assert_eq!(
        checkout,
        format!("git -c core.hooksPath=/dev/null switch --quiet --detach -- '{HEAD}'")
    );
    // The coordinator's commands, each in the checkout of the template, under 30 minutes.
    let provision = call_keyed(&rig, &key_of(1, "provision:1"));
    assert_eq!(command_run(&provision), "cargo fetch");
    let gate = call_keyed(&rig, &key_of(1, "gate:1"));
    assert_eq!(command_run(&gate), "make");
    let argv = gate.argv();
    let at = argv.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(argv[at + 1], "workspace/widgets");
    let at = argv.iter().position(|a| a == "--timeout").unwrap();
    assert_eq!(argv[at + 1], "1800");
    // The record says what it was made with.
    let entry = gate_entry(&rig, 1);
    assert_eq!(entry.source, "golden:abc123");
    assert_eq!(entry.commit, HEAD);
    assert_eq!(entry.provisions, Some(1));
    assert_eq!(entry.setup[2..], ["cargo fetch", "make"]);
    assert_eq!(entry.vims_id.as_deref(), Some("wsp_g1"));
    // A gate that passed reads as a setup that exited 0.
    assert_eq!(
        as_terminal(&rig.state.setup(gate_id(1))),
        (TerminalState::Exited, Some(0))
    );
}

#[test]
fn a_gate_whose_grant_is_not_yet_seen_gone_sends_no_checkout_until_it_is() {
    let rig = Rig::new();
    round(&rig);
    // The removal is under way when it answers, and still under way when first read. Scripted
    // before the rest of the gate's replies, since the first reply of a key's queue answers.
    rig.fake.when(
        "workspace turn-grant rm",
        &key_of(1, "ungrant"),
        Reply::ok(running("op_rm")),
    );
    rig.fake
        .when("operation show", "op_rm", Reply::ok(running("op_rm")));
    rig.fake.when(
        "operation show",
        "op_rm",
        Reply::ok(r#"{"id":"op_rm","status":"succeeded"}"#),
    );
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    for _ in 0..2 {
        rig.worker().advance(gate_id(1)).unwrap();
    }
    assert!(
        !gate_steps(&rig, 1).contains(&"exec checkout".to_owned()),
        "{:?}",
        gate_steps(&rig, 1)
    );
    // Read again, still under way: still no checkout.
    rig.worker().advance(gate_id(1)).unwrap();
    assert!(!gate_steps(&rig, 1).contains(&"exec checkout".to_owned()));
    // Seen finished: the grant has gone, and only then is the commit checked out.
    rig.worker().advance(gate_id(1)).unwrap();
    let steps = gate_steps(&rig, 1);
    let removed = steps
        .iter()
        .position(|s| s == "workspace turn-grant rm ungrant")
        .unwrap();
    let checked_out = steps.iter().position(|s| s == "exec checkout").unwrap();
    assert!(removed < checked_out, "{steps:?}");
    assert_eq!(settle(&rig, 1, 6), SetupState::Done);
}

#[test]
fn a_grant_that_is_not_seen_gone_is_a_gate_that_could_not_run_and_checks_nothing_out() {
    for answer in [
        Reply::refused("PERMISSION_DENIED", "no"),
        Reply::ok(r#"{"id":"op_rm","status":"failed","error":"BOOM"}"#),
        Reply::ok(r#"{"id":"wsp_g1","status":"running"}"#),
    ] {
        let rig = Rig::new();
        round(&rig);
        rig.fake
            .when("workspace turn-grant rm", &key_of(1, "ungrant"), answer);
        script_gate(&rig, 1, &[]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        let settled = settle(&rig, 1, 6);
        assert!(
            matches!(settled, SetupState::CouldNotRun { .. }),
            "{settled:?}"
        );
        assert_eq!(
            as_terminal(&settled),
            (TerminalState::Exited, None),
            "a gate that could not run, never one that failed"
        );
        let steps = gate_steps(&rig, 1);
        assert!(!steps.contains(&"exec checkout".to_owned()), "{steps:?}");
        assert!(!steps.iter().any(|s| s.contains("gate:1")), "{steps:?}");
        assert!(
            rig.worker()
                .tail(gate_terminal(1))
                .unwrap()
                .contains("ungrant"),
            "the tail says why"
        );
    }
}

#[test]
fn a_create_grant_fetch_or_checkout_that_fails_is_a_gate_that_could_not_run() {
    // A step that ran and failed, or that Vims refused.
    for (failing, reply) in [
        ("create", None),
        ("grant", Some(Reply::refused("FORBIDDEN", "no grant"))),
        ("fetch", Some(Reply::ok(exited("op_g1_fetch", 128)))),
        ("checkout", Some(Reply::ok(exited("op_g1_checkout", 1)))),
    ] {
        let rig = Rig::new();
        round(&rig);
        match (failing, reply) {
            ("create", _) => rig.fake.when(
                "operation show",
                "op_g1new",
                Reply::ok(r#"{"id":"op_g1new","status":"failed","error":"NO_HOST"}"#),
            ),
            ("grant", Some(reply)) => {
                rig.fake
                    .when("workspace turn-grant put", &key_of(1, "grant"), reply)
            }
            (_, Some(reply)) => rig
                .fake
                .when("operation show", &format!("op_g1_{failing}"), reply),
            _ => unreachable!(),
        };
        script_gate(&rig, 1, &[]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        let settled = settle(&rig, 1, 8);
        assert!(
            matches!(settled, SetupState::CouldNotRun { .. }),
            "{failing}: {settled:?}"
        );
        assert_eq!(
            as_terminal(&settled),
            (TerminalState::Exited, None),
            "{failing}"
        );
        let steps = gate_steps(&rig, 1);
        assert!(
            !steps
                .iter()
                .any(|s| s.contains("provision") || s.contains("gate:")),
            "{failing}: no command of the pull request runs: {steps:?}"
        );
    }
}

#[test]
fn with_no_github_connection_no_gate_workspace_is_made() {
    let rig = Rig::new();
    round(&rig);
    rig.on("templates show", &template());
    rig.on(
        "connection list",
        r#"[{"id":"conn_slack","provider":"slack"}]"#,
    );
    let Err(WorkerError::Failed(said)) =
        rig.worker().create(VIMS, gate_request(1, HEAD, commands()))
    else {
        panic!("a gate with no GitHub connection could not run");
    };
    assert!(said.contains("GitHub connection"), "{said}");
    assert!(rig.calls_of("new").len() == 1, "only the build's create");
    assert!(rig.record().iter().all(|w| w.role == Role::Build));
}

#[test]
fn a_gate_command_that_fails_is_the_gate_s_result_and_its_log_is_hidden_with_the_link_kept() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[("gate:1", 3)]);
    rig.fake.when(
        "operation logs",
        "op_g1_gate1",
        Reply::ok(format!("token {WORD} leaked; see {LINK} for the failure\n")),
    );
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let settled = settle(&rig, 1, 10);
    assert_eq!(as_terminal(&settled), (TerminalState::Exited, Some(3)));
    let tail = rig.worker().tail(gate_terminal(1)).unwrap();
    assert!(!tail.contains(WORD), "{tail}");
    assert!(tail.contains(LINK), "{tail}");
    // The tail names the failing command as the fleet's setup terminal does, so the gate's
    // result names it, with its output.
    let read = fleet_gate::result(TerminalState::Exited, Some(3), &tail, &commands());
    let fleet_gate::GateResult::Failed {
        command, output, ..
    } = read
    else {
        panic!("a failed gate: {read:?}");
    };
    assert_eq!(command.as_deref(), Some("make"));
    assert!(output.contains(LINK), "{output}");
    assert!(!output.contains(WORD), "{output}");
    // A result is never run again.
    rig.worker().advance(gate_id(1)).unwrap();
    assert_eq!(
        rig.calls_of("exec")
            .iter()
            .filter(|c| c.key() == Some(&key_of(1, "gate:1")[..]))
            .count(),
        1
    );
}

#[test]
fn a_provision_that_fails_or_a_command_past_its_limit_is_the_gate_s_result() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[("provision:1", 2)]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        as_terminal(&settle(&rig, 1, 10)),
        (TerminalState::Exited, Some(2))
    );
    assert!(!gate_steps(&rig, 1).contains(&"exec gate:1".to_owned()));

    let rig = Rig::new();
    round(&rig);
    rig.fake.when(
        "operation show",
        "op_g1_gate1",
        Reply::ok(r#"{"id":"op_g1_gate1","status":"failed","error":"HOST_COMMAND_TIMEOUT"}"#),
    );
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        as_terminal(&settle(&rig, 1, 10)),
        (TerminalState::Exited, Some(124))
    );
    let tail = rig.worker().tail(gate_terminal(1)).unwrap();
    let read = fleet_gate::result(TerminalState::Exited, Some(124), &tail, &commands());
    assert!(
        matches!(&read, fleet_gate::GateResult::Failed { command: Some(c), how, .. } if c == "make" && how == fleet_gate::RAN_TOO_LONG),
        "{read:?}"
    );
}

// A failed step whose logs cannot be read (#702).

/// Advances gate `k` up to the pass that first reads a failed step's logs, at most `passes`
/// times.
fn to_first_logs_read(rig: &Rig, k: u32, passes: usize) {
    for _ in 0..passes {
        if !rig.calls_of("operation logs").is_empty() {
            return;
        }
        rig.worker().advance(gate_id(k)).unwrap();
    }
    assert!(!rig.calls_of("operation logs").is_empty(), "no logs read");
}

#[test]
fn a_gate_command_whose_logs_answer_on_the_second_read_settles_with_them() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[("gate:1", 3)]);
    rig.fake.when(
        "operation logs",
        "op_g1_gate1",
        Reply::not_run("vims did not start"),
    );
    rig.fake.when(
        "operation logs",
        "op_g1_gate1",
        Reply::ok(format!("token {WORD} leaked; see {LINK} for the failure\n")),
    );
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    to_first_logs_read(&rig, 1, 10);
    // The read errored: the gate's failure waits for its output.
    assert_eq!(rig.state.setup(gate_id(1)), SetupState::Running);
    rig.worker().advance(gate_id(1)).unwrap();
    let settled = rig.state.setup(gate_id(1));
    assert_eq!(as_terminal(&settled), (TerminalState::Exited, Some(3)));
    let tail = rig.worker().tail(gate_terminal(1)).unwrap();
    let read = fleet_gate::result(TerminalState::Exited, Some(3), &tail, &commands());
    let fleet_gate::GateResult::Failed {
        command, output, ..
    } = read
    else {
        panic!("a failed gate: {read:?}");
    };
    assert_eq!(command.as_deref(), Some("make"));
    assert!(output.contains(LINK), "{output}");
    assert!(!output.contains(WORD), "{output}");
    assert!(!output.contains("could not be read"), "{output}");
    assert_eq!(rig.calls_of("operation logs").len(), 2);
}

#[test]
fn a_gate_command_whose_logs_never_answer_settles_after_three_passes_and_says_so() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[("gate:1", 3)]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    to_first_logs_read(&rig, 1, 10);
    for _ in 0..2 {
        assert_eq!(rig.state.setup(gate_id(1)), SetupState::Running);
        rig.worker().advance(gate_id(1)).unwrap();
    }
    let settled = rig.state.setup(gate_id(1));
    assert_eq!(as_terminal(&settled), (TerminalState::Exited, Some(3)));
    assert_eq!(rig.calls_of("operation logs").len(), 3);
    let tail = rig.worker().tail(gate_terminal(1)).unwrap();
    let read = fleet_gate::result(TerminalState::Exited, Some(3), &tail, &commands());
    let fleet_gate::GateResult::Failed {
        command, output, ..
    } = read
    else {
        panic!("a failed gate: {read:?}");
    };
    // The fallback names the command and its code, and the output says it could not be read.
    assert_eq!(command.as_deref(), Some("make"));
    assert!(output.contains("could not be read"), "{output}");
    let before = rig.fake.calls().len();
    rig.worker().advance(gate_id(1)).unwrap();
    assert_eq!(rig.fake.calls().len(), before);
}

#[test]
fn a_gate_fetch_whose_logs_never_answer_could_not_run_after_three_passes_and_says_so() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[("fetch", 128)]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    to_first_logs_read(&rig, 1, 10);
    for _ in 0..2 {
        assert_eq!(rig.state.setup(gate_id(1)), SetupState::Running);
        rig.worker().advance(gate_id(1)).unwrap();
    }
    let SetupState::CouldNotRun { reason } = rig.state.setup(gate_id(1)) else {
        panic!("{:?}", rig.state.setup(gate_id(1)));
    };
    assert!(
        reason.contains("fetch") && reason.contains("128"),
        "{reason}"
    );
    assert!(reason.contains("could not be read"), "{reason}");
    assert_eq!(rig.calls_of("operation logs").len(), 3);
}

#[test]
fn a_gate_fetch_whose_logs_answer_could_not_run_with_them_after_its_code() {
    for (logs, says) in [
        (
            format!("fatal: {WORD} denied; see {LINK}\n"),
            "ended with exit code 128: fatal: ".to_owned(),
        ),
        (String::new(), "ended with exit code 128".to_owned()),
        ("  \n".to_owned(), "ended with exit code 128".to_owned()),
    ] {
        let rig = Rig::new();
        round(&rig);
        script_gate(&rig, 1, &[("fetch", 128)]);
        rig.fake
            .when("operation logs", "op_g1_fetch", Reply::ok(logs.clone()));
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        to_first_logs_read(&rig, 1, 10);
        let SetupState::CouldNotRun { reason } = rig.state.setup(gate_id(1)) else {
            panic!("{logs:?}: {:?}", rig.state.setup(gate_id(1)));
        };
        assert!(reason.contains(&says), "{reason}");
        assert!(!reason.contains(WORD), "{reason}");
        assert!(!reason.contains("could not be read"), "{reason}");
        // The logs are trimmed, and logs of only white space are none.
        if logs.trim().is_empty() {
            assert!(reason.ends_with(&says), "{reason}");
        } else {
            assert!(reason.ends_with(LINK), "{reason}");
        }
    }
}

#[test]
fn a_gate_command_whose_logs_answer_at_once_settles_on_that_pass() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[("gate:1", 3)]);
    rig.fake.when(
        "operation logs",
        "op_g1_gate1",
        Reply::ok(format!("see {LINK}\n")),
    );
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    to_first_logs_read(&rig, 1, 10);
    let settled = rig.state.setup(gate_id(1));
    assert_eq!(as_terminal(&settled), (TerminalState::Exited, Some(3)));
    assert_eq!(rig.calls_of("operation logs").len(), 1);
}

#[test]
fn a_second_gate_makes_a_second_workspace() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    // Asked again, the first gate's create sends nothing.
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    script_gate(&rig, 2, &[]);
    let second = rig
        .worker()
        .create(VIMS, gate_request(2, BRANCH, commands()))
        .unwrap();
    assert_eq!(second, gate_id(2));
    assert_ne!(gate_id(1), gate_id(2));
    let news: Vec<String> = rig
        .calls_of("new")
        .iter()
        .map(|c| c.key().unwrap().to_owned())
        .collect();
    assert_eq!(
        news,
        [
            "foundry:acme__widgets__7__1:build:create:1".to_owned(),
            key_of(1, "create"),
            key_of(2, "create"),
        ]
    );
    assert_eq!(gate_entry(&rig, 2).commit, BRANCH);
    assert_eq!(settle(&rig, 2, 10), SetupState::Done);
    assert_eq!(gate_entry(&rig, 2).vims_id.as_deref(), Some("wsp_g2"));
}

#[test]
fn a_failed_gate_s_workspace_has_gone_before_the_build_is_woken_and_the_next_gate_pauses_it_again()
{
    let rig = Rig::new();
    round(&rig);
    // The session reported its pull request: the build is put at rest, then the gate made.
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    script_gate(&rig, 1, &[("gate:1", 1)]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        as_terminal(&settle(&rig, 1, 10)),
        (TerminalState::Exited, Some(1))
    );
    // The gate ended: its workspace is removed. Vims takes the removal and has not done it.
    rig.fake.when(
        "remove",
        &key_of(1, "remove"),
        Reply::ok(running("op_gone")),
    );
    rig.worker().archive(gate_id(1)).unwrap();
    assert_eq!(keys_of(&rig, "remove"), [key_of(1, "remove")]);
    assert_eq!(rig.calls_of("remove")[0].argv()[1], "wsp_g1");
    // The failure is sent back: the build is woken only once the gate's workspace has gone.
    rig.on("start", "{}");
    rig.fake
        .when("operation show", "op_gone", Reply::ok(running("op_gone")));
    let Err(WorkerError::Unreachable(said)) = rig.worker().wake(build_id()) else {
        panic!("the wake waits for the gate's workspace to go");
    };
    assert!(said.contains("gate"), "{said}");
    assert!(rig.calls_of("start").is_empty());
    tidy(&rig.worker());
    assert!(rig.calls_of("start").is_empty());
    rig.fake.when(
        "operation show",
        "op_gone",
        Reply::ok(r#"{"id":"op_gone","status":"succeeded"}"#),
    );
    tidy(&rig.worker());
    assert!(rig.record().iter().all(|w| w.role == Role::Build));
    rig.worker().wake(build_id()).unwrap();
    let calls = rig.commands();
    let removed = calls.iter().rposition(|c| c == "operation show").unwrap();
    let started = calls.iter().position(|c| c == "start").unwrap();
    assert!(removed < started, "{calls:?}");
    // No gate workspace was ever woken.
    assert!(rig.calls_of("start").iter().all(|c| c.argv()[1] == "wsp_1"));
    // The second gate round pauses the build again, and its gate is a second workspace.
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(
        keys_of(&rig, "pause"),
        [format!("{KEY}:pause:1:1"), format!("{KEY}:pause:2:1")]
    );
    script_gate(&rig, 2, &[]);
    rig.worker()
        .create(VIMS, gate_request(2, HEAD, commands()))
        .unwrap();
    assert_eq!(settle(&rig, 2, 10), SetupState::Done);
}

#[test]
fn a_gate_is_made_only_at_a_commit_with_the_coordinator_s_commands_and_a_known_gate_key() {
    let rig = Rig::new();
    round(&rig);
    let worker = rig.worker();
    // A gate's name with no commit, or with no commands of the coordinator's.
    for request in [
        new_branch("fac/7-1-g1", "main"),
        request("fac/7-1-g1", Checkout::Commit { sha: HEAD.into() }),
        gate_request(1, "main", commands()),
        gate_request(1, "-x", commands()),
        gate_request(1, &HEAD[..12], commands()),
        CreateWorkspace {
            setup: Setup::Commands {
                commands: commands(),
                limit_secs: 60,
            },
            ..gate_request(1, HEAD, commands())
        },
    ] {
        assert!(
            matches!(worker.create(VIMS, request), Err(WorkerError::Failed(_))),
            "refused"
        );
    }
    // Commands that are not the default branch's `provision` then `gate`, as the coordinator's
    // read of it gives them now: it moved, so the next gate reads it again.
    rig.on("templates show", &template());
    rig.on("connection list", CONNECTIONS);
    assert!(matches!(
        worker.create(VIMS, gate_request(1, HEAD, vec!["make".into()])),
        Err(WorkerError::Failed(_))
    ));
    assert_eq!(rig.calls_of("new").len(), 1, "only the build's");
    assert!(rig.record().iter().all(|w| w.role == Role::Build));
    // A build's name at a commit.
    let rig = Rig::new();
    assert!(matches!(
        rig.worker().create(
            VIMS,
            request("fac/7-1", Checkout::Commit { sha: HEAD.into() })
        ),
        Err(WorkerError::Failed(_))
    ));
    assert!(rig.fake.calls().is_empty());
}

#[test]
fn a_round_whose_gate_key_or_path_is_not_known_makes_no_gate() {
    let rig = Rig::new();
    round(&rig);
    // As a takeover that adopted the build from `vims show` holds it (#365).
    rig.worker()
        .write_entry(&run(), Role::Build, |e| e.gate_source = None)
        .unwrap();
    rig.on("templates show", &template());
    rig.on("connection list", CONNECTIONS);
    let looked = rig.calls_of("operation list").len();
    assert_eq!(HostWorker::gate_room(&rig.worker(), &run(), 1), Ok(()));
    assert_eq!(rig.calls_of("operation list").len(), looked);
    let Err(WorkerError::Failed(said)) =
        rig.worker().create(VIMS, gate_request(1, HEAD, commands()))
    else {
        panic!("no gate key, no gate");
    };
    assert!(said.contains("gate"), "{said}");
    assert_eq!(rig.calls_of("new").len(), 1);
    // A round whose gate key is known and whose gate path is not, as a build from before the
    // path writes it: no gate either.
    let rig = Rig::new();
    round(&rig);
    rig.worker()
        .write_entry(&run(), Role::Build, |e| e.gate_path = None)
        .unwrap();
    rig.on("templates show", &template());
    rig.on("connection list", CONNECTIONS);
    let Err(WorkerError::Failed(said)) =
        rig.worker().create(VIMS, gate_request(1, HEAD, commands()))
    else {
        panic!("no gate path, no gate");
    };
    assert!(said.contains("checkout path"), "{said}");
    assert_eq!(rig.calls_of("new").len(), 1);
    // With no round at all, none either.
    let rig = Rig::new();
    assert!(matches!(
        rig.worker().create(VIMS, gate_request(1, HEAD, commands())),
        Err(WorkerError::Failed(_))
    ));
    assert_eq!(rig.commands(), ["operation list"]);
}

#[test]
fn a_restarted_coordinator_carries_a_gate_on_and_runs_no_step_twice() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    for _ in 0..3 {
        rig.worker().advance(gate_id(1)).unwrap();
    }
    // Killed between two commands: the next holder finds each by its key.
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    for _ in 0..8 {
        if state.setup(gate_id(1)) != SetupState::Running {
            break;
        }
        rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    }
    assert_eq!(state.setup(gate_id(1)), SetupState::Done);
    let steps = gate_steps(&rig, 1);
    for step in [
        "new create",
        "workspace turn-grant put grant",
        "exec fetch",
        "workspace turn-grant rm ungrant",
        "exec checkout",
        "exec provision:1",
        "exec gate:1",
    ] {
        assert_eq!(
            steps.iter().filter(|s| *s == step).count(),
            1,
            "{step}: {steps:?}"
        );
    }
}

#[test]
fn the_gate_s_steps_and_commands_follow_its_record() {
    let entry = |provisions: Option<u32>, commands: usize| VimsWorkspace {
        role: Role::Gate(1),
        source: "golden:x".into(),
        commit: HEAD.into(),
        setup: std::iter::repeat_n("c".to_owned(), 2 + commands).collect(),
        attempts: BTreeMap::new(),
        vims_id: None,
        session: None,
        model: None,
        effort: None,
        launch: None,
        sleep_starts: Default::default(),
        gate_source: None,
        provisions,
        gate_path: None,
        grant_connection: None,
        rederived: false,
        vcpu: None,
    };
    assert_eq!(
        steps_of(&entry(Some(1), 3)),
        [
            Step::Create,
            Step::Grant,
            Step::Fetch,
            Step::Ungrant,
            Step::Checkout,
            Step::Provision(1),
            Step::Gate(1),
            Step::Gate(2),
        ]
    );
    let mut named = entry(Some(1), 3);
    named.setup = ["f", "c", "p", "g1", "g2"].map(str::to_owned).to_vec();
    assert_eq!(command_of(&named, &Step::Fetch), Some("f"));
    assert_eq!(command_of(&named, &Step::Checkout), Some("c"));
    assert_eq!(command_of(&named, &Step::Provision(1)), Some("p"));
    assert_eq!(command_of(&named, &Step::Gate(2)), Some("g2"));
    assert_eq!(command_of(&named, &Step::Grant), None);
    assert_eq!(vims_gate::GRANT_FOR, "10m");
    // With no count on record, the steps count the `provision` steps the record shows sent, and
    // no command is named: where `provision` ends cannot be told.
    let mut lost = named.clone();
    lost.provisions = None;
    lost.attempts = BTreeMap::from([("provision:1".to_owned(), 1)]);
    assert_eq!(
        steps_of(&lost)[5..],
        [Step::Provision(1), Step::Gate(1), Step::Gate(2)]
    );
    for step in [Step::Provision(1), Step::Gate(1), Step::Gate(2)] {
        assert_eq!(command_of(&lost, &step), None, "{step}");
    }
}

/// What `connection list` answers once a GitHub connection has been added ahead of the one the
/// gate was made with.
const NEWER: &str =
    r#"[{"id":"conn_new","provider":"github"},{"id":"conn_gh","provider":"github"}]"#;

/// The connection a `turn-grant put` or `rm` call names.
fn granted_on(call: &Call) -> String {
    let argv = call.argv();
    let at = argv
        .iter()
        .position(|a| a == "--read-only")
        .map_or(6, |at| at + 1);
    argv[at].clone()
}

fn grant_calls(rig: &Rig) -> Vec<Call> {
    let mut calls = rig.calls_of("workspace turn-grant put");
    calls.extend(rig.calls_of("workspace turn-grant rm"));
    calls
}

#[test]
fn the_grant_and_its_removal_name_the_connection_chosen_at_the_gate_s_create() {
    let rig = Rig::new();
    round(&rig);
    // The list at the create, then one with another GitHub connection ahead of it.
    script_gate_with(&rig, 1, &[], &[CONNECTIONS, NEWER, NEWER, NEWER]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        gate_entry(&rig, 1).grant_connection.as_deref(),
        Some("conn_gh")
    );
    assert_eq!(settle(&rig, 1, 10), SetupState::Done);
    let calls = grant_calls(&rig);
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert_eq!(granted_on(call), "conn_gh", "{:?}", call.argv());
    }
    assert_eq!(
        rig.calls_of("connection list").len(),
        1,
        "the list is read once"
    );
}

#[test]
fn a_restart_mid_gate_still_names_the_recorded_connection() {
    for first in [Reply::timeout(), Reply::ok("{}").dropped()] {
        let rig = Rig::new();
        round(&rig);
        rig.fake
            .when("workspace turn-grant rm", &key_of(1, "ungrant"), first);
        script_gate_with(&rig, 1, &[], &[CONNECTIONS, NEWER, NEWER, NEWER]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        // The create, then the grant and the fetch, then the ungrant, which gets no answer.
        for _ in 0..2 {
            rig.worker().advance(gate_id(1)).unwrap();
        }
        assert_eq!(rig.calls_of("workspace turn-grant rm").len(), 1);
        rig.on("templates show", &template());
        let state: Arc<VimsState> = Arc::default();
        for _ in 0..8 {
            if state.setup(gate_id(1)) != SetupState::Running {
                break;
            }
            rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
        }
        assert_eq!(state.setup(gate_id(1)), SetupState::Done);
        // The removal was sent again before the checkout, on the connection of the grant.
        let steps = gate_steps(&rig, 1);
        let removed = steps
            .iter()
            .position(|s| s == "workspace turn-grant rm ungrant")
            .unwrap();
        let checked_out = steps.iter().position(|s| s == "exec checkout").unwrap();
        assert!(removed < checked_out, "{steps:?}");
        for call in grant_calls(&rig) {
            assert_eq!(granted_on(&call), "conn_gh", "{:?}", call.argv());
        }
    }
}

#[test]
fn a_gate_with_no_recorded_connection_when_a_grant_is_sent_could_not_run_and_checks_nothing_out() {
    // Cleared before the grant is sent (after the create's pass) and before the ungrant is.
    for passes in [0, 1] {
        let rig = Rig::new();
        round(&rig);
        script_gate(&rig, 1, &[]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        for _ in 0..passes {
            rig.worker().advance(gate_id(1)).unwrap();
        }
        rig.worker()
            .write_entry(&run(), Role::Gate(1), |e| e.grant_connection = None)
            .unwrap();
        let settled = settle(&rig, 1, 6);
        assert!(
            matches!(settled, SetupState::CouldNotRun { .. }),
            "{passes}: {settled:?}"
        );
        let steps = gate_steps(&rig, 1);
        assert!(!steps.contains(&"exec checkout".to_owned()), "{steps:?}");
        assert!(!steps.iter().any(|s| s.contains("provision")), "{steps:?}");
        // Nothing is granted or removed on a connection looked for afresh.
        assert_eq!(rig.calls_of("connection list").len(), 1);
        let rm = steps
            .iter()
            .filter(|s| *s == "workspace turn-grant rm ungrant")
            .count();
        assert_eq!(rm, 0, "{steps:?}");
    }
}

#[test]
fn a_removal_whose_operation_vims_no_longer_knows_is_a_gate_that_could_not_run() {
    let rig = Rig::new();
    round(&rig);
    rig.fake.when(
        "workspace turn-grant rm",
        &key_of(1, "ungrant"),
        Reply::ok(running("op_rm")),
    );
    rig.fake.when(
        "operation show",
        "op_rm",
        Reply::refused("NOT_FOUND", "no such operation"),
    );
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let settled = settle(&rig, 1, 8);
    assert!(
        matches!(settled, SetupState::CouldNotRun { .. }),
        "{settled:?}"
    );
    assert!(!gate_steps(&rig, 1).contains(&"exec checkout".to_owned()));
}

#[test]
fn a_gate_template_named_after_the_round_began_changes_neither_its_key_nor_its_path() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    // The worker's project names a gate template now, and Vims answers nothing for it.
    with_gate_template(&rig)
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        call_keyed(&rig, &key_of(1, "create")).argv()[1],
        "golden:abc123"
    );
    assert_eq!(gate_entry(&rig, 1).source, "golden:abc123");
    for _ in 0..2 {
        with_gate_template(&rig).advance(gate_id(1)).unwrap();
    }
    let fetch = call_keyed(&rig, &key_of(1, "fetch")).argv();
    let at = fetch.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(fetch[at + 1], "workspace/widgets");
}

#[test]
fn a_restart_mid_gate_runs_the_rest_at_the_path_recorded_with_the_gate_key() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake
        .when("templates show", "widgets-gate", Reply::ok(gate_template()));
    with_gate_template(&rig)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.entry().gate_path.as_deref(), Some("workspace/gated"));
    script_gate(&rig, 1, &[]);
    with_gate_template(&rig)
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        gate_entry(&rig, 1).gate_path.as_deref(),
        Some("workspace/gated")
    );
    // Killed after the create's pass: the next holder has no state and reads no template for
    // the path, since the record holds it (and the template could be retired by now).
    with_gate_template(&rig).advance(gate_id(1)).unwrap();
    let state: Arc<VimsState> = Arc::default();
    for _ in 0..8 {
        if state.setup(gate_id(1)) != SetupState::Running {
            break;
        }
        with_gate_template_state(&rig, state.clone())
            .advance(gate_id(1))
            .unwrap();
    }
    assert_eq!(state.setup(gate_id(1)), SetupState::Done);
    let execs: Vec<Call> = rig
        .calls_of("exec")
        .into_iter()
        .filter(|c| c.key().is_some_and(|k| k.contains(":g1:")))
        .collect();
    assert_eq!(execs.len(), 4);
    for exec in execs {
        let argv = exec.argv();
        let at = argv.iter().position(|a| a == "--cwd").unwrap();
        assert_eq!(argv[at + 1], "workspace/gated", "{argv:?}");
    }
}

#[test]
fn a_grant_or_its_removal_answered_with_the_workspace_could_not_run_and_says_which() {
    for (step, command, says, not) in [
        (
            "grant",
            "workspace turn-grant put",
            "does not say the grant was made",
            "gone",
        ),
        (
            "ungrant",
            "workspace turn-grant rm",
            "does not say the grant is gone",
            "made",
        ),
    ] {
        let rig = Rig::new();
        round(&rig);
        // Scripted before the rest of the gate's replies, since the first reply of a key's queue
        // answers.
        rig.fake.when(
            command,
            &key_of(1, step),
            Reply::ok(r#"{"workspace":{"id":"wsp_g1","status":"running"}}"#),
        );
        script_gate(&rig, 1, &[]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        let SetupState::CouldNotRun { reason } = settle(&rig, 1, 8) else {
            panic!("{step}: a gate that could not run");
        };
        assert!(reason.contains(says), "{step}: {reason}");
        assert!(!reason.contains(not), "{step}: {reason}");
        assert!(!gate_steps(&rig, 1).contains(&"exec checkout".to_owned()));
    }
}

/// Gate 1 advanced until `step` has been sent, its operation scripted to run until told
/// otherwise as `op_live`.
fn gate_running_at(rig: &Rig, step: &str) {
    round(rig);
    // Scripted before the rest of the gate's replies, since the first reply of a key's queue
    // answers. Nothing answers a read of `op_live` until the test scripts one.
    rig.fake
        .when("exec", &key_of(1, step), Reply::ok(running("op_live")));
    script_gate(rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let sent = format!("exec {step}");
    for _ in 0..10 {
        if gate_steps(rig, 1).contains(&sent) {
            break;
        }
        rig.worker().advance(gate_id(1)).unwrap();
    }
    assert!(
        gate_steps(rig, 1).contains(&sent),
        "{:?}",
        gate_steps(rig, 1)
    );
    assert_eq!(rig.state.setup(gate_id(1)), SetupState::Running);
}

/// The gate's workspace removed while `op_live` runs in it, as a stopped run's workspaces are
/// archived (`runs::stop`): what runs is cancelled under the gate's own key, the removal waits
/// until it has ended, and no other step of the gate is sent, even once `op_live` has ended.
fn end_the_running_gate(rig: &Rig) {
    rig.fake
        .when("operation show", "op_live", Reply::ok(running("op_live")));
    rig.on("operation cancel", r#"{"id":"op_c","status":"running"}"#);
    rig.worker().archive(gate_id(1)).unwrap();
    let cancels = rig.calls_of("operation cancel");
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].argv()[2], "op_live");
    assert_eq!(cancels[0].key(), Some(&*key_of(1, "cancel:op_live")));
    assert!(rig.calls_of("remove").is_empty(), "the removal waits");
    let sent = gate_steps(rig, 1);
    // The command ends as the stop comes: a pass on the ending gate sends none of its steps.
    rig.fake
        .when("operation show", "op_live", Reply::ok(exited("op_live", 0)));
    for _ in 0..3 {
        let _ = rig.worker().advance(gate_id(1));
    }
    assert_eq!(gate_steps(rig, 1), sent);
    rig.on("remove", "{}");
    tidy(&rig.worker());
    assert_eq!(gate_steps(rig, 1)[sent.len()..], ["remove remove"]);
    assert_eq!(rig.calls_of("remove")[0].argv()[1], "wsp_g1");
    assert!(rig.record().iter().all(|w| w.role == Role::Build));
    assert!(rig.calls_of("start").is_empty());
}

#[test]
fn a_gate_ended_while_a_command_of_the_pull_request_runs_cancels_it_then_removes_its_workspace() {
    let rig = Rig::new();
    gate_running_at(&rig, "gate:1");
    end_the_running_gate(&rig);
}

#[test]
fn a_gate_ended_while_its_fetch_runs_under_the_grant_checks_nothing_out_and_runs_no_command() {
    let rig = Rig::new();
    gate_running_at(&rig, "fetch");
    end_the_running_gate(&rig);
    let steps = gate_steps(&rig, 1);
    assert!(
        !steps
            .iter()
            .any(|s| s == "exec checkout" || s.contains("provision") || s.contains("gate:")),
        "{steps:?}"
    );
}

#[test]
fn a_gate_after_a_later_round_is_made_from_that_round_s_gate_key_and_checked_out_at_its_path() {
    let moved = |key: &str, path: &str| {
        gate_template()
            .replace("golden:gate9", key)
            .replace("/workspace/gated", path)
    };
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake
        .when("templates show", "widgets-gate", Reply::ok(gate_template()));
    with_gate_template(&rig)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.entry().gate_source.as_deref(), Some("golden:gate9"));
    removed_build(&rig);
    // The gate template moved before the feedback round, which reads it again.
    rig.on("templates show", &template()).on(
        "new",
        r#"{"id":"op_f","status":"running","workspaceId":"wsp_2"}"#,
    );
    rig.fake.when(
        "templates show",
        "widgets-gate",
        Reply::ok(moved("golden:moved", "/workspace/moved")),
    );
    with_gate_template(&rig)
        .create(VIMS, existing("fac/7-1-f1", "feature/x"))
        .unwrap();
    let round = rig.entry();
    assert_eq!(round.role, Role::Feedback(1));
    assert_eq!(round.gate_source.as_deref(), Some("golden:moved"));
    assert_eq!(round.gate_path.as_deref(), Some("workspace/moved"));
    // It moves again before the round's gate: the gate is the feedback round's, from the key and
    // at the path that round recorded.
    rig.fake.when(
        "templates show",
        "widgets-gate",
        Reply::ok(moved("golden:third", "/workspace/third")),
    );
    script_gate(&rig, 1, &[]);
    with_gate_template(&rig)
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        call_keyed(&rig, &key_of(1, "create")).argv()[1],
        "golden:moved"
    );
    assert_eq!(gate_entry(&rig, 1).source, "golden:moved");
    for _ in 0..2 {
        with_gate_template(&rig).advance(gate_id(1)).unwrap();
    }
    let fetch = call_keyed(&rig, &key_of(1, "fetch")).argv();
    let at = fetch.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(fetch[at + 1], "workspace/moved");
}

#[test]
fn a_failed_gate_whose_removal_vims_keeps_refusing_holds_the_build_s_wake_listed_and_counted() {
    let rig = Rig::new();
    round(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    script_gate(&rig, 1, &[("gate:1", 1)]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(
        as_terminal(&settle(&rig, 1, 10)),
        (TerminalState::Exited, Some(1))
    );
    // Vims refuses the gate workspace's removal on every pass.
    for _ in 0..4 {
        rig.fake
            .on("remove", Reply::refused("PRECONDITION_FAILED", "in use"));
    }
    rig.worker().archive(gate_id(1)).unwrap();
    rig.on("start", "{}");
    for _ in 0..3 {
        let Err(WorkerError::Unreachable(said)) = rig.worker().wake(build_id()) else {
            panic!("the wake waits for the gate's workspace to go");
        };
        assert!(said.contains("gate"), "{said}");
        tidy(&rig.worker());
    }
    // The build is never started, and the removal is sent again under each next attempt.
    assert!(rig.calls_of("start").is_empty());
    let removes = keys_of(&rig, "remove");
    assert_eq!(removes.len(), 4, "{removes:?}");
    for (n, key) in removes.iter().enumerate() {
        assert_eq!(
            *key,
            format!("foundry:acme__widgets__7__1:g1:remove:{}", n + 1)
        );
    }
    // The status lists the gate's workspace as still to be removed, with Vims's refusal.
    let listed = to_remove(&rig);
    let gate = listed
        .iter()
        .find(|w| w.name == "fac/7-1-g1")
        .expect("the gate listed");
    let waits = gate.waits_on.clone().expect("still to be removed");
    assert!(waits.contains("PRECONDITION_FAILED"), "{waits}");
    // `limits.minutes` counts the wait, so the run goes stuck once it runs out rather than
    // waiting for ever: none of it is left out.
    assert!(rig.place(&rig.paced(100, 900)).excused.is_empty());
}

#[test]
fn a_gate_record_rewritten_without_its_provision_count_or_its_path_runs_nothing_more() {
    for lost in ["provisions", "gate_path"] {
        let rig = Rig::new();
        round(&rig);
        script_gate(&rig, 1, &[]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        let provision = "exec provision:1".to_owned();
        for _ in 0..10 {
            if gate_steps(&rig, 1).contains(&provision) {
                break;
            }
            rig.worker().advance(gate_id(1)).unwrap();
        }
        assert!(gate_steps(&rig, 1).contains(&provision), "{lost}");
        // A build that predates the field takes the lease and writes the record without it.
        rig.worker()
            .write_entry(&run(), Role::Gate(1), |entry| match lost {
                "provisions" => entry.provisions = None,
                _ => entry.gate_path = None,
            })
            .unwrap();
        let sent = gate_steps(&rig, 1);
        // The next holder, with no state of its own, and a gate template that has moved since.
        rig.fake.when(
            "templates show",
            "widgets-gate",
            Reply::ok(gate_template().replace("/workspace/gated", "/workspace/moved")),
        );
        let state: Arc<VimsState> = Arc::default();
        for _ in 0..4 {
            let _ = with_gate_template_state(&rig, state.clone()).advance(gate_id(1));
        }
        let settled = state.setup(gate_id(1));
        assert!(
            matches!(settled, SetupState::CouldNotRun { .. }),
            "{lost}: {settled:?}"
        );
        // No command was sent again, under its own key or a renumbered one.
        assert_eq!(gate_steps(&rig, 1), sent, "{lost}");
    }
}

#[test]
fn a_gate_whose_record_lost_its_provision_count_still_has_its_running_provision_cancelled() {
    let rig = Rig::new();
    gate_running_at(&rig, "provision:1");
    // A build that predates the count takes the lease and writes the record without it.
    rig.worker()
        .write_entry(&run(), Role::Gate(1), |entry| entry.provisions = None)
        .unwrap();
    end_the_running_gate(&rig);
}

#[test]
fn a_gate_command_whose_outcome_cannot_be_told_is_unknown_and_nothing_more_is_sent() {
    let forgotten = || Reply::refused("NOT_FOUND", "no such operation");
    let no_code = |op: &str| Reply::ok(format!(r#"{{"id":"{op}","status":"succeeded"}}"#));
    for (step, reply) in [
        ("gate:1", forgotten()),
        ("gate:1", no_code("op_g1_gate1")),
        ("provision:1", forgotten()),
        ("provision:1", no_code("op_g1_provision1")),
    ] {
        let rig = Rig::new();
        round(&rig);
        // Scripted before the rest of the gate's replies, since the first reply of a key's queue
        // answers.
        let op = format!("op_g1_{}", step.replace(':', ""));
        rig.fake.when("operation show", &op, reply);
        script_gate(&rig, 1, &[]);
        rig.worker()
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap();
        let settled = settle(&rig, 1, 10);
        assert!(
            matches!(settled, SetupState::Unknown { .. }),
            "{step}: {settled:?}"
        );
        // Read as a gate that ended with no exit code, which P2's gate reads as one that could
        // not run, never as a pass or a failure; the tail says which step.
        assert_eq!(
            as_terminal(&settled),
            (TerminalState::Exited, None),
            "{step}"
        );
        let tail = rig.worker().tail(gate_terminal(1)).unwrap();
        assert!(tail.contains(&format!("the {step} step")), "{step}: {tail}");
        // Nothing after the step is sent, on this pass or a later one.
        let execs = rig.calls_of("exec").len();
        rig.worker().advance(gate_id(1)).unwrap();
        assert_eq!(rig.calls_of("exec").len(), execs, "{step}");
        let steps = gate_steps(&rig, 1);
        if step == "provision:1" {
            assert!(!steps.contains(&"exec gate:1".to_owned()), "{steps:?}");
        }
        assert_eq!(
            steps
                .iter()
                .filter(|s| **s == format!("exec {step}"))
                .count(),
            1,
            "{step}: {steps:?}"
        );
    }
}

#[test]
fn a_gate_s_create_records_the_vcpu_of_the_gate_template_s_machine() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    rig.paced_with(sized_room(100, 100, Sizes { build: 4, gate: 2 }))
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(gate_entry(&rig, 1).vcpu, Some(2));
}

#[test]
fn a_gate_s_create_refused_for_quota_waits_and_is_sent_again_closed_from_its_recorded_key() {
    let rig = Rig::new();
    round(&rig);
    // Refused for quota first; scripted before the rest of the gate's replies, since the first
    // reply of a key's queue answers. Its next attempt is taken.
    rig.fake.when(
        "new",
        &key_of(1, "create"),
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.fake.when(
        "new",
        "foundry:acme__widgets__7__1:g1:create:2",
        Reply::ok(r#"{"id":"op_g1new","status":"running","workspaceId":"wsp_g1"}"#),
    );
    script_gate(&rig, 1, &[]);
    rig.paced(100, 100)
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let entry = gate_entry(&rig, 1);
    assert_eq!(entry.attempts["create"], 2);
    assert_eq!(rig.state.setup(gate_id(1)), SetupState::Running);
    // A pass after `feedback_seconds` with no slot for it sends nothing: no second create, no
    // grant, no command.
    rig.paced(100, 160).advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create"]);
    // The pass that has a slot for it sends the next attempt, closed and from the recorded key.
    let granted = rig.paced(100, 161);
    HostWorker::grant(&granted, &run());
    granted.advance(gate_id(1)).unwrap();
    let news: Vec<_> = rig
        .calls_of("new")
        .into_iter()
        .filter(|c| c.key().is_some_and(|k| k.contains(":g1:")))
        .collect();
    assert_eq!(news.len(), 2, "{news:#?}");
    assert_eq!(
        news[1].key(),
        Some("foundry:acme__widgets__7__1:g1:create:2")
    );
    assert_eq!(
        news[1].argv()[..5],
        ["new", "golden:abc123", "--no-wait", "--egress", "closed"]
    );
    // The retry keeps what the gate's create recorded.
    let entry = gate_entry(&rig, 1);
    assert_eq!(entry.provisions, Some(1));
    assert_eq!(entry.gate_path.as_deref(), Some("workspace/widgets"));
    assert_eq!(entry.grant_connection.as_deref(), Some("conn_gh"));
    assert_eq!(settle(&rig, 1, 10), SetupState::Done);
}

const BUILD_KEY: &str = "foundry:acme__widgets__7__1:build:create:1";

fn old_build(rig: &Rig) {
    rig.fake.on("new", Reply::ok(NEW_OP));
    let _ = rig
        .fake
        .new_workspace("golden:old999", Egress::Open, BUILD_KEY);
    rig.on(
        "show",
        r#"{"workspace":{"id":"wsp_1","status":"running","versions":{"base":{"variantDigest":"sha256:old999"}}}}"#,
    );
}

fn paced_with_gate_template(rig: &Rig, state: Arc<VimsState>) -> VimsWorker<'_> {
    with_gate_template_state(rig, state)
        .with_wall(rig.wall())
        .paced(paced_room(100, 100))
}

#[test]
fn a_takeover_with_no_record_that_finds_the_build_by_its_key_waits_on_a_gate_key_it_cannot_recover()
{
    let rig = Rig::new();
    old_build(&rig);
    let state: Arc<VimsState> = Arc::default();
    let worker = paced_with_gate_template(&rig, state.clone());
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    let entry = rig.entry();
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(entry.vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(entry.gate_source, None);
    assert_eq!(entry.gate_path, None);
    assert!(rig.calls_of("templates show").is_empty());
    let Err(reason) = HostWorker::gate_room(&worker, &run(), 1) else {
        panic!("the gate waits for a key nobody can show");
    };
    assert!(reason.contains("gate key"), "{reason}");
    rig.fake.on("operation list", Reply::timeout());
    let next_pass = paced_with_gate_template(&rig, state.clone());
    let Err(reason) = HostWorker::gate_room(&next_pass, &run(), 1) else {
        panic!("a gate key Vims cannot be asked for waits");
    };
    assert!(reason.contains("gate key"), "{reason}");
    assert!(reason.contains("could not be asked"), "{reason}");
    let place = HostWorker::host_place(&worker, &run()).expect("the run has a place");
    assert!(place.excused.is_empty(), "{place:?}");
    assert_eq!(rig.calls_of("new").len(), 1);
    assert!(rig.calls_of("templates show").is_empty());
    assert_eq!(rig.record().len(), 1);
    let _ = worker.keep(build_id());
    let listed = HostWorker::to_remove(&worker).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].run, run());
}

#[test]
fn a_takeover_that_finds_a_gate_s_create_refused_for_quota_sends_the_next_attempt_once_closed_from_the_round_s_key()
 {
    let rig = Rig::new();
    round(&rig);
    rig.fake.when(
        "new",
        &key_of(1, "create"),
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    let _ = rig
        .fake
        .new_workspace("golden:abc123", Egress::Closed, &key_of(1, "create"));
    rig.on("connection list", CONNECTIONS);
    let gate_news = || {
        rig.calls_of("new")
            .into_iter()
            .filter(|c| c.key().is_some_and(|k| k.contains(":g1:")))
            .collect::<Vec<_>>()
    };
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(gate_entry(&rig, 1).attempts["create"], 2);
    let pass = |now: u64, slot: bool| {
        let worker = rig.worker_with(state.clone()).paced(paced_room(100, now));
        if slot {
            HostWorker::grant(&worker, &run());
        }
        worker.advance(gate_id(1)).unwrap();
    };
    pass(100, true);
    pass(101, true);
    pass(160, false);
    assert_eq!(gate_news().len(), 1);
    rig.fake.when(
        "new",
        "foundry:acme__widgets__7__1:g1:create:2",
        Reply::ok(r#"{"id":"op_g1new","status":"running","workspaceId":"wsp_g1"}"#),
    );
    pass(161, true);
    let news = gate_news();
    assert_eq!(news.len(), 2, "{news:#?}");
    assert_eq!(
        news[1].key(),
        Some("foundry:acme__widgets__7__1:g1:create:2")
    );
    assert_eq!(
        news[1].argv()[..5],
        ["new", "golden:abc123", "--no-wait", "--egress", "closed"]
    );
}

#[test]
fn a_takeover_that_finds_a_feedback_or_resume_create_adopts_it_from_its_own_shape_and_waits_on_its_gate_key()
 {
    for (name, branch) in [
        (feedback_name(&run(), 1), "feature/x"),
        (resume_name(&run(), 1), "fac/7-1"),
    ] {
        let rig = Rig::new();
        rig.hub.tip("fac/7-1", BRANCH);
        rig.script_build(0);
        rig.fake
            .when("templates show", "widgets-gate", Reply::ok(gate_template()));
        with_gate_template(&rig)
            .create(VIMS, new_branch("fac/7-1", "main"))
            .unwrap();
        removed_build(&rig);
        let request = existing(&name, branch);
        let role = role_of(&run(), &name).unwrap();
        let created = key(&run(), role, &Step::Create, 1);
        rig.fake.on(
            "new",
            Reply::ok(r#"{"id":"op_r","status":"running","workspaceId":"wsp_r"}"#),
        );
        let _ = rig
            .fake
            .new_workspace("golden:old999", Egress::Open, &created);
        rig.fake.when(
            "show",
            "wsp_r",
            Reply::ok(
                r#"{"workspace":{"id":"wsp_r","status":"running","versions":{"base":{"variantDigest":"sha256:old999"}}}}"#,
            ),
        );
        let news = rig.calls_of("new").len();
        let worker = with_gate_template_state(&rig, Arc::default());
        worker.create(VIMS, request).unwrap();
        assert_eq!(rig.calls_of("new").len(), news, "{name}");
        let held = rig.record();
        assert_eq!(held.len(), 1, "{name}");
        let entry = &held[0];
        assert_eq!(entry.role, role, "{name}");
        assert_eq!(entry.vims_id.as_deref(), Some("wsp_r"), "{name}");
        assert_eq!(entry.source, "golden:old999", "{name}");
        assert_eq!(entry.commit, BRANCH, "{name}");
        assert_eq!(entry.setup.len(), 3, "{name}: {:?}", entry.setup);
        assert_eq!(entry.setup[2], "npm ci", "{name}");
        assert_eq!(entry.gate_source, None, "{name}");
        let Err(reason) = HostWorker::gate_room(&worker, &run(), 1) else {
            panic!("{name}: the round's gate waits for its key");
        };
        assert!(reason.contains("gate key"), "{name}: {reason}");
    }
}

#[test]
fn a_gate_record_from_before_provision_counts_with_only_its_create_is_no_found_gate_and_runs_nothing_more()
 {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Gate(1), |e| {
            e.provisions = None;
            e.grant_connection = None;
            e.attempts = BTreeMap::from([("create".to_owned(), 1)]);
        })
        .unwrap();
    assert!(!gate_entry(&rig, 1).source.is_empty());
    let calls = rig.fake.calls().len();
    rig.worker().advance(gate_id(1)).unwrap();
    let SetupState::CouldNotRun { reason } = rig.state.setup(gate_id(1)) else {
        panic!("a gate record with no provision count runs nothing more");
    };
    assert!(reason.contains("provision count"), "{reason}");
    assert_eq!(rig.fake.calls().len(), calls);
}

#[test]
fn a_takeover_with_no_gate_template_makes_the_build_s_digest_the_round_s_one_key() {
    let rig = Rig::new();
    old_build(&rig);
    rig.on("templates show", &template());
    let worker = rig.worker_with(Arc::default());
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    let entry = rig.entry();
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(entry.gate_source.as_deref(), Some("golden:old999"));
    assert_eq!(entry.gate_path.as_deref(), Some("workspace/widgets"));
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_gate_key_found_by_the_gate_s_own_create_is_taken_and_the_round_s_key_waits_no_longer() {
    let rig = Rig::new();
    old_build(&rig);
    let worker = paced_with_gate_template(&rig, Arc::default());
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    rig.fake.when(
        "new",
        &key_of(1, "create"),
        Reply::ok(r#"{"id":"op_g1new","status":"running","workspaceId":"wsp_g1"}"#),
    );
    let _ = rig
        .fake
        .new_workspace("golden:gate9", Egress::Closed, &key_of(1, "create"));
    assert_eq!(HostWorker::gate_room(&worker, &run(), 1), Ok(()));
    rig.fake.when(
        "show",
        "wsp_g1",
        Reply::ok(
            r#"{"workspace":{"id":"wsp_g1","status":"running","versions":{"base":{"variantDigest":"sha256:gate9"}}}}"#,
        ),
    );
    rig.fake
        .when("templates show", "widgets-gate", Reply::ok(gate_template()));
    rig.on("connection list", CONNECTIONS);
    let news = rig.calls_of("new").len();
    paced_with_gate_template(&rig, Arc::default())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(rig.calls_of("new").len(), news, "no second gate workspace");
    let gate = gate_entry(&rig, 1);
    assert_eq!(gate.source, "golden:gate9");
    assert_eq!(gate.vims_id.as_deref(), Some("wsp_g1"));
    assert_eq!(gate.gate_path.as_deref(), Some("workspace/gated"));
    let build = rig.entry();
    assert_eq!(build.gate_source.as_deref(), Some("golden:gate9"));
    assert_eq!(build.gate_path.as_deref(), Some("workspace/gated"));
}

#[test]
fn a_takeover_after_the_template_moved_makes_the_gate_from_the_key_the_first_holder_wrote() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake
        .when("templates show", "widgets-gate", Reply::ok(gate_template()));
    with_gate_template(&rig)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.fake.when(
        "templates show",
        "widgets-gate",
        Reply::ok(gate_template().replace("golden:gate9", "golden:moved")),
    );
    script_gate(&rig, 1, &[]);
    with_gate_template_state(&rig, Arc::default())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let new = call_keyed(&rig, &key_of(1, "create"));
    assert_eq!(
        new.argv()[..5],
        ["new", "golden:gate9", "--no-wait", "--egress", "closed"]
    );
    assert_eq!(gate_entry(&rig, 1).source, "golden:gate9");
}

fn old_gate(rig: &Rig, listing: &str) {
    rig.fake
        .when("new", &key_of(1, "create"), Reply::ok(listing));
    let _ = rig
        .fake
        .new_workspace("golden:gate9", Egress::Closed, &key_of(1, "create"));
}

const GATE_SHOWN: &str = r#"{"workspace":{"id":"wsp_g1","status":"running","versions":{"base":{"variantDigest":"sha256:gate9"}}}}"#;
const GATE_NEW: &str = r#"{"id":"op_g1new","status":"running","workspaceId":"wsp_g1"}"#;

#[test]
fn a_gate_vims_made_whose_checks_then_refuse_is_recorded_could_not_run_and_removed() {
    let rig = Rig::new();
    round(&rig);
    old_gate(&rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    rig.on(
        "connection list",
        r#"[{"id":"conn_slack","provider":"slack"}]"#,
    );
    rig.on("templates show", &template());
    let news = rig.calls_of("new").len();
    let state: Arc<VimsState> = Arc::default();
    let id = rig
        .worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .expect("a gate Vims made is never answered as a refusal that made nothing");
    assert_eq!(id, gate_id(1));
    assert_eq!(rig.calls_of("new").len(), news);
    assert_eq!(gate_entry(&rig, 1).vims_id.as_deref(), Some("wsp_g1"));
    assert!(matches!(
        state.setup(gate_id(1)),
        SetupState::CouldNotRun { .. }
    ));
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.fake.when(
        "remove",
        &key_of(1, "remove"),
        Reply::ok(running("op_gone")),
    );
    rig.worker_with(state).archive(gate_id(1)).unwrap();
    assert_eq!(rig.calls_of("remove")[0].argv()[1], "wsp_g1");
}

#[test]
fn a_gate_key_found_late_is_the_gate_s_own_and_the_round_s_only_when_it_has_none() {
    let rig = Rig::new();
    rig.fake
        .on("new", Reply::ok(r#"{"id":"op_new","status":"running"}"#));
    let _ = rig
        .fake
        .new_workspace("golden:old999", Egress::Open, BUILD_KEY);
    rig.on("operation show", r#"{"id":"op_new","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    with_gate_template_state(&rig, state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.entry().source, "");
    rig.on("operation show", NEW_DONE);
    rig.on("templates show", &template());
    rig.on(
        "show",
        r#"{"workspace":{"id":"wsp_1","status":"running","versions":{"base":{"variantDigest":"sha256:old999"}}}}"#,
    );
    with_gate_template_state(&rig, state.clone())
        .advance(build_id())
        .unwrap();
    let build = rig.entry();
    assert_eq!(build.source, "golden:old999");
    assert_eq!(build.gate_source, None);
    old_gate(&rig, r#"{"id":"op_g1new","status":"running"}"#);
    rig.on("operation show", r#"{"id":"op_g1new","status":"running"}"#);
    rig.fake
        .when("templates show", "widgets-gate", Reply::ok(gate_template()));
    rig.on("connection list", CONNECTIONS);
    with_gate_template_state(&rig, state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(gate_entry(&rig, 1).source, "");
    assert_eq!(rig.entry().gate_source, None);
    rig.on(
        "operation show",
        r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#,
    );
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    with_gate_template_state(&rig, state)
        .advance(gate_id(1))
        .unwrap();
    assert_eq!(gate_entry(&rig, 1).source, "golden:gate9");
    let build = rig.entry();
    assert_eq!(build.gate_source.as_deref(), Some("golden:gate9"));
    assert_eq!(build.gate_path.as_deref(), Some("workspace/gated"));
}

#[test]
fn the_lease_guard_is_checked_right_before_a_gate_s_create_grant_and_its_removal() {
    use super::turns::{Seen, Tapped, Watching, assert_checked_before_changes};
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let guard = Watching {
        log: log.clone(),
        store: rig.store.clone(),
    };
    let worker = || {
        VimsWorker::read(
            Some(Arc::new(Tapped {
                inner: rig.fake.clone(),
                log: log.clone(),
                store: rig.store.clone(),
            })),
            rig.state.clone(),
            &rig.store,
            &guard,
            &rig.hub,
            Rig::scope(),
        )
        .unwrap()
    };
    worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    for _ in 0..10 {
        if rig.state.setup(gate_id(1)) != SetupState::Running {
            break;
        }
        worker().advance(gate_id(1)).unwrap();
    }
    assert_eq!(rig.state.setup(gate_id(1)), SetupState::Done);
    assert_checked_before_changes(
        &log.lock().unwrap(),
        &[
            "new",
            "exec",
            "workspace turn-grant put",
            "workspace turn-grant rm",
        ],
    );
}

#[test]
fn a_found_gate_whose_show_fails_once_is_completed_by_advance_with_no_second_new() {
    let rig = Rig::new();
    round(&rig);
    old_gate(&rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::timeout());
    rig.on("connection list", CONNECTIONS);
    rig.on("templates show", &template());
    let news = rig.calls_of("new").len();
    let state: Arc<VimsState> = Arc::default();
    let first = rig
        .worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()));
    assert!(
        matches!(first, Err(WorkerError::Unreachable(_))),
        "{first:?}"
    );
    let held = gate_entry(&rig, 1);
    assert_eq!(held.vims_id.as_deref(), Some("wsp_g1"));
    assert_eq!(held.commit, HEAD);
    assert_eq!(held.setup.len(), 4);
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    rig.on("connection list", CONNECTIONS);
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.worker_with(state).advance(gate_id(1)).unwrap();
    let done = gate_entry(&rig, 1);
    assert_eq!(done.source, "golden:gate9");
    assert_eq!(done.provisions, Some(1));
    assert_eq!(done.grant_connection.as_deref(), Some("conn_gh"));
    assert_eq!(rig.calls_of("new").len(), news);
}

#[test]
fn a_found_gate_s_provision_and_gate_commands_an_earlier_holder_sent_are_not_adopted() {
    let rig = Rig::new();
    round(&rig);
    old_gate(&rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    rig.on("connection list", CONNECTIONS);
    rig.on("templates show", &template());
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    for (step, op) in [("provision:1", "op_p"), ("gate:1", "op_t")] {
        rig.fake
            .when("exec", &key_of(1, step), Reply::ok(running(op)));
        let old = Exec {
            cwd: None,
            timeout_seconds: None,
            no_wait: true,
            argv: vec!["bash".into(), "-lc".into(), "an older command".into()],
            stdin: Vec::new(),
        };
        rig.fake.exec("wsp_g1", &old, &key_of(1, step)).unwrap();
    }
    let execs = rig.calls_of("exec").len();
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Gate(1), |e| {
            for step in ["grant", "fetch", "ungrant", "checkout", "provision:1"] {
                e.attempts.insert(step.into(), 1);
            }
        })
        .unwrap();
    rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    let SetupState::Unknown { reason } = state.setup(gate_id(1)) else {
        panic!("the provision is not adopted");
    };
    assert!(reason.contains("earlier holder"), "{reason}");
    state.set_setup(gate_id(1), SetupState::Running);
    rig.worker()
        .write_entry(&run(), Role::Gate(1), |e| {
            e.attempts.insert("gate:1".into(), 1);
        })
        .unwrap();
    rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    assert!(matches!(
        state.setup(gate_id(1)),
        SetupState::Unknown { .. }
    ));
    assert_eq!(rig.calls_of("exec").len(), execs);
}

#[test]
fn a_gate_found_refused_for_good_could_not_run_and_sends_no_new() {
    let rig = Rig::new();
    round(&rig);
    rig.fake.when(
        "new",
        &key_of(1, "create"),
        Reply::refused("INVALID_ARGUMENT", "no such source"),
    );
    let _ = rig
        .fake
        .new_workspace("golden:gate9", Egress::Closed, &key_of(1, "create"));
    rig.on("connection list", CONNECTIONS);
    let news = rig.calls_of("new").len();
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(rig.calls_of("new").len(), news);
    assert!(matches!(
        state.setup(gate_id(1)),
        SetupState::CouldNotRun { .. }
    ));
}

fn found_gate_waiting(rig: &Rig, state: &Arc<VimsState>) {
    round(rig);
    old_gate(rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::timeout());
    rig.on("connection list", CONNECTIONS);
    rig.on("templates show", &template());
    let first = rig
        .worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()));
    assert!(
        matches!(first, Err(WorkerError::Unreachable(_))),
        "{first:?}"
    );
    assert!(
        gate_entry(rig, 1).source.is_empty(),
        "waits to be completed"
    );
}

#[test]
fn a_found_gate_whose_create_vims_no_longer_shows_waits_with_its_workspace_recorded_and_sends_no_new()
 {
    let rig = Rig::new();
    let state: Arc<VimsState> = Arc::default();
    found_gate_waiting(&rig, &state);
    let news = rig.calls_of("new").len();
    for _ in 0..4 {
        rig.fake
            .when("operation list", &key_of(1, "create"), Reply::ok("[]"));
    }
    let later: Arc<VimsState> = Arc::default();
    let Err(WorkerError::Unreachable(why)) = rig.worker_with(later.clone()).advance(gate_id(1))
    else {
        panic!("a later pass waits");
    };
    assert!(why.contains("no longer shows"), "{why}");
    assert_eq!(
        rig.worker_with(later.clone())
            .create(VIMS, gate_request(1, HEAD, commands()))
            .unwrap(),
        gate_id(1)
    );
    assert_eq!(rig.calls_of("new").len(), news);
    assert_eq!(gate_entry(&rig, 1).vims_id.as_deref(), Some("wsp_g1"));
    assert_eq!(later.setup(gate_id(1)), SetupState::Running);
}

#[test]
fn a_found_gate_completed_on_a_later_pass_whose_workspace_vims_no_longer_has_is_unknown_and_stays_recorded()
 {
    let rig = Rig::new();
    let state: Arc<VimsState> = Arc::default();
    found_gate_waiting(&rig, &state);
    let news = rig.calls_of("new").len();
    rig.fake.when(
        "show",
        "wsp_g1",
        Reply::refused("NOT_FOUND", "no such workspace"),
    );
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.worker_with(state.clone())
        .advance(gate_id(1))
        .expect("a workspace that is gone settles the gate");
    let SetupState::Unknown { reason } = state.setup(gate_id(1)) else {
        panic!("a gate whose workspace is gone has no setup to carry on");
    };
    assert!(reason.contains("no such workspace"), "{reason}");
    assert_eq!(rig.calls_of("new").len(), news);
    assert!(
        rig.calls_of("exec")
            .iter()
            .all(|c| !c.argv().iter().any(|a| a.contains(":g1:")))
    );
    assert_eq!(gate_entry(&rig, 1).vims_id.as_deref(), Some("wsp_g1"));
}

#[test]
fn a_lease_lost_while_a_found_gate_is_completed_is_no_gate_that_could_not_run() {
    let rig = Rig::new();
    let state: Arc<VimsState> = Arc::default();
    found_gate_waiting(&rig, &state);
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    let lost = VimsWorker::read(
        Some(rig.spy.clone()),
        state.clone(),
        &rig.store,
        &Lost,
        &rig.hub,
        Rig::scope(),
    )
    .unwrap();
    let Err(WorkerError::Failed(why)) = lost.advance(gate_id(1)) else {
        panic!("a lost lease is the lease's, not the gate's");
    };
    assert!(why.contains("lease"), "{why}");
    assert_eq!(state.setup(gate_id(1)), SetupState::Running);
    assert!(gate_entry(&rig, 1).source.is_empty());
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    rig.on("connection list", CONNECTIONS);
    rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    let gate = gate_entry(&rig, 1);
    assert_eq!(gate.source, "golden:gate9");
    assert!(gate.provisions.is_some());
    assert_eq!(state.setup(gate_id(1)), SetupState::Running);
}

#[test]
fn a_second_takeover_does_not_adopt_a_gate_s_provision_the_first_holder_sent_once_another_re_derived_it()
 {
    let rig = Rig::new();
    round(&rig);
    old_gate(&rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    rig.on("connection list", CONNECTIONS);
    rig.on("templates show", &template());
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.fake.when(
        "exec",
        &key_of(1, "provision:1"),
        Reply::ok(running("op_p")),
    );
    let old = Exec {
        cwd: None,
        timeout_seconds: None,
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "an older command".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_g1", &old, &key_of(1, "provision:1"))
        .unwrap();
    let execs = rig.calls_of("exec").len();
    rig.worker_with(Arc::default())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Gate(1), |e| {
            for step in ["grant", "fetch", "ungrant", "checkout", "provision:1"] {
                e.attempts.insert(step.into(), 1);
            }
        })
        .unwrap();
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    let SetupState::Unknown { reason } = state.setup(gate_id(1)) else {
        panic!("the provision is not adopted under the re-derived commands");
    };
    assert!(reason.contains("earlier holder"), "{reason}");
    assert_eq!(rig.calls_of("exec").len(), execs);
}

#[test]
fn a_gate_made_by_this_holder_is_not_marked_re_derived() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    rig.worker()
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert!(gate_steps(&rig, 1).contains(&"new create".to_owned()));
    assert!(!gate_entry(&rig, 1).rederived);
}

#[test]
fn a_restart_after_a_takeover_re_derived_a_gate_adopts_the_steps_that_holder_sent_itself() {
    let rig = Rig::new();
    round(&rig);
    old_gate(&rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    script_gate(&rig, 1, &[]);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert!(gate_entry(&rig, 1).rederived);
    for _ in 0..4 {
        rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    }
    assert!(gate_steps(&rig, 1).contains(&"exec provision:1".to_owned()));
    assert!(!gate_entry(&rig, 1).rederived);
    let state: Arc<VimsState> = Arc::default();
    for _ in 0..8 {
        if state.setup(gate_id(1)) != SetupState::Running {
            break;
        }
        rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    }
    assert_eq!(state.setup(gate_id(1)), SetupState::Done);
    let steps = gate_steps(&rig, 1);
    for step in [
        "exec fetch",
        "exec checkout",
        "exec provision:1",
        "exec gate:1",
    ] {
        assert_eq!(
            steps.iter().filter(|s| *s == step).count(),
            1,
            "{step}: {steps:?}"
        );
    }
}

#[test]
fn a_found_gate_s_checkout_an_earlier_holder_sent_is_adopted_since_it_is_of_the_gate_s_own_commit()
{
    let rig = Rig::new();
    round(&rig);
    old_gate(&rig, GATE_NEW);
    rig.fake.when("show", "wsp_g1", Reply::ok(GATE_SHOWN));
    rig.on("connection list", CONNECTIONS);
    rig.on("templates show", &template());
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    rig.fake
        .when("exec", &key_of(1, "checkout"), Reply::ok(running("op_c")));
    let old = Exec {
        cwd: None,
        timeout_seconds: None,
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "the checkout".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_g1", &old, &key_of(1, "checkout"))
        .unwrap();
    let execs = rig.calls_of("exec").len();
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Gate(1), |e| {
            for step in ["grant", "fetch", "ungrant", "checkout"] {
                e.attempts.insert(step.into(), 1);
            }
        })
        .unwrap();
    rig.fake
        .when("operation show", "op_c", Reply::ok(running("op_c")));
    rig.worker_with(state.clone()).advance(gate_id(1)).unwrap();
    assert_eq!(state.setup(gate_id(1)), SetupState::Running);
    assert_eq!(rig.calls_of("exec").len(), execs);
}

fn peer() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x55))
}

fn list_peer(rig: &Rig) {
    let store = &mut *rig.store.lock().unwrap();
    let mut held = store.settings().unwrap();
    held.seq += 1;
    held.machines = [me(), peer()]
        .into_iter()
        .map(|id| foundry_proto::settings::Machine {
            id,
            name: id.to_string(),
            address: String::new(),
            key: foundry_proto::hex::Hex::default(),
        })
        .collect();
    assert!(store.apply_settings(held).unwrap());
}

fn peer_speaks(rig: &Rig, protocol: u16) {
    rig.store
        .lock()
        .unwrap()
        .note_factory_link(peer(), protocol)
        .unwrap();
}

#[test]
fn a_gate_waits_while_a_listed_machine_speaks_protocol_10_and_is_made_once_it_speaks_11() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 10);
    let why = format!(
        "no gate is made while machine {} speaks protocol 10, below 11",
        peer()
    );
    assert_eq!(
        HostWorker::gate_room(&rig.worker(), &run(), 1),
        Err(why.clone())
    );
    assert_eq!(
        HostWorker::gate_room(&rig.paced(100, 100), &run(), 1),
        Err(why.clone())
    );
    let waiting = rig.place(&rig.paced(100, 160));
    assert_eq!(waiting.waits_on.as_deref(), Some(why.as_str()));
    assert_eq!(waiting.excused, [(100_000, 160_000)]);
    assert!(gate_steps(&rig, 1).is_empty(), "{:?}", gate_steps(&rig, 1));
    assert!(rig.record().iter().all(|w| w.role != Role::Gate(1)));
    peer_speaks(&rig, 11);
    let ready = rig.paced(100, 200);
    assert_eq!(HostWorker::gate_room(&ready, &run(), 1), Ok(()));
    ready
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    let made = rig.place(&rig.paced(100, 210));
    assert_eq!(made.waits_on, None);
    assert_eq!(made.excused, [(100_000, 200_000)]);
    assert_eq!(settle(&rig, 1, 10), SetupState::Done);
}

#[test]
fn a_gate_waits_while_a_listed_machine_s_protocol_is_not_known() {
    let rig = Rig::new();
    round(&rig);
    list_peer(&rig);
    let why = format!(
        "no gate is made while the protocol of machine {} is not known",
        peer()
    );
    let worker = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&worker, &run(), 1), Err(why.clone()));
    assert_eq!(rig.place(&worker).waits_on.as_deref(), Some(why.as_str()));
    peer_speaks(&rig, 11);
    assert_eq!(
        HostWorker::gate_room(&rig.paced(100, 130), &run(), 1),
        Ok(())
    );
    peer_speaks(&rig, 12);
    assert_eq!(
        HostWorker::gate_room(&rig.paced(100, 140), &run(), 1),
        Ok(())
    );
}

#[test]
fn a_gate_waits_while_the_machine_list_s_protocols_cannot_be_read() {
    let rig = Rig::new();
    round(&rig);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
        .unwrap()
        .execute_batch("DROP TABLE factory_catch_up")
        .unwrap();
    let worker = rig.paced(100, 100);
    let Err(why) = HostWorker::gate_room(&worker, &run(), 1) else {
        panic!("a store that cannot be read made room for the gate");
    };
    assert!(
        why.starts_with("no gate is made while the protocols of the machine list cannot be read"),
        "{why}"
    );
    assert_eq!(rig.place(&worker).waits_on.as_deref(), Some(why.as_str()));
    assert!(rig.record().iter().all(|w| w.role != Role::Gate(1)));
}

#[test]
fn a_gate_s_create_sent_again_waits_while_a_machine_has_fallen_behind_since_its_first() {
    let rig = Rig::new();
    round(&rig);
    rig.fake.when(
        "new",
        &key_of(1, "create"),
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.fake.when(
        "new",
        "foundry:acme__widgets__7__1:g1:create:2",
        Reply::ok(r#"{"id":"op_g1new","status":"running","workspaceId":"wsp_g1"}"#),
    );
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    let first = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&first, &run(), 1), Ok(()));
    first
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert_eq!(gate_entry(&rig, 1).attempts["create"], 2);
    peer_speaks(&rig, 10);
    let behind = rig.paced(100, 160);
    HostWorker::grant(&behind, &run());
    behind.advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create"]);
    let why = format!(
        "no gate is made while machine {} speaks protocol 10, below 11",
        peer()
    );
    let held = rig.paced(100, 161);
    assert_eq!(rig.place(&held).waits_on.as_deref(), Some(why.as_str()));
    let host_waits = HostWorker::host_state(&held)
        .unwrap()
        .waits
        .unwrap_or_default();
    assert!(host_waits.contains("the quota is spent"), "{host_waits}");
    let restarted = rig.worker_with(Arc::default());
    HostWorker::grant(&restarted, &run());
    restarted.advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create"]);
    peer_speaks(&rig, 11);
    let no_slot = rig.paced(100, 162);
    no_slot.advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create"]);
    let waits_on = rig.place(&no_slot).waits_on.unwrap_or_default();
    assert!(!waits_on.contains(&peer().to_string()), "{waits_on}");
    let caught_up = rig.paced(100, 163);
    HostWorker::grant(&caught_up, &run());
    caught_up.advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create", "new create"]);
    assert_eq!(settle(&rig, 1, 10), SetupState::Done);
}

#[test]
fn a_gate_s_grant_waits_while_a_machine_has_fallen_behind_since_its_create() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    let first = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&first, &run(), 1), Ok(()));
    first
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    peer_speaks(&rig, 10);
    for at in [102, 104] {
        rig.paced(100, at).advance(gate_id(1)).unwrap();
    }
    rig.worker_with(Arc::default()).advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create"]);
    assert!(grant_calls(&rig).is_empty());
    let why = format!(
        "no gate is made while machine {} speaks protocol 10, below 11",
        peer()
    );
    let waiting = rig.place(&rig.paced(100, 105));
    assert_eq!(waiting.waits_on.as_deref(), Some(why.as_str()));
    assert!(waiting.excused.is_empty(), "{:?}", waiting.excused);
    peer_speaks(&rig, 11);
    rig.worker().advance(gate_id(1)).unwrap();
    assert_eq!(grant_calls(&rig).len(), 1);
    assert_eq!(rig.place(&rig.paced(100, 106)).waits_on, None);
    assert_eq!(settle(&rig, 1, 10), SetupState::Done);
}

#[test]
fn a_gate_s_grant_held_for_a_machine_behind_counts_toward_limits_minutes_while_its_workspace_runs()
{
    let limit = 90 * 60_000;
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    let first = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&first, &run(), 1), Ok(()));
    first
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.fake.when(
        "operation show",
        "op_g1new",
        Reply::ok(r#"{"id":"op_g1new","status":"succeeded","workspaceId":"wsp_g1"}"#),
    );
    peer_speaks(&rig, 10);
    let now = 100 + 7_200;
    for at in [102, 3_700, now] {
        rig.paced(100, at).advance(gate_id(1)).unwrap();
    }
    assert!(grant_calls(&rig).is_empty());
    let place = rig.place(&rig.paced(100, now));
    assert!(place.excused.is_empty(), "{:?}", place.excused);
    assert!(super::worked_by(&place, now) > limit);
}

#[test]
fn a_gate_held_for_a_machine_behind_on_a_pass_that_finds_vims_not_ready_counts() {
    let rig = Rig::new();
    round(&rig);
    list_peer(&rig);
    peer_speaks(&rig, 10);
    let mut room = paced_room(100, 100);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    rig.wall.store(100_000, Ordering::SeqCst);
    let unready = rig.worker().paced(room);
    assert!(HostWorker::gate_room(&unready, &run(), 1).is_err());
    let mut room = paced_room(100, 160);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    rig.wall.store(160_000, Ordering::SeqCst);
    let still = rig.worker().paced(room);
    assert!(HostWorker::gate_room(&still, &run(), 1).is_err());
    let place = rig.place(&still);
    assert!(place.excused.is_empty(), "{:?}", place.excused);
}

#[test]
fn a_gate_s_grant_sent_with_no_answer_is_sent_again_and_seen_through_while_a_machine_is_behind() {
    let rig = Rig::new();
    round(&rig);
    rig.fake.when(
        "workspace turn-grant put",
        &key_of(1, "grant"),
        Reply::timeout(),
    );
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    let first = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&first, &run(), 1), Ok(()));
    first
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    rig.paced(100, 101).advance(gate_id(1)).unwrap();
    assert_eq!(rig.calls_of("workspace turn-grant put").len(), 1);
    peer_speaks(&rig, 10);
    assert_eq!(settle(&rig, 1, 12), SetupState::Done);
    let puts = rig.calls_of("workspace turn-grant put");
    assert_eq!(puts.len(), 2, "{puts:#?}");
    assert!(
        puts.iter()
            .all(|c| c.key() == Some(key_of(1, "grant").as_str()))
    );
    assert_eq!(rig.calls_of("workspace turn-grant rm").len(), 1);
}

#[test]
fn a_gate_whose_grant_was_sent_goes_on_to_its_removal_and_commands_while_a_machine_is_behind() {
    let rig = Rig::new();
    round(&rig);
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    let first = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&first, &run(), 1), Ok(()));
    first
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    while rig.calls_of("workspace turn-grant put").is_empty() {
        rig.worker().advance(gate_id(1)).unwrap();
    }
    peer_speaks(&rig, 10);
    assert_eq!(settle(&rig, 1, 12), SetupState::Done);
    assert_eq!(rig.calls_of("workspace turn-grant rm").len(), 1);
    let steps = gate_steps(&rig, 1);
    for step in ["fetch", "ungrant", "checkout", "provision:1", "gate:1"] {
        assert!(
            steps.iter().any(|s| s.ends_with(&format!(" {step}"))),
            "{step}: {steps:?}"
        );
    }
    assert_eq!(rig.place(&rig.paced(100, 110)).waits_on, None);
}

#[test]
fn a_gate_create_held_then_sent_with_no_answer_once_caught_up_no_longer_names_the_machine() {
    let rig = Rig::new();
    round(&rig);
    rig.fake.when("new", &key_of(1, "create"), Reply::timeout());
    script_gate(&rig, 1, &[]);
    list_peer(&rig);
    peer_speaks(&rig, 11);
    let first = rig.paced(100, 100);
    assert_eq!(HostWorker::gate_room(&first, &run(), 1), Ok(()));
    peer_speaks(&rig, 10);
    first
        .create(VIMS, gate_request(1, HEAD, commands()))
        .unwrap();
    assert!(gate_steps(&rig, 1).is_empty(), "{:?}", gate_steps(&rig, 1));
    let held = rig.place(&rig.paced(100, 101)).waits_on.unwrap_or_default();
    assert!(held.contains(&peer().to_string()), "{held}");
    peer_speaks(&rig, 11);
    rig.paced(100, 102).advance(gate_id(1)).unwrap();
    assert_eq!(gate_steps(&rig, 1), ["new create"]);
    let waits_on = rig.place(&rig.paced(100, 103)).waits_on.unwrap_or_default();
    assert!(!waits_on.contains(&peer().to_string()), "{waits_on}");
}
