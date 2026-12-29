# 174. A draft, a gate's machine and `git worktree list` have one owner

Status: accepted, 2026-12-30

## Context

Decisions [161](0161-a-rule-two-modules-share-has-one-owner.md), [164](0164-a-poisoned-lock-an-unread-secret-store-and-three-small-rules-have-one-owner.md), [167](0167-a-removal-an-edit-refusal-and-four-small-rules-have-one-owner.md) and [171](0171-a-machine-lookup-who-acts-and-a-cli-probe-have-one-owner.md) gave shared rules one owner each. More were still written out in several modules:

- The build step and the gate step each put a pull request back to draft, and each decided what GitHub's answer means.
- A gate request keeps its machine as text. Six places read it back as a target, and ten as the id of a machine of the fleet.
- Three steps worded why a run in another state is not theirs.
- What Vims refused was worded eight times in three files.
- Five modules ran `git worktree list` and read its output.
- The web drew the sun and moon icons twice, offered the same choice of machines twice and of repeats twice, and wrote `(offline)` after a machine's name in four files.

## Decision

- `redraft` puts an open pull request that is not a draft back to draft, and says what became of it. The caller decides what its run does next.
  - A rate limit, a timeout, a refused login, `gh` not starting and an answer that cannot be read are errors. Nothing is written, and the next pass asks again.
  - After any other answer the pull request is read again, because success means drafted or no longer open, and a failure does not say which. If that read fails, the error is the first call's, or its own when the first call succeeded.
  - A pull request that is closed by then is given back as closed. One that is a draft by then, or whose call succeeded, is recorded as drafted.
  - Otherwise, a failure with no answer from GitHub is an error, asked again. Any other failure is refused: the pull request is not a draft, or does not exist.
- `go_stuck` and the action that moves a run back to draft still call `mark_pr_draft` alone, because they do not read what became of the pull request.
- `Req::target` reads a gate's machine, which can be a host. `Req::machine_id` reads it as a machine of the fleet, and gives nothing for a host.
- `not_this_steps_state` words a state that another step owns.
- `Refusal::said` words what Vims refused, ready for a comment.
- `Inner::worktrees` lists a clone's worktrees.
- `ThemeIcon` is in `web/src/icons.tsx`, `MachineOptions` in a file of its own, `RepeatOptions` in `web/src/ScheduleFields.tsx`, and `offlineNamed` in `web/src/fleet.ts`.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when a copy, as it was spelled before, comes back. No lint covers the choice of machines as a whole, only its `(offline)`.

## Code

- `crates/foundryd/src/factory/runs/redraft.rs`: `redraft`, `Redrafted`
- `crates/foundryd/src/factory/runs/gating.rs`: `target`, `machine_id`
- `crates/foundryd/src/factory/runs/mod.rs`: `not_this_steps_state`
- `crates/foundryd/src/factory/vims/mod.rs`: `said`
- `crates/foundryd/src/workspaces/git.rs`: `worktrees`
- `web/src/icons.tsx`: `ThemeIcon`
- `web/src/MachineOptions.tsx`: `MachineOptions`
- `web/src/ScheduleFields.tsx`: `RepeatOptions`
- `web/src/fleet.ts`: `offlineNamed`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_171`
- `web/eslint/one-rule-owners.js`: `offlineName`
