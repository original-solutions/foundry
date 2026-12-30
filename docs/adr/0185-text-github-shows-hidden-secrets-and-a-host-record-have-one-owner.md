# 185. Text GitHub shows, hidden secrets and a host record have one owner

Status: accepted, 2026-12-31

## Context

Decisions [161](0161-a-rule-two-modules-share-has-one-owner.md), [164](0164-a-poisoned-lock-an-unread-secret-store-and-three-small-rules-have-one-owner.md), [167](0167-a-removal-an-edit-refusal-and-four-small-rules-have-one-owner.md), [171](0171-a-machine-lookup-who-acts-and-a-cli-probe-have-one-owner.md) and [174](0174-a-draft-a-gates-machine-and-git-worktree-list-have-one-owner.md) gave shared rules one owner each. More were still written out in several places:

- Text from a session was changed in three places so that it mentions no one on GitHub and opens no HTML comment.
- Nine places in four files each built the function that hides the known secrets in a text.
- Seven commands each said what to set when a machine has no data directory, and two errors repeated a longer sentence.
- Four kinds of session job each decided whether a job is still at work on a commit.
- The store picked the newest generation of each run's records in three reads.
- 21 places took the Vims run out of a host record by its variant.
- The web drew the lines a change adds and removes in six places.

## Decision

- `defused` breaks each `@` and each `<!--` in a text. The caller cleans the text first, because what is cleaned differs. `needs_person_field` keeps its own rule, because it also breaks links and issue references.
- `hiding` in `secrets.rs` gives the function that hides the known secrets. It reads the store on each call, so a secret set later is hidden too. An answer of the API is still hidden through `api/hidden.rs`, and the guard on that counts `hiding` as well.
- `for_command` in `home.rs` gives a command its data directory, or says what to set. `NO_HOME` is the sentence the two errors share.
- `at_work` and `at_work_on` in `api/session_job.rs` say whether a job runs, and whether it runs for a commit. An arbiter's and a release manager's job are asked for by commit alone. A review round keeps its progress beside its key, so it reads its own.
- `newest_per_run` picks the newest generation of each run. A queue's records are keyed by project and a host session's by session, so those reads keep their own keys.
- `HostRun::vims` gives a record's Vims run. In the Vims worker, `workspaces_of` lists the workspaces of all records.
- `LineCounts` is in a file of its own, and shows a count of no removed lines in grey. Two screens keep their own drawing: `web/src/Archive.tsx`, because it shows that count in red, and `web/src/StepsFiles.tsx`, because it shows that count in red and uses lighter shades of green and red.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when a copy, as it was spelled before, comes back.

## Code

- `crates/foundryd/src/factory/text.rs`: `defused`
- `crates/foundryd/src/secrets.rs`: `hiding`
- `crates/foundryd/src/home.rs`: `for_command`, `NO_HOME`
- `crates/foundryd/src/api/session_job.rs`: `at_work`, `at_work_on`
- `crates/foundryd/src/store/factory.rs`: `newest_per_run`
- `crates/foundry-proto/src/factory.rs`: `vims`
- `crates/foundryd/src/factory/vims/worker.rs`: `workspaces_of`
- `web/src/LineCounts.tsx`: `LineCounts`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_174`
- `web/eslint/one-rule-owners.js`: `lineCounts`
