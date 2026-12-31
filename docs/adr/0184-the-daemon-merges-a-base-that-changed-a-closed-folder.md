# 184. The daemon merges a base that changed a closed folder

Status: accepted, 2026-12-31

## Context

A factory session cannot write under its worktree's `.claude/`, `.codex/` or `.agents/` (`docs/specs/session-permissions.md`, SP2), and its own git cannot either. When the base branch changed a tracked file there, `git merge` failed in the session, the run ended stuck, and a person merged the base by hand. This repo tracks `.agents/skills/release/SKILL.md`, so any build that had to merge `main` after that file changed was stopped (#2620).

The daemon can write there, but it runs outside the sandbox. A session has written to the worktree, and git runs programs a repo names: hooks, `core.fsmonitor`, and the merge drivers and filters a `.gitattributes` asks for.

## Decision

- The daemon on the session's machine merges `origin/<base>` in the session's worktree before the session is told to. It does so when the base changes a file in one of the three folders that the branch lacks. Every other merge stays the session's, with one exception: while the daemon's own merge is not pushed, a newer base is merged as well, whether or not it changes one of those folders. When that newer base changes none of them and conflicts, nothing is merged and the session is told to merge it.
- The coordinator asks for it wherever the message asks for a merge of the base: a merge conflict, a failed required check, a review or a receipt sent back while the conflict stands, a feedback round for a conflict or for failed merge queue checks, and a failure an earlier attempt still owes. A failed gate command and a round that only answers a review ask for no merge.
- **The fetch, the plan and the merge read neither the clone's nor the worktree's config.** They run in a bare repo the daemon makes for the merge at `<data dir>/fetches/merge-<workspace>.git` and removes after it. That repo is `GIT_DIR`, the worktree is `GIT_WORK_TREE`, and the clone lends its objects. The config, hooks, `config.worktree` and `info/attributes` of the clone and the worktree are not read. A `.gitattributes` still applies, but a driver or a filter it names is not defined, so git uses its own merge and writes the file as it is stored. The base is fetched through the same repo, so the fetch moves no ref of the clone.
- **Two commands run in the clone and do read its config:** `rev-parse`, which reads the branch and what of it was pushed, and `update-ref`, which moves the branch to a clean merge. They rely on the clone's `config` and `hooks/` being closed to sessions (SP2), as every other git command the daemon runs in the clone does. A change that opens either to a session has to move these two out first.
- **The merge is planned before a file is written.** `git merge-tree` gives the result first. When a file in one of the three folders conflicts, was changed on the branch, or would not come out as the base has it, the answer names it and nothing was written. That covers a file only the branch changed: a session can commit one with plumbing without writing it, and no step here may put it on disk.
- A merge that starts and then fails, or does not match its plan, is undone. The undo restores only the paths the merge writes, and any path it staged that the plan did not name, never the whole tree, so it writes no other file of the session's commit.
- **A merge that cannot be taken back is not handed to the session.** The lock and the marker stay, the ask is answered as one to ask again, and no session is messaged. The next ask takes the merge back first.
- **It is asked again for ten minutes.** After that the owner answers that the merge is half done, with the worktree and the last reason, and the run ends stuck. The run's record on the machine holds both; the comment on the issue says only that a person has to put a worktree right. The time is counted from the first failure and kept in memory, so a daemon that restarts counts again. Every later ask still tries first, so a merge that can be taken back by then is.
- A merge can remove the last file of one of the three folders, and git then removes the folder. The daemon makes it again, because the sandbox's deny needs a folder to hold.
- The daemon holds the worktree's `index.lock` for the whole merge. It works only when the worktree's git folder is the clone's own, `HEAD` is the workspace's branch, and no other git command is under way. Uncommitted changes, a file git does not track, ignored ones included, that is where the merge would write a file or make a folder, or an index that hides files from git (`assume-unchanged`, `skip-worktree`) leave the worktree alone.
- **A daemon stopped in the middle leaves a marker.** It is in the merge's repo and names the lock, the branch's commit, the base's commit and the planned tree, and it is written before the first file is. The next ask for that workspace finds it, puts the branch, the index and the merge's files back, removes the lock, and then merges again. When the lock is gone, the daemon takes it again before it touches anything. When another git command holds it, nothing is touched and the ask is answered as one to ask again. The index goes in place only while the lock is the daemon's own. A merge that ends without a new index in place drops its commits from the marker first and gives the lock up after, so it is not taken back a second time. When the branch has moved since, or the worktree is on another branch, it removes only the lock and leaves the files as they are.
- **A finished merge is known by a second file, `foundry-installing`.** Putting the index in place renames `index.lock` to `index`, so the lock is gone while the marker still names the commits. The daemon writes that file in the merge's repo just before the rename, and removes it when the rename fails. With the lock gone, the file means that the merge is finished, and it is not taken back: without it, a daemon killed after the rename would undo a finished merge, and the edits made since with it. With the lock still there, the rename did not happen, so the next ask removes the file and takes the merge back.
- An archive removes the merge's repo, with what a half-done merge left in it, and forgets how long that merge has been failing.
- A merge that applies cleanly is committed with the branch and the base as its two parents, as the project's factory login. ADR 0178 carries a review over a merge of that shape. The branch moves only from the commit the daemon read. The session pushes it.
- A merge that conflicts elsewhere is left as `git merge` leaves it, with `MERGE_HEAD` and the conflicted index in place.
- A file in the three folders that cannot be merged ends the run stuck and names the file. This holds after a failed required check too, though the check may have failed for another reason: #2620 asks for it, and a session cannot write there, so a branch rarely changes those files.
- An ask whose answer was lost, because the machine could not be reached, the link dropped or no answer came in time, may still be running there. The session is sent nothing, and the next pass asks again. The owner does one merge at a time for a workspace, so the second ask waits for the first.
- A merge the daemon cannot do for any other reason is logged, and the run goes on as before. The message is then the one the session got before this decision.
- No ledger step records the merge, so the answer can be repeated. A coordinator that repeats a pass, after a refused send or a restart, asks again. The daemon knows its own merge by its committer and subject, and until the session has pushed it answers with the same commit, or with a new one when the base has moved on and merges cleanly. A merge left in progress is answered as in progress again.
- No `*_SINCE` constant guards the call. A machine whose build does not know the route answers "not found", and the run goes on as before. That is also what a coordinator would do with a machine it knew to be too old.

## Consequences

- An issue that asks for an edit in one of the three folders still ends stuck.
- A merge writes a file that git LFS or another filter manages as it is stored, so an LFS file the base changed is a pointer in the worktree until something checks it out again.
- Accepted: a process the session left running can change the worktree while the daemon merges, a folder swapped for a link included. The merge has the reach of the service user there. A merge outside the sandbox was agreed on 2026-12-30, in #2620, with the merge's isolation as the guard.
- Accepted: the clone's object store is shared with every session of the project, as it is for every other git command the daemon runs in the clone.
- Accepted: taking back a merge that was cut short restores the files that merge wrote, so an edit made to one of them between the stop and the next ask is lost. The lock was in place all that time, so none of it was committed.
- Accepted: a session that removes the lock of a merge that could not be taken back, and commits what is there, moves the branch. The next ask then gives the lock up and leaves the files as they are.
- Accepted: a daemon killed while git is writing the merge's files can leave a file the plan did not name, because git records such a file only at the end. It stays in the worktree as an untracked file.
- Accepted: a daemon killed after it wrote `foundry-installing` and before the rename leaves the lock, and the next ask takes the merge back. When something removes the lock before that ask, the merge reads as finished and is not taken back. The branch or `MERGE_HEAD` has the merge by then and its files are written, but the index is the one from before it.
- A build that does not know the half done answer reads it as an unknown one, and the run goes on as it did before.

## Code

- `crates/foundryd/src/workspaces/merge_base.rs`: `BaseMerge`, `BaseMergeRefused`, `HALF_MERGED_FOR`, `half_merged`, `drop_base_merge`, `try_merge_base`, `in_the_way`, `no_room_for`, `strays`, `closed`, `merge_base`, `CLOSED_FOLDERS`, `base_tip`, `recover`, `plan`, `earlier`, `undo`, `keep_closed_folders`, `move_branch`, `own_gitdir`
- `crates/foundryd/src/workspaces/merge_base/held.rs`: `INSTALLING`, `Held`, `Left`, `Marker`, `link`, `install`, `release`
- `crates/foundryd/src/workspaces/archive.rs`: `archive`
- `crates/foundryd/src/factory/runs/base_merge.rs`: `Needed`, `merge`
- `crates/foundryd/src/factory/fleet.rs`: `base_merge_read`
- `crates/foundryd/src/api/factory/worker.rs`: `base_merge_refused`
- `crates/foundryd/src/factory/runs/gating/send_back.rs`: `base_to_merge`
- `crates/foundryd/src/factory/runs/gating.rs`: `Owing`
- `crates/foundryd/src/factory/runs/feedback.rs`: `base_to_merge`
- `crates/foundryd/src/factory/runs/round.rs`: `carry_on`
- `crates/foundryd/src/factory/runs/building.rs`: `send_carried_failure`
- `crates/foundryd/src/factory/messages.rs`: `CLOSED_FOLDERS`, `base_merged`, `base_merge_in_progress`, `base_merge_stuck`, `base_merge_half_done`, `base_merge_half_done_detail`, `with_base_merge`
