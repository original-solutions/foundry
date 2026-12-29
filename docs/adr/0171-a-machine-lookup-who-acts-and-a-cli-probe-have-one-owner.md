# 171. A machine lookup, who acts and a CLI probe have one owner

Status: accepted, 2026-12-29

## Context

Decisions [161](0161-a-rule-two-modules-share-has-one-owner.md), [164](0164-a-poisoned-lock-an-unread-secret-store-and-three-small-rules-have-one-owner.md) and [167](0167-a-removal-an-edit-refusal-and-four-small-rules-have-one-owner.md) gave shared rules one owner each. More were still written out in several modules:

- A machine was looked up by its id in the shared settings in about 20 places. Three routes each worded the answer for a machine that is not listed.
- Some requests are served only by the acting coordinator. Five modules in `api/` each asked who acts, and each built the refusal for a machine that no longer does: `director_save.rs`, `director_thread.rs`, `projects.rs`, `search.rs`, and `factory.rs` for three of its edits.
- Two routes each chose the status for a body that cannot be read, two each answered for a workspace that was made but whose setup did not start, and two each turned a refused restore into its words.
- Antigravity and Grok each read a version and compared it with the oldest one Foundry accepts. Antigravity and Codex each ran a sign-in check that reads the exit code alone. Four modules worded why a probe of a program failed.
- The web drew its close icon in six files and its more icon in three.

## Decision

- `SharedSettings::machine` finds a machine by its id, and `listed_machine` in `api/mod.rs` answers `404` when there is none. `api/machine_link.rs` and `api/machine_priority.rs` keep their own words, because they quote what was sent.
- `acting_elsewhere` in `api/carry.rs` gives the machine to carry a request to, or nothing when this machine acts. The caller says what was not done. `attention.rs` holds the rule, `acting_for`, and still asks it, because it answers with a `Refusal` of its own. The route in `api/factory.rs` that grants room on Vims also compares for itself: only another machine calls it, and it never carries the request on.
- `unread_body` and `made_without_setup` in `api/error.rs` give those two answers. `Restored::ready` gives the words of a refused restore.
- `cli_version.rs` reads and compares the version of a provider's program. `codex_models.rs` keeps its own check, because it reads the numbers as Claude Code's version is read.
- `process.rs` runs every probe. `probed` and `stdout_within` say why one failed. The first waits on a thread and quotes the last line of the error output. The second waits on the async runtime and quotes nothing, because what `agy` prints can hold an email address. `exit_code_within` reads the exit code alone and throws the output away.
- `CloseIcon` and `MoreIcon` are in `web/src/icons.tsx`.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when a copy, as it was spelled before, comes back.

## Code

- `crates/foundry-proto/src/settings.rs`: `machine`
- `crates/foundryd/src/api/mod.rs`: `listed_machine`
- `crates/foundryd/src/api/carry.rs`: `acting_elsewhere`
- `crates/foundryd/src/api/error.rs`: `unread_body`, `made_without_setup`
- `crates/foundryd/src/workspaces/restore.rs`: `ready`
- `crates/foundryd/src/cli_version.rs`: `is_version`, `at_least`
- `crates/foundryd/src/process.rs`: `probed`, `stdout_within`, `exit_code_within`
- `web/src/icons.tsx`: `CloseIcon`, `MoreIcon`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_167`
- `web/eslint/one-rule-owners.js`: `isLastDot`
