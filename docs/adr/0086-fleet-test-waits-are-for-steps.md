# 86. A fleet test waits for the fleet's steps, not for the wall clock

Status: accepted, 2026-12-01

## Context

The fleet tests run several daemons in one process, beside every other test binary of the gate. A step that takes a second or two on a quiet machine takes many times that on a loaded one. Two tests failed on a loaded factory machine (#718): the join test whose last step had a 30-second limit, and the gate test that moved the factory's clock on before the factory could count the minutes it moved.

## Decision

- A fleet test waits for a step it can see, such as a record held, a key revoked or a machine shown offline. It does not wait for a span of wall time.
- When a wait must have a wall-clock limit, the limit is `STEP_BOUND`, 120 seconds. It is an outer bound only: it ends a test whose fleet never takes the step, and a passing test never meets it. A wait that holds several steps is split into one wait for each step, so a failure names the step that stalled.
- The factory counts a machine's minutes unreachable only from when the coordinator's links show it offline, which is `OFFLINE_AFTER` on the wall clock after they last heard it. A test that cuts a machine off first waits until the coordinator shows it offline, and only then moves the factory's clock on. If the test moved the clock on earlier, the machine would still show online and the move would count for nothing. The minutes would then come from the harness's ticker alone, which a loaded machine slows.

## Code

- `crates/foundryd/tests/fleet/main.rs`: `STEP_BOUND`
- `crates/foundryd/tests/fleet/join.rs`: `a_removed_machine_that_holds_its_removal_never_lists_itself_again_and_one_that_missed_it_revokes_it`
- `crates/foundryd/tests/fleet/factory/workers.rs`: `gate_machine_cut_off`
