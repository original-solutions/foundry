# 164. A poisoned lock, an unread secret store and three small rules have one owner

Status: accepted, 2026-12-27

## Context

Decision [161](0161-a-rule-two-modules-share-has-one-owner.md) gave six shared rules one owner each. Five more were still written out in several modules:

- A mutex that a panic poisoned is still taken, with the value it holds. `lock.rs` says so, but about 45 files wrote it out. Three did something else: one start of a Director thread panicked, one wait for a saved learning gave up, and a test fake panicked.
- When the secret store cannot be read, hiding a text gives a placeholder. Ten places compared the hidden text with that placeholder to know whether the store was read. A text that is the placeholder itself was read, and a copy that forgets this refuses it.
- An arbiter, a Director or a Release Manager may have a worktree whose head no worker could name. Three modules each turned that empty head into no commit.
- The factory writes a machine's id into its ledger. Four places parsed it back beside `parse_machine`.
- Two web modules each kept the timer that gives up on a request and says how long it waited.

## Decision

- `lock::lock` takes every mutex in `foundryd`. Three stay apart. `session_keys.rs` waits on a `Condvar` and `join.rs` tries a lock that may be held, and both go on with a poisoned value. `factory/vims/relay/terminal.rs` tries the lock on a viewer's last renewal and gives up when it cannot take it: a held lock skips that renewal, and after a panic poisoned it that viewer's hold is never renewed again.
- `secrets::if_read` gives the hidden text, or nothing when the store was not read. Each caller says its own refusal. `api/hidden.rs`, `api/factory.rs` and `sessions/turns.rs` still name the placeholder, only to show it.
- `receipt::read_only_job_wrote` takes a head that may be empty. The gate and its review always carry a head, so they ask `read_only_session_wrote`, where an empty head counts as a write, as decision [150](0150-a-safety-rule-on-text-has-one-owner.md) says.
- `progress::parse_machine` reads a machine id from the ledger. `factory/ledger/steps.rs` keeps a stricter reader, which takes only an id spelled as the ledger writes it.
- `within` in `web/src/api.ts` gives up on a request. Two waits stay apart because they say something else when they end: the install of an update, in the same file, and the store of an account key, in `web/src/accounts.ts`.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when a copy, as it was spelled before, comes back.

## Consequences

- A Director thread that starts after a panic poisoned the store's lock now starts, and a wait for a saved learning goes on. Both did otherwise before.

## Code

- `crates/foundryd/src/lock.rs`: `lock`
- `crates/foundryd/src/secrets.rs`: `if_read`
- `crates/foundryd/src/factory/receipt.rs`: `read_only_job_wrote`
- `crates/foundryd/src/factory/runs/progress.rs`: `parse_machine`
- `web/src/api.ts`: `within`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_161`
- `web/eslint/one-rule-owners.js`: `abortsLater`
