# 142. Why a workspace is still here is what the last tidy decided, and the storage answer reads nothing new

Status: accepted, 2026-12-23

## Context

`docs/specs/machine-storage.md`, "Why a workspace is still here" and "The calls", gives every machine two reads of another machine: what fills its disk, with a reason beside each live workspace, and its cleanup log (#2112). The owner answers "from what it already knows". This record says what that is, and settles what the spec leaves open.

## Decision

- **The tidy says why, where it decides.** Each branch of `Tidy` that leaves a workspace returns its reason with `Settled::Kept` or `Settled::Refused`, so a new branch cannot compile without one. A finished pass replaces the whole set, held in memory by the `Workspaces` the api shares. A pass that could not read the store leaves the last set.
- **A workspace the last pass did not judge is `Quiet`.** That covers one quiet for less than an hour and one the daemon has not tidied since it started.
- **The factory tag and a busy terminal are read when the call comes.** Both can change between two passes, and `in_use` is the same test the tidy makes.
- **The sample and the call can word one refusal differently.** `archive_refused` keeps the error it always sent for a workspace whose pull request could not be read. The call says the spec's `its pull request could not be read`. `Settled::Refused` holds both.
- **An open pull request comes before unpushed commits.** A branch can have a merged pull request and an open one found by its name. The spec's list puts `pull request open` first.
- **The tidy asks GitHub by the branch's name for every workspace it judges,** not only one with no session record that has been quiet for a day. An open pull request found only by its name is then said from the first quiet hour, not the twenty-fourth. It costs one more `gh pr list` in a pass for each workspace that is not one of those, whose branch is on a remote, and whose branch on `origin` does not end at the worktree's `HEAD` or at one of the branch's own commits: `origin` moved ahead, or the local branch was reset or rebased. A workspace with new commits on top of what it pushed was asked about before, and still is. What is archived, and what the sample says, does not change.
- **A refusal is cut to 240 bytes where the tidy makes it,** redacted first, by the `cut` the sample uses. A refusal can name every file git ignores, and the answer goes to every machine that asks.
- **Large needs a busy terminal, not the words `In use`.** A factory workspace says that the factory archives it, but its build files still fill the disk while it works, so it is marked when it is in use.
- **Live workspaces are answered before the first measurement,** with no sizes. The measurement alone is none. A size is the one measured, never one read for the call, so a call starts no walk of the disk.
- **The cleanup answer leaves the folder out.** `CleanupRow` has no such field. A row's `error` holds no path (ADR 0139).
- **Only the first page says how much was freed.** With `before`, the answer has no `freed`.
- **An older owner is `503`.** `needs` in `sync/call.rs` checks `STORAGE_SINCE` before anything is sent. The usage call has no such check and answers the older owner's `400`.

## Code

- `crates/foundryd/src/workspaces/tidy.rs`: `Settled`, `Here`, `Workspaces::why_here`, `in_use`
- `crates/foundryd/src/api/machine_storage.rs`: `Storage`, `Cleanups`, `CleanupRow`, `LARGE_BUILD_FILES`
- `crates/foundryd/src/sync/call.rs`: `needs`
- `crates/foundry-proto/src/messages.rs`: `STORAGE_SINCE`
- `crates/foundryd/src/machine.rs`: `cut`
