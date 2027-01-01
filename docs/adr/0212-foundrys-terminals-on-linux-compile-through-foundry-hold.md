# 212. Foundry's terminals on Linux compile through foundry-hold

Status: accepted, 2027-01-01. Builds on [210](0210-a-rust-compile-waits-for-memory-behind-one-wrapper.md).

## Context

ADR 210 made the wrapper and set it nowhere. [machine-capacity.md](../specs/machine-capacity.md) says which terminals use it. Three things were left to choose: who puts the copy in place, what Foundry does when it cannot tell whether a wrapper is already named, and how a setup command's clock knows that the command only waits.

## Decision

- **Each version puts its own copy.** `foundryd install` does, and so does a daemon that starts from `current`. A rollback starts the earlier version, which puts its own copy back, so nothing keeps a second one. A daemon that does not run from `current`, such as one a test starts, puts none.
- **A daemon that cannot put the copy starts all the same.** It logs an error, and an older copy still works. An install that cannot says so and fails.
- **Doubt keeps the wrapper out.** A cargo configuration that cannot be read or parsed counts as one that names a wrapper, and so does a variable set to nothing, which is how a person turns a wrapper off. A configuration that another one brings in with `include` is not read.
- **Every terminal is told its place, with the wrapper or without.** A person can then set the wrapper by hand, and its compiles take their right turn.
- **The setup script asks the files, not the daemon.** Each compile writes `waiting` or `running` in the command's own folder each second. A file older than 5 seconds says nothing, so a wrapper that was killed stops giving time back. The time limit has to hold while the daemon restarts, so the script counts by itself.
- **A kernel kill is not the command's only when it came between two looks that both found it waiting.** A kill in any other second still marks the command's failure as one that the machine caused.

## Consequences

- A change of wrapper reaches a terminal when it opens, not while it runs.
- A Codex session does not get the variable until #2929 has tried its sandbox.
- On a Mac a Codex build is not granted `<home>/bin`. Only Linux has the wrapper, and each folder granted there adds denials to a list that ADR 0189 keeps at 340.
- A scheduled session counts as other work, and so does the terminal that sets up its workspace. The machine that queues the session tells the one that makes the workspace, with `scheduled` on the create, from `SCHEDULED_CREATE_SINCE`. An older machine refuses a create with a field it does not know, so it is not told, and its setup counts as a person's.
- On macOS no command writes those files, so a setup command's clock runs as it did.

## Code

- `crates/foundryd/src/capacity/terminal.rs`: `Turn`, `Terminal`, `names_a_wrapper`
- `crates/foundryd/src/update/hold_copy.rs`: `put`
- `crates/foundryd/src/update.rs`: `starting_with`
- `crates/foundryd/src/service.rs`: `stage`
- `crates/foundryd/src/workspaces/mod.rs`: `SETUP_LIMITED`, `in_the_queue`
- `crates/foundryd/src/sessions/mod.rs`: `in_the_queue`
- `crates/foundryd/src/workspaces/create.rs`: `turn_of`
- `crates/foundry-proto/src/messages.rs`: `SCHEDULED_CREATE_SINCE`
