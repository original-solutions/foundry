# 182. The daemon merges a base that changed a closed folder

Status: accepted, 2026-12-31

## Context

A factory session cannot write under its worktree's `.claude/`, `.codex/` or `.agents/` (`docs/specs/session-permissions.md`, SP2), and its own git cannot either. When the base branch changed a tracked file there, `git merge` failed in the session, the run ended stuck, and a person merged the base by hand. This repo tracks `.agents/skills/release/SKILL.md`, so any build that had to merge `main` after that file changed was stopped (#2620).

The daemon can write there, but it runs outside the sandbox. A session has written to the worktree, and git runs programs a repo names: hooks, `core.fsmonitor`, and the merge drivers and filters a `.gitattributes` asks for.

## Decision

- The daemon on the session's machine merges `origin/<base>` in the session's worktree before the session is told to. It does so only when the base changes a file in one of the three folders that the branch lacks. Every other merge stays the session's.
- The coordinator asks for it wherever the message asks for a merge of the base: a merge conflict, a failed required check, a review or a receipt sent back while the conflict stands, a feedback round for a conflict or for failed merge queue checks, and a failure an earlier attempt still owes. A failed gate command and a round that only answers a review ask for no merge.
- **Its git reads no config a session could have written.** It runs in a bare repo the daemon makes for the merge at `<data dir>/fetches/merge-<workspace>.git` and removes after it. That repo is `GIT_DIR`, the worktree is `GIT_WORK_TREE`, and the clone lends its objects. The config, hooks, `config.worktree` and `info/attributes` of the clone and the worktree are not read. A `.gitattributes` still applies, but a driver or a filter it names is not defined, so git uses its own merge and writes the file as it is stored. The base is fetched through the same repo, so no ref of the clone moves.
- **The merge is planned before a file is written.** `git merge-tree` gives the result first. When a file in one of the three folders conflicts, was changed on the branch, or would not come out as the base has it, the answer names it and nothing was written. A merge that starts and does not match its plan is undone.
- The daemon holds the worktree's `index.lock` for the whole merge. It works only when the worktree's git folder is the clone's own, `HEAD` is the workspace's branch, and no other git command is under way. Uncommitted changes, or an untracked file the merge would write over, leave the worktree alone.
- A merge that applies cleanly is committed with the branch and the base as its two parents, as the project's factory login. ADR 0178 carries a review over a merge of that shape. The branch moves only from the commit the daemon read. The session pushes it.
- A merge that conflicts elsewhere is left as `git merge` leaves it, with `MERGE_HEAD` and the conflicted index in place.
- A file in the three folders that cannot be merged ends the run stuck and names the file. After a failed required check alone the session is sent the failure all the same, with the files named, because the check may have failed for another reason. It ends stuck itself when the check needs the base.
- A merge the daemon cannot do for any other reason is logged, and the run goes on as before. The message is then the one the session got before this decision.
- No ledger step records the merge. A coordinator that repeats a pass asks again, and the second answer is that nothing is needed or that the same merge is in progress.
- No `*_SINCE` constant guards the call. A machine whose build does not know the route answers "not found", and the run goes on as before. That is also what a coordinator would do with a machine it knew to be too old.

## Consequences

- An issue that asks for an edit in one of the three folders still ends stuck.
- A merge writes a file that git LFS or another filter manages as it is stored, so an LFS file the base changed is a pointer in the worktree until something checks it out again.
- Accepted: a process the session left running can change the worktree while the daemon merges, a folder swapped for a link included. The merge has the reach of the service user there. A person agreed to a merge outside the sandbox when the issue was made ready.
- Accepted: the clone's object store is shared with every session of the project, as it is for every other git command the daemon runs in the clone.
- After a restart between the merge and the message, the session gets the message without the sentence that says the base is merged. Its own `git merge` then says it is up to date.

## Code

- `crates/foundryd/src/workspaces/merge_base.rs`: `BaseMerge`, `closed`, `merge_base`, `base_tip`, `plan`, `undo`, `HeldIndex`, `own_gitdir`
- `crates/foundryd/src/factory/runs/base_merge.rs`: `Needed`, `merge`
- `crates/foundryd/src/factory/runs/gating/send_back.rs`: `base_to_merge`
- `crates/foundryd/src/factory/runs/gating.rs`: `unsent_base_merge`, `owed_base_merge`
- `crates/foundryd/src/factory/runs/feedback.rs`: `base_to_merge`
- `crates/foundryd/src/factory/runs/round.rs`: `carry_on`
- `crates/foundryd/src/factory/runs/building.rs`: `send_carried_failure`
- `crates/foundryd/src/factory/messages.rs`: `CLOSED_FOLDERS`, `base_merged`, `base_merge_in_progress`, `base_merge_refused`, `base_merge_stuck`, `with_base_merge`
