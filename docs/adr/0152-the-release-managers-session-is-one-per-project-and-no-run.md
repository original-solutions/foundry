# 152. The Release Manager's session is one per project, kept in the pass's memory and counted as no run

Status: accepted, 2026-12-25

## Context

The Release Manager (`docs/specs/merge-queue.md`) is a read-only session that puts the waiting pull requests in order. It is not about one issue, so it has no run, no ledger and no record of a stop, which is where the gate, the arbiter and the Director keep what they started. Its answer is worth little: without one, the rule order stands. What must not happen is that a session nobody reads any more keeps a gate slot or a worktree.

## Decision

- **The workspace has one name for a project, `fac/release-manager`.** It names no issue, so no reader of run names takes it for a build. The page and an attention item show `Release Manager` in its place.
- **What was asked is kept in the pass's memory, and no event is written.** `Memo::asked` holds the machine, the workspace, the commit and the numbers given. It counts as one gate slot while it is there. A coordinator that restarts, or another that takes over, starts with nothing asked and no slot held, and has no answer.
- **Each pass ends what is left over.** `Asker::sweep` ends the sessions of any workspace with that name that is not the one asked, and archives it. A machine that is unreachable is left for a later pass. `Asker::ask` does the same first, and starts nothing until the leftover is gone, so a project has one at a time.
- **Every end gives the slot back, whatever the machine answers.** The one that could not be stopped is left for the sweep.
- **The machine keeps the time limit.** The coordinator has its own, one minute longer, for a machine that answers but never ends the session.
- **The order is checked twice.** The machine checks the message, and the coordinator checks the order it is sent against the numbers it gave, since it acts on it.
- **Its three routes are a list of their own.** `RELEASE_MANAGER_ROUTES` is beside the worker's other routes, each behind `RELEASE_MANAGER_SINCE`, so a machine below it is refused before anything is sent.

## Consequences

- An answer that arrives while the coordinator restarts is lost, and the queue uses the rule order until it asks again.
- Nothing in the Factory view says that a Release Manager was asked or why it gave no answer.

## Code

- `crates/foundryd/src/factory/runs/release_managing.rs`: `Asker`, `Asked`, `Room`, `holding`
- `crates/foundryd/src/factory/runs/progress.rs`: `release_manager_name`, `shown_name`
- `crates/foundryd/src/factory/pass.rs`: `ReleaseRoom`, `Memo`
- `crates/foundryd/src/factory/pass/book.rs`: `place_alone`
- `crates/foundryd/src/factory/placing.rs`: `Need`
- `crates/foundryd/src/factory/release_manager.rs`: `check`, `order`
- `crates/foundryd/src/api/carry.rs`: `RELEASE_MANAGER_ROUTES`
- `web/src/factory.ts`: `workspaceName`
