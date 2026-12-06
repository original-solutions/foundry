use super::*;
use crate::clock::{Clock, FakeClock};

fn facts() -> Facts {
    Facts {
        state: SessionState::Idle,
        power: Power::Running,
        terminals: 0,
        background: false,
        send: false,
        first_prompt: false,
        keyboard: Keyboard::Factory,
        gate: Gate::Building,
        halted: false,
        need: Need::None,
    }
}

fn with(state: SessionState, power: Power) -> Facts {
    Facts {
        state,
        power,
        ..facts()
    }
}

const QUIET: Outcome = Outcome::Heard {
    lines: false,
    pane: Some(1),
};

struct Rig {
    clock: FakeClock,
    schedule: Schedule,
}

impl Rig {
    fn new() -> Self {
        Rig {
            clock: FakeClock::new(),
            schedule: Schedule::new(),
        }
    }

    fn tick(&mut self, facts: &Facts) -> Action {
        self.clock.advance(READ_EVERY);
        self.schedule.next(self.clock.now(), facts)
    }

    fn report(&mut self, read: Outcome) {
        self.schedule.read(self.clock.now(), read);
    }

    fn tick_and_read(&mut self, facts: &Facts, read: Outcome) -> Action {
        let action = self.tick(facts);
        if action == Action::Read {
            self.report(read);
        }
        action
    }

    fn run(&mut self, facts: &Facts, ticks: usize, read: Outcome) -> Vec<Action> {
        (0..ticks)
            .map(|_| self.tick_and_read(facts, read))
            .collect()
    }
}

fn all(actions: &[Action], expected: Action) -> bool {
    actions.iter().all(|a| *a == expected)
}

#[test]
fn a_running_session_reads_only_while_its_state_is_starting_or_working() {
    for (state, expected) in [
        (SessionState::Starting, Action::Read),
        (SessionState::Working, Action::Read),
        (SessionState::Idle, Action::Nothing),
        (SessionState::WaitingForYou, Action::Nothing),
        (SessionState::Finished, Action::Nothing),
    ] {
        let mut rig = Rig::new();
        let actions = rig.run(&with(state, Power::Running), 5, QUIET);
        assert!(all(&actions, expected), "{state:?}: {actions:?}");
    }
}

#[test]
fn an_asleep_or_paused_session_that_is_idle_waiting_or_finished_is_not_read_and_a_step_wakes_it() {
    for power in [Power::Asleep, Power::Paused] {
        for state in [
            SessionState::Idle,
            SessionState::WaitingForYou,
            SessionState::Finished,
        ] {
            let mut rig = Rig::new();
            let quiet = with(state, power);
            assert!(all(&rig.run(&quiet, 5, QUIET), Action::Nothing));
            let step = Facts {
                need: Need::Exec,
                ..quiet
            };
            assert_eq!(rig.tick(&step), Action::Wake, "{power:?} {state:?}");
        }
    }
}

#[test]
fn an_asleep_session_that_is_starting_or_working_is_woken() {
    for state in [SessionState::Starting, SessionState::Working] {
        let mut rig = Rig::new();
        assert_eq!(rig.tick(&with(state, Power::Asleep)), Action::Wake);
    }
}

#[test]
fn nothing_of_a_halted_run_is_woken() {
    for state in [SessionState::Starting, SessionState::Working] {
        let mut rig = Rig::new();
        let halted = Facts {
            halted: true,
            ..with(state, Power::Asleep)
        };
        assert_eq!(rig.tick(&halted), Action::Nothing);
    }
    let mut rig = Rig::new();
    let halted = Facts {
        halted: true,
        need: Need::Exec,
        terminals: 1,
        send: true,
        ..with(SessionState::Idle, Power::Asleep)
    };
    assert_eq!(rig.tick(&halted), Action::Nothing);
}

#[test]
fn a_manual_stop_wakes_a_sleeping_session() {
    let mut rig = Rig::new();
    let stop = Facts {
        need: Need::End { captured: false },
        ..with(SessionState::Idle, Power::Asleep)
    };
    assert_eq!(rig.tick(&stop), Action::Wake);
}

#[test]
fn a_terminal_or_a_send_wakes_a_sleeping_idle_session() {
    let mut rig = Rig::new();
    let terminal = Facts {
        terminals: 1,
        ..with(SessionState::Idle, Power::Asleep)
    };
    assert_eq!(rig.tick(&terminal), Action::Wake);
    let send = Facts {
        send: true,
        ..with(SessionState::Idle, Power::Paused)
    };
    assert_eq!(rig.tick(&send), Action::Wake);
}

#[test]
fn a_paused_session_that_is_working_is_not_woken() {
    let mut rig = Rig::new();
    assert_eq!(
        rig.tick(&with(SessionState::Working, Power::Paused)),
        Action::Nothing
    );
}

#[test]
fn a_run_at_rest_for_its_gate_is_woken_for_nothing() {
    for power in [Power::Asleep, Power::Paused] {
        let at_rest = Facts {
            gate: Gate::Paused,
            terminals: 1,
            send: true,
            need: Need::Exec,
            ..with(SessionState::Working, power)
        };
        let mut rig = Rig::new();
        assert!(
            all(&rig.run(&at_rest, 3, QUIET), Action::Nothing),
            "{power:?}"
        );
    }
    let waiting = Facts {
        gate: Gate::Waiting,
        terminals: 1,
        send: true,
        need: Need::Exec,
        ..with(SessionState::Idle, Power::Asleep)
    };
    let mut rig = Rig::new();
    assert_eq!(rig.tick(&waiting), Action::Nothing);
}

#[test]
fn a_run_waiting_for_its_gate_while_asleep_and_working_is_woken() {
    let mut rig = Rig::new();
    let working = Facts {
        gate: Gate::Waiting,
        ..with(SessionState::Working, Power::Asleep)
    };
    assert_eq!(rig.tick(&working), Action::Wake);
}

#[test]
fn a_build_asleep_idle_before_its_gate_is_woken_but_one_waiting_at_it_is_not() {
    let exec = Facts {
        need: Need::Exec,
        ..with(SessionState::Idle, Power::Asleep)
    };
    let terminal = Facts {
        terminals: 1,
        ..with(SessionState::Idle, Power::Asleep)
    };
    for building in [exec, terminal] {
        let mut rig = Rig::new();
        assert_eq!(rig.tick(&building), Action::Wake);
        let waiting = Facts {
            gate: Gate::Waiting,
            ..building
        };
        assert_eq!(rig.tick(&waiting), Action::Nothing);
    }
}

#[test]
fn a_stopped_or_unknown_session_is_left_alone() {
    for power in [Power::Stopped, Power::Unknown] {
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::Idle,
            SessionState::Finished,
        ] {
            let mut rig = Rig::new();
            let busy = Facts {
                terminals: 1,
                send: true,
                background: true,
                need: Need::Exec,
                ..with(state, power)
            };
            assert!(all(&rig.run(&busy, 3, QUIET), Action::Nothing));
        }
    }
}

#[test]
fn a_session_is_read_every_tick_while_starting_or_working() {
    let mut rig = Rig::new();
    assert!(all(
        &rig.run(&with(SessionState::Starting, Power::Running), 5, QUIET),
        Action::Read
    ));
    assert!(all(
        &rig.run(&with(SessionState::Working, Power::Running), 5, QUIET),
        Action::Read
    ));
}

#[test]
fn a_session_is_read_every_tick_while_a_terminal_is_open() {
    let mut rig = Rig::new();
    let open = Facts {
        terminals: 1,
        ..facts()
    };
    assert!(all(&rig.run(&open, 5, QUIET), Action::Read));
    assert!(all(&rig.run(&facts(), 5, QUIET), Action::Nothing));
}

#[test]
fn an_idle_session_with_nothing_at_work_is_never_read_in_half_an_hour() {
    let mut rig = Rig::new();
    let ticks = (30 * 60 / READ_EVERY.as_secs()) as usize;
    assert!(all(&rig.run(&facts(), ticks, QUIET), Action::Nothing));
}

#[test]
fn a_background_shell_is_read_until_it_ends() {
    let mut rig = Rig::new();
    let background = Facts {
        background: true,
        ..facts()
    };
    assert!(all(&rig.run(&background, 10, QUIET), Action::Read));
    assert!(all(&rig.run(&facts(), 10, QUIET), Action::Nothing));
}

#[test]
fn a_send_is_read_until_its_outcome_settles() {
    let mut rig = Rig::new();
    let send = Facts {
        send: true,
        ..facts()
    };
    assert!(all(&rig.run(&send, 6, QUIET), Action::Read));
    assert!(all(&rig.run(&facts(), 6, QUIET), Action::Nothing));
}

#[test]
fn one_read_follows_every_wake() {
    for away in [Power::Asleep, Power::Paused, Power::Unknown, Power::Stopped] {
        let mut rig = Rig::new();
        let away = with(SessionState::Idle, away);
        assert!(all(&rig.run(&away, 3, QUIET), Action::Nothing));
        assert_eq!(rig.tick_and_read(&facts(), QUIET), Action::Read);
        assert!(all(&rig.run(&facts(), 5, QUIET), Action::Nothing));
        assert!(all(&rig.run(&away, 3, QUIET), Action::Nothing));
        assert_eq!(rig.tick_and_read(&facts(), QUIET), Action::Read);
        assert_eq!(rig.tick_and_read(&facts(), QUIET), Action::Nothing);
    }
}

#[test]
fn a_session_running_from_its_first_tick_owes_no_read_for_power() {
    let mut rig = Rig::new();
    assert_eq!(rig.tick(&facts()), Action::Nothing);
}

#[test]
fn a_pause_stop_or_kill_reads_once_then_captures_the_pane() {
    let mut rig = Rig::new();
    let ending = Facts {
        need: Need::End { captured: false },
        ..facts()
    };
    assert_eq!(rig.tick_and_read(&ending, QUIET), Action::Read);
    assert_eq!(rig.tick(&ending), Action::Capture);
    assert_eq!(rig.tick(&ending), Action::Capture);
    let captured = Facts {
        need: Need::End { captured: true },
        ..facts()
    };
    assert_eq!(rig.tick(&captured), Action::Nothing);
}

#[test]
fn a_read_made_before_the_end_began_does_not_count_for_it() {
    let mut rig = Rig::new();
    rig.tick_and_read(
        &Facts {
            terminals: 1,
            ..facts()
        },
        QUIET,
    );
    let ending = Facts {
        need: Need::End { captured: false },
        ..facts()
    };
    assert_eq!(rig.tick(&ending), Action::Read);
}

#[test]
fn a_refused_send_is_read_once() {
    let mut rig = Rig::new();
    assert_eq!(rig.tick(&facts()), Action::Nothing);
    rig.schedule.owe();
    assert_eq!(rig.tick_and_read(&facts(), QUIET), Action::Read);
    assert!(all(&rig.run(&facts(), 5, QUIET), Action::Nothing));
}

#[test]
fn an_owed_read_waits_while_the_journal_cannot_be_read() {
    let mut rig = Rig::new();
    rig.schedule.owe();
    assert_eq!(
        rig.tick_and_read(&facts(), Outcome::Unreadable),
        Action::Read
    );
    assert_eq!(
        rig.tick_and_read(&facts(), Outcome::Unreadable),
        Action::Read
    );
    assert_eq!(rig.tick_and_read(&facts(), QUIET), Action::Read);
    assert_eq!(rig.tick(&facts()), Action::Nothing);
}

#[test]
fn a_hand_back_with_no_terminal_open_reads_once_first() {
    let mut rig = Rig::new();
    assert_eq!(rig.tick(&facts()), Action::Nothing);
    let handing = Facts {
        keyboard: Keyboard::HandingBack { target: 3 },
        ..facts()
    };
    assert_eq!(rig.tick_and_read(&handing, QUIET), Action::Read);
    assert!(all(&rig.run(&handing, 5, QUIET), Action::Nothing));
}

#[test]
fn a_hand_back_with_a_terminal_open_adds_no_read_beyond_the_terminals() {
    let mut rig = Rig::new();
    let with_terminal = Facts {
        terminals: 1,
        keyboard: Keyboard::HandingBack { target: 3 },
        ..facts()
    };
    assert_eq!(
        rig.tick_and_read(&with_terminal, Outcome::Unreadable),
        Action::Read
    );
    let closed = Facts {
        terminals: 0,
        ..with_terminal
    };
    assert!(all(&rig.run(&closed, 5, QUIET), Action::Nothing));
}

#[test]
fn a_manual_first_prompt_is_read_for_two_minutes_then_not() {
    let mut rig = Rig::new();
    let prompt = Facts {
        first_prompt: true,
        ..facts()
    };
    let window = (FIRST_PROMPT_READS.as_secs() / READ_EVERY.as_secs()) as usize;
    let first = rig.run(&prompt, window, QUIET);
    assert!(all(&first, Action::Read), "{first:?}");
    assert!(!rig.schedule.unconfirmed(rig.clock.now()));
    assert_eq!(rig.tick(&prompt), Action::Nothing);
    assert!(rig.schedule.unconfirmed(rig.clock.now()));
    assert!(all(&rig.run(&prompt, 10, QUIET), Action::Nothing));
}

#[test]
fn a_first_prompt_read_in_time_stops_the_reads_and_is_not_unconfirmed() {
    let mut rig = Rig::new();
    let prompt = Facts {
        first_prompt: true,
        ..facts()
    };
    assert!(all(&rig.run(&prompt, 10, QUIET), Action::Read));
    assert!(all(&rig.run(&facts(), 100, QUIET), Action::Nothing));
    assert!(!rig.schedule.unconfirmed(rig.clock.now()));
}

#[test]
fn a_prompt_that_lands_late_is_read_at_the_next_wake_or_terminal() {
    let mut rig = Rig::new();
    let prompt = Facts {
        first_prompt: true,
        ..facts()
    };
    rig.run(&prompt, 70, QUIET);
    assert!(rig.schedule.unconfirmed(rig.clock.now()));
    assert!(all(&rig.run(&facts(), 5, QUIET), Action::Nothing));
    let asleep = with(SessionState::Idle, Power::Asleep);
    assert!(all(&rig.run(&asleep, 5, QUIET), Action::Nothing));
    assert_eq!(rig.tick_and_read(&facts(), QUIET), Action::Read);
    assert_eq!(rig.tick(&facts()), Action::Nothing);
    let terminal = Facts {
        terminals: 1,
        ..facts()
    };
    assert_eq!(rig.tick_and_read(&terminal, QUIET), Action::Read);
}

#[test]
fn pane_output_without_a_hook_line_for_twelve_minutes_is_never_stuck() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    for epoch in 0..360u64 {
        let read = Outcome::Heard {
            lines: false,
            pane: Some(epoch),
        };
        assert_eq!(rig.tick_and_read(&working, read), Action::Read);
    }
}

#[test]
fn no_output_and_no_hook_line_for_ten_minutes_is_stuck_at_ten_minutes() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    assert_eq!(rig.tick_and_read(&working, QUIET), Action::Read);
    let quiet_since = rig.clock.now();
    loop {
        let action = rig.tick_and_read(&working, QUIET);
        let quiet = rig.clock.now() - quiet_since;
        if action == Action::Stuck {
            assert!(quiet >= STUCK_AFTER, "{quiet:?}");
            assert!(quiet < STUCK_AFTER + READ_EVERY, "{quiet:?}");
            break;
        }
        assert_eq!(action, Action::Read);
        assert!(quiet < STUCK_AFTER, "{quiet:?}");
    }
}

#[test]
fn quiet_time_while_not_working_does_not_count_toward_stuck() {
    let mut rig = Rig::new();
    assert!(all(&rig.run(&facts(), 330, QUIET), Action::Nothing));
    let working = with(SessionState::Working, Power::Running);
    assert!(all(&rig.run(&working, 290, QUIET), Action::Read));
}

#[test]
fn time_with_the_journal_unreadable_does_not_count_toward_stuck() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    assert_eq!(rig.tick_and_read(&working, QUIET), Action::Read);
    assert!(all(
        &rig.run(&working, 240, Outcome::Unreadable),
        Action::Read
    ));
    assert!(all(&rig.run(&working, 280, QUIET), Action::Read));
    assert!(rig.run(&working, 30, QUIET).contains(&Action::Stuck));
}

#[test]
fn a_hook_line_resets_the_quiet_time() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    rig.run(&working, 200, QUIET);
    let line = Outcome::Heard {
        lines: true,
        pane: Some(1),
    };
    assert_eq!(rig.tick_and_read(&working, line), Action::Read);
    assert!(all(&rig.run(&working, 280, QUIET), Action::Read));
}

#[test]
fn a_sleeping_workspace_is_never_stuck() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    assert!(all(&rig.run(&working, 150, QUIET), Action::Read));
    let asleep = with(SessionState::Working, Power::Asleep);
    assert!(all(&rig.run(&asleep, 1800, QUIET), Action::Wake));
    assert!(all(&rig.run(&working, 140, QUIET), Action::Read));
}

#[test]
fn a_journal_unreadable_for_ten_minutes_while_running_is_stuck() {
    let mut rig = Rig::new();
    let open = Facts {
        terminals: 1,
        ..facts()
    };
    assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    let first = rig.clock.now();
    loop {
        let action = rig.tick_and_read(&open, Outcome::Unreadable);
        let gone = rig.clock.now() - first;
        if action == Action::Stuck {
            assert!(gone >= UNREADABLE_AFTER, "{gone:?}");
            assert!(gone <= UNREADABLE_AFTER + READ_EVERY * 2, "{gone:?}");
            break;
        }
        assert_eq!(action, Action::Read);
        assert!(gone < UNREADABLE_AFTER + READ_EVERY * 2, "{gone:?}");
    }
}

#[test]
fn a_journal_unreadable_while_asleep_does_not_count() {
    let mut rig = Rig::new();
    let open = Facts {
        terminals: 1,
        ..facts()
    };
    for _ in 0..150 {
        assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    }
    let asleep = with(SessionState::Idle, Power::Asleep);
    assert!(all(&rig.run(&asleep, 900, QUIET), Action::Nothing));
    for _ in 0..120 {
        assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    }
}

#[test]
fn a_read_that_hears_the_journal_again_resets_the_unreadable_time() {
    let mut rig = Rig::new();
    let open = Facts {
        terminals: 1,
        ..facts()
    };
    for _ in 0..250 {
        assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    }
    assert_eq!(rig.tick_and_read(&open, QUIET), Action::Read);
    for _ in 0..250 {
        assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    }
}

#[test]
fn a_missing_pane_with_no_session_end_fails_the_session_until_its_state_shows_it() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    let nopane = Outcome::Heard {
        lines: false,
        pane: None,
    };
    assert_eq!(rig.tick_and_read(&working, nopane), Action::Read);
    assert_eq!(rig.tick(&working), Action::Failed);
    assert_eq!(rig.tick(&working), Action::Failed);
    let failed = with(SessionState::Failed, Power::Running);
    assert!(all(&rig.run(&failed, 5, QUIET), Action::Nothing));
}

#[test]
fn a_missing_pane_after_session_end_is_not_a_failure() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    let nopane = Outcome::Heard {
        lines: true,
        pane: None,
    };
    assert_eq!(rig.tick_and_read(&working, nopane), Action::Read);
    let finished = Facts {
        terminals: 1,
        ..with(SessionState::Finished, Power::Running)
    };
    assert_eq!(rig.tick(&finished), Action::Read);
    assert_eq!(rig.tick(&finished), Action::Read);
}

#[test]
fn a_pane_that_comes_back_clears_the_pending_failure() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    let nopane = Outcome::Heard {
        lines: false,
        pane: None,
    };
    assert_eq!(rig.tick_and_read(&working, nopane), Action::Read);
    rig.report(QUIET);
    assert_eq!(rig.tick(&working), Action::Read);
}

#[test]
fn an_idle_session_nobody_reads_is_never_stuck_for_an_unreadable_journal() {
    let mut rig = Rig::new();
    let open = Facts {
        terminals: 1,
        ..facts()
    };
    assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    assert!(all(&rig.run(&facts(), 900, QUIET), Action::Nothing));
}

#[test]
fn a_finished_or_failed_session_is_never_stuck_for_an_unreadable_journal() {
    for state in [SessionState::Finished, SessionState::Failed] {
        let mut rig = Rig::new();
        let open = Facts {
            terminals: 1,
            ..with(state, Power::Running)
        };
        assert!(all(&rig.run(&open, 400, Outcome::Unreadable), Action::Read));
    }
}

#[test]
fn a_stuck_journal_keeps_saying_stuck_and_an_owed_read_gives_up() {
    let mut rig = Rig::new();
    let idle = facts();
    rig.schedule.owe();
    let mut stuck = false;
    for _ in 0..400 {
        if rig.tick_and_read(&idle, Outcome::Unreadable) == Action::Stuck {
            stuck = true;
            break;
        }
    }
    assert!(stuck);
    assert_eq!(rig.tick(&idle), Action::Stuck);
    let shown = with(SessionState::Stuck, Power::Running);
    assert!(all(&rig.run(&shown, 50, QUIET), Action::Nothing));
}

#[test]
fn a_quiet_working_session_keeps_saying_stuck() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    while rig.tick_and_read(&working, QUIET) != Action::Stuck {}
    assert_eq!(rig.tick(&working), Action::Stuck);
    assert_eq!(rig.tick(&working), Action::Stuck);
}

#[test]
fn a_run_waiting_at_its_gate_and_paused_idle_is_woken_for_a_step() {
    let mut rig = Rig::new();
    let step = Facts {
        gate: Gate::Waiting,
        need: Need::Exec,
        ..with(SessionState::Idle, Power::Paused)
    };
    assert_eq!(rig.tick(&step), Action::Wake);
}

#[test]
fn a_journal_unreadable_while_unreachable_or_stopped_does_not_count() {
    for gone in [Power::Unknown, Power::Stopped] {
        let mut rig = Rig::new();
        let open = Facts {
            terminals: 1,
            ..facts()
        };
        for _ in 0..150 {
            assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
        }
        let away = with(SessionState::Idle, gone);
        assert!(all(&rig.run(&away, 900, QUIET), Action::Nothing));
        let mut reads = 150;
        loop {
            let action = rig.tick_and_read(&open, Outcome::Unreadable);
            if action == Action::Stuck {
                break;
            }
            assert_eq!(action, Action::Read, "{gone:?}");
            reads += 1;
        }
        assert!(reads >= 299, "{gone:?} {reads}");
        assert!(reads <= 303, "{gone:?} {reads}");
    }
}

#[test]
fn a_read_owed_after_a_give_up_is_made() {
    let mut rig = Rig::new();
    let idle = facts();
    rig.schedule.owe();
    while rig.tick_and_read(&idle, Outcome::Unreadable) != Action::Stuck {}
    let asleep = with(SessionState::Stuck, Power::Asleep);
    assert!(all(&rig.run(&asleep, 3, QUIET), Action::Nothing));
    let shown = with(SessionState::Stuck, Power::Running);
    assert_eq!(rig.tick(&shown), Action::Read);
}

const SLEPT: Duration = Duration::from_secs(15 * 60);

#[test]
fn a_gap_with_no_tick_does_not_make_a_quiet_session_stuck() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    assert!(all(&rig.run(&working, 150, QUIET), Action::Read));
    rig.clock.advance(SLEPT);
    let line = Outcome::Heard {
        lines: true,
        pane: Some(1),
    };
    assert_eq!(rig.tick_and_read(&working, line), Action::Read);
    let ticks = (STUCK_AFTER.as_secs() / READ_EVERY.as_secs()) as usize;
    assert!(all(&rig.run(&working, ticks - 1, QUIET), Action::Read));
    assert_eq!(rig.tick_and_read(&working, QUIET), Action::Stuck);
}

#[test]
fn a_gap_with_no_tick_does_not_make_an_unreadable_journal_stuck() {
    let mut rig = Rig::new();
    let open = Facts {
        terminals: 1,
        ..facts()
    };
    for _ in 0..150 {
        assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    }
    rig.clock.advance(SLEPT);
    assert_eq!(rig.tick_and_read(&open, Outcome::Unreadable), Action::Read);
    let mut after = 0;
    while rig.tick_and_read(&open, Outcome::Unreadable) == Action::Read {
        after += 1;
    }
    assert!((150..=152).contains(&after), "{after}");
}

#[test]
fn a_gap_of_exactly_the_unwatched_limit_counts_and_one_longer_does_not() {
    let line = Outcome::Heard {
        lines: true,
        pane: Some(1),
    };
    let working = with(SessionState::Working, Power::Running);
    let nearly = (STUCK_AFTER - UNWATCHED_AFTER).as_secs() / READ_EVERY.as_secs();
    for (extra, expected) in [
        (Duration::ZERO, Action::Stuck),
        (Duration::from_nanos(1), Action::Read),
    ] {
        let mut rig = Rig::new();
        assert_eq!(rig.tick_and_read(&working, line), Action::Read);
        assert!(all(
            &rig.run(&working, nearly as usize, QUIET),
            Action::Read
        ));
        rig.clock.advance(UNWATCHED_AFTER - READ_EVERY + extra);
        assert_eq!(rig.tick(&working), expected, "{extra:?}");
    }
}

#[test]
fn a_gap_keeps_the_quiet_time_counted_before_it() {
    let mut rig = Rig::new();
    let working = with(SessionState::Working, Power::Running);
    assert!(all(&rig.run(&working, 150, QUIET), Action::Read));
    rig.clock.advance(SLEPT);
    assert_eq!(rig.tick_and_read(&working, QUIET), Action::Read);
    let mut after = 0;
    while rig.tick_and_read(&working, QUIET) == Action::Read {
        after += 1;
    }
    assert!(after == 150, "{after}");
}
