# 154. The Release Manager's session is one per project, kept in the pass's memory and counted as no run

Status: accepted, 2026-12-25

## Context

The Release Manager (`docs/specs/merge-queue.md`) is a read-only session that puts the waiting pull requests in order. It is not about one issue, so it has no run, no ledger and no record of a stop, which is where the gate, the arbiter and the Director keep what they started. Its answer is worth little: without one, the rule order stands. What must not happen is that a session nobody reads any more keeps a gate slot or a worktree.

## Decision

- **The workspace has one name for a project, `fac/release-manager`.** It names no issue, so no reader of run names takes it for a build. The page and an attention item show `Release Manager` in its place.
- **What was asked is kept in the pass's memory, and no event is written.** `Memo::asked` holds the machine, the workspace, the commit and the numbers given. It counts as one gate slot while it is there. A coordinator that restarts, or another that takes over, starts with nothing asked and no slot held, and has no answer.
- **A pass that holds the lease ends what is left over.** `Asker::sweep` ends the sessions of any workspace with that name that is not the one asked, and archives it. A workspace with that name that has a branch is a person's, because the Release Manager's is a checkout of a commit, and it is left alone. A machine that is unreachable, and a pass that fails before it gets there, leave it for a later pass. `Asker::ask` does the same first, and starts nothing until every leftover is gone, with one exception. A leftover on a machine that has been unreachable for `MACHINE_GONE_AFTER` does not hold up a new one, because a machine that never returns would stop the project from asking again. Until that machine returns and the next sweep ends the old session, a project can have two. Only the newer one is read.
- **Every end gives the slot back, whatever the machine answers.** The one that could not be stopped is left for the sweep. While the project's config does not load, nothing reads an answer, so that pass ends the one asked as well as what is left over. When passes keep failing, the one asked is forgotten once its time is over, and the next sweep removes its workspace.
- **A start that may not have arrived is sent once more.** A machine that is asked before its record of the new workspace has reached the coordinator is sent nothing. The coordinator keeps such a start until the machine says the session runs, and sends it again when the machine says it knows of no session. The time limit starts again with it.
- **Each commit has a workspace of its own.** The tag of the create call holds the commit, so asking again after a create whose answer was lost never gets a workspace at an older commit.
- **A coordinator that no longer holds the lease forgets what it asked.** The pass that finds the lease gone clears `Memo::asked`, so its slot is free for the other projects this machine still coordinates. The coordinator that holds the lease next sweeps the workspace.
- **A reader's session is run in one place.** `Reader::hear` starts it, looks at it until its limit and ends it, for the Director and the Release Manager both. Each keeps only its body file, its parser and its result.
- **The machine keeps the time limit.** The coordinator has its own, one minute longer, for a machine that answers but never ends the session.
- **The order is checked twice.** The machine checks the message, and the coordinator checks the order it is sent against the numbers it gave, since it acts on it.
- **Its three routes are a list of their own.** `RELEASE_MANAGER_ROUTES` is beside the worker's other routes, each behind `RELEASE_MANAGER_SINCE`, so a machine below it is refused before anything is sent.

## Consequences

- An answer that arrives while the coordinator restarts is lost, and the queue uses the rule order until it asks again.
- Nothing in the Factory view says that a Release Manager was asked or why it gave no answer.

## Code

- `crates/foundryd/src/factory/runs/release_managing.rs`: `Asker`, `Asked`, `Room`, `holding`
- `crates/foundryd/src/factory/runs/progress.rs`: `release_manager_name`, `is_a_persons`, `shown_name`
- `crates/foundryd/src/factory/gate.rs`: `MACHINE_GONE_AFTER`
- `crates/foundryd/src/factory/pass.rs`: `ReleaseRoom`, `Memo`, `let_go`
- `crates/foundryd/src/factory/pass/book.rs`: `place_alone`
- `crates/foundryd/src/factory/placing.rs`: `Need`
- `crates/foundryd/src/factory/release_manager.rs`: `check`, `order`
- `crates/foundryd/src/api/session_job.rs`: `SessionHost`, `Reader`, `Ending`
- `crates/foundryd/src/api/carry.rs`: `RELEASE_MANAGER_ROUTES`
- `web/src/factory.ts`: `workspaceName`
