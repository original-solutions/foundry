# 139. A cleanup is logged by the deletion, and the log never decides one

Status: accepted, 2026-12-23

## Context

`docs/specs/machine-storage.md`, "The log" and ST4, gives each machine a local table of the worktrees and build caches it deleted (#2111). The deletion of [ADR 0137](0137-a-folder-in-removing-is-settled-under-one-lock-and-deleted-under-a-new-name.md) runs on a task of its own, can be stopped at any point, and is tried again by a later start or tidy that knows only the folder's name. This record says how a row follows it.

## Decision

- **A row belongs to a folder's name.** `Store::start_cleanup` takes up the row that is not `done` for the same name in `removing/`, and adds one only when there is none. A later try therefore keeps the kind, reason and first size of the call that started the deletion, although it could not work them out itself.
- **The row starts after the move and ends before the name is let go.** A row is `waiting` from when the folder has its new name. The deletion writes the row's end while the name is still in the set of ADR 0137, and `Workspaces::settle_cleanups` looks in that set before it looks for the folder. A row whose folder is gone and whose name is free is therefore one nobody saw end.
- **The log cannot stop a deletion.** `CleanupLog` turns each store error into a warning and gives back nothing. A deletion whose row could not be written goes on with no row. One whose end could not be written is ended by the next tidy, with its size cleared.
- **The archive's own reason also covers an old copy it deletes.** Settling after the record is stored can find a copy an earlier run left under the workspace's id. The spec takes the reason from the call that started the deletion, and that is the archive.
- **A factory tag comes before the tidy's reason.** The spec's first row says "whoever asked". The tidy skips tagged workspaces today, so the order only matters if that changes.
- **A size is complete or it is none.** `make_deletable` skips a file that goes while it runs. A file it cannot read for any other reason fails the try, as a folder does. Blocks of folders are not counted.
- **An error is kept without its path.** The errors of `writable.rs` hold the path and the cause apart, so the log line names the folder and `why` gives the row the cause alone. A row never takes the text of an error it does not know, only its kind.

## Code

- `crates/foundryd/src/store/cleanups.rs`: `Cleaned`, `Cleanup`, `Store::start_cleanup`
- `crates/foundryd/src/workspaces/cleanups.rs`: `Cause`, `CleanupLog`, `Workspaces::settle_cleanups`
- `crates/foundryd/src/workspaces/settle.rs`: `Inner::delete_aside`
- `crates/foundryd/src/workspaces/writable.rs`: `make_deletable`, `why`
