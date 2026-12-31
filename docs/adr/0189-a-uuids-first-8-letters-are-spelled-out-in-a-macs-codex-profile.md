# 189. A UUID's first 8 letters are spelled out in a Mac's Codex profile

Status: accepted, 2026-12-31. Amends [ADR 0182](0182-a-mac-codex-build-closes-what-is-beside-each-grant-with-patterns.md): its patterns no longer spell out the whole of a granted UUID.

## Context

ADR 0182 closes what is beside each grant with patterns, about four rules for each letter of a granted name. Foundry names a session, a clone, a project's folder and a worktree by a UUID of 36 letters each, so a build's profile held about 800 `deny` entries.

The C10 tests that need no key were run on a Mac on 2026-12-31, at `b7525d839`, with Codex 0.180.0 and macOS 27.3.1. Nine of ten passed. `build_works_in_folders_named_by_uuids` failed, and macOS gave two errors:

- `Argument list too long (os error 7)`, with the folders in Cargo's `target/tmp`.
- `sandbox-exec: too many levels of backtracking`, with the folders in a short path.

So no build could start a command in the folders Foundry really makes.

The same day a script made the rules with fewer letters of each UUID and ran them through `codex sandbox`, for a session, a clone and a worktree in its project's folder, with `<foundry>` at a path of 38 letters:

| Letters spelled out | Result |
|---|---|
| 8, 9 and 10 | `cd`, `git add` and `git commit` worked, in about a second |
| 11 | no command starts: `too many levels of backtracking` |
| all 36 | no command starts, with `<foundry>` at each length tried from 30 to 110 letters |

With 8 letters a path of 110 letters worked too. That profile held 323 `deny` entries. Neighbours that differ in letter 1, 2, 5 or 8 were refused, and so were `<session>.curl`, `<session>2`, `secrets.json`, `accounts/`, `git-askpass2` and `~/.codex/auth.json`. Only a neighbour with the same first 8 letters could be read.

## Decision

- For a granted name that is a UUID, or a UUID with an ending such as `.git`, the patterns for each letter stop after the 8th. The pattern that closes the whole name with something after it, `<name>?*`, stays. Every other name gets the patterns of ADR 0182.
- The starts of a UUID that are closed as they are, from its first letter to its first 8, have no second entry with `/**` after it. Each is a path and not a pattern, and a `deny` on a path closes what is under it. This keeps the profile of a build that also reads the skills' folder under the bound below.
- **What this opens:** a name with the same first 8 letters as a granted UUID and a difference after them. The patterns do not close it.
- A start on macOS stops with a reason when a folder on the way to a grant already holds such an entry. The reason names the folder and not the entry. An entry that begins with a whole granted name does not stop it: it is granted, or `<name>?*` closes it, as it does the files Foundry keeps beside a session's folder. A folder that does not exist yet stops nothing. One that cannot be listed stops the start, because what it holds is not known.
- A unit test holds the profile of a build named by UUIDs to at most 340 `deny` entries.
- The machine's own check (AP6) names its session's folder, clone, project's folder and worktree by UUIDs. With short names it would pass on a Mac that cannot start a real build. The names are fixed, but for the session's folder, which starts with the process's number and is removed after the check.
- The check's folders are deeper than a build's: they are in `codex-models/build-check` in Foundry's folder. With `clones`, `worktrees` and `messages` there, its profile had 411 `deny` entries, over the 340 a build is held to, so it could fail on a Mac that runs a build. They are now `c`, `w` and `m`. A unit test holds the check's profile to at least a build's count and at most 340.
- The look for a neighbour has the time limit of the listing on Linux. A folder that is not listed in time, or cannot be listed, holds the start, which is tried again. A neighbour that is there refuses it.

## Consequences

- Foundry's ids are random. Two share their first 8 letters about once in 4 billion pairs, and the start refuses one that is there. An entry made after the start, with the same 8 letters, can be read by the build: that is the risk that remains.
- With `codex` in a long path under `~/.codex`, such as `~/.codex/packages/standalone/releases/<version>/bin`, no command starts even with 4 letters of each UUID, because the names on the way add patterns of their own. `~/.codex/bin` works. This is a known limit and is not solved here. The machine's check will report that such a Mac cannot run a build once `NO_BUILD_ON_A_MAC` is removed. Until then every Mac reports that fixed reason, and no build check runs on one.
- The profile changed, so every macOS line of C10 is owed again (#2569). The entries without `/**` were not in the profile the script ran.
- `NO_BUILD_ON_A_MAC` stays, and the Linux profile does not change.

## Code

- `crates/foundryd/src/sessions/codex.rs`: `beside`, `spelled_start`, `LETTERS_SPELLED`, `no_neighbour_is_open`, `closed_with_no_open_neighbour`, `closed_beside_the_granted`, `build_files`, `build_check`, `CheckPlaces`
- `crates/foundryd/tests/codex_contract.rs`: `build_works_in_folders_named_by_uuids`
