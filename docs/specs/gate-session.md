# The gate session

Product: Foundry. A change to P2's gate, and to P2b's decision that the review is a setup terminal in its own workspace.

Status: approved 2026-12-03, from Tom's gate order. Gemini and Grok reviewed it over five rounds. Claude's seat failed twice and was dropped. Sol was not called. Both seats that answered said the draft was ready to approve, and Tom set it approved. See [docs/specs/README.md](README.md) for build status.

## Why

A factory pull request is judged by the session that wrote it, and the full suite often runs twice.

The build session runs `factory.gate` in its worktree, then reports. On foundry, CI runs that same list again. `docs/specs/ci-gate.md` made the GitHub checks the factory's gate and left the build session's copy in place. The session's Check step also runs a persona panel and writes the score into the pull request. `docs/specs/P2b-review-stage.md` adds a second review after that gate. The panel and review-gate answer the same question. The two suite runs answer the same question.

The acceptance criteria are not a gate at all. `ci-gate.md` leaves them to Check. A session can report `FACTORY-DONE` with a criterion that has no test.

## Goal

One head is marked ready only when three gates have passed on that commit. The acceptance criteria are judged by a session that did not build the change.

1. Every acceptance criterion on the issue has a test for that scenario, and the change implements it.
2. The suite is green on that commit. The suite is CI when "Choosing the gate" in `ci-gate.md` gates the attempt in CI. Otherwise the suite is the one local command run.
3. review-gate has posted a saved round of 5/5 on that commit, and the factory settled nothing in it.

A failure of any of the three goes back to the build session. A new commit drops all three results. The cycle is implement, gate session, implement, gate session, until one commit passes, then `factory:pr-open`.

Exit criterion: on foundry, of the first 10 pull requests that reach `factory:pr-open` with `review_gate` on, each has an acceptance receipt, a green suite result, and a posted review-gate round of 5/5, all naming the same commit. None of the 10 ran `factory.gate` in the build session. None of the 10 ran the suite inside the gate session.

## Config

`review_gate: true` in `.dw/config.yml` turns this spec on. The key is the one P2b cut 2 loads. Absent or false, a run is unchanged: `ci-gate.md` and P2's gate stand, the build session still runs `factory.gate`, and there is no receipt.

`limits.review_rounds` loads with it, default 5. `gate_in_ci` keeps its meaning. It chooses where the suite runs. It does not turn the receipt or the gate session on or off.

With `review_gate` on, a Vims project's gate session and `review-round` are placed on a fleet machine, never on the Vims host. A local suite for that project stays on the Vims host, in the gate workspace it uses today. The fleet session is placed only after that suite exits 0, at the same commit. The workspace fetch uses the login the placement carries, including when that project's fleet factory is off.

Until the acceptance receipt is built (#961), `review-round` runs where P2b put it, in its own `-v<k>` workspace placed after the gate passes, with no gate session. When this spec is built, the round moves into the gate workspace and that workspace kind is dropped.

## Scope

In, only when `review_gate` is on:

- A gate session in the gate workspace `fac/<N>-<attempt>-g<k>`, detached at the head, with no branch.
- The acceptance receipt, the factory's check of it, and a worker read that carries it back.
- The suite, once, either as CI or as the setup terminal.
- One `foundryd review-round` on that workspace after the receipt and the suite have passed.
- A last confirmation that the suite is still green on that commit before ready.
- Send-back of a receipt failure, a red suite, or open findings to the build session.
- The build session stops running the `factory.gate` list and skips its persona panel.

Out:

- Closing the issue. Ready means the pull request is marked ready and the label moves to `factory:pr-open`. A person merges it or closes the issue.
- A second review after `pr-open`. `babysit-prs` still reads the posted round.
- Settles by the factory or by either session. P2b R2 stands.
- The gate session, or `review-round`, on a Vims host.
- A new label, a new lane, or a second workspace for the review.
- Any repo but foundry turning the key on. Another repo does that in its own config change.
- The gate session holding a GitHub token, editing the tree outside `.factory/`, pushing, or running `provision` or `gate`.

## Decisions

| # | Question | Decision |
|---|---|---|
| G1 | Who judges the criteria | One gate session, never the build session. It is a P1 session in the gate workspace. It has one turn, the receipt. `review-round` is a worker process in that same workspace, not a second Foundry session and not a Claude turn. P2b's separate review workspace is not built |
| G2 | What the builder runs | With `review_gate` on, the tests for the change it wrote. It does not run the `factory.gate` list and does not run the persona panel |
| G3 | Where the suite runs | Once. When "Choosing the gate" gates the attempt in CI, the suite is those checks and no setup commands run. Otherwise the setup terminal runs `provision` and then `gate` once, from the default branch's config, and the gate session starts only after that terminal exits 0. The gate session never runs those commands |
| G4 | Order | On a CI attempt, the push starts the checks and the receipt is written while they run. On a local attempt, the setup terminal finishes first. `review-round` does not start until the receipt passes and the suite for that commit is green. A failed receipt does not wait for the suite. A red suite does not start `review-round` |
| G5 | Who decides ready | The factory, from three artifacts: the receipt file, the suite result for that commit, and `.factory/review-result.txt` plus the review-gate comment on the pull request. It does not read the session's turn text. A session terminal has no tail |
| G6 | Suite at the end | On a CI attempt, after review-gate posts 5/5 the factory reads the checks on that commit again. Ready needs them still green. On a local attempt, the suite result is the setup terminal's exit 0 on that commit. There is no later check read. A moved head starts the attempt over |
| G7 | Send-back | One path, the gate-failure path P2 already uses, including interruption and resume. The message names which gate failed. The build session is the only session that edits the branch |
| G8 | What an event spends | See the table under Send-back. A failure sent back and fixed spends one counter, once |
| G9 | Slot | With `review_gate` on, the gate session uses a gate slot and counts as a session against `max_sessions`. This withdraws, for that key only, the ci-gate rule that a CI attempt places no workspace and takes no slot |
| G10 | Who polls | The factory polls the checks. The gate session does not |

## How it runs

A CI attempt, the path "Choosing the gate" gates in CI:

```mermaid
flowchart TD
  impl["Build session implements. Runs the tests for this change. Pushes. FACTORY-DONE."]
  suite["CI starts from the push. No setup commands."]
  open["Factory opens the gate session on that commit. No token. Detached worktree."]
  ac{"Receipt passes"}
  back["Factory sends that failure to the build session and ends the gate session."]
  ci{"Checks for this commit"}
  rev["Worker runs review-round in the gate workspace."]
  five{"Result file and posted comment are 5/5 on this commit"}
  still{"Factory reads the checks again. Still green"}
  ready["Factory marks the pull request ready and moves the label to factory:pr-open."]

  impl --> suite
  impl --> open
  open --> ac
  ac -->|fail| back
  ac -->|pass| ci
  suite --> ci
  ci -->|red| back
  ci -->|pending| ci
  ci -->|green| rev
  rev --> five
  five -->|open findings| back
  five -->|5/5| still
  still -->|red| back
  still -->|green| ready
  back -->|new commit| impl
```

The gate session ends when the receipt is stored. `review-round` runs after that, with no session held.

A local attempt, the path "Choosing the gate" gates locally, including a change under `.github/` or a list of 3,000 files or more: the setup terminal runs `provision` and `gate` to completion before the factory opens the gate session. Exit non-zero is a send-back and no session starts. Exit 0 is the suite result. A Vims project's local suite stays on the Vims host. The fleet session is placed only after that exit 0. The receipt does not overlap that run. After 5/5 the factory does not read GitHub checks. The same setup exit, on the same commit, is the suite result that ready requires.

With `review_gate` on, a local attempt does not also wait for `required_checks`. That wait in `ci-gate.md` is withdrawn for this key.

## What runs once

| Work | Where it runs | Where it does not run |
|---|---|---|
| Tests for the change | Build session, before the push | Gate session |
| `provision` and `factory.gate` | CI, or the setup terminal on a local attempt | Build session, gate session |
| Acceptance receipt | Gate session, one write per commit | Build session |
| review-gate | `review-round`, once per commit, after the receipt and the suite have passed | Build session, persona panel, the gate session's model |
| Check-status read | The factory, on a CI attempt | Either session |

A failed receipt does not get a review round. A red suite does not get a review round. The same commit does not get a second receipt or a second round.

## The build session

With `review_gate` on, the launch message gains one line, on a new run, a resume, and a feedback round:

> The factory's gate session checks the acceptance criteria. The suite and review-gate run outside your session. Do not run `factory.gate`. Do not run the persona panel. Never settle a finding, and never edit `.review.md` or `.dw/config.yml`.

The build session runs the tests that cover the criteria it implemented or changed. A red result there is its own fix loop, before the push. That run spends nothing.

`FACTORY-DONE` still reports the pull request. The factory does not open the gate session before that line.

## The gate session

The machine needs a review-gate checkout that meets P2b R6, and a free session slot as well as a free gate slot. It does not need the `factory-build` skill. No such machine: the review waits with the reason listing each machine, and that wait uses the gate's could-not-run backoff, 1, 2, 4 and 8 passes, then stuck `gate-could-not-run`.

The session environment is `helpers_off_env`. It has model access and no GitHub token. The model is the fleet model. The prompt is the body file P2 already uses for a first prompt. Turn 1 tells it to write the receipt and stop. It does not name a `--maker-model` for review-gate.

The worktree is detached at the commit. There is no branch and no token, so this session cannot push. A pull request head that moves is a moved head, whoever pushed it.

`gate-session-wrote` is a commit created in the worktree, or a path `git status` shows against the gated commit outside `.factory/`, gitignored paths excluded. The check runs when the receipt is read. Files the setup terminal wrote first, including `target/`, `web/node_modules`, and the web build, are gitignored and do not count. A local `review/<N>-<attempt>-<k>` branch is not a commit in this worktree and does not stick the run.

The session start that builds this uses `helpers_off_env` and does not take a login. That start, the receipt read, and `review-round` share one `*_SINCE` constant. An older worker does not serve them, and placement skips it.

The factory stores a passing receipt, and a setup exit 0, in the run record for that commit. The gate session ends when that receipt is stored. It does not stay up for the suite wait or for `review-round`. Ready ends the build session. The gate session is already gone.

A crash during the turn, or a turn that ends with no receipt file, retries the turn. On a healthy machine the retry uses the same workspace. A stored setup exit 0 is not run again, on that machine or on another. A machine unreachable for 5 minutes frees the slot, as a gate does today. The receipt and the setup exit already stored are kept. A new workspace on the next machine does not run `provision` or `gate` again.

A gate session that stops in `waiting for you` sticks at once with `gate-session-waited`. It spends no `review_rounds`. Placement failure, a turn that produces no receipt, a machine lost before the receipt is stored, and a `review-round` that dies with no result file share one could-not-run count. The fifth sticks `gate-could-not-run`. A receipt the factory rejects is not in that count.

The factory archives the workspace on send-back and on ready. A stuck run keeps its workspace.

`limits.minutes` counts the gate session's turn. It does not count the suite wait, and it does not count `review-round`. This replaces P2b R10. `review-round` is killed at 50 minutes, and that death is a could-not-run, not a spent review round. If `limits.minutes` runs out during the turn, the run sticks the way a hung build session does today.

### The receipt

Before placement, the factory reads the issue body. The criteria are the lines under a heading `## Acceptance criteria` that match `- [ ]` or `- [x]` at the start of the line. The heading match is case sensitive. A nested line is not a criterion. No such heading, or no such lines, stops the run `needs-info` before a gate workspace is placed. The comment is `The issue has no acceptance criteria.` The draft pull request stays open.

The session writes `.factory/ac-receipt.txt`. One block per criterion, blocks separated by a blank line:

```text
criterion: <the checkbox text, trimmed>
test: <path in the git tree at this commit>
implementation: <path in the git tree at this commit>
result: pass
```

A criterion the issue does not ask the suite to run uses `test: verified <path>` instead of a test path. A block may repeat `test:` and `implementation:`. A failure uses `result: fail` and a `reason:` line.

The worker read returns the file. The factory accepts it only when every criterion line has one block whose `criterion` text matches that line after trim, every path exists in the git tree at the commit (`git cat-file -e`), and every `result` is `pass`. A path that exists only as an untracked worktree file does not count. A `test:` path that names a suite test fails the criterion when that test is ignored, skipped, or not executed by the suite. A `test: verified <path>` line is only for a criterion the issue does not ask the suite to run. The factory checks `<path>` with `git cat-file -e` at the commit, as a blob. It does not grade whether the test asserts the criterion.

The read is a new worker route. Its `*_SINCE` constant is set to `PROTOCOL + 1` on the day it is built. An older worker answers that it has no such route, and placement does not pick that machine.

### review-round

The factory does not act on a check result while the receipt turn is still running. A red check that finishes during the turn is held. If the receipt then fails, that held check is dropped and spends nothing. If the receipt passes, the held check is the suite result.

When the receipt has passed and the suite is green, the worker runs `foundryd review-round` in the gate workspace. One commit has at most one running `review-round`. A second start returns the one already running. The subcommand is the one P2b specifies, including `--poster`, `python3 -P`, the issue body appended under `## Issue #<N>`, and the exits 10 to 15. The token is that process's environment. It is not the session's. Reviewers still run with the cut environment from P2b R7, and the factory passes no `--maker-model`.

The process writes `.factory/review-result.txt`. The file holds the commit, the exit code, the `review-gate-state:` line when that exit prints one, the finding lines, and the last line. Exits 12 and 13 have no state line. The worker returns those bytes. Issue #956 parses the file. The send-back's finding text is the finding lines. The factory also reads the posted comment. It does not read a session turn. Exit 0, a posted 5/5 on this commit, and a result file that names that commit are the only review pass.

A pass tells running, finished, or dead. Dead with no result file is a could-not-run. A moved head, a closed issue, a stop, or an archive kills the process. The stops in P2b for rounds spent, no progress, an unchanged head, a changed `.review.md`, a disputed finding, a handoff, and a round that could not run still apply.

Issue #954's separate Review workspace and setup kind are not built. Its `review-round` subcommand is. Issue #956 parses the result file.

## Send-back

If the gate session is still open, the factory ends it. It sends one message to the build session.

- `The acceptance receipt failed`, then the failing blocks.
- `The factory gate failed`, then the suite output or the failing check names, as today.
- `The factory review found`, then the open findings, as P2b specifies.

Once a receipt failure is recorded for a commit, a check result for that same commit sends nothing and spends nothing. The builder's next commit starts a new suite.

The build session fixes the branch and pushes, or stops `FACTORY-STOP: stuck`. It does not settle. The new commit drops the receipt, the suite result, and the review on the previous commit.

A later `FACTORY-DONE` on the same commit, after a failed receipt, a red suite, or open findings, sticks the run with `gate-no-change`. No second receipt and no second `review-round`.

| Event | Spends |
|---|---|
| Suite red, CI or setup exit non-zero | 1 `gate_retries` |
| Receipt fails | 1 `review_rounds`, no `gate_retries` |
| Review findings open | 1 `review_rounds`, no `gate_retries` |
| The commit the builder pushes after a send-back | nothing |
| That new commit's suite is red | 1 `gate_retries` |
| Head or base moves while the checks that started at the push are still pending, before `review-round` has started, including during the receipt turn | nothing. A cancelled run on the old commit is not a red suite. The receipt turn ends if it is open. The old receipt and suite result are dropped. The next attempt starts at "Choosing the gate". This row does not cover a move during `review-round` or after review-gate has posted, even when a re-read is still pending |
| Head moves during the receipt turn once checks are no longer pending, or during the receipt turn of a local attempt | 1 `gate_retries`. The receipt turn ends. The attempt is dropped. The next attempt starts at "Choosing the gate" |
| Head moves during `review-round`, during the local setup, or after review-gate has posted | 1 `gate_retries`, no `review_rounds`. The result is dropped. A failing setup exit on that old commit spends nothing more |
| A check result for a commit whose receipt failure is already recorded | nothing |

The fifth receipt failure or open review sticks `review-rounds-spent`. When the last one is a receipt failure, the comment lists the failed blocks and has no review URL. `review-no-progress` compares saved review rounds only, not receipt failures. `gate_retries` exhausted by a red suite or a moved head sticks the run with the gate reason, as today.

## Ready

On a CI attempt the factory marks ready when, on one commit, the receipt passes, the result file and the posted comment are 5/5, and a check read taken after that post is green. A pending re-read waits for the rest of `checks_minutes`. A GitHub read error is asked again next pass inside that budget. A conflict uses the conflict send-back. A head that moves after review-gate has posted spends 1 `gate_retries`, the result is dropped, and the next attempt starts at "Choosing the gate".

On a local attempt the factory marks ready when the receipt passes, the result file and the posted comment are 5/5, and the setup exit 0 was for that same commit.

It posts the results comment, including `review-gate: round <n>, 5/5`, moves the label to `factory:pr-open`, and ends the build session. The gate session has already ended.

## Changes to other documents

- `docs/specs/P2-factory.md` step 5. With `review_gate` on, the gate workspace holds the session and, on a local attempt, the setup terminal before it. The pass condition is the three artifacts.
- `docs/specs/P2b-review-stage.md`. R8 and the review workspace are replaced by G1. R10 is replaced by the counting rule above. The launch line quoted there is replaced by the line in "The build session". The posted 5/5, no factory settle, the stops, `--poster`, no `--maker-model`, and the machine's `review` field stand.
- `docs/specs/ci-gate.md`. With `review_gate` on, the factory does judge the acceptance criteria, the build session does not run `factory.gate`, a CI attempt does place a gate workspace and take a gate slot, and a local attempt does not also wait for `required_checks`. A cancelled check on a commit whose head has moved spends nothing. Renaming a required check does not end `checks-timed-out` while this key is on. With the key off, those ci-gate rules stand.
- The `factory-build` skill, in `original-solutions/factory-on-paradev`. It follows the launch line above when the line is present.

`review_gate` and `limits.review_rounds` load as issue #952 specifies. The machine field in #953 and `.review.md` in #955 still apply. The verdict rules in #956 still apply, reading the result file. #954's `review-round` subcommand is kept. Its Review workspace is not. #957's "review after the suite, in a second workspace, with no receipt" is not built.

## Tests

- With `review_gate` off, a CI attempt places no gate session and no receipt.
- With `review_gate` on, a CI attempt places one gate session, runs no setup commands, and the build log does not contain the `factory.gate` list. The session environment has no `GH_TOKEN` and no `GITHUB_TOKEN`.
- An issue with no acceptance-criteria lines stops `needs-info` before placement. The comment is `The issue has no acceptance criteria.`
- A receipt missing a criterion, naming a path not in the git tree at the commit, or carrying `result: fail` is sent back. `review-round` is not started. A later red check on that commit spends nothing.
- A passing receipt and a red suite are sent back. `review-round` is not started.
- A passing receipt and a green suite run `review-round` once. The token is in that process. The factory reads `.factory/review-result.txt`, not the session turn.
- Exit 0 with a posted 5/5, then a green re-read, marks ready on a CI attempt. A red re-read is sent back. A pending re-read waits inside `checks_minutes`.
- A local attempt runs `provision` and `gate` once. The session starts only after exit 0. Ready does not read GitHub checks.
- A write outside `.factory/`, or a commit in the gate worktree, sticks `gate-session-wrote`. The workspace is kept.
- A second `FACTORY-DONE` on the same commit after a send-back sticks `gate-no-change`.
- The fifth receipt failure sticks `review-rounds-spent` with the failed blocks and no review URL. A red suite with no `gate_retries` left sticks with the gate reason.
- A worker that does not serve the new read is not placed.
