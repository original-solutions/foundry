# 182. A Mac's Codex build closes what is beside each grant with patterns

Status: accepted, 2026-12-30. Amended by [ADR 0189](0189-a-uuids-first-8-letters-are-spelled-out-in-a-macs-codex-profile.md): only the first 8 letters of a UUID are spelled out, and a start stops when a neighbour would be open.

## Context

A Codex build's profile denies `<foundry>` and grants the worktree, the clone and the session's own folder inside it. On macOS a `deny` on a folder also refuses a `stat` of the folder. `cd` in `/bin/sh` and git both need one for every folder above the worktree, so a build could not commit (#2569).

These were tried on a Mac on 2026-12-30, with Codex 0.180.0:

- Leaving `<foundry>` open and denying each closed entry that is there. A file made after the start could then be read.
- The pattern `<foundry>/*` or `<foundry>/**`. A plain pattern wins over the grants inside it.
- Patterns with a negated class that match every name but the granted ones. `cd`, `git add` and `git commit` worked, and 16 of 16 private files stayed closed, 10 of them made after the start.

Listing what is there at the start, as Linux does, was not settled.

## Decision

- A denied folder with a grant inside loses its `deny`. In it, and in each folder on the way to a grant, patterns deny every name but the granted ones and the ones on the way to them. Each pattern is written once as it is and once with `/**` after it.
- The patterns are made from the granted names alone. Nothing on the disk is read for them.
- When one granted name is the start of another, the class after it also holds `/`. Codex 0.180.0 turns `[!x]` into `[^x]`, which matches a `/`, and the pattern would close what is inside the shorter granted folder. This case was read in Codex's source and has not been run on a Mac.
- A granted name with a letter that a pattern cannot carry stops the start with a reason. Leaving the pattern out would open what is beside the grant, and there is no way to write such a letter as itself.
- The rule is applied where the profile's paths are made, so the machine's own check (AP6) runs the profile a build gets.
- `NO_BUILD_ON_A_MAC` stays until the macOS lines of C10 say `passed` with this profile. The results from the profile before it do not count, so those lines were set back to `not run yet`.

## Consequences

- A build on a Mac can list the names in `<foundry>`, `worktrees/`, `clones/` and `sessions/`, and not what is in them.
- A UUID adds about four rules for each of its letters, 144 in all. `build_works_in_folders_named_by_uuids` fails when a commit between such names takes 10 seconds or more. Nobody has run it yet.
- The patterns rest on how Codex reads a class. A version that reads it in another way fails the contract tests of C10.
- The Linux profile does not change.

## Code

- `crates/foundryd/src/sessions/codex.rs`: `closed_beside_the_granted`, `beside`, `cannot_close_beside`, `PATTERN_LETTERS`, `build_files`
- `crates/foundryd/src/codex_models.rs`: `NO_BUILD_ON_A_MAC`
