# 133. The review tests start few processes and wait on a jumping clock, and the round keeps its own git work on macOS

Status: accepted, 2026-12-20

## Context

The `foundryd review` command's tests (`mod tests` in `crates/foundryd/src/workspaces/review.rs`, run as `review::tests`) ran about 2.9 times slower on `macos-check` than on Linux (#1906). Their total seconds, the sum of the `PASS [ Ns ]` times of every `foundryd::bin/foundryd review::tests::` line (131 tests) in a job's log. The macOS figure is from the `macos-check` job, and the Linux figure from the eight `test (1..8)` jobs of the same run:

| Run | Commit | macOS | Linux |
|---|---|---|---|
| 49793165201 | `main`, 16 Dec | 207.2 | 65.1 |
| 49906257911 | `main`, 16 Dec | 177.6 | 67.8 |
| 50564268618 | `main`, 20 Dec | 189.8 | 66.6 |
| 50577640376, attempt 1 | `b7ba4d62a`, this change | 134.1 | 37.3 |
| 50577640376, attempt 2 (`macos-check` re-run) | `b7ba4d62a`, this change | 128.0 | |
| 50577640376, attempt 3 (the whole run re-run) | `b7ba4d62a`, this change | 133.3 | 38.2 |

On macOS the group fell from 191.5 s on average to 131.8 s over the three attempts. On Linux it fell from 66.5 s to 37.8 s. Every job of run 50577640376 passed on attempts 1 and 3, and `macos-check` passed on all three attempts, with no failed, flaky or retried `review::tests::` test. The commits after `b7ba4d62a` add this record and merge `main`, which touched neither `review.rs` nor `.github/workflows/check.yml`, so the code under test is the same.

### How it was measured, on macOS

Temporary commit `53bdd5421` timed, inside the tests, each process a review test starts and each fixture it builds, and ran the group alone on `macos-check` (run 50574324652). Commit `036c06d07` reverted it.

Run alone, the group summed to 194.6 s (66.5 s of wall time). Inside the full macOS selection it summed to 190.1 s. The rest of the suite is not the cause.

### Process start is the platform cost

A review test runs no model and no network. Its time goes to the processes it starts: the `git` that builds its fixture repositories, the round's own `git` calls, and the `python3` stub that stands in for review-gate. Under the test run's load on the macos-15 arm64 runner:

| Process | macOS | Linux |
|---|---|---|
| a fixture (`git init` and 7 git commands) | 177 ms | 21 ms |
| test-side `git init` | 29 ms | 3.1 ms |
| test-side `git commit` | 32 ms | 4.3 ms |
| a round's `git` call | ~39 ms | ~10.5 ms |
| a round's `git fetch` | 104 ms | 17 ms |
| a stub `pr-state` call | 107 ms | 46 ms |
| a stub `review` call | 205 ms | 142 ms |
| a stub `post` call | 180 ms | 133 ms |

With nothing else running, a `sh` start on the runner cost 4.0 ms, `git rev-parse` 6.5 ms and `git init` 22 ms.

Over the group, before this change:

- **Fixtures.** 252 fixtures, each a `git init` and 7 git commands: 44.7 s on macOS.
- **Stub calls.** Each started 6 to 11 processes: an `ls | grep` to count earlier calls, `env | grep | sort` to record the git environment, `git remote get-url`, a `touch` per marker and a `$(cat …)` subshell per canned word. 366 `pr-state` calls (39.1 s), 154 `review` calls (31.6 s) and 67 `post` calls (12.1 s).
- **Test-side git.** About 42 s.
- **The round's own git.** 1241 calls, about 51 s.

### Where each test's macOS time goes

CI is run 50564268618, macOS seconds then Linux seconds. The breakdown is from the timing run, the group alone.

| Test | CI | Where the macOS time goes | Head, 50577640376 attempt 1 |
|---|---|---|---|
| `a_review_that_fails_keeps_its_code_when_no_saved_round_on_the_head_can_be_its_result` | 17.18 / 4.03 | 17.5 s: 24 rounds. 24 fixtures 4.07 s, the round's git 132 calls 5.49 s, the stub 72 calls 6.73 s. A round costs 548 ms in Whole mode, 296 ms in Prepare, 166 ms in Review and 84 ms in Post | 11.3 |
| `the_limit_counts_the_whole_round_not_each_program` | 12.27 / 12.20 | 12.4 s: 11.94 s of stub programs sleeping in real time, so that the round's real clock passes its limit | 0.48 |
| `post_keeps_its_time_after_the_programs_before_it` | 12.13 / 11.18 | 12.0 s: the `review` stub sleeps 6.16 s and the `post` stub 5.13 s, in real time | 1.53 |
| `a_saved_round_on_the_head_with_no_status_or_score_word_posts_nothing_and_is_seven` | 5.58 / 1.32 | 7.7 s: 8 fixtures 2.43 s, the round's git 2.06 s, the stub 2.35 s | 3.94 |
| `a_stored_head_the_clean_repo_lacks_is_fetched_from_the_clone_by_a_second_fetch` | 5.52 / 0.99 | 4.7 s: 6 fixtures 0.80 s, 55 test-side git calls 0.88 s, the rest the round's fetches (104 ms a fetch) and clean-worktree setup | 4.55 |
| `a_review_that_fails_while_another_round_is_saved_on_the_head_is_that_round` | 4.66 / 0.95 | 4.6 s: 6 fixtures 1.27 s, the round's git 1.20 s, the stub 1.79 s | 3.36 |
| `a_whole_round_on_any_other_step_one_read_runs_the_review_as_before` | 4.62 / 0.82 | 3.4 s: 6 fixtures 0.56 s, the round's git 0.99 s, the stub 1.59 s | 3.01 |
| `a_failed_read_before_post_posts_nothing_and_is_a_lost_round` | 4.23 / 0.70 | 3.7 s: 6 fixtures 0.75 s, the round's git 1.28 s, the stub 1.52 s | 2.97 |
| `each_failing_program_exits_with_its_own_code` | 4.07 / 0.91 | 4.7 s: 8 fixtures 1.58 s, 19 stub calls 1.52 s | 2.98 |
| `prepare_failures_write_the_result_the_whole_round_writes` | 3.35 / 0.86 | 3.9 s: 10 fixtures 1.56 s, the stub 0.84 s | 3.14 |
| `a_round_killed_by_any_signal_takes_its_running_program_down_with_it` | 3.23 / 1.74 | 3.3 s: 4 fixtures 0.46 s. The round runs as a child copy of the test binary, so a real signal kills a real process, four times at 678 ms a start (2.7 s) | 3.31 |
| `review_maps_the_verdict_to_a_code` | 3.13 / 0.69 | 3.3 s: 5 fixtures 0.48 s, the stub 0.71 s | 2.54 |

## Decision

The tests fix the causes that are theirs, in `mod tests` of `crates/foundryd/src/workspaces/review.rs`:

| Cause | Fix | Commit |
|---|---|---|
| The two 12 s tests waited out real time with sleeping stubs | They use the jumping test clock the other round time tests use: a stub program's sleep jumps the round's clock while that program runs | `a5739dc2b` |
| A stub call started 6 to 11 processes | The stub (`STUB`) counts its calls with a shell loop, reads canned words with `read`, writes markers with `: >`, and records the git environment and `origin` only for the two tests that set `record-gitenv` and `record-origin`. It starts its shell and, when a test asks for a diff, `git` | `fc85fd824` |
| The faster stub exposed a race: a clock jump could land before the round read its start time | Each stub call marks its end with an `EXIT` trap, and `Jumps` jumps once a call has run `JUMP_AFTER` (50 ms) or has ended | `fc85fd824` |
| Every `fixture()` ran a `git init` and 7 git commands | Each test process builds the plain fixture once (`PLAIN`) and copies its files (`copy_tree`) for each further fixture. The 11 tests' own `fixture_with` calls, which build their own history, are built fresh | `b7ba4d62a` |

No test is deleted, ignored or skipped by `cfg!`, no assertion is loosened, no limit is raised, and the set of tests `macos-check` selects is unchanged.

The rest stays, because it is not the tests' doing:

- **Process start on the runner.** That is the platform.
- **The round's own git calls.** `rev-parse --verify`, `branch --force`, `diff --name-only`, `cat-file`, `merge-base`, `fetch` and `worktree add` are each a range or safety check the round needs, so none is needless product work. They are most of what remains of the slowest test and of the second-fetch test. The product code is unchanged.
- **The signal test's child starts.** The test kills a real round process, which is the behaviour it proves.
- **The 300 ms wait in `review_pid`.** It covers a race the test cannot observe: the round reports its child's pid.

## Code

- `crates/foundryd/src/workspaces/review.rs`: `STUB`, `Fixture`, `fixture_with`, `copy_tree`, `PLAIN`, `Jumps`, `JUMP_AFTER`, `review_pid`
