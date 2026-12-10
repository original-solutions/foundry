# 108. Workspaces read git state from disk and fall back to git

Status: accepted, 2026-12-10

## Context

Making a workspace used to spawn git for read-only questions: the clone's `remote.origin.url`, its `origin/*` and tag refs, its local branches, whether it has any linked worktree, and a new worktree's `HEAD`. It also spawned `git init --bare` for the empty repo a token fetch stages in. Each spawn costs a few milliseconds, and a create made several. The answers are in small files git writes in a documented format, and git itself reads them the same way for the common case.

## Decision

Workspaces read those answers from git's files and ask git only when the files are in a form the reader does not cover. A reader that cannot be sure returns nothing, and the caller runs the git command it ran before.

- `remote.origin.url` comes from the clone's own `config`. The reader falls back to `git config` on any `include` or `includeIf` section, a section header it cannot parse, or a `url` value holding a quote, a backslash, `#` or `;`. With no fallback trigger, the last `url` in `[remote "origin"]` wins, as in git.
- Refs under `refs/remotes/origin/`, `refs/tags/` and `refs/heads/` come from `packed-refs` and then the loose files, a loose file winning over a packed line, as in git. `refs/remotes/origin/HEAD` is left out, as the `for-each-ref` calls it replaces left it out. The reader falls back to `for-each-ref` when the repo uses reftable, a packed or loose value is not a full object id (a symbolic ref included), or an entry is neither a file nor a folder.
- A clone with no entries under `worktrees/` has no linked worktree, so `git worktree list` is skipped. An unreadable folder counts as having entries.
- A new worktree's branch comes from its `.git` file's `gitdir` and that folder's `HEAD`. A `HEAD` that is not `ref: refs/heads/<branch>` falls back to `git symbolic-ref HEAD`.
- The empty repo a token fetch stages in is written by the daemon (`HEAD`, a bare `config` and empty `objects` and `refs` folders). This is the same no-template repo `git init --bare --template=` made, so it holds no hooks or config that git did not need.
- Writes still go through git. Nothing here creates or moves a ref, an index or a worktree.

The cost is accepted: these readers track git's file formats, and a new format outside the fallbacks above would be misread rather than refused. Reftable is the only other ref storage git ships today, and it falls back.

## Code

- `crates/foundryd/src/workspaces/git.rs`: `read_origin_url`, `read_refs_prefix`, `collect_loose_refs`, `read_worktree_gitdir`, `read_worktree_head_branch`, `init_bare_empty`, `local_branches`, `worktree_head_branch`, `tracked`, `origin_url`, `registered`
