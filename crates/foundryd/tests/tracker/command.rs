use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

use foundryd::factory::tracker::acts::Act;
use foundryd::factory::tracker::contract::Person;
use foundryd::factory::tracker::fake::{ADA, Board, FIRST, Fault, SAM, SCOPE, SECOND, TOKEN};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use crate::act_on;

const NAMED: [&str; 6] = ["--scope", SCOPE, "--ticket", FIRST, "--ticket", SECOND];

struct Ran {
    out: String,
    err: String,
    code: Option<i32>,
}

fn start(address: &str, args: &[&str]) -> (Child, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_foundryd"))
        .args(["tracker", "check", address])
        .args(args)
        .env("HOME", home.path())
        .env("FOUNDRY_HOME", home.path())
        .env("FOUNDRY_SECRETS", "file")
        .env("RUST_LOG", "trace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (child, home)
}

fn every_act() -> Vec<Act> {
    let person = |id: &str, name: &str| Person {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    let both = [(FIRST, SECOND), (SECOND, FIRST)];
    let acts = |(ticket, blocker): (&str, &str)| {
        let ticket = ticket.to_owned();
        let assign = |to| Act::Assign {
            ticket: ticket.clone(),
            to,
        };
        [
            assign(None),
            assign(Some(person(SAM, "Sam"))),
            assign(Some(person(ADA, "Ada"))),
            Act::Press {
                ticket: ticket.clone(),
            },
            Act::Edit {
                ticket: ticket.clone(),
            },
            Act::EditTitle {
                ticket: ticket.clone(),
            },
            Act::EditBody {
                ticket: ticket.clone(),
            },
            Act::PressThenComment {
                ticket: ticket.clone(),
            },
            Act::CommentAsAnother {
                ticket: ticket.clone(),
            },
            Act::Release {
                ticket: ticket.clone(),
            },
            Act::Close {
                ticket: ticket.clone(),
            },
            Act::WaitFor {
                blocker: blocker.to_owned(),
                ticket,
            },
        ]
    };
    both.into_iter().flat_map(acts).collect()
}

fn run(board: &Board, args: &[&str], token: &str, on_act: impl Fn(&Act, &Child)) -> Ran {
    let (mut child, _home) = start(board.address(), args);
    let mut stdin = child.stdin.take().unwrap();
    let _ = writeln!(stdin, "{token}");
    drop(stdin);
    let known = every_act();
    let mut out = String::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if let Some(asked) = line.strip_prefix("DO     ") {
            let act = known.iter().find(|act| act.to_string() == asked);
            let act = act.unwrap_or_else(|| panic!("no such act: {asked}"));
            on_act(act, &child);
            act_on(board, act);
        }
        out.push_str(&line);
        out.push('\n');
    }
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let code = child.wait().unwrap().code();
    Ran { out, err, code }
}

fn verdicts(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|line| line.starts_with("PASS  ") || line.starts_with("FAIL  "))
        .collect()
}

#[test]
fn the_command_passes_a_tracker_that_keeps_its_promises() {
    let board = Board::start().unwrap();

    let ran = run(&board, &NAMED, TOKEN, |_, _| {});

    assert_eq!(ran.code, Some(0), "{}{}", ran.out, ran.err);
    let lines = verdicts(&ran.out);
    assert_eq!(lines.len(), 7);
    assert!(
        lines.iter().all(|line| line.starts_with("PASS")),
        "{lines:#?}"
    );
    assert!(board.connections().is_empty());
    let said = format!("{}{}", ran.out, ran.err);
    for hidden in [
        TOKEN,
        "The first ticket",
        "The second ticket",
        "It works",
        "Edited by",
    ] {
        assert!(!said.contains(hidden), "{hidden}\n{said}");
    }
}

#[test]
fn the_command_names_the_broken_promise_and_exits_non_zero() {
    std::thread::scope(|scope| {
        for promise in 1..=7 {
            scope.spawn(move || {
                let fault = Fault::ALL.into_iter().find(|f| f.promise() == promise);
                let board = Board::broken(fault.unwrap()).unwrap();

                let ran = run(&board, &NAMED, TOKEN, |_, _| {});

                assert_eq!(ran.code, Some(1), "{fault:?} {}", ran.out);
                for (line, number) in verdicts(&ran.out).into_iter().zip(1..) {
                    let verdict = if number == promise { "FAIL" } else { "PASS" };
                    let wanted = format!("{verdict}  {number}. ");
                    assert!(line.starts_with(&wanted), "{fault:?} {line}");
                }
                assert_eq!(verdicts(&ran.out).len(), 7);
            });
        }
    });
}

#[test]
fn what_it_needs_is_said_before_any_call() {
    let board = Board::start().unwrap();
    let cases: [(&[&str], &str); 4] = [
        (&[], "--scope"),
        (&["--scope", SCOPE, "--ticket", FIRST], "--ticket"),
        (&NAMED, "the token is empty"),
        (
            &[&NAMED[..], &["--token-file", "/no/such/file"]].concat(),
            "the token file cannot be opened",
        ),
    ];
    for (args, wrong) in cases {
        let ran = run(&board, args, "", |_, _| {});

        assert_eq!(ran.code, Some(2), "{args:?} {}", ran.err);
        for need in [
            "a scope made for testing",
            "a token of the tracker, as one line on standard input or in the file",
            "who may press Ready on both tickets, because a token cannot",
            "It releases its claims",
        ] {
            assert!(ran.out.contains(need), "{need}\n{}", ran.out);
        }
        assert!(ran.err.contains(wrong), "{wrong}\n{}", ran.err);
    }
    assert!(board.calls().is_empty(), "{:?}", board.calls());
}

#[test]
fn the_needs_come_first_when_the_check_goes_on() {
    let board = Board::start().unwrap();
    let (mut child, _home) = start(board.address(), &NAMED);
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    out.read_line(&mut first).unwrap();

    assert!(first.contains("It needs:"), "{first}");
    assert!(board.calls().is_empty(), "{:?}", board.calls());
    drop(child.stdin.take());
    out.read_to_string(&mut first).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(2));
}

#[test]
fn an_address_that_is_not_https_gets_no_token() {
    let secret = "http://person:hunter2@tracker.example.test/api";
    let (child, _home) = start(secret, &NAMED);
    let ran = child.wait_with_output().unwrap();
    let err = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(ran.status.code(), Some(2));
    assert!(err.contains("must start with https://"), "{err}");
    assert!(
        !err.contains("hunter2") && !err.contains("tracker.example"),
        "{err}"
    );
}

#[test]
fn a_token_file_is_read_by_its_first_line() {
    let board = Board::start().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("token");
    std::fs::write(&file, format!("{TOKEN}\nanother line\n")).unwrap();
    let args = [&NAMED[..], &["--token-file", file.to_str().unwrap()]].concat();

    let ran = run(&board, &args, "", |_, _| {});

    assert_eq!(ran.code, Some(0), "{}{}", ran.out, ran.err);
}

#[test]
fn a_token_the_tracker_does_not_know_is_said_and_not_shown() {
    let board = Board::start().unwrap();
    let ran = run(&board, &NAMED, "not-the-token", |_, _| {});
    assert_eq!(ran.code, Some(1));
    assert!(ran.out.contains("(401)"), "{}", ran.out);
    assert!(!ran.out.contains("not-the-token") && !ran.err.contains("not-the-token"));
}

#[test]
fn a_signal_releases_the_claim_and_exits_non_zero() {
    for signal in [Signal::SIGINT, Signal::SIGTERM, Signal::SIGHUP] {
        let board = Board::start().unwrap();

        let ran = run(&board, &NAMED, TOKEN, |act, child| {
            if matches!(act, Act::PressThenComment { .. }) {
                assert!(board.ticket(FIRST).unwrap().claim.is_some());
                let pid = i32::try_from(child.id()).unwrap();
                kill(Pid::from_raw(pid), signal).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });

        assert_eq!(ran.code, Some(1), "{signal} {}{}", ran.out, ran.err);
        assert!(
            ran.out.contains("it was interrupted"),
            "{signal} {}",
            ran.out
        );
        assert_eq!(board.ticket(FIRST).unwrap().claim, None, "{signal}");
        assert!(board.connections().is_empty(), "{signal}");
    }
}

#[test]
fn a_second_signal_ends_a_release_that_hangs_and_says_what_may_be_left() {
    let board = Board::start().unwrap();
    let began = std::time::Instant::now();

    let ran = run(&board, &NAMED, TOKEN, |act, child| {
        if matches!(act, Act::PressThenComment { .. }) {
            board.hang();
            let pid = Pid::from_raw(i32::try_from(child.id()).unwrap());
            for _ in 0..2 {
                kill(pid, Signal::SIGINT).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    });

    assert!(began.elapsed() < std::time::Duration::from_secs(20));
    let said = format!("{}{}", ran.out, ran.err);
    assert_eq!(ran.code, Some(1), "{said}");
    assert!(said.contains("Stopped at once."), "{said}");
    assert!(
        said.contains(FIRST) && said.contains("may still be claimed"),
        "{said}"
    );
}

#[test]
fn a_hangup_does_not_end_the_release() {
    let orders = [
        [Signal::SIGHUP, Signal::SIGHUP, Signal::SIGINT],
        [Signal::SIGINT, Signal::SIGHUP, Signal::SIGHUP],
        [Signal::SIGTERM, Signal::SIGHUP, Signal::SIGHUP],
    ];
    std::thread::scope(|scope| {
        for signals in orders {
            scope.spawn(move || a_release_outlasts(signals));
        }
    });
}

fn a_release_outlasts(signals: [Signal; 3]) {
    let board = Board::start().unwrap();

    let ran = run(&board, &NAMED, TOKEN, |act, child| {
        if matches!(act, Act::PressThenComment { .. }) {
            board.fail_next(usize::MAX);
            let pid = Pid::from_raw(i32::try_from(child.id()).unwrap());
            for signal in signals {
                kill(pid, signal).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            board.fail_next(0);
        }
    });

    let said = format!("{signals:?} {}{}", ran.out, ran.err);
    assert_eq!(ran.code, Some(1), "{said}");
    assert!(!said.contains("Stopped at once."), "{said}");
    assert_eq!(board.ticket(FIRST).unwrap().claim, None, "{said}");
    assert!(board.connections().is_empty(), "{said}");
}
