use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use foundryd::factory::tracker::acts::{Act, Hands, NOBODY};
use foundryd::factory::tracker::check::{Pace, Plan, check, last_call};
use foundryd::factory::tracker::client::{Address, Token};
use foundryd::factory::tracker::contract::{Connection, Person as Someone, Take};
use foundryd::factory::tracker::fake::{ADA, Board, FIRST, Fault, SAM, SCOPE, SECOND, TOKEN};
use foundryd::factory::tracker::report::Report;

use crate::{act_on, client};

struct Person<'a, F: FnMut(&Act, &Board) -> bool> {
    board: &'a Board,
    asked: Vec<Act>,
    before: F,
}

impl<F: FnMut(&Act, &Board) -> bool> Hands for Person<'_, F> {
    fn ask(&mut self, act: &Act) {
        self.asked.push(act.clone());
        if (self.before)(act, self.board) {
            act_on(self.board, act);
        }
    }
}

fn plan(board: &Board) -> Plan {
    Plan {
        address: Address::for_test(board.address()).unwrap(),
        token: Token::parse(TOKEN).unwrap(),
        scope: SCOPE.to_owned(),
        first: FIRST.to_owned(),
        second: SECOND.to_owned(),
    }
}

fn pace(person: Duration) -> Pace {
    Pace {
        shortest: Duration::from_millis(1),
        longest: Duration::from_millis(8),
        person,
        retry: Duration::from_millis(8),
        away: Duration::from_secs(1),
        leave: Duration::from_secs(1),
    }
}

fn run(
    board: &Board,
    plan: &Plan,
    stop: &AtomicBool,
    before: impl FnMut(&Act, &Board) -> bool,
) -> (Report, Vec<Act>) {
    run_at(pace(Duration::from_secs(5)), board, plan, stop, before)
}

fn run_at(
    pace: Pace,
    board: &Board,
    plan: &Plan,
    stop: &AtomicBool,
    before: impl FnMut(&Act, &Board) -> bool,
) -> (Report, Vec<Act>) {
    let mut person = Person {
        board,
        asked: Vec::new(),
        before,
    };
    let report = check(plan, pace, stop, &mut person);
    (report, person.asked)
}

fn whole(board: &Board) -> Report {
    run(board, &plan(board), &AtomicBool::new(false), |_, _| true).0
}

fn nothing_is_left(board: &Board, what: &str) {
    for key in [FIRST, SECOND] {
        assert_eq!(board.ticket(key).unwrap().claim, None, "{what}: {key}");
    }
    assert!(board.connections().is_empty(), "{what}");
}

#[test]
fn a_tracker_that_keeps_every_promise_passes_each() {
    let board = Board::start().unwrap();

    let report = whole(&board);

    let lines = report.lines();
    assert!(report.passed(), "{lines:#?}");
    assert_eq!(lines.len(), 7);
    for (line, promise) in lines.iter().zip(1..) {
        assert!(line.starts_with(&format!("PASS  {promise}. ")), "{line}");
    }
    nothing_is_left(&board, "a pass");
    assert!(board.ticket(FIRST).unwrap().closed && board.ticket(SECOND).unwrap().closed);
}

#[test]
fn what_the_spec_lists_is_seen() {
    let board = Board::start().unwrap();

    let lines = whole(&board).lines().join("\n");

    for seen in [
        "a claim read before a new assigned person and a new Ready was answered 409",
        "a claim whose answer was lost was found again",
        "it could not be pressed on a claimed ticket",
        "each write after a person released the claim was refused",
        "each write that named the person before was answered 409",
        "it kept that text after an edit",
        "a second connection does not see it as its own",
        "this token could not press it",
        "this token could not edit a person's comment",
        "an edit of the title cleared it",
        "an edit of the title made a new revision",
        "an edit of the body cleared it",
        "an edit of the body made a new revision",
        "the comment of a person who may not press Ready does not instruct",
        "a release of a second connection was refused",
        "the next claim has the text of its own time",
    ] {
        assert!(lines.contains(seen), "{seen}\n{lines}");
    }
}

#[test]
fn a_broken_promise_fails_and_no_other_does() {
    let broken = |fault: Fault| {
        let board = Board::broken(fault).unwrap();
        let report = whole(&board);
        let lines = report.lines();
        assert_eq!(report.failed(), [fault.promise()], "{fault:?} {lines:#?}");
        assert_eq!(report.stopped(), None, "{fault:?}");
        assert!(!report.passed(), "{fault:?}");
        let fails = lines.iter().filter(|line| line.starts_with("FAIL"));
        assert_eq!(fails.count(), 1, "{lines:#?}");
        nothing_is_left(&board, &format!("{fault:?}"));
    };
    std::thread::scope(|scope| {
        for fault in Fault::ALL {
            scope.spawn(move || broken(fault));
        }
    });
    let promises: std::collections::BTreeSet<usize> =
        Fault::ALL.into_iter().map(Fault::promise).collect();
    assert!(promises.into_iter().eq(1..=7));
}

#[test]
fn a_person_who_does_nothing_ends_the_check_with_nothing_left() {
    let acts = {
        let board = Board::start().unwrap();
        run(&board, &plan(&board), &AtomicBool::new(false), |_, _| true).1
    };
    std::thread::scope(|scope| {
        for last in 0..acts.len() {
            scope.spawn(move || {
                let board = Board::start().unwrap();
                let mut asked = 0;
                let mut person = Person {
                    board: &board,
                    asked: Vec::new(),
                    before: |_: &Act, _: &Board| {
                        asked += 1;
                        asked <= last
                    },
                };
                let stop = AtomicBool::new(false);
                let pace = pace(Duration::from_millis(100));

                let report = check(&plan(&board), pace, &stop, &mut person);

                let stopped = report.stopped().unwrap_or_default();
                assert!(stopped.contains("nobody did this in time"), "{stopped}");
                assert_eq!(report.failed(), [1, 2, 3, 4, 5, 6, 7]);
                assert!(!report.passed());
                assert!(report.left().is_empty(), "{:?}", report.left());
                nothing_is_left(&board, &format!("act {last}"));
            });
        }
    });
}

#[test]
fn an_edit_of_only_the_title_or_only_the_body_is_not_the_edit_that_was_asked_for() {
    for (title, body) in [(true, false), (false, true)] {
        let board = Board::start().unwrap();
        let mut person = Person {
            board: &board,
            asked: Vec::new(),
            before: |act: &Act, board: &Board| {
                let now = board.ticket(FIRST).unwrap();
                if !matches!(act, Act::Edit { .. }) || now.claim.is_none() {
                    return true;
                }
                let new = |changed: bool, old: &str| match changed {
                    true => "Changed by a person".to_owned(),
                    false => old.to_owned(),
                };
                let title = new(title, now.title.as_str());
                let body = new(body, now.body.as_str());
                board.edit(FIRST, &title, &body).unwrap();
                false
            },
        };
        let stop = AtomicBool::new(false);

        let report = check(
            &plan(&board),
            pace(Duration::from_millis(200)),
            &stop,
            &mut person,
        );

        let stopped = report.stopped().unwrap_or_default();
        let wanted = "nobody did this in time: Change both the title and the body of";
        assert!(stopped.starts_with(wanted), "{stopped}");
        assert!(report.failed().contains(&4));
        nothing_is_left(&board, "half an edit");
    }
}

#[test]
fn an_interrupt_while_a_ticket_is_claimed_releases_it() {
    let board = Board::start().unwrap();
    let stop = AtomicBool::new(false);
    let mut was_claimed = false;

    let (report, _) = run(&board, &plan(&board), &stop, |act, board| {
        if matches!(act, Act::PressThenComment { .. }) {
            was_claimed = board.ticket(FIRST).unwrap().claim.is_some();
            stop.store(true, Ordering::SeqCst);
        }
        true
    });

    assert!(was_claimed);
    assert_eq!(report.stopped(), Some("it was interrupted"));
    assert!(!report.passed());
    nothing_is_left(&board, "an interrupt");
}

#[test]
fn a_tracker_that_is_away_for_a_moment_is_asked_again() {
    let board = Board::start().unwrap();
    let (report, _) = run(
        &board,
        &plan(&board),
        &AtomicBool::new(false),
        |_, board| {
            board.fail_next(2);
            true
        },
    );
    assert!(report.passed(), "{:#?}", report.lines());
}

#[test]
fn a_claim_that_cannot_be_released_is_said() {
    let board = Board::start().unwrap();
    let (report, _) = run(
        &board,
        &plan(&board),
        &AtomicBool::new(false),
        |act, board| {
            if matches!(act, Act::PressThenComment { .. }) {
                board.fail_next(usize::MAX);
            }
            true
        },
    );

    assert!(!report.passed());
    let left = report.left().join("\n");
    assert!(
        left.contains(FIRST) && left.contains("can release it"),
        "{left}"
    );
    assert!(report.lines().join("\n").contains("Left behind: "));
}

type Arrange = fn(&Board, &mut Plan);

#[test]
fn only_the_named_tickets_are_touched_and_a_wrong_one_changes_nothing() {
    let cases: [(&str, Arrange); 7] = [
        ("no scope with that id", |_, plan| {
            plan.scope = "other".to_owned()
        }),
        ("must not be the same", |_, plan| {
            plan.second = FIRST.to_owned()
        }),
        ("PROD-7 is not a ticket of that scope", |board, plan| {
            board.add("PROD-7");
            plan.first = "PROD-7".to_owned();
        }),
        ("PROD-7 is not a ticket of that scope", |board, plan| {
            board.add("PROD-7");
            plan.second = "PROD-7".to_owned();
        }),
        ("ISS-2 is closed", |board, _| board.close(SECOND).unwrap()),
        ("ISS-1 waits for another", |board, _| {
            board.wait_for(FIRST, SECOND).unwrap();
        }),
        ("ISS-1 is claimed", |board, _| {
            board.press(SAM, FIRST).unwrap();
            let ticket = board.ticket(FIRST).unwrap();
            let other = client(board);
            let me = Connection {
                scope: SCOPE.to_owned(),
                take: Take::Everyone,
            };
            other.connect(&me, &Default::default()).unwrap();
            let ask = crate::ask(&ticket);
            other.claim(FIRST, &ask, &Default::default()).unwrap();
        }),
    ];
    for (why, arrange) in cases {
        let board = Board::start().unwrap();
        let mut plan = plan(&board);
        arrange(&board, &mut plan);
        let before = (
            board.ticket(FIRST),
            board.ticket(SECOND),
            board.connections(),
        );
        let made = board.calls().len();

        let (report, asked) = run(&board, &plan, &AtomicBool::new(false), |_, _| true);

        assert!(
            report.stopped().unwrap_or_default().contains(why),
            "{why}: {report:?}"
        );
        assert!(!report.passed() && asked.is_empty(), "{why}");
        let calls = board.calls();
        assert!(
            calls[made..].iter().all(|call| call.starts_with("GET ")),
            "{why}: {calls:?}"
        );
        assert_eq!(
            before,
            (
                board.ticket(FIRST),
                board.ticket(SECOND),
                board.connections()
            ),
            "{why}"
        );
    }
}

mod review_findings {
    use super::*;

    #[test]
    fn a_press_that_is_refused_with_any_refusal_is_not_a_press() {
        for status in [StatusCode::UNAUTHORIZED, StatusCode::NOT_IMPLEMENTED] {
            let board = Board::start().unwrap();
            board.refuse_a_press_with(status);

            let report = whole(&board);

            assert!(report.passed(), "{status}: {:#?}", report.lines());
            let presses = ["POST /issues/ISS-1/ready", "PUT /issues/ISS-1"];
            for press in presses.into_iter().chain(["PATCH /issues/ISS-1"]) {
                assert!(board.calls().iter().any(|call| call == press), "{press}");
            }
        }
    }

    #[test]
    fn a_tracker_that_is_away_at_a_press_has_not_refused_it() {
        let board = Board::start().unwrap();
        board.refuse_a_press_with(StatusCode::SERVICE_UNAVAILABLE);

        let report = whole(&board);

        let stopped = report.stopped().unwrap_or_default();
        assert!(stopped.contains("503"), "{stopped}");
        assert!(!report.passed());
        let lines = report.lines().join("\n");
        assert!(!lines.contains("this token could not press it"), "{lines}");
    }

    #[test]
    fn a_press_that_is_taken_after_an_outage_fails_the_first_promise() {
        let board = Board::broken(Fault::TokenPressesReady).unwrap();
        board.fail_next_presses(2);

        let report = whole(&board);

        assert_eq!(report.failed(), [1], "{:#?}", report.lines());
    }

    #[test]
    fn a_release_that_is_taken_and_not_done_is_said() {
        let board = Board::start().unwrap();
        board.keep_a_released_claim();
        let stop = AtomicBool::new(false);

        let (report, _) = run(&board, &plan(&board), &stop, |act, _| {
            if matches!(act, Act::PressThenComment { .. }) {
                stop.store(true, Ordering::SeqCst);
            }
            true
        });

        assert!(!report.passed());
        let left = report.left().join("\n");
        let why = "the tracker took a release and kept the claim";
        assert!(left.contains(FIRST) && left.contains(why), "{left}");
        assert!(!left.contains(SECOND), "{left}");
    }

    #[test]
    fn a_connection_that_cannot_be_removed_is_said_when_every_promise_was_kept() {
        let board = Board::start().unwrap();
        board.fail_to_disconnect();

        let report = whole(&board);

        assert!(report.failed().is_empty(), "{:#?}", report.lines());
        assert!(!report.passed());
        let left = report.left().join("\n");
        let connections = board.connections();
        assert_eq!(connections.len(), 2);
        for connection in connections.keys() {
            assert!(left.contains(&connection.to_string()), "{left}");
        }
    }

    #[test]
    fn another_act_than_the_one_that_was_asked_for_is_not_judged() {
        type Wrong = (fn(&Act) -> bool, fn(&Board), &'static str, &'static str);
        let both = |board: &Board| board.edit(FIRST, "Another title", "Another body").unwrap();
        let cases: [Wrong; 3] = [
            (
                |act| matches!(act, Act::EditTitle { .. }),
                both,
                "Change only the title of",
                "an edit of the title",
            ),
            (
                |act| matches!(act, Act::EditBody { .. }),
                both,
                "Change only the body of",
                "an edit of the body",
            ),
            (
                |act| matches!(act, Act::CommentAsAnother { .. }),
                |board| board.comment(SAM, FIRST, "The same person.").unwrap(),
                "Write any comment on",
                "the comment of a person who may not press Ready",
            ),
        ];
        for (is_asked, do_wrong, asked, verdict) in cases {
            let board = Board::start().unwrap();

            let (report, _) = run_at(
                pace(Duration::from_millis(200)),
                &board,
                &plan(&board),
                &AtomicBool::new(false),
                |act, board| {
                    let wrong = is_asked(act);
                    if wrong {
                        do_wrong(board);
                    }
                    !wrong
                },
            );

            let stopped = report.stopped().unwrap_or_default();
            let wanted = format!("nobody did this in time: {asked}");
            assert!(stopped.starts_with(&wanted), "{stopped}");
            let lines = report.lines().join("\n");
            assert!(!lines.contains(verdict), "{verdict}\n{lines}");
            nothing_is_left(&board, asked);
        }
    }

    #[test]
    fn a_write_whose_answer_is_lost_is_repeated_and_done_once() {
        let board = Board::start().unwrap();
        board.lose_answers();

        let report = whole(&board);

        assert!(report.passed(), "{:#?}", report.lines());
        let comments = board.ticket(FIRST).unwrap().comments;
        let ours = comments
            .iter()
            .filter(|comment| comment.body.as_str().contains("foundryd tracker check"));
        assert_eq!(ours.count(), 1);
        nothing_is_left(&board, "lost answers");
    }

    #[test]
    fn a_claim_that_is_shown_with_another_connection_is_released() {
        let board = Board::start().unwrap();
        board.hide_who_holds_a_claim();

        let report = whole(&board);

        assert!(!report.passed());
        let stopped = report.stopped().unwrap_or_default();
        assert!(stopped.contains("names another connection"), "{stopped}");
        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "a claim of an unknown connection");
    }

    #[test]
    fn a_claim_of_another_connection_is_left_and_said() {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);
        let stranger = client(&board);

        let (report, _) = run(&board, &plan(&board), &stop, |act, board| {
            if matches!(act, Act::EditTitle { .. }) {
                let ask = crate::ask(&board.ticket(FIRST).unwrap());
                stranger.claim(FIRST, &ask, &Default::default()).unwrap();
                stop.store(true, Ordering::SeqCst);
            }
            true
        });

        let left = report.left().join("\n");
        let why = "claimed by a connection that is not this check's";
        assert!(left.contains(FIRST) && left.contains(why), "{left}");
        let claim = board.ticket(FIRST).unwrap().claim.unwrap();
        assert_eq!(claim.connection, stranger.connection());
    }

    #[test]
    fn two_people_are_enough_where_only_the_assigned_person_may_press_ready() {
        let board = Board::start().unwrap();
        board.let_only_the_assigned_person_press();
        let assigned = |ticket: &str| {
            let person = board.ticket(ticket).unwrap().assignee;
            person.map_or(SAM.to_owned(), |person| person.id)
        };

        let (report, _) = run_at(
            pace(Duration::from_secs(1)),
            &board,
            &plan(&board),
            &AtomicBool::new(false),
            |act, board| {
                match act {
                    Act::Press { ticket } => {
                        board.press(&assigned(ticket), ticket).unwrap();
                    }
                    Act::PressThenComment { ticket } => {
                        let by = assigned(ticket);
                        assert!(board.press(&by, ticket).is_err());
                        board.comment(&by, ticket, "I may press it.").unwrap();
                    }
                    Act::CommentAsAnother { ticket } => {
                        let by = [SAM, ADA].into_iter().find(|by| *by != assigned(ticket));
                        board.comment(by.unwrap(), ticket, "I may not.").unwrap();
                    }
                    Act::Release { ticket } => {
                        board.release(&assigned(ticket), ticket).unwrap();
                    }
                    _ => return true,
                }
                false
            },
        );

        assert!(report.passed(), "{:#?}", report.lines());
        let lines = report.lines().join("\n");
        let verdict = "the comment of a person who may not press Ready does not instruct";
        assert!(lines.contains(verdict), "{lines}");
        assert!(!lines.contains("Not checked: "), "{lines}");
    }

    #[test]
    fn where_everybody_may_press_ready_the_report_says_what_was_not_checked() {
        let board = Board::start().unwrap();

        let (report, _) = run(
            &board,
            &plan(&board),
            &AtomicBool::new(false),
            |act, board| {
                let Act::CommentAsAnother { ticket } = act else {
                    return true;
                };
                board.comment(SAM, ticket, NOBODY).unwrap();
                false
            },
        );

        assert!(report.passed(), "{:#?}", report.lines());
        let lines = report.lines();
        let unchecked = lines
            .iter()
            .filter(|line| line.starts_with("Not checked: "));
        assert_eq!(unchecked.count(), 1, "{lines:#?}");
        let whole = whole(&Board::start().unwrap()).lines().join("\n");
        assert!(!whole.contains("Not checked: "), "{whole}");
    }

    #[test]
    fn a_name_from_the_tracker_cannot_drive_the_terminal() {
        let act = Act::Assign {
            ticket: FIRST.to_owned(),
            to: Some(Someone {
                id: format!("id\u{feff}\u{202e}{}", "x".repeat(200)),
                name: "Sam\u{1b}[2J\nPASS\u{7}".to_owned(),
            }),
        };

        let shown = act.to_string();

        let tail = "x".repeat(116);
        assert_eq!(shown, format!("Assign ISS-1 to Sam [2J PASS (id  {tail})."));
    }
}

#[test]
fn what_a_lost_claim_kept_from_being_tried_is_said() {
    let board = Board::broken(Fault::ReassignEndsClaim).unwrap();

    let report = whole(&board);

    let lines = report.lines();
    let skipped = lines
        .iter()
        .filter(|line| line.starts_with("Not checked: what a person may do on a claimed ticket"));
    assert_eq!(skipped.count(), 1, "{lines:#?}");
}

mod time_limits {
    use super::*;

    fn at_the_claim(act: &Act) -> bool {
        matches!(act, Act::PressThenComment { .. })
    }

    #[test]
    fn an_outage_of_many_calls_is_waited_out() {
        let board = Board::start().unwrap();
        let (report, _) = run(
            &board,
            &plan(&board),
            &AtomicBool::new(false),
            |act, board| {
                if at_the_claim(act) {
                    board.fail_next(12);
                }
                true
            },
        );
        assert!(report.passed(), "{:#?}", report.lines());
    }

    #[test]
    fn a_tracker_that_says_how_long_to_wait_is_left_alone_for_that_long() {
        let board = Board::start().unwrap();
        let patient = Pace {
            away: Duration::from_secs(10),
            ..pace(Duration::from_secs(15))
        };
        let mut limited = None;

        let (report, _) = run_at(
            patient,
            &board,
            &plan(&board),
            &AtomicBool::new(false),
            |act, board| {
                if at_the_claim(act) {
                    board.limit_next(1, 1);
                    limited = Some(Instant::now());
                }
                true
            },
        );

        assert!(report.passed(), "{:#?}", report.lines());
        assert!(limited.unwrap().elapsed() >= Duration::from_secs(1));
    }

    #[test]
    fn an_address_where_nothing_answers_is_said_at_once() {
        let board = Board::start().unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let wrong = Plan {
            address: Address::for_test(&address).unwrap(),
            ..plan(&board)
        };
        let patient = Pace {
            away: Duration::from_secs(10),
            ..pace(Duration::from_secs(5))
        };
        let began = Instant::now();

        let (report, asked) = run_at(patient, &board, &wrong, &AtomicBool::new(false), |_, _| {
            true
        });

        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(report.stopped().is_some());
        assert!(asked.is_empty());
    }

    #[test]
    fn a_wait_past_the_limit_is_not_begun() {
        let board = Board::start().unwrap();
        let mut limited = None;
        let (report, _) = run(
            &board,
            &plan(&board),
            &AtomicBool::new(false),
            |act, board| {
                if at_the_claim(act) {
                    board.limit_next(usize::MAX, 3600);
                    limited = Some(Instant::now());
                }
                true
            },
        );
        assert!(report.stopped().is_some());
        assert!(limited.unwrap().elapsed() < Duration::from_secs(5));
        assert!(!report.left().is_empty());
    }

    fn interrupted_while_limited(calls: usize, seconds: u64, leave: u64) -> (Board, Report) {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);
        let pace = Pace {
            leave: Duration::from_secs(leave),
            ..pace(Duration::from_secs(5))
        };
        let (report, _) = run_at(pace, &board, &plan(&board), &stop, |act, board| {
            if at_the_claim(act) {
                board.limit_next(calls, seconds);
                stop.store(true, Ordering::SeqCst);
            }
            true
        });
        (board, report)
    }

    #[test]
    fn the_end_waits_as_long_as_the_tracker_asks_when_that_leaves_time_to_release() {
        let (board, report) = interrupted_while_limited(1, 2, 6);

        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "a limit longer than one step's share");
    }

    #[test]
    fn the_end_does_not_ask_again_before_the_tracker_allows() {
        let began = Instant::now();

        let (board, report) = interrupted_while_limited(4, 1, 8);

        assert!(began.elapsed() >= Duration::from_secs(3));
        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "four answers that ask to wait");
    }

    #[test]
    fn a_tracker_that_always_asks_to_wait_does_not_hold_the_end_of_the_check() {
        let began = Instant::now();

        let (_, report) = interrupted_while_limited(usize::MAX, 1, 3);

        assert!(began.elapsed() < Duration::from_secs(8));
        assert!(report.left().join("\n").contains(FIRST));
    }

    #[test]
    fn the_end_asks_again_after_a_short_outage() {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);

        let (report, _) = run(&board, &plan(&board), &stop, |act, board| {
            if at_the_claim(act) {
                board.fail_next(3);
                stop.store(true, Ordering::SeqCst);
            }
            true
        });

        assert_eq!(report.stopped(), Some("it was interrupted"));
        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "a short outage at the end");
    }

    #[test]
    fn the_end_waits_out_an_outage_of_more_than_a_quarter_of_its_time() {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);
        let pace = Pace {
            leave: Duration::from_secs(4),
            ..pace(Duration::from_secs(5))
        };

        std::thread::scope(|scope| {
            let (report, _) = run_at(pace, &board, &plan(&board), &stop, |act, _| {
                if at_the_claim(act) {
                    board.fail_next(usize::MAX);
                    stop.store(true, Ordering::SeqCst);
                    scope.spawn(|| {
                        std::thread::sleep(Duration::from_millis(1800));
                        board.fail_next(0);
                    });
                }
                true
            });
            assert!(report.left().is_empty(), "{:?}", report.left());
        });

        nothing_is_left(&board, "an outage in the first half of the end");
    }

    fn interrupted_with(leave: Duration, trouble: impl Fn(&Board)) -> (Board, Report) {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);
        let pace = Pace {
            leave,
            ..pace(Duration::from_secs(5))
        };
        let (report, _) = run_at(pace, &board, &plan(&board), &stop, |act, board| {
            if at_the_claim(act) {
                trouble(board);
                stop.store(true, Ordering::SeqCst);
            }
            true
        });
        (board, report)
    }

    #[test]
    fn a_release_that_fails_for_a_moment_is_sent_again_with_its_key() {
        let earlier = Cell::new(0);

        let (board, report) = interrupted_with(Duration::from_secs(4), |board| {
            earlier.set(board.release_keys().len());
            board.fail_next_releases(2);
        });

        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "two releases that failed");
        let keys = board.release_keys().split_off(earlier.get());
        assert_eq!(keys.len(), 3);
        assert!(keys.iter().all(|key| *key == keys[0]), "{keys:?}");
    }

    #[test]
    fn a_release_whose_answer_is_lost_is_seen_to_be_done() {
        let (board, report) =
            interrupted_with(Duration::from_secs(4), Board::lose_the_next_release);

        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "a release whose answer was lost");
    }

    #[test]
    fn a_disconnect_that_fails_for_a_moment_is_sent_again_with_its_key() {
        let (board, report) = interrupted_with(Duration::from_secs(4), |board| {
            board.fail_first_disconnects(2);
        });

        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "disconnects that failed twice each");
        let sent = board.disconnect_keys();
        assert_eq!(sent.len(), 2, "{sent:?}");
        for keys in sent.values() {
            assert_eq!(keys.len(), 3, "{sent:?}");
            assert!(keys.iter().all(|key| *key == keys[0]), "{sent:?}");
        }
        let different: BTreeSet<_> = sent.values().flatten().collect();
        assert_eq!(different.len(), 2, "{sent:?}");
    }

    #[test]
    fn the_connections_go_when_the_tickets_cannot_be_read() {
        let (board, report) = interrupted_with(Duration::from_secs(2), Board::fail_ticket_reads);

        assert!(board.connections().is_empty(), "{:?}", report.left());
        let left = report.left();
        assert_eq!(left.len(), 2, "{left:?}");
        for key in [FIRST, SECOND] {
            let says = format!("{key} may still be claimed");
            assert!(left.iter().any(|line| line.contains(&says)), "{left:?}");
        }
    }

    #[test]
    fn a_wait_of_any_length_does_not_end_the_report() {
        let (_, report) = interrupted_with(Duration::from_secs(2), |board| {
            board.limit_next(usize::MAX, u64::MAX);
        });

        assert_eq!(report.stopped(), Some("it was interrupted"));
        assert_eq!(report.left().len(), 4, "{:?}", report.left());
    }

    #[test]
    fn a_slow_tracker_has_time_to_release_at_the_end() {
        let (board, report) = interrupted_with(Duration::from_secs(6), |board| {
            board.answer_after(Duration::from_millis(1050));
        });

        assert!(report.left().is_empty(), "{:?}", report.left());
        nothing_is_left(&board, "a slow tracker at the end");
    }

    #[test]
    fn the_connections_go_when_a_ticket_read_hangs() {
        let (board, report) = interrupted_with(Duration::from_secs(8), Board::hang_ticket_reads);

        assert!(board.connections().is_empty(), "{:?}", report.left());
        let left = report.left();
        assert_eq!(left.len(), 2, "{left:?}");
        for key in [FIRST, SECOND] {
            let says = format!("{key} may still be claimed");
            assert!(left.iter().any(|line| line.contains(&says)), "{left:?}");
        }
    }

    #[test]
    fn a_call_at_the_end_has_as_long_as_a_slow_tracker_may_take() {
        let whole = Pace::default().leave;
        assert_eq!(last_call(whole), Duration::from_secs(30));
        for left in [1, 7, 29, 60].map(Duration::from_secs) {
            assert_eq!(last_call(left), left.min(Duration::from_secs(30)));
        }
        assert!(!last_call(Duration::ZERO).is_zero());
    }

    #[test]
    fn the_end_has_time_for_two_claims_on_the_slowest_tracker_that_is_allowed() {
        let slowest = Duration::from_secs(30);
        let mut left = Pace::default().leave;
        for call in 1..=6 {
            assert_eq!(last_call(left - left / 4), slowest, "ticket call {call}");
            left -= slowest;
        }
        assert_eq!(last_call(left), slowest);
    }

    #[test]
    fn the_first_call_waits_as_long_as_the_tracker_asks() {
        let board = Board::start().unwrap();
        board.limit_next(1, 1);
        let patient = Pace {
            away: Duration::from_secs(10),
            ..pace(Duration::from_secs(5))
        };
        let began = Instant::now();
        let mut first_act = None;

        let (report, _) = run_at(
            patient,
            &board,
            &plan(&board),
            &AtomicBool::new(false),
            |_, _| {
                first_act.get_or_insert_with(Instant::now);
                true
            },
        );

        assert!(report.passed(), "{:#?}", report.lines());
        assert!(first_act.unwrap() - began >= Duration::from_secs(1));
    }

    #[test]
    fn an_interrupt_ends_the_wait_for_a_tracker_that_is_away() {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);
        let patient = Pace {
            away: Duration::from_secs(60),
            ..pace(Duration::from_secs(60))
        };
        let began = Instant::now();

        std::thread::scope(|scope| {
            let (report, _) = run_at(patient, &board, &plan(&board), &stop, |act, board| {
                if at_the_claim(act) {
                    board.fail_next(usize::MAX);
                    scope.spawn(|| {
                        std::thread::sleep(Duration::from_millis(300));
                        stop.store(true, Ordering::SeqCst);
                    });
                }
                true
            });
            assert!(!report.passed());
            assert!(!report.left().is_empty());
        });

        assert!(began.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_tracker_that_stops_answering_does_not_hold_the_end_of_the_check() {
        let board = Board::start().unwrap();
        let stop = AtomicBool::new(false);
        let mut hung = None;

        let (report, _) = run(&board, &plan(&board), &stop, |act, board| {
            if at_the_claim(act) {
                board.hang();
                hung = Some(Instant::now());
                stop.store(true, Ordering::SeqCst);
            }
            true
        });

        assert!(hung.unwrap().elapsed() < Duration::from_secs(5));
        assert_eq!(report.stopped(), Some("it was interrupted"));
        let left = report.left().join("\n");
        assert!(
            left.contains(FIRST) && left.contains("can release it"),
            "{left}"
        );
    }
}
