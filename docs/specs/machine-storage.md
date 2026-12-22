# Machine storage

Product: Foundry. Each machine shows what its disk holds, cleans up what its work left behind, and keeps a log of every cleanup.

Status: draft 2026-12-22, awaiting Tom's approval. Tom agreed the shape in chat. Reviewed over four council rounds (Claude, Gemini, Grok, Sol, GLMu): four seats ended ready to approve, and Sol did not (see "Dissent"). See [docs/specs/README.md](README.md) for build status.

## Why

Builds leave worktrees and build files behind. Foundry already removes most of them: the tidy archives quiet workspaces and clears their build caches, and the factory archives its own workspaces ([P1-core.md](P1-core.md), "Workspaces"). Nobody can see it happen, how much space it freed, or that it failed.

Measured on the five Linux workers on 2026-12-22:

| Fact | Evidence |
|---|---|
| E1. Worktrees are the largest use | About 125 GB of the 152 GB used on w1. One workspace held 78 GB, 66 GB of it Cargo's `target/` |
| E2. Some deletions never succeed | Four folders sit in `removing/`: 24.7 GB on w5, 372 MB on w1, and 372 MB and 23 MB on w2 |
| E3. The cause of E2 is one bug | Go writes its module cache with mode `555`. A file cannot be unlinked from a folder its owner cannot write, so `remove_dir_all` fails with `Permission denied`. All four folders hold a Go module cache, and each is named for a workspace whose record is archived |
| E4. E2 is only in the daemon's log | `delete_in_background` logs a warning, and only the next start tries again |
| E5. Some space is not Foundry's to clean | 5.1 GB in `~/factory/runs` on w3 and 4.2 GB in `~/swarm` on w1 |

## Goal

Tom opens Machines, sees what fills each disk, and reads what was cleaned, when, why and how much it freed. A cleanup that fails is tried again without a restart, and he is told if it keeps failing.

Exit criterion: archive a workspace from another machine's UI, and its owner's Storage page logs the worktree, with the space it freed, within a minute of the deletion ending. The four folders in E2 are gone after the release that holds issue 1 starts, with nobody touching them, apart from any whose workspace is live again by then.

## Scope

In:

- Deleting read-only folders, and trying a failed deletion again at each tidy.
- A cleanup log on each machine, kept 90 days.
- An hourly measurement of each machine's disk.
- A disk bar on each machine's card, and a Storage page per machine.
- One attention item, `Cleanup failed`.
- A mark on a workspace in use whose build files are large.

Out:

- New cleanup rules, and settings for the existing timings. The log should first show whether a timing is wrong. If so, the setting goes in Settings → Machines.
- Clearing the build files of a workspace in use, however large. It could break the build that is running.
- Deleting anything Foundry did not make. The page lists it and offers no button.
- Logging the removal of a project's clone, of a workspace's `files/` folder, or of a worktree the start's sweep removes because no workspace names it. They keep today's code and log lines.
- Package caches such as `~/.npm` and `~/.cargo`. Later builds use them.
- Vims workspaces. Their disks are not a fleet machine's.
- Warning before a disk fills. `Disk low` already covers a machine under its limit.

## Decisions

| # | Question | Decision |
|---|---|---|
| ST1 | Where it lives | Under Machines. A disk belongs to a machine, and its owner does the cleaning. The page changes nothing, so it is not in Settings |
| ST2 | Where the data is kept | In local tables in the owner's store, never synced, like `usage`. Another machine's UI reads them through a carried call. An offline machine's storage cannot be read, and the page says so |
| ST3 | What allows a deletion | Only the workspace's record, as today. A log row never allows one. A worktree moved to `removing/` is deleted only once its workspace's record is stored as archived. Until then its folder can be put back |
| ST4 | What a log row is | One worktree or build cache Foundry deleted or is deleting. It is written when the deletion starts, after the point of no return. A crash just before that is covered by the next look at `removing/`, which writes the missing row |
| ST5 | Read-only folders, and freed space | One pass over the folder before it is deleted does both. It gives the owner read, write and search on each folder that lacks them, the top one included, and adds up the disk blocks of files with a single link. It opens each folder from its parent, follows no symlink and never changes a file's mode. If it meets a mount point, a Linux bind mount included, or a folder it cannot open or change, the try fails and nothing is deleted. Otherwise the size is stored and the existing `remove_dir_all` deletes the tree. This happens only to folders in `removing/` that are being deleted. The size is an estimate, so the UI says `about` |
| ST6 | Trying again | Each tidy looks at every folder in `removing/` with the rule a start uses ("Settling `removing/`"). An in-memory set names the folders being deleted, so no two deletions share one, and a folder in it is skipped without counting a try |
| ST7 | When it is Tom's problem | After the third try that ended in an error. The machine's sample carries how many rows are not `done` and have at least 3 failed tries. `Cleanup failed` is raised while that is above 0, so it does not flicker during a fourth try |
| ST8 | How often disk is measured | 5 minutes after a start, then an hour after the last measurement ended. One thread, one walk at a time. The newest measurement is kept in the store, so a restart still shows it with its age |
| ST9 | What is listed outside Foundry's folder | On Linux, the folders over 1 GB at the top of the service user's home, hidden ones included. The hourly walk sizes them. It leaves out Foundry's data folder at any depth, since that is `~/.local/share/foundry` by default, and anything not on the data folder's filesystem. On macOS only the total, because walking a home there raises privacy prompts |
| ST10 | Order | Log rows are ordered by their row number. Their time, `at`, is shown, never sorted on. The 90 days are counted by the machine's own clock from when a row ended, as `usage` counts its own |
| ST11 | Large build files | A workspace in use with 20 GB or more of build files is marked `Large build files`. The mark changes no cleanup and raises nothing |

## How it works

### Deleting

A worktree's archive runs as today up to the end: the folder moves to `removing/<workspace id>`, git forgets the worktree, and the record is stored as archived. If git refuses, the folder goes back, as today. What changes is that nothing in `removing/` is deleted before the record is stored. After that, still under the workspace's lock, the archive settles its own folder with the rule below. It does not wait for the deletion.

A build cache moves straight to `removing/<new random id>`, as today, and its deletion starts.

**Settling `removing/`.** One function, called for each folder by a start and by each tidy, and for one workspace's folder by its archive and by Resume. It runs under the workspace's lifecycle lock, the one `Workspaces::locked` gives. Archive and Resume already hold it, so they do not take it again. A start and a tidy take it, then read the folder and the record:

| The folder's name | What happens |
|---|---|
| In the set of folders being deleted | Skipped |
| Not a workspace id, or the store cannot be read | Left, as today |
| The id of an archived workspace | Renamed to `removing/<new random id>`, then deleted |
| An id with no record: a cache, or a worktree already renamed | Deleted |
| The id of a live workspace whose own folder is missing | Put back, as today. If that fails, left |
| The id of a live workspace whose own folder is there, or could not be checked | Left, as today |

The rename means a folder being deleted never holds a name that Resume or a second archive of the same workspace would use. The new name enters the set before the rename, and leaves it if the rename fails. A cache's name enters before its move. A folder whose rename failed stays for the next tidy.

Resume settles the workspace's folder in `removing/` before it makes the worktree again. It goes on only when nothing is left there under the workspace's id. If the folder or the store could not be read, or the rename failed, Resume fails, says so and changes nothing. Trying it again is safe.

A folder that cannot be moved aside is removed where it stands before the record is stored, as today and without ST5: by git, or by `remove_any` when git no longer lists it. Once the record is stored, that writes a `done` row with no size. If the removal fails, the archive fails as today and writes no row. An archive that found no folder writes no row.

`remove_any`'s other callers do not change.

The row's reason comes from the call that started it:

| Caller | Kind | Reason shown |
|---|---|---|
| Archive of a workspace with a factory tag, whoever asked | `worktree` | `factory workspace archived` |
| Any other archive by a person | `worktree` | `archived by hand` |
| Tidy, merged | `worktree` | `merged, quiet for 1 hour` |
| Tidy, unshipped | `worktree` | `nothing to ship, quiet for 24 hours` |
| Tidy, cache | `build_files` | `quiet for 12 hours` |
| A start, tidy or Resume that deletes a folder no row names, for an archived workspace | `worktree` | `left by an earlier run` |
| The same, for an id with no record | `unknown` | `left by an earlier run` |

A row for an archived workspace takes its project and name from the record. A folder that is left or put back gets no row.

### The log

A new table, `cleanups`:

| Column | Holds |
|---|---|
| `id` | Row number, rising and never used again |
| `at`, `ended` | Unix seconds when the deletion started and ended |
| `project`, `workspace`, `name` | The ids, and the workspace's name as it was then. Empty when not known |
| `kind`, `reason` | As above |
| `folder` | The folder's name in `removing/`. Never sent to the UI |
| `state` | `waiting`, `failed` or `done` |
| `bytes` | The first complete size ST5 measured, stored before anything is deleted and kept through later tries. Shown as freed only once the row is `done`. A `done` row with none reads `size not known` |
| `tries`, `error` | Tries that ended in an error, and the last one's kind, such as `Permission denied`, with no path in it |

- A failed row stays `failed` while it is tried again.
- A row that is not `done`, whose folder is gone and not being deleted, becomes `done` at the next tidy, with its `ended` set then and its size cleared, since Foundry did not see the deletion end.
- A `done` row goes 90 days after it ended. Any other row stays until it is `done`.
- A store that cannot be written never stops a deletion the record already allows. The daemon logs a warning.

### Measuring

The walk counts disk blocks, stays on one filesystem, follows no symlink and counts a hard-linked file once, where it first meets it. It visits the parts in the table's order. A folder that disappears during the walk is skipped. Any other folder it cannot read is counted in `unread`, and the page says how many there were.

| Part | What it is |
|---|---|
| Worktrees | `worktrees/`, without its build files |
| Build files | Each folder the tidy's `ignored` lists in a live workspace's worktree, at any depth, that `is_cache` accepts or that `MADE_AGAIN` names, such as `target/` and `node_modules/`. If git cannot answer for a worktree, all of it counts under Worktrees |
| Project clones | `clones/` and `fetches/` |
| Foundry | The rest of the data folder, `removing/` included |
| Other | The volume's size, less the four parts above and Free. It includes blocks the filesystem reserves |
| Free | What an unprivileged user can write, as `free_disk` reads it |

The volume's size and Free come from one `statvfs` call at the end of the walk. When the four parts and Free add up to more than the volume, as after a deletion during the walk or with blocks shared on APFS, Other is not known: the sizes are shown and the bar is not drawn.

`Build files` is a size, not a promise. The 12-hour rule clears only tagged caches at the top of a worktree. The rest goes when the workspace is archived.

It keeps the worktree and build-file sizes of each live workspace. It also keeps the name and size of each **unclaimed** entry: one directly in `worktrees/<project>/` that the sweep's `named` matches to no live workspace of any owner, with no branch when git does not list it, and that does not end in `.factory`, or one directly in `worktrees/` that is not named as a project id.

### Why a workspace is still here

The owner answers with the first of these that holds, from what it already knows:

1. `Factory workspace: the factory archives it`, from its factory tag.
2. `In use`: a terminal in it is busy, as the tidy judges it.
3. `Kept: <reason>`: why the last tidy left it. The tidy keeps this in memory for every workspace it judged and left. `archive_refused` in the sample does not change. The reason is the first of these that holds:
   - the refusal of an archive the tidy tried, merged or not, redacted as `refused` redacts it today
   - `its pull request could not be read`
   - `pull request open`, also when the open one is found only by the branch's name
   - `merged, but not all of it is pushed`
   - `no merged pull request`
4. `Quiet`, also before the first tidy after a start.

### The calls

Both are `POST`, carried to the machine they name, and answer `503` naming the cause when it is offline or older than `STORAGE_SINCE`. That constant is `PROTOCOL + 1` as `main` has it on the day it is built.

- `/api/machines/{id}/storage`, no body: the newest measurement, when it was taken, and the workspaces with their reasons and marks. Before the first measurement it answers with none.
- `/api/machines/{id}/cleanups` `{before?}`: without `before`, every row that is not `done`, then the newest 100 `done` rows, and the space freed by rows that ended in the last 7 days. With `before`, the next 100 `done` rows below that row number.

The daemon that forwards a call checks the link's protocol first. The UI tells an older machine from an offline one by the protocol it already holds for each machine, not by the `503`.

### The sample

`MachineSample` gains `cleanup_failed`, a `u32`, `#[serde(default)]`, skipped when 0 and optional in TypeScript. `Cleanup failed` is read from it, so every machine raises it for the whole fleet.

## The UI

**Machine card.** Under `Disk free`, a bar with the six parts, a text legend with sizes, its age such as `Measured 24 min ago`, and the link `Storage`. The Machines page fills it with one storage call per online machine when it opens, and again every 10 minutes. It reads `Not measured yet` before the first measurement. An offline machine shows `Disk free` as today and no bar. An older one reads `Update this machine to see its storage.`

**Storage page**, at `/machines/<id>/storage`, titled `Storage on <machine>`:

- **Disk**: the same bar and age, or `Not measured yet`. The cleanup log shows either way.
- **Workspaces**: a table with project, workspace, worktree, build files, total and `Why it is here`, largest first, with the ST11 mark. A name links to the workspace's newest open terminal, and is plain text when it has none. A workspace made since the last measurement reads `Not measured yet`.
- **Unclaimed in worktrees**: the unclaimed entries with sizes, under `No workspace uses these. Foundry removes a git worktree here only at a start, and only when it holds no work. It never deletes anything else here.` Hidden when empty.
- **Outside Foundry**: the folders of ST9 with sizes, under `Foundry never deletes these.` Hidden when empty.
- **Cleanup log**: `About 41.2 GB freed in the last 7 days`, then the rows that are not `done`, then the rest, newest first, with **Show older**.

Log rows read:

- `14:20 · foundry / fix-login · worktree · merged, quiet for 1 hour · freed about 11.3 GB`
- `14:20 · foundry / fix-login · build files · quiet for 12 hours · deleting`
- `14:20 · foundry / fix-login · worktree · archived by hand · failed 3 times: Permission denied · trying again`
- `14:20 · foundry / fix-login · worktree · left by an earlier run · freed about 24.7 GB`
- `14:20 · foundry / fix-login · worktree · archived by hand · size not known`

An `unknown` row leaves its kind out. While the page is open, both calls are read again every 30 seconds, and the older rows already shown stay.

An offline machine's page reads `<machine> is offline. Its storage shows when it is back.` An older one's reads `<machine> runs an older Foundry. Update it to see its storage.`

**Need you.** `Cleanup failed on <machine>`, with `Foundry could not delete N folders and keeps trying.`, linking to the Storage page.

## Tests

- **Settling:** each row of its table, from a start and from a tidy. A tidy that runs while an archive waits on git deletes nothing, and git's refusal still puts the folder back whole. A crash after the move, after git forgets the worktree, and after the record is stored each end with the folder put back or deleted, as the record says.
- **Resume:** archive, Resume and archive again while the first deletion is paused leaves the live worktree whole, and both deletions end. A Resume straight after a crash between the record and the rename settles the old folder first. One whose rename fails is refused and changes nothing.
- **Read-only:** nested `555` folders go, with the top one `555` too. A symlink to a read-only folder outside the tree leaves that folder's mode and files alone. A mount point inside the tree fails the try before anything is deleted.
- **Log:** each caller writes its kind and reason. A refused archive, and one that found no folder, write no row. A `waiting` row whose folder is gone becomes `done`. Three errors raise the item, a long deletion does not, a fourth try does not clear it, and a success does. An unwritable store still lets the folder go. A failed row older than 100 `done` ones is in the first answer.
- **Reasons:** each `Kept` branch of the tidy gives its own reason, a merged workspace held by an ignored file among them.
- **Measuring:** a hard link counts once, a symlink is not followed, the six parts add up to the volume or no bar is drawn, a virtualenv is not build files, `~/.local` leaves out the data folder, a live workspace in a folder named for its branch is not unclaimed, and macOS never walks the home.
- **Wire:** a sample without `cleanup_failed` parses, and a call to an older peer answers `503`.
- **Web:** every state of the bar, table and log above, older and offline apart, and the page at phone width.

## Cut

| Issue | Holds | Needs |
|---|---|---|
| 1 | "Deleting" without its rows, ST5 without its size, and settling at each tidy. This frees the 25 GB in E2 | none |
| 2 | The `cleanups` table, its rows and sizes | 1 |
| 3 | The measurement and its table | none |
| 4 | The two calls, `STORAGE_SINCE`, the tidy's kept reasons, `cleanup_failed` and the attention item | 2, 3 |
| 5 | The disk bar, the Storage page, the guide and the feature map | 4 |

Issue 1 is a bug fix that is useful alone and can go first.

## Dissent

Sol held two points in the final round. The other four seats read both and approved without them.

- **Refuse to archive a workspace while an old copy of it sits in `removing/` under its id.** Not taken. Such a workspace could never be archived, and the page has no way to clear the copy. The old copy goes once the workspace is archived, as it does at the next start today. Resume no longer creates this state, and none of the five Linux workers held such a copy on 2026-12-22.
- **Watch for a mount that appears while a deletion runs.** Not taken. The pass before a deletion already refuses a tree that holds a mount. Covering the time after it needs a custom deleter in place of `remove_dir_all`.
