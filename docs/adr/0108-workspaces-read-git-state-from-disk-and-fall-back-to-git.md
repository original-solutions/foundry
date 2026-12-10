# 108. Workspaces read git state from disk and fall back to git

Status: accepted, 2026-12-10

## Context

Making a workspace used to spawn git for read-only questions: the clone's `origin/*` and tag refs, its local branches, whether it has any linked worktree, and a new worktree's `HEAD`. It also spawned `git init --bare` for the empty repo a token fetch stages in. Each spawn costs a few milliseconds, and a create made several. The answers are in small files git writes in a documented format, and git itself reads them the same way for the common case.

## Decision

Workspaces read those answers from git's files and ask git only when the files are in a form the reader does not cover. A reader that cannot be sure returns nothing, and the caller runs the git command it ran before.

- `remote.origin.url` is still read with `git config`. It decides which repo the clone fetches from, and a worktree can write the clone's config in forms a line reader misses (a continued line, `config.worktree`), so it is not read from disk.
- Refs under `refs/remotes/origin/`, `refs/tags/` and `refs/heads/` come from the loose files and then `packed-refs`, a loose file winning over a packed line, as in git. Reading the loose files first means a `pack-refs` that runs during the read, which writes `packed-refs` before it removes a loose file, cannot hide a ref or bring back its old value. `refs/remotes/origin/HEAD` is left out, as the `for-each-ref` calls it replaces left it out. The reader falls back to `for-each-ref` when the repo uses reftable, a packed or loose value is not a full object id (a symbolic ref included), or an entry is neither a file nor a folder.
- A clone with no entries under `worktrees/` has no linked worktree, so `git worktree list` is skipped. An unreadable folder counts as having entries.
- A new worktree's branch comes from its `.git` file's `gitdir` and that folder's `HEAD`. A `HEAD` that is not `ref: refs/heads/<branch>` falls back to `git symbolic-ref HEAD`, as does a worktree whose git folder or common dir holds a `reftable` folder (reftable leaves a stub `HEAD` naming `.invalid`) or that has no `commondir` file.
- The empty repo a token fetch stages in is written by the daemon (`HEAD`, a bare `config` and empty `objects` and `refs` folders). Like the repo `git init --bare --template=` made, it holds no hooks. Its `config` is fixed (`repositoryformatversion`, `filemode`, `bare`) and leaves out the settings `git init` probes from the filesystem, such as `core.ignorecase` and, on macOS, `core.precomposeunicode`. The token-holding git in that repo runs with git's defaults for them.
- Writes still go through git. Nothing here creates or moves a ref, an index or a worktree.

The cost is accepted: these readers track git's file formats, and a new format outside the fallbacks above would be misread rather than refused. Reftable is the only other ref storage git ships today, and it falls back.

## Code

- `crates/foundryd/src/workspaces/git.rs`: `read_refs_prefix`, `collect_loose_refs`, `read_worktree_gitdir`, `read_worktree_head_branch`, `init_bare_empty`, `local_branches`, `worktree_head_branch`, `tracked`, `registered`
