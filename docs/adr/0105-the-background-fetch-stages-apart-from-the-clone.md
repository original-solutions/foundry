# 105. The background fetch stages apart from the clone

Status: accepted, 2026-12-09

## Context

A manual create skips its own fetch when a fetch of the project under 2 minutes old holds its base (#1203). To keep that true, every machine fetches each project clone in the background once a minute. For a project whose factory is on, that fetch carries the login's token, and the rule for a token fetch is that it reads no config, objects or refs that other code can write. The clone is shared with every worktree, and an agent in a worktree can write its config, its objects and an alternates file. A first version staged the background fetch with the clone's objects as an alternate, so the token-holding git read what a worktree could have planted. Downloading every branch whole into an empty repo each minute, as a create's token fetch does when a remote ref moved, would keep the rule but fetch each repo in full 1,440 times a day.

## Decision

The background fetch stages in a repo of its own. It carries forward what its own earlier rounds downloaded, and a round with nothing to carry first borrows the clone's objects through a git that holds no token.

- Each round stages in `<data dir>/fetches/<project>-ahead.git`, made with no template and run under the same token hardening as a create's fetch. It never names the clone's objects as an alternate and never copies the clone's refs by name.
- After a round, the staging repo's objects move to `<project>-ahead.objects` and its refs stay in memory. The next round moves them back in, so it downloads only what changed.
- Before moving them back, the round checks the kept folder: a real folder holding only two-hex loose-object folders, `pack` and `info`, each holding only regular files. Anything else, a link anywhere included, is removed and the round has nothing to carry, so the token-holding git never follows a link out of the folder. Plain object files that another process of the same user writes into the folder are out of scope: such a process can already write the clone and the daemon's own binaries, and the refs a round carries in come from memory, so a planted object cannot change what lands.
- A round has nothing to carry on its first run after the daemon starts, after a round that failed or was stopped by git's time limit before its download finished, after the project's repo changed, and when the kept folder was removed (#2343). It then fetches the commits the clone's `origin/` branches and tags name from the clone into the staging repo, before the token-holding git runs. This fetch holds no token. Git packs the objects in the clone, and the staging side recomputes each object's id and checks that nothing a commit needs is missing, so a planted file, alternates entry, graft or shallow list in the clone reaches the staging repo only as whole objects under their true ids. The commits are stored as `refs/borrowed/<object id>`, never under the clone's names.
- The token fetch reads the borrowed refs only to tell the remote which commits it already has, so the remote sends what the clone lacks. The remote may therefore see the ids of the commits the clone's `origin/` branches and tags name and of their ancestors, those of a ref a worktree planted there included. A round lands, records and keeps only `refs/remotes/origin/` and `refs/tags/`, which come from the remote, so a borrowed ref never moves a ref of the clone and is gone after its round.
- A round whose clone lends nothing downloads in full. A borrow git fails, on a broken ref or a planted graft list for example, is logged. A planted shallow list is not: git refuses the refs it cuts and exits well.
- A round that has nothing to carry and follows a failed one asks the remote for its `HEAD` before it borrows, and fails there when the remote does not answer. An unreachable remote then costs one copy of the clone, not one a minute.
- The round runs outside the project's lock. It takes the lock only to land the refs that moved since it read the clone, each with `update-ref` against the value it read, so a ref the clone moved meanwhile is left as it is. A round whose landing fails records no fetch, so the next manual create fetches for itself. It still keeps what it downloaded, so the next round carries it in rather than borrowing the clone again.
- A manual create skips its fetch only while the clone's `origin/<base>` is still the commit the last fetch left there. A background round records only the refs whose clone value equals what it downloaded once it has landed, so a ref a worktree moved during the round, or since, makes the create fetch first. A create's own fetch forces every branch ref, so it records the clone's refs as it reads them back straight after, under the project's lock.
- A create's token fetch first lists the remote's branches and tags with `ls-remote`, run with the token in its own empty staging repo `<data dir>/fetches/<project>.git` under the same hardening, never in the clone. When the clone already has refs and every listed ref equals the clone's `origin/<branch>` or tag, the create downloads nothing and records the clone's refs as they are. Otherwise it downloads every branch whole into that empty repo and lands it, as before, and keeps no objects afterwards. A failed listing fails the create as its fetch.
- A round starts at most `FETCH_AHEAD_AT_ONCE` (4) fetches at once.
- A round removes the kept objects of every project not in settings or with no clone.
- The cost is accepted: one extra object store per fetched project, and a local copy of the clone's objects on a round with nothing to carry, because the kept refs live in memory.

## Code

- `crates/foundryd/src/workspaces/mod.rs`: `fetch_ahead_round`, `fetch_ahead_of`, `drop_kept_except`, `record_fetch`, `Fetched`, `Kept`, `FETCH_AHEAD_AT_ONCE`
- `crates/foundryd/src/workspaces/create.rs`: `needed_ref`
- `crates/foundryd/src/workspaces/git.rs`: `fetch`, `parse_ls_remote_refs`, `download_ahead`, `carry_into`, `borrow_from`, `keep_from`, `land_moved`, `plain_objects`, `only_files`
