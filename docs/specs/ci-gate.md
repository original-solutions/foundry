# CI as the gate

Product: Foundry. A change to P2's gate.

Status: approved 2026-11-28. Drafted from a chat about slow `factory:pr-open` labels and revised over four council rounds (Claude, Gemini, Grok, Sol). Three seats said ready. Sol's last points are in: a base change restarts the wait, and the deadline holds when GitHub cannot be read. Tom accepted the one hole C6 names. The change is built: the macos-check job (#430, split over two runners in #494), `gate_in_ci` and the Actions-only check reads (#437), and the gate (#469). See [docs/specs/README.md](README.md) for build status.

With `review_gate` on, `docs/specs/gate-session.md` changes some rules below, and each place says so. With the key off, the rules here stand.

## Why

A factory pull request is gated three times today. The build session runs `factory.gate` in its worktree before it reports. The factory then runs `provision` and `gate` again in a gate workspace on a gate machine. CI runs on every push to the draft as well. With `review_gate` on, the build session does not run `factory.gate` (`docs/specs/gate-session.md`, G2).

The factory's gate is the slow one, and the one most likely to fail for reasons that have nothing to do with the change:

- It takes 14 minutes on foundry and 17 to 32 minutes on people-hub. CI on foundry takes 3 minutes. It runs the gate's commands and also the release-cfg tests and the browser test, but only on Linux. The factory's gate runs on macOS, and foundry has macOS-only code and tests.
- The pull request stays a draft, and the issue stays `factory:building`, for the whole gate. The UI shows the session as finished, so the run looks stuck.
- Of the last five gates on record on 2026-11-28, one passed. Three of the four failures were the gate machine's own setup: `make provision`, its MySQL, and one timeout. A failure goes back to a session that cannot fix the machine, so the run ends stuck and the draft stays a draft.
- Each gate holds a gate slot (`max_gates`, 2 by default), so one slow gate holds up the next run.

Foundry already reads CI. With `required_checks` set, a run waits for the named checks on the commit it gated after the local gate passes. Foundry does not set it, so CI never gates a foundry run, and on a repo that does set it the two run one after the other. With `review_gate` on, a local attempt does not also wait for `required_checks`.

## Goal

A repo whose CI covers its gate can say so. The factory then gates a pull request on its CI checks alone, with no gate workspace, whenever CI cannot have been changed by the pull request.

Exit criterion, with `review_gate` off: on foundry, over 10 runs after this ships, every run gated in CI is marked ready and labelled `factory:pr-open` within 2 passes of its required checks all passing, and none of them creates a gate workspace.

## Scope

In:

- A `gate_in_ci` key in `.dw/config.yml` that makes the required checks the gate.
- The factory skips the gate workspace for a pull request that CI cannot have been changed by, and runs the local gate as today for any other.
- A macOS job in foundry's `check.yml`, then foundry's own `.dw/config.yml` turning the key on.

Out:

- Any change to the build session or the `factory-build` skill. The session reports after it pushes, as today, and the factory alone waits for CI. A session that waits for CI itself may come later, once runs show red CI checks spending retries. It would need the same REST read the factory uses, one time budget shared with the factory's, and the skill's source back under `~/EA/skills/factory-build`.
- Trimming the build session's own local gate run. With `review_gate` on, the build session does not run `factory.gate` (`docs/specs/gate-session.md`).
- Turning the key on for people-hub or any other repo. Each repo does that in its own config change.
- Judging the issue's acceptance criteria in the factory. The session's Check step owns that, as today. With `review_gate` on, the factory does judge them, through the gate session's receipt (`docs/specs/gate-session.md`).
- What happens when someone merges a pull request by hand before the gate has passed. A run already ends when its pull request is merged.
- The send-back stall seen on PR #400 on 2026-11-28. A red check goes back through the same path, so that stall needs its own fix.

## Decisions

| # | Question | Decision |
|---|---|---|
| C1 | How a repo opts in | A new key, `gate_in_ci: true`. `required_checks` keeps its meaning. Reading a set `required_checks` as "CI is the gate" was rejected, because it would quietly drop the local gate on a repo that sets both today |
| C2 | Which pull requests need the local gate | One that changes anything under `.github/`, or whose base is not the default branch. CI runs the workflow files from the pull request's own commit, while the local gate runs the default branch's commands, so a session could otherwise edit a workflow until a check passes without running anything. A base other than the default branch runs that base's workflows, and the changed-file list is against that base. Tests and build scripts can be edited under either gate, so they add no new risk |
| C3 | The guarded path | Fixed at `.github/`, not configurable. A list would need its own validation so that a bad entry could never leave workflows unguarded, and no repo has asked for one |
| C4 | `gate` with `gate_in_ci` | Still required and non-empty. It is what runs when C2 applies |
| C5 | Which check runs count on a CI-gated attempt | Only runs from the GitHub Actions app (`app.slug` is `github-actions`) with the conclusion `success`. A build session can hold a GitHub App token (`factory-build`, "GitHub account"), and a check run that token creates carries that App's name. On the CI path such a run would be the whole gate. The local-gate path, and every repo without `gate_in_ci`, read checks exactly as today |
| C6 | Binding to one workflow, event or merge commit | Not needed. Required check names must be unique across the workflows on the default branch. With C2 and C5, a run that matches can then only come from the default branch's own workflow. Foundry meets this: `release.yml` runs on tags only, and none of its job names is a `check.yml` job name. One hole is accepted, on Tom's decision of 2026-11-28. A session that pushes the same commit, opens a second pull request into a branch with a gutted `check.yml`, and gets green runs there, has those runs land on the same commit. That takes a deliberately dishonest session, which could as easily delete tests under the local gate. The guard stops a session taking a shortcut, not a hostile one. For merging, [council.md](council.md) CN8, 3 closes this hole: a required check counts toward a factory merge only when it comes from a GitHub Actions workflow run on that head whose event is `pull_request` and whose `pull_requests` names that pull request against the default branch. A check that cannot be bound this way is missing evidence, and the factory does not merge. GitHub lists on a run every pull request that has its head today, so the run must also have run on that pull request's own branch in its own repository, and no check counts when the pull request's base was changed after it was opened or another pull request has the same head branch. |
| C7 | Who waits for CI | The factory alone, with its existing REST read of the head commit's check runs. A wait in the session as well would stack two `checks_minutes` budgets, count against `limits.minutes`, hold a `max_runs` slot, and add GitHub calls to an account that ran out of GraphQL quota on 2026-11-28. With `review_gate` on, the launch message tells the session so: once it has pushed it reports, and it does not wait for CI or watch the pull request's checks ([P2b-review-stage.md](P2b-review-stage.md), "Config") |
| C8 | Acceptance criteria | Not a factory check. The factory cannot judge them, and the skill already makes the session check them before it ships. With `review_gate` on, the factory does judge them: a gate session writes a receipt and the factory checks it (`docs/specs/gate-session.md`, G1) |
| C9 | macOS on foundry | A macOS job in `check.yml`, as a required check, before foundry sets the key. The repo is public and `release.yml` already runs on `macos-15`. Building the key does not wait on the job. Turning it on for foundry does |

## How it works

### Config

```yaml
factory:
  gate: [...]                # unchanged, still required
  required_checks: [lint, "test (1)", web]
  gate_in_ci: true
```

- `gate_in_ci` is optional and defaults to false. Without it nothing changes.
- With it, `required_checks` must be non-empty, or the file does not load. A file that does not load leaves the project idle with an attention item, as today.
- No two workflows on the default branch may produce a check with the same name as a required check (C6). The factory does not check this. It is a rule for whoever edits the workflows.

The coordinator reads `gate_in_ci` from the default branch's `.dw/config.yml`, like every other key, so a pull request cannot turn it on.

### Choosing the gate

When a run reaches the gate, a project with `gate_in_ci` decides for each attempt, before it places anything, whether the attempt is gated in CI or locally:

1. It reads the pull request's head commit and base branch.
2. A base other than the default branch: gated locally.
3. Otherwise it reads the files the pull request changes, all pages. For a renamed file it reads both the old and the new path.
4. It reads the head and the base again. If either changed, it records nothing, and the next pass starts again at step 1.
5. Any path under `.github/`, or a list of 3,000 files or more (where GitHub stops listing): gated locally.
6. Otherwise: gated in CI, on the head commit read in step 1.

A read that fails records nothing and is asked again next pass. An attempt gated locally runs exactly as today, required checks included. With `review_gate` on, a local attempt does not also wait for `required_checks`. So a required check can be red, or turn red, when the run is already at Ready for merge. On a project whose merge queue is on, the queue then acts on it or the card offers to ([merge-queue.md](merge-queue.md), "A failed check").

### An attempt gated in CI

The run records that the attempt is waiting for CI on that commit, and when the wait began. It places no gate workspace and takes no gate slot. With `review_gate` on, it does place a gate workspace and take a gate slot, for the gate session and then the review session (`docs/specs/gate-session.md`, G9). Waiting is not a pass: nothing records a gate pass until the checks have all passed. The time spent waiting stays out of `limits.minutes`, as the time a gate runs does today.

On each pass while it waits, the run reads the pull request and the check runs on the recorded commit. It asks GitHub for the Actions app's runs only (the check-runs read's `app_id` filter), so another app's later run of the same name cannot hide an Actions run. It then takes the first of these that holds, in this order:

- The pull request was merged or closed: the run ends, as a run does when its pull request ends today. Nothing is recorded as a pass.
- The head or the base moved: the next attempt is chosen again from step 1 of "Choosing the gate". A pull request moved off the run's base goes through the existing check that it is still the run's pull request. This comes before a failed check, because `check.yml` cancels an old head's runs on every push, and a cancelled run must not spend a retry. With `review_gate` on, a cancelled check on a commit whose head has moved still spends nothing. What the move itself spends is the table under "Send-back" in `docs/specs/gate-session.md`.
- GitHub says the pull request conflicts with its base: a failed attempt at once, sent back with the conflict message, as the local gate's conflict check does today. It spends no `gate_retries`, and cannot end the run, unless the attempt just before it in the same round also failed on a conflict: then it spends one. An unknown `mergeable` state is not a conflict and holds nothing back.
- A required check completed as anything but `success` (`failure`, `cancelled`, `timed_out`, `neutral`, any other): the failure goes back to the session as a check failure, as it does today after a local gate, and spends one of `gate_retries`. With none left, the run is stuck. A failed check whose link is a job of a GitHub Actions workflow run of this repo is pending, not failed, while that workflow run has a later attempt that has not completed (queued, waiting, requested, pending or in progress): the run keeps waiting inside `checks_minutes` and reads that attempt's result. A workflow run or job that cannot be read, as with a token that has no Actions read, leaves the check failed.
- A required check is pending or missing: the run keeps waiting, up to `limits.checks_minutes` from the start of the wait, then is stuck (`checks-timed-out`), as today. A skipped run counts as missing. So a check that never runs, and an Actions outage, end the run stuck, never ready.
- Every required check passed: the attempt passes.

A pass whose reads fail decides nothing and is asked again next pass, and the `checks_minutes` deadline keeps running from the start of the wait. A failed read ends the run only past the deadline and after that read has failed for 5 minutes without a break, or for `checks_minutes` when that is shorter. The pull request and the required checks are counted apart: a read of one that succeeds starts only its own 5 minutes again. A pass that does not make a read, because the build session is at work, because another read failed first or because the pass ended before it reached the run, starts that read's 5 minutes again too, so two lone failures with such a pass between them do not add up. So one failed read late in a wait whose earlier reads succeeded is asked again, and a wait whose own pull request or checks read fails on every pass ends stuck, with the stuck comment naming what could not be read. Passes that end before they reach the run leave it waiting, however long they go on. Checks that are read and are still pending or missing at the deadline get no extra time. The 5 minutes are counted in the daemon's memory, so a restart starts them again.

With `review_gate` on, the check read taken after review-gate's 5/5 post has its own deadline: the rest of `checks_minutes`, counted from the post. The rest is `checks_minutes` less the time the wait spent from its start to the gate pass, and never less than 5 minutes, or `checks_minutes` when that is shorter: a pass whose green read came late still gets a re-read that can be asked again. The time the review took is not checks time. A pending read is asked again next pass until that deadline, then is stuck (`checks-timed-out`) (`docs/specs/gate-session.md`, "Ready"). A read that fails is asked again next pass too, and it ends the run stuck the same way only past that deadline and after that read has failed for 5 minutes without a break, or for `checks_minutes` when that is shorter.

When every required check passed, the run records the pass and the check results that decided it, then finishes the pass as today. The pull request is marked ready, the build session is ended, the results are posted and the label moves to `factory:pr-open`.

The results comment lists each required check with its result and a link to its run, from the read that decided the pass. A run that resumes after a restart posts the same comment. It does not say the factory ran a fresh checkout, because it did not.

An attempt that is sent back to its build session for review findings, or for a failed acceptance receipt, leaves a rejected commit whose runs still hold runners. Once the message has been sent, the run cancels the GitHub Actions `pull_request` runs of this repo that have not completed on the commit the attempt recorded when its wait began, never on the pull request's head as it is by then. A run that has already finished is left as it is. A cancel GitHub refuses, or does not answer, is a warning in the log and changes nothing else, and is not asked again. When the project's GitHub App may not write to Actions, GitHub refuses every cancel, so the project also has the **Need you** item `GitHub App cannot stop CI runs`, which names the App and the repo and clears once the App may. A daemon that stops between the message and the cancel leaves the runs to finish. Nothing is cancelled:

- for a send-back for a failed check, a failed gate command or a conflict, because the same commit can pass once its failed check is rerun;
- for a send-back of an arbiter's ruling;
- for an attempt whose required checks had all passed, or one gated locally;
- when the run goes stuck, whatever the reason: its runs finish;
- when the build session has ended, so no message was sent.

The same commit can be gated in CI again: an arbiter rules every finding wrong, or a person settles the findings and clicks **Retry**. So before each wait begins, the run reruns what was cancelled on that commit. A ruled gate cut off before its wait was recorded reads the pull request again first. When the pull request is merged or closed, or its head is another commit by then, no wait begins and nothing is rerun: rerunning the old commit's runs could cancel the new head's through the workflow's concurrency group. The attempt ends as it does above when that happens during a wait. For each workflow it looks only at the newest `pull_request` run of this repo on the commit, and reruns it when it completed as `cancelled`. An older cancelled run of a workflow that has a newer one is left alone, because rerunning it would cancel the newer one through the workflow's concurrency group. A rerun GitHub refuses is a warning in the log and the wait begins anyway, with the check still `cancelled`, which is a check failure as above. An HTTP 5xx that `gh` reports as a refusal is taken as one. When GitHub does not answer, the wait does not begin and the next pass asks again. A run whose cancel has not finished yet is not `completed`, so it is not rerun, and its checks can still end `cancelled`, a check failure too. While a rerun has not completed, its earlier cancelled checks read as pending, by the later-attempt rule above. A cancel and a rerun record nothing on the run.

Both calls need the credential the factory uses for the project to have Actions write: the GitHub App where it is installed on the repo, otherwise the factory login's token (`docs/install.md`). Without it each is a warning in the log, and the runs finish as they would have.

`retro` counts the attempt as a gate pass or failure like any other.

Feedback rounds after `pr-open` gate their new head the same way.

### Renaming a required check

A pull request that renames or removes a required check changes `.github/`, so it is gated locally. After the local gate it still waits for the names in the default branch's `required_checks`, which it no longer produces, so it ends `checks-timed-out`. A change like that is merged by hand, with the workflow and the config change together, or keeps the old name until the config has moved. While `review_gate` is on, a local attempt does not wait for `required_checks`, so renaming a required check does not end `checks-timed-out`.

### Adding a required check

A pull request that adds a job and its name to `required_checks` also strands work, once it merges: the pull requests already open. Their heads were checked by the old workflow, so they never get the new check, and a re-run uses the old workflow again. Their runs read the new `required_checks` from the default branch. A run that waits on CI ends `checks-timed-out`, and the merge queue does not merge a pull request whose head lacks the check.

So the person who merges it does the second of these, and the first leaves less of it to do:

- before the merge, let the factory runs in flight finish and the merge queue empty;
- right after the merge, see that every pull request that is still open gets a new head, which runs the new workflow and gets the check:
  - with no factory run, or with a run waiting on its gate or CI: update its branch from the default branch, or push to it. The run gates the new head (`gate-session.md`, "Send-back", says what the move spends);
  - with a run still building: nothing. The session's next push gets the check;
  - with a run at `pr-open`: an instructor comments on the pull request and asks the session to merge the default branch. That starts a feedback round, which gates and reviews the new head. Updating the branch by hand is not enough: nothing gates a moved head at `pr-open` again, and the merge queue refuses a head that is not the one the gate passed.

### Foundry's own config

Before foundry sets the key, `check.yml` gains a job named `macos-check` on `macos-15`. It runs the factory gate's Rust commands on macOS: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo nextest run --workspace --locked` and `cargo test --workspace --doc --locked`. It ran on two runners, `macos-check (1)` and `macos-check (2)`, each taking half the tests. It now runs on one, because the free plan's five macOS runners are shared by every pull request: it runs clippy on the selected `foundryd` and `foundry-holder` targets and only the tests of code that behaves differently on macOS (the `macos-check` entry in `check.yml`'s header names them), and leaves the platform-neutral tests and the doc tests to Linux. It must not be named `macos`, because `release.yml` then had a job of that name (C6). That change touches `.github/`, so it is gated locally, and it lands before the config change below.

Every machine then runs a `foundryd` release that has `gate_in_ci`. A machine on an older release ignores the key, gates locally and then waits for the checks, which is safe but slow, and would make the exit criterion fail for a reason that has nothing to do with this change.

Foundry's `.dw/config.yml` then sets `gate_in_ci: true`, and lists every job in `check.yml` as a required check: `changes`, `lint`, `test-build`, `test (1)` to `test (4)`, `release-cfg (1)`, `e2e`, `web` and `macos-check`. `changes` runs first and reads which paths changed. A job those paths cannot break still runs and succeeds, on Linux, with nothing to do. Every job does all its work, `macos-check` on a macOS runner, whatever the paths: on a push to `main`; when the base or paths cannot be read; or when walking up to 20 first-parent commits back from the commit the change is built on (the first included) encounters a check concluded as something other than `success` or `cancelled` (such as `failure` or `timed_out`), cannot read checks, reaches a commit with no parent, or exhausts all 20 commits without finding one where every required check succeeded and nothing is pending. When a commit's checks are pending, cancelled, missing, or absent, `changes` continues to its first parent and diffs between that newest passing commit and the head so untested commits' paths are included. A person makes this change on `main`, since a factory session may not change `.dw/config.yml`.

The first factory runs after the change are the canary. One of them should have a red check, to show the failure reaches the session once and the retry passes, given the send-back stall seen on PR #400. The change is undone by removing the key from the config.

## Changes to other documents

- `docs/specs/P2-factory.md`, "Repo config": add `gate_in_ci`. "A run", step 5: an attempt can be gated in CI, as above.
- `docs/install.md`: the factory login's token needs Actions write, and so does the GitHub App where the factory uses one.

## Testing

Unit tests in `factory::config`:

- `gate_in_ci` absent, or false, loads as today. True with an empty `required_checks` does not load.

Gating tests, through the fake tracker:

- A pull request on the default branch that changes nothing under `.github/` places no gate workspace and takes no gate slot. With `review_gate` on, it places one and takes a gate slot (`docs/specs/gate-session.md`, G9). With `review_gate` off and all checks passed, it is marked ready and moved to `pr-open` within 2 passes.
- A pull request that changes `.github/workflows/check.yml` is gated locally, then waits for checks, as today.
- A rename out of `.github/` is gated locally.
- A pull request whose base is not the default branch is gated locally.
- A head that moves between the two head reads records nothing, and the next pass decides again.
- A changed-files read that fails places nothing and records nothing, and the next pass asks again.
- A list of 3,000 files is gated locally.
- On a CI-gated attempt, a `success` run from another app does not pass a check, and a `failure` run from another app does not fail it. A `neutral` Actions run does not pass. A repo without `gate_in_ci` still counts any app's `success` and `neutral`.
- A pull request closed while it waits for CI ends the run with no pass recorded and no label moved.
- A pull request that GitHub reports as conflicting after the first pass is sent back with the conflict message on the next pass.
- A failed check is sent back once and spends a retry. With none left the run is stuck.
- A failed check whose workflow run has a later attempt queued or in progress keeps the run waiting, and a green later attempt passes. A failed check whose workflow run has no later attempt, or that cannot be read, is sent back.
- A pending check past `checks_minutes` is stuck with `checks-timed-out`. A skipped check counts as missing.
- A head that moves while checks are waited for is chosen again, with its changed files read again, and a `cancelled` run on the old head spends no retry.
- A base that changes while checks are waited for is chosen again.
- A `cancelled` or `timed_out` Actions run on the recorded head is a failed check.
- An unknown `mergeable` state with every check passed still passes.
- Reads that keep failing through the wait end the run stuck at `checks_minutes`.
- The results comment lists each required check, its result and its link, and is the same when posted after a restart.
- A send-back for review findings, and one for a failed receipt, cancels the runs of the commit the attempt waited on, once and after the message. A second attempt's send-back names the second commit. A refused cancel still ends sent back.
- A send-back for a failed check, a failed gate command, a conflict or an arbiter's ruling cancels nothing. Neither does an attempt whose checks had passed, one gated locally, a run that goes stuck, or a build session that has ended.
- Each start of a wait asks for the cancelled runs of its commit to be rerun first. A refusal starts the wait anyway. No answer records no wait, and the next pass asks again.
- A commit sent back for review findings that the arbiter rules all wrong is gated again, its runs are rerun, and it reaches ready with no gate retry spent.

On foundry, after the key is turned on, the canary runs (see "Foundry's own config") are read from their run records: the timestamps of `FACTORY-DONE`, the checks read and the label change, one run with a red check sent back and retried, and one run whose pull request changes `.github/` gated locally.

## Acceptance criteria

- A project without `gate_in_ci` gates exactly as before. The existing gating tests pass unchanged.
- With `gate_in_ci` and `review_gate` off, a pull request on the default branch that changes nothing under `.github/` is gated without a gate workspace, and is marked ready and labelled `factory:pr-open` within 2 passes of its required checks all passing.
- Any other pull request is gated locally.
- On a CI-gated attempt, only a GitHub Actions `success` counts, and nothing is marked ready on a commit whose required checks have not all passed.
- A pull request merged or closed while it waits for CI records no pass.
- A commit sent back for review findings or a failed receipt has its unfinished `pull_request` runs cancelled, and has them rerun before it is gated in CI again.
- Foundry's `check.yml` has a required macOS job before foundry sets the key.
- The exit criterion above holds over 10 foundry runs.
