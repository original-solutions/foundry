# Time to full green

`perf/ci-timing.mjs` answers two questions about a change to `.github/workflows/check.yml`:

1. Do all the required checks pass in under 300 seconds, counted from when the run was created?
2. Did the same tests still run?

It reads files you saved earlier. It makes no network calls, reads no token and writes nothing.

```bash
node perf/ci-timing.mjs --base DIR --candidate DIR [--config FILE] [--json]
```

| Exit status | Meaning |
|---|---|
| 0 | Goal met: at least one candidate run is full and green on its first attempt, and every such run took under 300 seconds and matches the base |
| 1 | Goal missed, or unverified |
| 2 | Wrong options, or evidence it cannot read |

The required names come from `factory.required_checks` in the `.dw/config.yml` saved with each run. A run saved without it uses the file `--config` names, or else the checkout's file, and the report says which. `--config` never replaces a saved file: when every run has its own, the report says the option was not used.

Run its tests with `node --test perf/ci-timing.test.mjs`. They need no network. CI does not run them.

## Collect the evidence

You need `gh`, signed in with read access to the repo, and `jq`. Save the files outside the repo, as the example does. Logs are untrusted text and can hold private details, so never commit them.

```bash
collect() {
  repo=$1 out=$2/$3 run=$3
  [ -n "$run" ] || { echo "collect needs a run id" >&2; return 1; }
  save() {
    file=$out/$1
    shift
    if gh api "$@" > "$file.tmp"; then mv -f "$file.tmp" "$file"; else rm -f "$file.tmp"; return 1; fi
  }
  mkdir -p "$out/logs"
  save run.json "repos/$repo/actions/runs/$run" || {
    rmdir "$out/logs" "$out" 2> /dev/null
    echo "run $run was not collected: GitHub did not send it" >&2
    return 1
  }
  sha=$(jq -r .head_sha "$out/run.json")
  save check.yml -H 'Accept: application/vnd.github.raw' \
    "repos/$repo/contents/.github/workflows/check.yml?ref=$sha"
  save config.yml -H 'Accept: application/vnd.github.raw' \
    "repos/$repo/contents/.dw/config.yml?ref=$sha"
  for n in $(seq "$(jq .run_attempt "$out/run.json")"); do
    save "attempt-$n.json" "repos/$repo/actions/runs/$run/attempts/$n"
    save "attempt-$n-jobs.json" "repos/$repo/actions/runs/$run/attempts/$n/jobs?per_page=100"
  done
  for job in $(jq -r '.jobs[] | select(.status == "completed") | .id' "$out/attempt-1-jobs.json"); do
    save "logs/$job.log" --allow-escape-sequences "repos/$repo/actions/jobs/$job/logs"
  done
  return 0
}

evidence=$(mktemp -d)
collect original-solutions/foundry "$evidence/base" 53241759739
collect original-solutions/foundry "$evidence/candidate" 53241690478
node perf/ci-timing.mjs --base "$evidence/base" --candidate "$evidence/candidate"
```

If GitHub does not send the run itself, `collect` says so and returns 1. Collect the run again, because the command cannot know it is missing. Any other file GitHub does not send is left out, so the report calls it unavailable rather than reading the error as evidence. Collecting a run again never removes what its folder already holds: a file GitHub does not send the second time stays as it was first saved.

To find run ids, including the cancelled and failed ones:

```bash
gh run list --repo original-solutions/foundry --workflow check.yml --limit 50 \
  --json databaseId,event,headBranch,status,conclusion,attempt,createdAt
```

Collect every run in the period you are judging, not only the good ones. The command cannot know about a run you left out.

Each side is a folder with one folder per run, named by run id:

| File | Holds |
|---|---|
| `run.json` | The run as it is now |
| `check.yml` | The workflow at the run's revision. Without it the command uses the checkout's copy and says so |
| `config.yml` | `.dw/config.yml` at the run's revision, which names its required checks |
| `attempt-N.json`, `attempt-N-jobs.json` | Attempt N and its jobs |
| `logs/<job id>.log` | The log of each job of attempt 1 |
| `results.json` | The names of the vitest tests, described below. Without them the run cannot meet the goal |

## What it reports

**Runs that count.** A run counts only when its first attempt is its only attempt, every required check appears once with the same run, attempt and revision, and every one passed. All other runs are listed as `failed`, `cancelled`, `pending`, `rerun` or `missing data`, with the reason and no time. A green job with a failed step counts as `failed`, whether the job's step records or its log show the failure. For a rerun, each earlier attempt is shown as `inspected` or `unavailable`. An attempt whose saved file is an error, or belongs to another run or attempt, is `unavailable`.

**Time.** All times are in seconds.

| Figure | Measured |
|---|---|
| wall | From run creation to the end of the last required check, queueing included |
| initial wait | From run creation to the start of the first job |
| waited, for each job | From the end of its last prerequisite (`needs`) to its start |
| ran, for each job | From its start to its end |
| runner time | The sum of every required job's run time |
| test-build path | `changes`, then `test-build` (the part that ended last, when it is split), then the `test` partition that ended last, with the wait before each |
| last required | The check that ended last, and how long after that path it ended |

The summary lines give the sample size, the median, the nearest-rank p90 and the share strictly under 300 seconds. Pull request, queue and main runs are never pooled.

**Work.** The `changes` job turns suites off when no changed path can break them, and those jobs then pass in seconds.

| Class | Meaning |
|---|---|
| `full` | Every suite ran |
| `path-selected` | Some suites were turned off, as the `changes` log says |
| `no-op` | Every suite was turned off |
| `unconfirmed` | The steps that ran and the `changes` log disagree, or one is missing |

Only `full` runs can meet the goal.

**Tests.** A candidate's tests are compared with every test the base runs ran.

| Suite | Compared by |
|---|---|
| nextest: Linux, Linux `release-cfg`, macOS | Platform, Cargo profile, nextest profile, binary and test name. The partitions must all be there and agree on the total. The number of partitions may differ from the base |
| Playwright: main and fresh configs | Platform, project, file and title |
| Doctests | Platform, file, item and kind, such as `compile fail`, from the log. The line number is left out, so a doctest that moved still matches. When one item has several, they are numbered in line order |
| vitest | Platform, and the names in `results.json` on both sides, because its log only gives a count. With counts alone the suite is `counts only` and the run is `unverified` |
| `cargo fmt`, `clippy`, `check` and `build`, `tsc`, `eslint` | No tests to name. The command checks that the same steps passed and that the same commands are in the log, each on the same platform |

A job may be split into parts named `lint (1)`, `lint (2)` and so on, as `test` is. When the two sides split a job differently, its parts are compared together: every step, command and test of the base must be in one of them, on the same platform. A `--shard` or `--partition` option is not a change. The parts that run one Playwright, vitest or doctest suite must all be on one platform, because the command does not record which test ran where. The platform is that of the job whose log shows the suite's results, so a suite that only `results.json` names is `unverified`.

`test`, `release-cfg` and `macos-check` may keep their lint or build steps in one part and their tests in another. Only the parts that run nextest count as partitions, in the order of their numbers, and a single one of `release-cfg` or `macos-check` needs no `--partition`. `test-build` may be split when exactly one of its parts builds the nextest archive. With two archives the command cannot tell which partition ran which, so the run is unverified.

New tests are accepted. These make a run `unverified`, even when the totals match:

- a base test did not run, or a test ran twice
- a suite has no test names on one of the sides
- no log shows the results of a Playwright, vitest or doctest suite, even when `results.json` names its tests
- the names in `results.json`, run or ignored, disagree with the log
- a check the base required is no longer required
- a nextest selection changed: its filter, packages, `RUSTFLAGS` or a variable the filter uses
- a Playwright selection changed: the step's command, the `e2e` script npm prints, or a `FOUNDRY_` or `PLAYWRIGHT_` variable set on the step. A different number of workers is not a change
- the e2e log does not show the `playwright test` command
- a log on either side does not show the `cargo` or `npm run` command behind a passed step, or the script `npm run` started
- a base run's log is missing for a job whose commands are compared
- a log is missing, cut short or does not add up, in the candidate or in any base run. The report names the base run, so you can collect it again or leave it out
- a required job has a name no base run has, such as a new `lint-docs`
- there are fewer ignored tests than in the base
- a browser test that passed is now marked as expected to fail
- a work step or command from the base is gone. The commit an action is pinned to is not compared, and `taiki-e/install-action` counts as setup, as does everything a local action such as `./.github/actions/setup` runs

### Supply test names

The log of `vitest` holds no names, so a run needs these to be `met`. They add names to the log's count and do not replace the log. Put a `results.json` in the run's folder on both sides:

```json
{
  "run_id": 53241690478,
  "run_attempt": 1,
  "head_sha": "9733fdf71dace1bee85cf4a9d16e565a589a8e77",
  "suites": {
    "vitest": { "complete": true, "selection": "vitest run", "executed": ["a.test.ts › adds"], "ignored": [] }
  }
}
```

`executed` lists the tests that ran and passed, and `ignored` lists the ones the log counts as skipped or ignored. A suite's key is the name the report prints, such as `playwright fresh`.

`selection` is required and says what was asked to run. It is compared as text with the base's `results.json`, so write it the same way on both sides. This also holds for a suite whose log already names its tests: a different `selection`, or one given on only one side, makes the run `unverified`.

## Example

No change to make CI faster has been measured yet, so this compares two ordinary full runs. The base is main at `db1fefc32`, and the candidate is a pull request. It shows what a comparison looks like, not an improvement.

| | Base, run 53241759739 | Candidate, run 53241690478 |
|---|---|---|
| Wall | 1,502 s | 1,639 s |
| Initial wait | 2 s | 3 s |
| Runner time | 5,328 s | 5,759 s |
| Test-build path ends | 733 s | 754 s |
| Last required check | `macos-check` | `e2e` |
| nextest Linux | 22,603 ran | 22,681 ran, 2 base tests did not run |
| nextest Linux `release-cfg` | 409 ran | 411 ran, verified |
| nextest macOS | 4,174 ran | 4,198 ran, verified |
| Playwright main | 295 ran | 296 ran, verified |
| Playwright fresh | 7 ran | 7 ran, verified |
| vitest | 8,604 ran | 8,604 ran, counts only, so parity is unproven |
| Doctests | 4 ran | 4 ran, verified |

The result is `missed`. The Linux total went up by 78, yet two base tests are gone, which a comparison of totals would hide. A reviewer then checks whether the pull request renamed or removed them on purpose.

The run that prompted this command, 53223668922, measures 1,928 seconds: 256 waiting for the first runner, and `macos-check` last.

## Limitations

- **It proves no exit status.** A green step shows that its shell exited 0. It does not show that a wrapper passed on the exit status of the command inside it. The command looks for failures in the logs, and `required_check_failures` in `crates/foundryd/src/factory/config.rs` rejects `continue-on-error`, but a failure that prints nothing recognisable stays hidden.
- **CI does not write `results.json` yet.** Until something supplies the names of the vitest tests, a fast run is `unverified`, not `met`.
- **Ignored nextest tests are only counted.** Swapping one ignored contract test for another goes unseen unless `results.json` names them. For the `release-cfg` and macOS runs, the log mixes ignored tests with tests the filter left out, so they are not counted either.
- **Both Playwright suites share one selection.** One npm script runs both configs, so a change to the script flags both. An edit inside a config file is seen only through the tests that ran.
- **A test deleted or renamed on purpose is flagged.** Use base runs close to the candidate's merge base to keep that list short. A renamed step or command is flagged too, and so is a new required job until a base run has it.
- **The platform comes from the runner's labels.** A custom label with no `ubuntu`, `linux` or `macos` in it makes the run `unverified`.
- **It relies on today's log formats** of nextest, Playwright, vitest and `cargo test`. A format it does not know gives `unverified`, not a pass.
- **A pull request run is read with the `check.yml` of its head commit.** GitHub runs the merge with the base branch, which can differ.
- **One fast run is not a trend.** Look at the sample size before you read the median or p90.
