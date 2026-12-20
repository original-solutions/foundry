# 132. The workspaces fixture imports its remotes, and the product keeps its own git work on macOS

Status: accepted, 2026-12-20

## Context

`workspaces::tests` (`crates/foundryd/src/workspaces/tests.rs`) ran about 3.3 times slower on `macos-check` than on Linux (#1905). Its total seconds, the sum of the group's nextest per-test times in the job log:

| Run | Commit | Platform | Tests | Seconds |
|---|---|---|---|---|
| 49793165201 | `main`, 16 Dec | macOS | 345 | 368.3 |
| 49906257911 | `main`, 16 Dec | macOS | 345 | 168.0 |
| 50564268618 | `main`, 20 Dec | macOS | 352 | 232.2 |
| 50564268618 | `main`, 20 Dec | Linux | 352 | 69.9 |
| 50578222226, attempt 1 | `30e08e878`, this change | macOS | 352 | 188.4 |
| 50578222226, attempt 2 (`macos-check` re-run) | `30e08e878`, this change | macOS | 352 | 135.3 |
| 50578222226, attempt 1 | `30e08e878`, this change | Linux | 352 | 54.0 |

`macos-check` passed on both attempts of run 50578222226 (2437 tests run, 2437 passed), and every other `check` job of attempt 1 passed. The commits after `30e08e878` add this record and change no code.

### How it was measured, on macOS

A temporary workflow, `.github/workflows/profile-1905.yml`, was added in `cd24dfb61` and removed in `30e08e878`. It ran on one macos-15 runner and one ubuntu-latest runner, before this change (run 50573452284) and after it (run 50576658759). It ran:

- a process-start bench;
- the `workspaces::` tests in three modes: default, with `core.fsync=none`, and serial;
- each test below alone, three times: plain, under `GIT_TRACE2_EVENT`, and with `core.fsync=none`.

Each trace was summed per test into top-level and nested git processes, git's own seconds, and the commands that cost most.

### Process start is the platform cost

| Command | macOS | Linux |
|---|---|---|
| `/usr/bin/true` | 4.9 ms | 0.42 ms |
| `sh -c true` | 13.4 ms | 0.50 ms |
| `git --version` | 11.9 ms | 0.82 ms |
| `git init --bare` | 20.3 ms | 2.5 ms |
| `git commit --allow-empty` | 25.4 ms | 4.0 ms |
| `git clone`, local | 48.3 ms | 9.9 ms |
| `git push`, one commit | 91.9 ms | 18.3 ms |
| `git fetch`, new repo | 96.5 ms | 19.9 ms |
| `git worktree add` and `remove` | 47.9 ms | 8.4 ms |

`macos-check` runs the group on 3 CPUs beside about 1,400 other tests, so a test's CI time is often 4 to 6 times its time alone. The `workspaces::` tests, serial and alone, took 199.3 s on macOS and 61.7 s on Linux before this change. They took 151.3 s and 51.4 s after it, on a macOS runner that was slower on every bench line (`git push` 124.8 ms, `git clone` 73.7 ms).

File-system work is not a cause. With `core.fsync=none`, each test below took about the time it took without it, alone on macOS: for example 3.74 s against 3.71 s, 2.82 s against 2.68 s, and 0.14 s against 0.17 s. The store's `PRAGMA fullfsync` was already ruled out in #1905.

### Where each test's macOS time goes

- **CI** is run 50564268618, macOS seconds then Linux seconds.
- **Alone** is one run on the profile runners, before this change and after it.
- **git** is top-level and nested git processes, from trace2.
- **git s** is git's own seconds on macOS, summed over every process.

The 10 slowest on macOS. The run's 8th slowest test is in `workspaces::pr::tests`, outside this group:

| Test | CI | Alone, macOS | Alone, Linux | git | git s | Sleeps, polling, other |
|---|---|---|---|---|---|---|
| `a_fetch_that_hangs_fails_in_time_and_frees_the_project` | 5.73 / 5.18 | 5.76 → 5.53 | 5.14 → 5.14 | 27/28 → 23/21 | 0.84 → 0.33 | Its 5 s `within` limit, against a remote that sleeps 23.65 s. 2 `submodule foreach`: 0.33 s → 0.18 s |
| `tidy_workspaces::a_busy_session_or_a_shell_keeps_a_merged_workspace_and_restarts_its_quiet` | 4.52 / 1.32 | 3.74 → 2.31 | 0.96 → 0.77 | 199/196 → 175/154 | 4.16 → 2.32 | No sleeps; `FakeClock` moves time. 6 fixtures. Pushes 12 (0.90 s) → 6 (0.33 s). 10 `submodule foreach`: 0.90 s → 0.65 s |
| `fetch_ahead::a_background_round_runs_no_more_than_its_bound_of_fetches_at_once` | 3.50 / 1.05 | 2.82 → 1.77 | 1.01 → 0.85 | 119/140 → 91/91 | 3.19 → 1.59 | One fixed 500 ms wait, the check that no more than the bound start. Polls every 20 ms. 7 projects, whose pushes went from 7 (0.47 s) to 0 |
| `tidy_workspaces::a_merged_workspace_holding_an_ignored_file_no_tool_makes_again_is_kept` | 3.03 / 0.83 | 2.40 → 1.70 | 0.64 → 0.54 | 159/126 → 147/105 | 2.60 → 1.57 | No sleeps. Pushes 6 → 3. 9 `submodule foreach`: 0.76 s → 0.60 s |
| `bounded_children::a_gh_call_stopped_at_its_limit_leaves_the_pr_unknown_and_takes_its_grandchild` | 2.49 / 2.12 | 2.35 → 2.27 | 2.10 → 2.09 | 19/20 → 15/13 | 0.48 → 0.22 | Its 2 s gh limit |
| `tidy_workspaces::a_workspace_that_moved_on_from_its_merged_pull_request_is_kept` | 2.36 / 0.75 | 1.65 → 1.23 | 0.43 → 0.36 | 94/104 → 82/83 | 2.22 → 1.35 | No sleeps. Pushes 9 → 6. 3 `submodule foreach`: 0.29 s |
| `bounded_children::a_git_call_stopped_at_its_limit_takes_the_grandchild_it_started` | 2.04 / 2.03 | 2.04 → 2.04 | 2.03 → 2.03 | 0/0 → 0/0 | 0 | Its 2 s limit, on a fake git. No project |
| `the_token_fetch_reads_nothing_planted_in_the_fetch_repo_and_leaves_none` | 1.97 / 0.65 | 1.24 → 0.89 | 0.37 → 0.27 | 68/103 → 52/72 | 2.04 → 1.11 | No sleeps. Pushes 6 → 1. 10 fetches |
| `a_commit_on_the_branch_shows_only_its_own_change` | 1.88 / 0.26 | 0.31 → 0.24 | 0.11 → 0.08 | 27/16 → 23/9 | 0.36 → 0.16 | No sleeps. 1.88 s in CI against 0.31 s alone, which is contention |
| `a_commit_on_a_detached_head_is_unpushed_work` | 1.87 / 0.09 | 0.35 → 0.26 | 0.11 → 0.09 | 19/22 → 15/15 | 0.40 → 0.21 | No sleeps. 1.87 s in CI against 0.35 s alone, which is contention |

Five from the 0.5–1 s band:

| Test | CI | Alone, macOS | Alone, Linux | git | git s | Sleeps, polling, other |
|---|---|---|---|---|---|---|
| `a_commit_that_is_not_a_full_object_id_is_refused_before_git_runs` | 0.79 / 0.05 | 0.14 → 0.05 | 0.05 → 0.03 | 7/8 → 3/1 | 0.23 → 0.02 | None. Its whole cost was the fixture |
| `a_create_that_cannot_record_its_workspace_leaves_no_branch_behind` | 0.97 / 0.09 | 0.40 → 0.21 | 0.10 → 0.08 | 24/16 → 20/9 | 0.41 → 0.19 | None. 6 `worktree` calls |
| `a_config_that_cannot_be_read_is_a_failed_setup` | 0.94 / 0.09 | 0.30 → 0.16 | 0.08 → 0.06 | 11/14 → 7/7 | 0.38 → 0.11 | None |
| `a_second_workspace_of_a_project_reuses_its_clone_and_fetches` | 0.71 / 0.10 | 0.47 → 0.21 | 0.12 → 0.08 | 21/27 → 13/14 | 0.73 → 0.19 | None. 2 pushes → 0 |
| `an_awkward_name_becomes_a_branch_and_its_worktree_is_made` | 0.75 / 0.14 | 0.52 → 0.24 | 0.13 → 0.09 | 30/17 → 26/10 | 0.45 → 0.17 | None. 7 `worktree` calls |

Over all 352 `workspaces::tests`, counted with `GIT_TRACE2_EVENT` on Linux, the group started 16,168 git processes before this change and 11,652 after it (−28%). Nested processes went from 8,146 to 5,273.

### The cause in the tests

`Setup::project` built each remote with 7 top-level and 8 nested git processes: `init --bare`, `clone`, `config` twice, `add`, `commit` and `push`. The `push` starts `receive-pack`, `pack-objects`, `unpack-objects` and `maintenance`. That came to about 0.14 s per project on macOS alone. `Remote::push` repeated `checkout`, `add`, `commit` and `push` in the source clone for every later change, although only 3 tests read that clone.

## Decision

The fixture fixes the cause in the tests:

| Cause | Fix in `crates/foundryd/src/workspaces/tests.rs` |
|---|---|
| `Setup::project` cloned each remote and pushed a first commit: 15 git processes | `Setup::project` runs `git init --bare` and one `git fast-import` (`import`), which writes the first commit into `remote.git`: 2 processes |
| `Remote::push` committed and pushed from the source clone for every change | While no test has read the source clone, `Remote::push` imports the change on top of the last commit with one `git fast-import`. A non-fast-forward fails it, as it fails a push |
| Every test paid for a source clone that 3 tests read | `Remote::src` clones on its first read, at the last imported branch and commit (`git clone -b`). From then on `push` commits and pushes from that clone, as before |

No test, assertion, limit or timeout changes, and nor does the set of tests `macos-check` selects.

The rest stays, because it is not the tests' doing:

- **Process start on the runner.** That is the platform.
- **Limit-bound tests.** The 5 s fetch limit, the two 2 s limits and the 500 ms bound check take the same time on both platforms. Shortening them would loosen what they check.
- **The product's own git work.**
  - `refuse_dirty` runs `git submodule foreach --recursive`, a shell script that costs 65–100 ms per call on macOS. It runs for every real workspace it archives, and a gitlink can exist without a `.gitmodules`, so it is not needless.
  - Git starts `maintenance run --auto` after the product's fetches: 707 times over the group after this change. Turning it off would take a process-wide environment change, which is an `unsafe` `set_var` in the daemon, for work a real clone needs.

  The product code is unchanged.

## Code

- `crates/foundryd/src/workspaces/tests.rs`: `Remote`, `SourceHead`, `import`, `Setup`
- `crates/foundryd/src/workspaces/archive.rs`: `refuse_dirty`
