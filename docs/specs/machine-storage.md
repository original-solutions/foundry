# Machine storage

Product: Foundry. Each machine shows what its disk holds, cleans up what its work left behind, and keeps a log of every cleanup.

Status: draft 2026-12-22, awaiting Tom's approval. Tom agreed the shape in chat. See [docs/specs/README.md](README.md) for build status.

## Why

Builds leave worktrees and build files behind. Foundry already removes most of them: the tidy archives quiet workspaces and clears their build caches, and the factory archives its own workspaces ([P1-core.md](P1-core.md), "Workspaces"). Nobody can see it happen, how much space it freed, or that it failed.

Measured on the five Linux workers on 2026-12-22:

| Fact | Evidence |
|---|---|
| E1. Worktrees are the largest use | About 125 GB of the 152 GB used on w1. One workspace held 78 GB, 66 GB of it Cargo's `target/` |
| E2. Some deletions never succeed | Four folders sit in `removing/`: 24.7 GB on w5, 372 MB on w1, and 372 MB and 23 MB on w2 |
| E3. The cause of E2 is one bug | Go writes its module cache with mode `555`. A file cannot be unlinked from a folder its owner cannot write, so `remove_dir_all` fails with `Permission denied`. All four folders hold a Go module cache |
| E4. E2 is only in the daemon's log | `delete_in_background` logs a warning, and only the next start tries again |
| E5. Some space is not Foundry's to clean | 5.1 GB in `~/factory/runs` on w3 and 4.2 GB in `~/swarm` on w1 |

## Goal

Tom opens Machines, sees what fills each disk, and reads what was cleaned, when, why and how much it freed. A cleanup that fails is tried again without a restart, and he is told if it keeps failing.

Exit criterion: on every fleet machine, `removing/` holds nothing older than an hour. Archive a workspace from another machine's UI, and its owner's Storage page logs the worktree with the space it freed, within a minute of the deletion ending.

## Scope

In:

- Deleting read-only folders, and trying a failed deletion again at each tidy.
- A cleanup log on each machine, kept 90 days.
- An hourly measurement of each machine's disk.
- A disk bar on each machine's card, and a Storage page per machine.
- One attention item, `Cleanup failed`.

Out:

- New cleanup rules, and settings for the existing timings. The log should first show whether a timing is wrong. If so, the setting goes in Settings → Machines.
- Clearing the build files of a workspace in use, however large. It could break the build that is running.
- Deleting anything Foundry did not make. The page lists it and offers no button.
- Package caches such as `~/.npm` and `~/.cargo`. Later builds use them.
- Vims workspaces. Their disks are not a fleet machine's.
- Warning before a disk fills. `Disk low` already covers a machine under its limit.

## Decisions

| # | Question | Decision |
|---|---|---|
| ST1 | Where it lives | Under Machines. A disk belongs to a machine, and its owner does the cleaning. The page changes nothing, so it is not in Settings |
| ST2 | Where the data is kept | In local tables in the owner's store, never synced, like `usage`. Another machine's UI reads them through a carried call. An offline machine's storage cannot be read, and the page says so |
| ST3 | What a log row is | One folder Foundry set out to delete: a worktree, a build cache or a workspace's `files/` folder. The row is written before the folder is moved aside, and updated when its deletion ends or fails. A crash therefore leaves a `waiting` row, not a gap |
| ST4 | How freed space is counted | The deletion adds up the disk blocks of each file as it unlinks it, and counts a file only when that was its last link. This needs no walk of its own. It can overstate on APFS, where files can share blocks, so the UI says `about` on macOS |
| ST5 | Read-only folders | When a folder refuses an unlink or a read with `Permission denied`, the deletion gives its owner write, read and search on that folder and tries once more. It changes folders only, never a file or a symlink's target, and only below the folder being deleted |
| ST6 | Trying again | Each tidy tries every `waiting` or `failed` row again, and a start does as today. A folder being deleted is in an in-memory set, so no two deletions share one |
| ST7 | When it is Tom's problem | After the third failed try, about 20 minutes. The machine's sample then carries the count and `Cleanup failed` is raised. It leaves when no row has failed three times |
| ST8 | How often disk is measured | 5 minutes after a start, then an hour after the last measurement ended. One thread, one walk at a time. The newest measurement is kept in the store, so a restart still shows it with its age |
| ST9 | What `Other` may list | On Linux, the folders over 1 GB at the top of the service user's home, apart from Foundry's data folder. On macOS only the total, because walking a home there raises privacy prompts |
| ST10 | Order | Log rows are ordered by their row number. Their time is shown, never sorted on. The 90 days are counted by the machine's own clock, as `usage` counts them |

## How it works

### Deleting

`remove_any` gains ST5 and returns the bytes it freed. `delete_in_background` takes the row to update. These callers write a row:

| Caller | Kind | Reason shown |
|---|---|---|
| Archive by a person | `worktree` | `archived by hand` |
| Archive of a workspace with a factory tag | `worktree` | `factory workspace archived` |
| Tidy, merged | `worktree` | `merged, quiet for 1 hour` |
| Tidy, unshipped | `worktree` | `nothing to ship, quiet for 24 hours` |
| Tidy, cache | `build_files` | `quiet for 12 hours` |
| Archive or sweep of `files/` | `files` | the archive's reason, or `left by an earlier run` |
| Sweep of `removing/` with no row | `worktree` | `left by an earlier run` |

The owner tells a factory archive by the workspace's factory tag, so the archive call gains no field.

When a folder cannot be moved aside, git deletes it in place, as today. That row ends `done` with no size, and the page reads `size not known`. An archive that is refused, or whose folder is put back, deletes its row.

### The log

A new table, `cleanups`:

| Column | Holds |
|---|---|
| `id` | Row number, rising |
| `at` | Unix seconds when the cleanup started |
| `project`, `workspace`, `name` | The ids, and the workspace's name as it was then |
| `kind`, `reason` | As above |
| `folder` | The folder's name in `removing/`, to find the row again. Never sent to the UI |
| `state` | `waiting`, `done` or `failed` |
| `bytes` | Space freed so far, empty when not known. A try that fails part-way adds what it freed |
| `tries`, `error` | Failed tries, and the last error cut to 240 bytes |

A `done` row goes after 90 days. A `waiting` or `failed` row stays until its folder is gone.

A store that cannot be written never stops a cleanup. The daemon logs a warning and deletes the folder.

### Measuring

The walk counts disk blocks, stays on one filesystem, follows no symlink and counts a hard-linked file once. A folder that disappears during the walk is skipped. Any other folder it cannot read is counted in `unread`, and the page says how many there were.

| Part | What it is |
|---|---|
| Worktrees | `worktrees/`, without its build files |
| Build files | Folders in a worktree that git ignores and that are a tagged cache or in the tidy's `MADE_AGAIN` list, such as `target/` and `node_modules/` |
| Project clones | `clones/` and `fetches/` |
| Foundry | The rest of the data folder, `removing/` included |
| Other | Space used on the volume, less the four parts above, never below 0 |
| Free | `free_disk` as the sample reads it |

It keeps the worktree and build-file sizes of each live workspace. It also keeps the name and size of each folder in `worktrees/` that no live workspace names.

### Why a workspace is still here

The Storage page gives each workspace the first of these that holds. The owner works it out when asked:

1. `Factory run in progress`, or `Kept for a stuck run`.
2. `In use`: a terminal in it is busy, as the tidy judges it.
3. `Kept: <reason>`: the tidy's last refusal.
4. `Quiet for <time>`.

### The calls

Both are `POST`, carried to the machine they name, and answer `503` naming the cause when it is offline or older than `STORAGE_SINCE`. That constant is `PROTOCOL + 1` as `main` has it on the day it is built.

- `/api/machines/{id}/storage`, no body: the newest measurement, when it was taken, and the workspaces with their reasons. Before the first measurement it answers with none.
- `/api/machines/{id}/cleanups` `{before?}`: up to 100 rows, newest first, below row `before`. It also gives the space freed over the last 7 days.

### The sample

`MachineSample` gains `cleanup_failed`, `{count}`, `#[serde(default)]`, skipped when empty and optional in TypeScript. `Cleanup failed` is read from it, so every machine raises it for the whole fleet.

## The UI

**Machine card.** Under `Disk free`, a bar with the six parts, a text legend with sizes, and the link `Storage`. It reads `Not measured yet` before the first measurement. An offline machine shows `Disk free` as today and no bar.

**Storage page**, at `/machines/<id>/storage`, titled `Storage on <machine>`:

- **Disk**: the same bar, with `Measured 24 min ago`.
- **Workspaces**: a table with project, workspace, worktree, build files, total and `Why it is here`, largest first. Each name opens the workspace. A workspace made since the last measurement reads `Not measured yet`.
- **Not made by Foundry**: the folders of ST9 and the unnamed folders in `worktrees/`, with sizes, under `Foundry never deletes these.` It is hidden when empty.
- **Cleanup log**: `41.2 GB freed in the last 7 days`, then the rows, newest first, with **Show older**. Failed and waiting rows are pinned above the rest.

Log rows read:

- `14:20 · foundry / fix-login · worktree · merged, quiet for 1 hour · freed 11.3 GB`
- `14:20 · foundry / fix-login · build files · quiet for 12 hours · deleting`
- `14:20 · foundry / fix-login · worktree · archived by hand · failed 3 times: Permission denied · trying again`

An offline machine's page reads `<machine> is offline. Its storage shows when it is back.`

**Need you.** `Cleanup failed on <machine>`, with `Foundry could not delete N folders and keeps trying.`, linking to the Storage page.

## Tests

- **Deletion:** a tree with `555` folders goes. A symlink to a read-only folder outside the tree leaves that folder's mode and files alone. A file with a second link elsewhere counts as 0 freed.
- **Log:** each caller writes its kind and reason. A refused archive leaves no row. A row left `waiting` by a restart ends `done`. Three failures raise the item, and a later success clears it. An unwritable store still lets the folder go.
- **Retry:** a tidy during a deletion does not start a second one.
- **Measuring:** a hard link counts once, a symlink is not followed, `Other` is never negative, and macOS never walks the home.
- **Wire:** a sample without `cleanup_failed` parses, and an older peer answers `503`.
- **Web:** every state of the bar, table and log above, and the page at phone width.

## Cut

| Issue | Holds | Needs |
|---|---|---|
| 1 | ST5, and retries at each tidy from the folders in `removing/`. This frees the 25 GB in E2 | none |
| 2 | The `cleanups` table, its callers and freed bytes | 1 |
| 3 | The measurement and its table | none |
| 4 | The two calls, `STORAGE_SINCE`, `cleanup_failed` and the attention item | 2, 3 |
| 5 | The disk bar, the Storage page, the guide and the feature map | 4 |

Issue 1 is a bug fix that is useful alone and can go first.
