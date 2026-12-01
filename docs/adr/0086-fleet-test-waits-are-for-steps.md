# 86. A fleet test waits for the fleet's steps, not for the wall clock

Status: accepted, 2026-12-01

## Context

The fleet tests run several daemons in one process, beside every other test binary of the gate. A step that takes a second or two on a quiet machine takes many times that on a loaded one. Two tests failed on a loaded factory machine (#718): the join test whose last step had a 30-second limit, and the gate test that moved the factory's clock on before the factory could count the minutes it moved.

## Decision

- A fleet test waits for a step it can see, such as a record held, a key revoked or a machine shown offline. It does not wait for a span of wall time.
- This decision changes four tests: the join test that #718 names, the two gate tests that share `gate_machine_cut_off` (`a_gate_whose_machine_goes_offline_is_run_again_on_another`, which #718 names, and `a_gate_on_the_build_machine_cut_off_is_run_again_on_another`), and the claim test `a_claim_whose_machine_never_answers_is_launched_on_another`, which moved the clock on the same way. Other fleet tests keep their own limits, such as the 10- and 30-second waits in the join file's other tests; moving them is not part of this decision.
- In those tests, a wait that must have a wall-clock limit has 120 seconds: `STEP_BOUND` in the join test, and the factory tests' `WAIT`, also 120 seconds, in the others. It is an outer bound only: it ends a test whose fleet never takes the step, and a passing test never meets it. The join test's last wait held two steps, so it is split into one wait for each, and a failure names the step that stalled. The tests' other waits keep the conditions they had.
- The factory counts a machine's minutes unreachable only from when the coordinator's links show it offline, which is `OFFLINE_AFTER` on the wall clock after they last heard it. The gate tests and the claim test cut a machine off, wait with `shown_offline` until the coordinator shows it offline, and only then move the factory's clock on. If the test moved the clock on earlier, the machine would still show online and the move would count for nothing. The minutes would then come from the harness's ticker alone, which a loaded machine slows. Other factory tests that cut a machine off and move the clock on, such as `a_worker_cut_off_from_the_lease_holder_ends_its_session_and_the_run_resumes_elsewhere`, are not part of this decision.

## Code

- `crates/foundryd/tests/fleet/main.rs`: `STEP_BOUND`
- `crates/foundryd/tests/fleet/join.rs`: `a_removed_machine_that_holds_its_removal_never_lists_itself_again_and_one_that_missed_it_revokes_it`
- `crates/foundryd/tests/fleet/factory/workers.rs`: `shown_offline`
- `crates/foundryd/tests/fleet/factory/workers.rs`: `gate_machine_cut_off`
- `crates/foundryd/tests/fleet/factory/workers.rs`: `a_claim_whose_machine_never_answers_is_launched_on_another`
