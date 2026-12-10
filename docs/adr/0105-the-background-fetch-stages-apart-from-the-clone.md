# 105. The background fetch stages apart from the clone

Status: accepted, 2026-12-09

## Context

A manual create skips its own fetch when a fetch of the project under 2 minutes old holds its base (#1203). To keep that true, every machine fetches each project clone in the background once a minute. For a project whose factory is on, that fetch carries the login's token, and the rule for a token fetch is that it reads no config, objects or refs that other code can write. The clone is shared with every worktree, and an agent in a worktree can write its config, its objects and an alternates file. A first version staged the background fetch with the clone's objects as an alternate, so the token-holding git read what a worktree could have planted. Downloading every branch whole into an empty repo each minute, as a create's token fetch does when a remote ref moved, would keep the rule but fetch each repo in full 1,440 times a day.

## Decision

The background fetch stages in a repo of its own and carries forward only what its own earlier rounds downloaded.

- Each round stages in `<data dir>/fetches/<project>-ahead.git`, made with no template and run under the same token hardening as a create's fetch. It never names the clone's objects as an alternate and never copies the clone's refs.
- After a round, the staging repo's objects move to `<project>-ahead.objects` and its refs stay in memory. The next round moves them back in, so it downloads only what changed.
- Before moving them back, the round checks the kept folder: a real folder holding only two-hex loose-object folders, `pack` and `info`, each holding only regular files. Anything else, a link anywhere included, is removed and the round downloads in full, so the token-holding git never follows a link out of the folder. Plain object files that another process of the same user writes into the folder are out of scope: such a process can already write the clone and the daemon's own binaries, and the refs a round carries in come from memory, so a planted object cannot change what lands.
- The round runs outside the project's lock. It takes the lock only to land the refs that moved since it read the clone, each with `update-ref` against the value it read, so a ref the clone moved meanwhile is left as it is. A round whose landing fails records no fetch, so the next manual create fetches for itself.
- A manual create skips its fetch only while the clone's `origin/<base>` is still the commit the last fetch left there. A background round records only the refs whose clone value equals what it downloaded once it has landed, so a ref a worktree moved during the round, or since, makes the create fetch first. A create's own fetch forces every branch ref, so it records the clone's refs as it reads them back straight after, under the project's lock.
- A create's token fetch first lists the remote's branches and tags with `ls-remote`, run with the token in its own empty staging repo `<data dir>/fetches/<project>.git` under the same hardening, never in the clone. When the clone already has refs and every listed ref equals the clone's `origin/<branch>` or tag, the create downloads nothing and records the clone's refs as they are. Otherwise it downloads every branch whole into that empty repo and lands it, as before, and keeps no objects afterwards. A failed listing fails the create as its fetch.
- A round starts at most `FETCH_AHEAD_AT_ONCE` (4) fetches at once.
- A round removes the kept objects of every project not in settings or with no clone.
- The cost is accepted: one extra object store per fetched project, and a full download on the first round after the daemon starts, because the kept refs live in memory.

## Code

- `crates/foundryd/src/workspaces/mod.rs`: `fetch_ahead_round`, `fetch_ahead_of`, `drop_kept_except`, `record_fetch`, `Fetched`, `Kept`, `FETCH_AHEAD_AT_ONCE`
- `crates/foundryd/src/workspaces/create.rs`: `needed_ref`
- `crates/foundryd/src/workspaces/git.rs`: `fetch`, `parse_ls_remote_refs`, `download_ahead`, `carry_into`, `keep_from`, `land_moved`, `plain_objects`, `only_files`
