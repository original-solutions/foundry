# 201. A sign-in's terminal is held in its own module, and four more rules have one owner

Status: accepted, 2027-01-01

## Context

`accounts.rs` says which AI accounts a machine has. It also held code that has nothing to do with an AI account: how a sign-in's terminal is followed and closed, how a folder of its own is made, and whether a program is missing from the search path. A GitHub sign-in, a session and the factory each imported `accounts` for one of these. The factory's only use of `accounts` was the search path.

Some rules were also still written out in several modules, after the decisions that [185](0185-text-github-shows-hidden-secrets-and-a-host-record-have-one-owner.md) lists:

- A cancel and the keeping of a login race. An account's sign-in and a GitHub sign-in each decided the winner with their own entry, flags and lock.
- A session that starts while its job is being stopped must be ended. The arbiter's, the Director's and the Release Manager's jobs shared that code, and a review round had a copy. Those jobs, a review round and a council review each had their own type for why a start failed.
- The merge queue and the shadow review each kept the faults of a pass, so that a fault is logged once until it changes.
- The Vims relay hid and cut what Vims printed in two files, and six places read which attempt a step is at.
- Three places in `workspaces` read a project's repo together with the logins its fetch carries.

## Decision

- `sign_in_terminal.rs` holds a sign-in of any kind. `SignInsHeld` keeps each sign-in and decides under one lock whether it can still be cancelled. A sign-in that began keeping its login is too late to cancel, and one that was cancelled first is refused when it asks to begin. Each kind of sign-in says what its own outcomes mean through `Reaches`.
- That refusal drops a first sign-in. `accounts.rs` decides what a cancel means for the others, as it did before:
  - A repeat Codex sign-in stands once Codex has written a new login that `codex login status` accepts. A cancel after the new login was written answers that it came too late.
  - A repeat Grok sign-in stands only when Grok had also exited with code 0 before the cancel, which then answers that it came too late. Without that exit code the cancel ends the sign-in, and the account's status does not change.
  - A sign-in to the machine's own Antigravity login keeps nothing in Foundry. Its outcome is what the machine's own status says, cancelled or not.
  - A cancelled first sign-in of an added Antigravity account adds nothing. A repeat one stands as a repeat Grok sign-in does: only when `agy` had also exited with code 0 and left a new login before the cancel, which then answers that it came too late.
- `lacks_program` is in `process.rs`, and `make_own` is in `private_folder.rs`. A GitHub sign-in and the factory no longer name `accounts`.
- `start_unless_stopped` starts a job's session, and ends it when the job was stopped meanwhile. `Failed` words why a start failed. A review round and a council review use them, but a council seat's start does not look at the stop, because the review ends its seats itself.
- `Faults::settle` keeps a pass's faults. A lost lease is not a fault, so it is returned.
- `failure_text` is what the relay keeps of what Vims printed, and `attempt_held` reads a step's attempt. A step with no attempt recorded is at its first.
- `source_of` reads a project's repo and logins. The fetch ahead reads every project at once, so it keeps its own read.
- `crates/foundryd/tests/module_graph.rs` fails when one of these copies, as it was spelled before, comes back.

## Code

- `crates/foundryd/src/sign_in_terminal.rs`: `SignInsHeld`, `Reaches`, `watch`, `close`
- `crates/foundryd/src/process.rs`: `lacks_program`
- `crates/foundryd/src/private_folder.rs`: `make_own`
- `crates/foundryd/src/api/session_job.rs`: `start_unless_stopped`, `end_or_warn`, `Failed`
- `crates/foundryd/src/factory/runs/faults.rs`: `Faults`
- `crates/foundryd/src/factory/vims/relay/mod.rs`: `failure_text`
- `crates/foundryd/src/factory/vims/keys.rs`: `attempt_held`
- `crates/foundryd/src/workspaces/mod.rs`: `source_of`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_185`
