# 219. CI on main tests only the newest commit, and pull requests walk first parents for a passing base

Status: accepted, 2027-01-02

## Context

Every push to `main` previously got its own concurrency group (`check-refs/heads/main-<sha>`) and ran `check.yml` to completion. When merges landed every 15 to 30 minutes, runs on `main` piled up in front of pull requests and queue candidates. At the same time, `changes` only inspected the single commit a pull request or queue candidate was built on, and fell back to running every suite whenever that commit had pending, cancelled, missing, or absent checks (or was `main`'s tip with unfinished checks). As a result, an untested commit on `main` forced every pull request built on top of it to run every suite regardless of which files changed.

## Decision

- **Share one `main` concurrency group with `cancel-in-progress: false` for non-release pushes.** Non-release pushes to `refs/heads/main` use `check-refs/heads/main` with `cancel-in-progress` set to `false` (`github.event_name == 'pull_request'`). A running `main` check is never cancelled by a later push, while GitHub replaces any older pending run so only the newest waiting commit keeps its place.
- **Keep independent groups for `chore(release): ` commits, pull requests, and queue candidates.** Commits on `main` whose message starts with `chore(release): ` keep their own `check-<ref>-<sha>` group, so a later push does not replace their pending run. This only matters for a release commit that lands on `main` without `[skip ci]`, or that is tagged directly: a version bump merged with `[skip ci]` starts no run. The group does not protect the commit a release is normally based on. `.github/scripts/release.py` requires a green `check.yml` push run on that base, which is normally the newest green ordinary commit on `main`. An ordinary commit whose pending run is replaced by a later push has no green run of its own, and ships through the next green commit on `main` after it. Pull requests keep `check-<pr_number>` with `cancel-in-progress: true`, and `foundry-queue/**` pushes keep `check-<ref>-<sha>` with `cancel-in-progress: false`.
- **Walk up to 20 first-parent commits to find the newest passing base.** Starting from `built_on` (the merge base of a pull request or the parent of a queue candidate), `changes` walks first parents (`^1`) for at most 20 commits (including `built_on`):
  - If every name in `CHECKS` succeeded and nothing is pending, stop and diff `compare_base...head`.
  - If any check concluded as something other than `success` or `cancelled` (such as `failure` or `timed_out`), run every suite.
  - If checks are pending, cancelled, missing, or none ran, continue to the first parent.
  - If checks cannot be read, no parent exists, or 20 commits are exhausted, run every suite.
- **Include untested commits' paths in the diff.** Diffing from the newest fully passing commit to `head` ensures that paths changed by skipped or unfinished commits on `main` are included alongside the pull request's own changes.

## Consequences

- `main` no longer accumulates a backlog of queued CI runs during bursts of merges, while preserving the cargo cache saved by completed `main` runs.
- A red run on `main` can cover several merges between the previous tested commit and the newest one while the merge queue continues progressing.
- Pull requests and queue candidates built on untested commits still narrow their suites by path, at the trade-off of also running suites touched by the intervening untested commits.

## Code

- `.github/workflows/check.yml`: `cancel-in-progress`, `id: flags`
- `crates/foundryd/src/factory/config.rs`: `mod newest_passing_base_commit`
