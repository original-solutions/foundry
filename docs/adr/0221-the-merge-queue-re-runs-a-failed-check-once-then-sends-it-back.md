# 221. The merge queue re-runs a failed check once, then sends the pull request back

Status: accepted, 2027-01-02. Amends [ADR 0177](0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md), under which only a conflict sent a pull request back.

## Context

A pull request that changes `.github/` is gated on a machine, and with `review_gate` on that gate does not wait for the required checks. So a run can reach Ready for merge with a required check already red, and any run can have a check turn red there later. The queue kept such a pull request out and did nothing else. #3053 stopped this way on one flaky test, and its card offered only `Open PR`.

Making the gate on a machine wait for the checks would not do. It would end a pull request that renames a required check as `checks-timed-out`, and it would miss a check that fails after the gate.

## Decision

- The queue's record of a card says `checks_failed` when a required check completed as a failure on the gated head and none is still going. It is worked out from the check states, not from the sentence the card shows.
- Under `auto` the first failure on a head runs the failed jobs again, once. Most single failures are flaky tests, and a re-run is far cheaper than a build session. A failure after that starts a round whose session gets the failed checks.
- Each action is a ledger step written before the call to GitHub or the start of the round. An action lost with its coordinator is not repeated, so a lost re-run costs a session and never a second re-run.
- A re-run counts for its head whoever asked for it and whatever GitHub answered.
- Automatic rounds stop at `limits.gate_retries` for a run. A conflict has no such limit, because each one comes from a new commit on the default branch. A check can fail for a reason no session can fix.
- The round goes by the path of `Resolve conflicts` but does not keep the review: its session changes code, so its head is gated and reviewed again ([ADR 0178](0178-a-review-is-carried-through-a-round-that-only-resolved-a-conflict.md)).
- The card has a button for each action in both modes, and a press is not limited by what was done before.

## Consequences

- Under `press` nothing happens without a press, as before, and now there is something to press.
- A flaky required check merges by itself on its second run, so the flake is seen only in the ledger and on GitHub.
- A session told of a failed check merges the base branch first, so a check repaired there is not repaired twice.
- A build without the field shows no new button, and a ledger from an older build still parses.

## Code

- `crates/foundryd/src/factory/queue/entry.rs`: `checks_failed`, `judge`
- `crates/foundryd/src/factory/queue/failed_checks.rs`: `FailedChecks`, `Reruns`
- `crates/foundryd/src/factory/queue/drive/repair.rs`: `repair_checks`, `send_back`, `last_rerun`, `SETTLES_MS`
- `crates/foundryd/src/factory/queue/pressed.rs`: `Pressing`, `Pressed`
- `crates/foundryd/src/factory/runs/feedback.rs`: `ask_to_fix_checks`, `checks_rounds_unasked`
- `crates/foundryd/src/factory/messages.rs`: `queue_checks_text`
- `crates/foundryd/src/factory/ledger/steps.rs`: `QueueChecksRerun`
- `web/src/flow/ChecksButtons.tsx`: `ChecksButtons`
