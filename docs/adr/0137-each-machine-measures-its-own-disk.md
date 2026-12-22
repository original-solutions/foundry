# 137. Each machine measures its own disk, from a plan made before the walk

Status: accepted, 2026-12-22

## Context

`docs/specs/machine-storage.md` (ST2, ST8, ST9) has each machine size its worktrees, build files, clones and the rest of its data folder once an hour. A walk takes minutes on a full disk. It needs what only the workspaces know: which folders are live, which are build files, and which nothing claims. It must not hold the store's lock or a workspace's lock while it reads folders, and the daemon must still stop within its limit.

## Decision

- The workspaces make a plan first, `OnDisk`: the live worktrees with their build folders, and the unclaimed entries. Each project is listed and named under its own lock, so a folder being made is never seen before its record is written. The lock is let go before the walk starts, and the walk reads only the plan and the disk.
- The plan holds the live workspaces of every owner, this machine's first, because the sweep's `named` claims a folder for any of them. Two records that lead to one folder give one entry.
- A plan that is wrong is worse than none, because it would replace a good measurement. When git cannot list the worktrees of a clone that is there, or a folder cannot be listed, the plan fails, a warning is logged and the last measurement stays. Three things do not fail it: a clone or folder that is missing, a file in a folder's place, and a folder the daemon may not read, which the walk counts in `unread`. When git cannot say what one worktree ignores, the plan stands and all of that worktree counts under Worktrees.
- A build folder is sized only where the walk of the worktrees meets it. One inside another build folder, or behind a symlink, is not counted twice.
- The walk compares canonical paths, so a data folder reached through a symlink is measured the same.
- The walk asks whether to go on before each folder. Dropping the task answers no, so a daemon that is stopping does not wait for a walk to end.
- The store keeps one row, the newest measurement as JSON with the time it was taken inside it. Nothing reads that time to choose between two: a later write replaces the earlier.
- The 1 GB a folder in the home must pass to be listed is 1,000,000,000 bytes.

## Consequences

- A folder made or removed between the plan and the end of its walk can count in the part it was in when the plan was made. The next hour's measurement corrects it.
- While a clone, or the folder that holds the clones, cannot be opened, a worktree that only its checked-out branch ties to a workspace counts as unclaimed.
- A clone that opens but stays damaged stops new measurements, with a warning each hour that carries git's error, until it is repaired or removed.
- A field added to `Measurement` needs a default, or the kept row stops being read.

## Code

- `crates/foundryd/src/storage.rs`: `measure`, `Walk`, `StopsWhenDropped`, `LISTED_OVER`
- `crates/foundryd/src/workspaces/storage.rs`: `OnDisk`, `project_on_disk`, `branches`, `left_to_the_walk`, `is_folder`, `build_folders`
- `crates/foundryd/src/store/storage.rs`: `Measurement`, `keep_measurement`
