# The gate session

Product: Foundry. A change to P2's gate, and to P2b's decision that the review is a setup terminal in its own workspace.

Status: approved 2026-12-03, from Tom's gate order. Gemini and Grok reviewed it over five rounds. Claude's seat failed twice and was dropped. Sol was not called. Both seats that answered said the draft was ready to approve, and Tom set it approved. See [docs/specs/README.md](README.md) for build status.

Pending amendment: [council.md](council.md) (approved) changes this spec (the factory merging under CN8); see its Amends.

## Why

A factory pull request is judged by the session that wrote it, and the full suite often runs twice.

The build session runs `factory.gate` in its worktree, then reports. On foundry, CI runs that same list again. `docs/specs/ci-gate.md` made the GitHub checks the factory's gate and left the build session's copy in place. The session's Check step also runs a persona panel and writes the score into the pull request. `docs/specs/P2b-review-stage.md` adds a second review after that gate. The panel and review-gate answer the same question. The two suite runs answer the same question.

The acceptance criteria are not a gate at all. `ci-gate.md` leaves them to Check. A session can report `FACTORY-DONE` with a criterion that has no test.

## Goal

One head is marked ready only when three gates have passed on that commit. The acceptance criteria are judged by a session that did not build the change.

1. Every acceptance criterion on the issue has a test for that scenario, and the change implements it.
2. The suite is green on that commit. The suite is CI when "Choosing the gate" in `ci-gate.md` gates the attempt in CI. Otherwise the suite is the one local command run.
3. review-gate has posted a saved round of 5/5 on that commit, and the factory settled nothing in it. Under `review: council`, the council passed on that commit instead ([council.md](council.md), CN4).

A failure of any of the three goes back to the build session. A new commit drops all three results. The cycle is implement, gate session, implement, gate session, until one commit passes, then `factory:pr-open`.

Exit criterion: on foundry, of the first 10 pull requests that reach `factory:pr-open` with `review_gate` on, each has an acceptance receipt, a green suite result, and a posted review-gate round of 5/5, all naming the same commit. None of the 10 ran `factory.gate` in the build session. None of the 10 ran the suite inside the gate session.

## Config

`review_gate: true` in `.dw/config.yml`, or a `review` key of `review-gate`, `council` or `shadow`, turns this spec on: the gate session runs whenever the effective `review` is not `off` ([council.md](council.md), CN11). The key is the one P2b cut 2 loads. With the effective `review` `off`, a run is unchanged: `ci-gate.md` and P2's gate stand, the build session still runs `factory.gate`, and there is no receipt.

Wherever this spec says `review_gate` is on, read the effective `review` is not `off`. A review-gate round and its review session run only when it is `review-gate` or `shadow`. Under `council` the council review replaces only that round, in the same gate workspace, at the reviewed head, and needs no review-gate checkout (council.md, CN4).

`limits.review_rounds` loads with it, default 10. `gate_in_ci` keeps its meaning. It chooses where the suite runs. It does not turn the receipt or the gate session on or off.

With `review_gate` on, the gate session and review session of a run built on Vims are placed on a fleet machine, never on the Vims host. A local suite for that run stays on the Vims host, in the gate workspace it uses today. The fleet session is placed only after that suite exits 0, at the same commit. The workspace fetch uses the login the placement carries, including when that project's fleet factory is off.

With `review_gate` on, the round runs as the review session in the gate workspace (#968), and only there. P2b's separate review workspace and its setup kind are gone (#1276). `REVIEW_SETUP_SINCE` stays as a protocol number with nothing placed on it, since protocol numbers are never reused (ADR 0110).

## Scope

In, only when `review_gate` is on:

- A gate session in the gate workspace `fac/<N>-<attempt>-g<k>`, detached at the head, with no branch.
- The acceptance receipt, the factory's check of it, and a worker read that carries it back.
- The suite, once, either as CI or as the setup terminal.
- One review session on that workspace after the receipt has passed (in parallel with pending CI checks on a CI attempt, or after setup exit 0 on a local attempt). It shows the round's report as it moves: while `review` runs, the worker sends it a fixed message to read the report again when review-gate's phase changes, and otherwise at most every three minutes when the report has changed. Each message is one model call through the gateway. The worker runs every step of the round: `prepare` and `post` with the token, and `review` as its own tokenless child.
- A last confirmation that the suite is still green on that commit before ready.
- Send-back of a receipt failure, a red suite, or open findings to the build session.
- The build session stops running the `factory.gate` list and skips its persona panel.

Out:

- Closing the issue. Ready means the pull request is marked ready and the label moves to `factory:pr-open`. A person merges it, on GitHub or from the Flow board, or closes the issue. The factory never merges unasked: no factory path sends the merge call, and the Flow board sends it on a person's confirmed press of `Merge` on the run's card (`flow-board.md`). The route checks the run, not who calls it, so the confirm dialog guards only the board's press.
- A second review after `pr-open`. `babysit-prs` still reads the posted round.
- Settles by the factory or by any session. P2b R2 stands.
- The gate session, or the review session, on a Vims host.
- A new label, a new lane, or a second workspace for the review.
- Any repo but foundry turning the key on. Another repo does that in its own config change.
- The gate session holding a GitHub token, editing the tree outside `.factory/`, pushing, or running `provision` or `gate`.

## Decisions

| # | Question | Decision |
|---|---|---|
| G1 | Who judges the criteria | One gate session, never the build session, judges the acceptance criteria. It is a P1 session in the gate workspace. It has one turn, the receipt, and then ends. After a passing receipt (and, on a local attempt, a green suite), the review round is a second P1 session in that same workspace, visible in the Foundry UI, never the build session and never the gate session. It is token-free and read-only. It shows the round's report as it moves: while `review` runs, the worker sends it a fixed message to read the report again when review-gate's phase changes, and otherwise at most every three minutes when the report has changed. Each message is one model call through the gateway. Foundry's worker, not the session, runs review-gate's `review` as its own tokenless child, posts the round, and writes `.factory/review-result.txt`, so the verdict it posts is never one the session wrote. The review always runs where the gate ran: a review that cannot run in the gate workspace is a could-not-run ("The review session"), and an attempt with no gate session, from a ledger before #1293 or one that passed while `review_gate` was off and is finished after it was turned on, sticks at once |
| G2 | What the builder runs | With `review_gate` on, the tests for the change it wrote. It does not run the `factory.gate` list and does not run the persona panel |
| G3 | Where the suite runs | Once. When "Choosing the gate" gates the attempt in CI, the suite is those checks and no setup commands run. Otherwise the setup terminal runs `provision` and then `gate` once, from the default branch's config, and the gate session starts only after that terminal exits 0. The gate session never runs those commands |
| G4 | Order | On a CI attempt, the push starts the checks and the receipt is written while they run. Once the receipt passes and the checks have not failed, the review session starts immediately in the same gate workspace while CI runs in parallel. A failed receipt does not wait for the suite and starts no review session. A red suite already finished when the receipt passes sends back without starting the review session; a red suite arriving while the review session runs stops the review session and sends back the red suite without spending a review round. Open review findings send back immediately without waiting for pending CI checks, spending one `review_rounds` and no `gate_retries`. A 5/5 review while CI is still pending waits for CI to pass before marking ready. On a local attempt, the setup terminal finishes first, then the receipt, then the review session |
| G5 | Who decides ready | The factory, from four artifacts: the receipt file, the suite result for that commit, `.factory/review-result.txt`, and review-gate's comment on the pull request. The result file sets the review's outcome, and the factory checks the posted 5/5 on GitHub before a pass: the oldest `<!-- review-gate-v2:comment -->` comment by the expected poster must hold a round that is `done`, scores 5 and names this head. It does not read either session's turn text to decide ready. Under `review: council` the review's artifact is the coordinator's own council record for that head ([council.md](council.md), CN5), not a comment. The council's posted comment is a record, and no decision reads it (CN7). The gate session's terminal has no tail. The review session is visible in the Foundry UI and shows the report as it moves; that tail is not a verdict |
| G6 | Suite at the end | On a CI attempt, if the checks turned green before review-gate posted 5/5, the factory reads the checks on that commit again after 5/5 and ready needs them still green. If review-gate posted 5/5 while the checks were still pending, the factory keeps waiting for those checks to pass on that commit (within `checks_minutes`) and marks ready once they are green. Under `review: council`, the coordinator's post of the council's record ([council.md](council.md), CN7) takes the place of review-gate's 5/5 in both cases. On a local attempt, the suite result is the setup terminal's exit 0 on that commit. There is no later check read. A moved head starts the attempt over |
| G7 | Send-back | One path, the gate-failure path P2 already uses, including interruption and resume. The message names which gate failed. The build session is the only session that edits the branch |
| G8 | What an event spends | See the table under Send-back. A failure sent back and fixed spends one counter, once |
| G9 | Slot | With the gate session on, the gate workspace uses a gate slot for the receipt session and for the review that follows in that same workspace: the review session, or under `review: council` the three council seats ([council.md](council.md), Slots). None of them counts against `max_sessions`. A machine whose `max_sessions` is 0 takes none, and so does a paused machine (`settings-clarity.md`, SC10) (`placing.rs`, `place_check`). They are not open at the same time: the gate session ends when the receipt is stored, and the review session starts only after a passing receipt (and, on a local attempt, a green suite). This withdraws, for that key only, the ci-gate rule that a CI attempt places no workspace and takes no slot |
| G10 | Who polls | The factory polls the checks. The gate session does not |

## How it runs

A CI attempt, the path "Choosing the gate" gates in CI:

```mermaid
flowchart TD
  impl["Build session implements. Runs the tests for this change. Pushes. FACTORY-DONE."]
  suite["CI starts from the push. No setup commands."]
  open["Factory opens the gate session on that commit. No token. Detached worktree."]
  ac{"Receipt passes"}
  back["Factory sends that failure to the build session and ends any open gate or review session."]
  ci{"Checks for this commit"}
  rev["Worker runs prepare with the token, opens the review session to watch, runs review with no token, ends the session, then posts."]
  five{"Result file is 5/5 on this commit"}
  still{"Checks on this commit after 5/5"}
  ready["Factory marks the pull request ready and moves the label to factory:pr-open."]

  impl --> suite
  impl --> open
  open --> ac
  ac -->|fail| back
  ac -->|pass| ci
  suite --> ci
  ci -->|red| back
  ci -->|pending or green| rev
  rev --> five
  five -->|open findings| back
  five -->|5/5| still
  still -->|red| back
  still -->|pending| still
  still -->|green| ready
  back -->|new commit| impl
```

The gate session ends when the receipt is stored. The review session opens after that, in the same workspace, so the two are never open together.

A local attempt, the path "Choosing the gate" gates locally, including a change under `.github/` or a list of 3,000 files or more: the setup terminal runs `provision` and `gate` to completion before the factory opens the gate session. Exit non-zero is a send-back and no session starts. Exit 0 is the suite result. A Vims project's local suite stays on the Vims host. The fleet session is placed only after that exit 0. The receipt does not overlap that run. After 5/5 the factory does not read GitHub checks. The same setup exit, on the same commit, is the suite result that ready requires.

With `review_gate` on, a local attempt does not also wait for `required_checks`. That wait in `ci-gate.md` is withdrawn for this key.

## What runs once

| Work | Where it runs | Where it does not run |
|---|---|---|
| Tests for the change | Build session, before the push | Gate session |
| `provision` and `factory.gate` | CI, or the setup terminal on a local attempt | Build session, gate session |
| Acceptance receipt | Gate session, one write per commit | Build session |
| review-gate | The review session, once per commit, after the receipt has passed (in parallel with pending CI on a CI attempt, or after setup exit 0 on a local attempt): the worker runs `pr-state`, `review` and `post`, the session watches | Build session, persona panel, the gate session's model |
| Check-status read | The factory, on a CI attempt | Either session |

A failed receipt does not get a review round. A suite already red when the receipt passes starts no review round. If CI turns red during review, the factory stops the review and spends no `review_rounds` for that attempt. The same commit does not get a second receipt or a second round, except one round after the arbiter settles every disputed finding on an unchanged head (`arbiter.md`, A20), and, under `review: council`, one council review after a person has settled every open finding on an unchanged head ([council.md](council.md), CN5, "After a stop").

## The build session

With `review_gate` on, the launch message gains one line, on a new run, a resume, and a feedback round:

> The factory's gate session checks the acceptance criteria. The suite and the factory review run outside your session. Do not run `factory.gate`. Do not run the persona panel. Never settle a finding, and never edit `.review.md` or `.dw/config.yml`.

The build session runs the tests that cover the criteria it implemented or changed. A red result there is its own fix loop, before the push. That run spends nothing.

`FACTORY-DONE` still reports the pull request. The factory does not open the gate session before that line.

## The gate session

The machine needs a review-gate checkout that meets P2b R6, and a free session slot as well as a free gate slot. It does not need the `factory-build` skill. No such machine: the review waits with the reason listing each machine, and that wait uses the gate's could-not-run backoff, 1, 2, 4 and 8 passes, then stuck `gate-could-not-run`.

The session environment is `helpers_off_env`. It has model access and no GitHub token. The model is the fleet model. The prompt is the body file P2 already uses for a first prompt. Turn 1 tells it to write the receipt and stop. It does not name a `--maker-model` for review-gate.

The worktree is detached at the commit. There is no branch and no token, so this session cannot push. A pull request head that moves is a moved head, whoever pushed it.

`gate-session-wrote` is a commit created in the worktree, or a path `git status` shows against the gated commit outside `.factory/`, gitignored paths excluded. The check runs when the receipt is read. Files the setup terminal wrote first, including `target/`, `web/node_modules`, and the web build, are gitignored and do not count. A local `review/<N>-<attempt>-<k>` branch is not a commit in this worktree and does not stick the run.

The session start that builds this uses `helpers_off_env` and does not take a login. That start and the receipt read share one `*_SINCE` constant. The review session's start and finish are named by `REVIEW_SESSION_SINCE`, which a gate under `review_gate` also needs, so both sessions land on the same machine. An older worker does not serve them, and placement skips it with the reason naming the constant. The review is never placed on another machine. A gate machine that speaks below `REVIEW_SESSION_SINCE` when the review session would start, a gate session placed by an older build or a machine that was downgraded, is a could-not-run whose reason names the constant, with the usual backoff, and the fifth sticks `review-could-not-run` with that reason. A worker that updates within the backoff carries on. With `review_gate` on, a recorded pass whose attempt has no gate session sticks at once with `Stuck::CouldNotRun` and the reason "the pass has no gate session to review in". It is never finished unreviewed. A P2b round, a `review-requested` step that is not a session round, still open when a build without that path starts is archived and written as a could-not-run, and the attempt then follows these rules.

The factory stores a passing receipt, and a setup exit 0, in the run record for that commit. The gate session ends when that receipt is stored. It does not stay up for the suite wait or for the review session. Ready ends the build session. The gate session is already gone.

A crash during the turn, a turn that ends with no receipt file, or a turn whose receipt names none of the issue's criteria retries the turn. A receipt names none of them when the issue has criteria and no block names one of them, by a `criterion:` line equal to it or, in a block with no `criterion:` line, by a first line that is its checkbox text; an empty receipt file is such a receipt, and so is one that also names a test file too large to read. A receipt file too large to read is not: it is sent back. That retry is written with the reason "the receipt names none of the issue's criteria", spends no `review_rounds` and sends nothing to the build session, which could not change the receipt. The first message of each turn says that a receipt file already there is from an earlier turn that was not accepted, and that the session writes the whole file again. On a healthy machine the retry uses the same workspace. A stored setup exit 0 is not run again, on that machine or on another. A machine unreachable for 5 minutes frees the slot, as a gate does today. The receipt and the setup exit already stored are kept. A new workspace on the next machine does not run `provision` or `gate` again.

A gate session that stops in `waiting for you` sticks at once with `gate-session-waited`. It spends no `review_rounds`. Placement failure, a turn that produces no receipt, a turn whose receipt names none of the issue's criteria, and a machine lost before the receipt is stored share the gate's could-not-run count; the fifth sticks `gate-could-not-run`. A review session that ends with no result file counts on the review's own could-not-run count; the fifth sticks `review-could-not-run`. A receipt the factory rejects is not in that count: one in which at least one block names a criterion of the issue, or a receipt file too large to read, is sent back as today.

The factory archives the workspace on send-back and on ready. A stuck run keeps its workspace.

`limits.minutes` counts the gate session's receipt turn. It does not count the suite wait, and it does not count the review session. The review session is stopped at 50 minutes, and that stop is a could-not-run, not a spent review round. If `limits.minutes` runs out during the receipt turn, the run sticks the way a hung build session does today.

### The receipt

Before placement, the factory reads the issue body. The criteria are the lines under a heading `## Acceptance criteria` that match `- [ ]` or `- [x]` at the start of the line. The heading match is case sensitive. A nested line is not a criterion. No such heading, or no such lines, stops the run `needs-info` before a gate workspace is placed. The comment is `The issue has no acceptance criteria.` The draft pull request stays open.

The session writes `.factory/ac-receipt.txt`, a path from the top of the gate worktree (the folder `git rev-parse --show-toplevel` prints), whatever folder the session's shell is in. A receipt in a `.factory` folder anywhere else is a write outside `.factory/` and sticks the run with `gate-session-wrote`. One block per criterion, blocks separated by a blank line:

```text
criterion: <the checkbox text, trimmed>
test: <path in the git tree at this commit>
implementation: <path in the git tree at this commit>
result: pass
```

A criterion the issue does not ask the suite to run uses `test: verified <path>` instead of a test path. The path after `verified` is one file in the git tree at this commit, never a folder. For a criterion that says something is deleted, absent, or that a command prints nothing, the path is a file that stays and shows it, such as the file a symbol moved into or a file that used to import what was removed. A block may repeat `test:` and `implementation:`. A failure uses `result: fail` and a `reason:` line. A block's first line may be the checkbox text without `criterion: `: when the block has no `criterion:` line and its first line, trimmed, is exactly the text of one of the issue's criteria, that line is the block's criterion, whether or not it holds a colon. Any other first line is read as a field, as before, and a criterion's text anywhere but first in the block, without its prefix, is not a criterion line.

A criterion fails when anything it asks for that a file at the commit can show is missing, incomplete or wrong: code, a test, a doc, a config. The session runs no suite, has no GitHub token and sees no pull request, so some results are out of its sight: whether a command, a test or CI passes, what the pull request says, a measurement, or a check a person makes. Not seeing one is not a failure by itself. No commit can fix it, so the build session would report the same commit and the run would stick `gate-no-change`. The session judges every part the tree can show, and judges behaviour by reading the code, whether or not a test runs it. A test or case the criterion asks for that is not in the tree is a failure, never `not seen here` or `needs a person`. Only when each of those parts is there and right, and all that is left is a result it cannot see, does it write `result: pass` with one `reason:` line of one of two kinds. What the factory itself gets a result of on this commit depends on how the attempt is gated, not on the project's files in the worktree: a CI attempt reads the checks the factory's own `factory.required_checks` names, and a local attempt, a local fallback while `factory.gate_in_ci` is on included, runs the commands under its own `factory.provision` and `factory.gate`, in order. The first message carries that list, the factory's list: one `check: <name>` line per check on a CI attempt, or one `command: <command>` line per command on a local attempt, each command hidden as the ledger hides text and put on one line. An empty list says the factory runs nothing on the commit, so every result the session cannot see needs a person. `reason: not seen here: <what it could not see>` is for a result something on the factory's list gives on this commit. `reason: needs a person: <what it could not see>` is for everything else it cannot see: the pull request's text, a measurement, a person's check, or a check or command that is not on the factory's list, whatever the project's files say. When it cannot tell which it is, it writes `reason: needs a person: <what it could not see>`. When one criterion has both kinds, the line is `reason: needs a person:` and names only the part the factory's list does not give. Either line names a result and never something missing from the tree. That block names files in the tree at the commit. `test:` is a test's own file when the criterion asks for or names a test the suite runs. For a whole command, a CI job, the pull request's text, a measurement or a person's check it is `test: verified <path>` with the file closest to the criterion. `implementation:` is the file that does what the criterion asks for, or that same closest file when no other fits. The suite result covers only what the project's required checks, or its `factory.provision` and `factory.gate` on a local attempt, run. Nothing in the factory checks any other command, the pull request's text, a measurement or a person's check. When the factory accepts a receipt, it writes the criterion and the words after `needs a person:` of each passing block with that prefix as `gate-receipt-needs-person <k> <json>`, before `gate-receipt-passed <k>`. A receipt with none writes no step, and a `not seen here:` line is neither stored nor posted. A crash between the two steps and a second read of the receipt leave one list for that k. A session retried before its receipt passes leaves no list from an earlier read. When the secret store cannot be read, the factory writes neither step and reads the receipt again later. The gate results comment on the pull request then ends with the heading `**Needs a person before merge**`, the line ``The factory did not check these on `<short head>`:``, and one `- [ ] <criterion>: <what>` line for each item, or `- [ ] <criterion>` when the words are empty. The list is the one of the attempt and commit that passed, and a CI attempt and a local attempt post it the same way. An attempt an arbiter's ruling opens on the same commit reuses the sent-back attempt's accepted receipt, so it keeps that receipt's list and posts it. With no list the comment is as it was. The criterion and the words are untrusted text. Each is cut to one line of at most 200 characters, as a failed check's fields are, then broken with a zero-width space after each `&`, `]`, `<`, `@` and `#`, after the `:` of `://`, and inside `www.` and `GH-`, so it opens no Markdown link, autolink (`://` or `www.`), issue reference (`#` or `GH-`), entity, mention or HTML comment. No entity or backslash escape is added, so text in backticks reads as written. At most ten are listed, then `and <n> more`. The step keeps the list as the comment shows it: each text already cut, and only a count for any past the tenth, so a long reason still fits the ledger and is never lost. Each text is hidden as the ledger hides text before it is cut, so a secret in it is hidden whole, and the step's JSON writes each `@` as `\u0040`, so the ledger's URL redaction cannot run from a link in one text into the next and the list always reads back. Whoever merges checks those against the issue. Ticking a box does nothing, and it does not change when a run is marked ready. A merge loop does not check them, so such a criterion can merge unchecked.

The worker read returns the file. The factory accepts it only when every criterion line has one block whose `criterion` text matches that line after trim, every path exists in the git tree at the commit (`git cat-file -e`), and every `result` is `pass`. A path that exists only as an untracked worktree file does not count. A `test:` path that names a suite test fails the criterion when that test is ignored, skipped, or not executed by the suite. A `test: verified <path>` line is only for a criterion the issue does not ask the suite to run, or one whose result the session cannot see and that names no test the suite runs. The factory checks `<path>` with `git cat-file -e` at the commit, as a blob. It does not grade whether the test asserts the criterion.

The read is a new worker route. Its `*_SINCE` constant is set to `PROTOCOL + 1` on the day it is built. An older worker answers that it has no such route, and placement does not pick that machine.

### The review session

The factory does not act on a check result while the receipt turn is still running. A red check that finishes during the turn is held. If the receipt then fails, that held check is dropped and spends nothing. If the receipt passes, the held check is the suite result.

When the receipt has passed and the suite has not failed (in parallel with pending CI on a CI attempt, or after setup exit 0 on a local attempt), the factory calls the worker's review start with the round's token and poster (P2b R7, R9). One commit has at most one review session. The worker runs all three steps of the round, and the session only watches:

1. **Worker, with the token, before the session starts.** The worker makes `<data dir>/reviews/<workspace>/<id>` and runs `foundryd review-round prepare .factory/review-request.json <folder>/tree`. That mode makes an empty repository in the folder with `git init --template=` and copies the base's tip and the head into it by SHA from the gate worktree, `git fetch --no-tags <gate worktree> <base_sha> <head>`, hardened, tokenless, with `GIT_NO_LAZY_FETCH=1` and `GIT_ALLOW_PROTOCOL=file` on that call only. The copy is by git's transport only, so each object is hashed again and no ref, replace ref, grafts file, config, attributes or hook comes with it. A failed fetch, a shallow result or no merge base is exit 3. The repository's `origin` names the pull request's GitHub repo, for review-gate to read the name from, and nothing is fetched from it. It then adds a detached worktree at the head at `<folder>/tree`, and runs the `.review.md` diff check (exit 13) there. `pr-state --poster <poster>` runs from the gate workspace into `.factory/review-state.json` (exits 12 and 4). A stored head the round's repository lacks, as after a rebase, is copied in by a second fetch of that one SHA under the same rules; a failed second fetch is a log line and the round goes on. Then come the unchanged-head check (exit 14) and the `review/<N>-<attempt>-<k>` ref in the round's repository (`git branch --force`, no checkout). When step 1's read is a saved round on the head that is not open, holds no open blocker or action, and can be written as a result (it has a comment URL, a status and a score), `prepare` ends there instead of making the ref: it writes that round as `.factory/review-result.txt`, with the commit, the saved round's exit (0 for done at 5/5, 7 otherwise), step 1's state line, the saved round's open findings and its last line, runs no `review`, and no session opens (P2b step 3). Every `.factory/` file stays in the gate workspace. `.factory/review-request.json` holds no token. A failure writes `.factory/review-result.txt` with its exit and no session opens.
2. **Worker, with no token, while the session watches.** The worker opens a P1 session in the gate workspace, visible in the Foundry UI. Its environment is `helpers_off_env` plus model access, with no `GH_TOKEN` and no `GITHUB_TOKEN`. The worktree stays detached. It starts with `--tools Read` and `--setting-sources ""`: it can read, but it cannot run a command or write a file, and the pull request's settings and hooks do not load. Its first message tells it to read the live report, `.factory/review-out/report.md`. While `review` runs, the worker looks at `<out>/status.json` and the report every ten seconds. When the phase there has changed, or when the report has changed and three minutes have passed since the last message, it types one fixed message telling the session to read the report again. It reads each file only when the file and the folders above it in the worktree are not symlinks, and only its first MiB. A busy session is asked at the next look. A send that fails is not tried again, since it may have typed its line: the next phase change, or the next changed report three minutes on, asks again. A session that is gone is not asked again. No message is sent once the status says the round is `done`, `aborted` or `incomplete`, and none starts after `review` exits; one already being typed then can still reach the session before the worker ends it. Each message is one model call through the gateway. Beside it, the worker runs `foundryd review-round review .factory/review-request.json <folder>/tree` as its own child, from the gate workspace, with `GITHUB_TOKEN`, `GH_TOKEN` and `FOUNDRY_GIT_TOKEN` taken out of its environment. That mode runs review-gate's `review` with an argument vector, never a shell, so no pull request text is typed or parsed by a model or a shell. review-gate's `review` runs in `<folder>/tree`, with `--state-file` and `--out` pointing back into the gate workspace. It writes `<out>/verdict.json` and `.factory/review-reviewed.txt`, which names the commit and `review`'s exit code. The worker passes the same tree to `post`, and removes the folder when the round ends: done, findings, lost, timed out or stopped. A folder a crashed worker left is removed when the next round in that workspace starts, and never reused, and the first such round after the daemon starts removes every one first. The round's own repository closes tampering a session left in the shared `.git` before the round, not a same-user process acting during it (`P1-core.md`, "Security").
3. **Worker, with the token, after the session.** When its `review` child exits, the worker ends the session. It posts only when that child exited with a code, not on a signal, and `.factory/review-request.json` and `.factory/review-state.json` still hold what step 1 wrote. Then it runs `foundryd review-round post .factory/review-request.json <folder>/tree`. That mode first reads `pr-state --poster <poster>` again, without rewriting `.factory/review-state.json`. When that state holds a saved round on the reviewed head, it runs no `post` and posts nothing, unless that is the round step 1 read and it is open (a person settled every finding it left open) or has no status. A round other than step 1's (another round number, or a round where step 1 read none or one on another head) is one that a round which left a gate machine that only looked gone posted there; step 1's own round that is not open was posted before this round began, and reaches this step only when it cannot be written as a result, since `prepare` ends the round at step 1 on one it can write. Either way, it writes that saved round as `.factory/review-result.txt`, with the commit, step 1's state line, the saved round's open findings and its last line, and exit 0 for done at 5/5, 10 for open, and 7 otherwise. Such a round with no comment URL, status or score, or one that is open with no open blocker or action, cannot be written as a result, so it is a lost round, never a post: exit 7 when the `review` child finished with a verdict to post, and the review's own exit code when it ended incomplete (11), failed (6) or out of time (8), with no findings and no last line, which leaves a posted round the run never read (P2b's known gap, #1148): the next review on the head stops when that round holds an open blocker or action, ends at step 1 with that round as its result when it is not open and can be written, and otherwise reviews the head again, then posts a second round on it when it is open or has no status, and is a lost round again when it is not open but has no comment URL or score, so every retry of the head ends as could-not-run until a person acts. A failed read exits as step 1's does, 12 for a handoff, 8 when its minute runs out and 4 otherwise, and is a lost round, never a post. The read also runs when the `review` child ended without a verdict to post (incomplete, failed or out of time): a saved round on the head that it can write is the result all the same, so a review that fails on a head that already passed does not hide the pass, and otherwise the exit is the review's own and nothing is posted. With no saved round on the head, or only the one step 1 read when it is open with every finding it left open settled by a person, or has no status, it runs `post --poster <poster>`, then writes `.factory/review-result.txt`. Otherwise the round is lost. The read has a minute and `post` two: `review` stops three minutes before the round's limit, and the post mode's own limit is three minutes.

The worker holds the token from the start call in memory only. A worker restart between steps 1 and 3 loses it, and that is a could-not-run. Every review-gate call is `python3 -P`, the issue body is appended under `## Issue #<N>`, and the exits are 0 and 10 to 15. The session has only the Read tool, so it starts no process; the worker's own steps still run as the machine's one OS user (`P1-core.md`, "Security"). Reviewers still run with the cut environment from P2b R7, and the factory passes no `--maker-model`. The session's model is the fleet model. A write outside `.factory/`, or a commit in the gate worktree, during the review session sticks the run with `gate-session-wrote`, as it does for the receipt turn.

The worker's `post` step writes `.factory/review-result.txt`. `prepare` is the other step that writes it with a round's result: when step 1 reads a settled saved round on the head it can write, `prepare` writes that round as the result and the round ends there. The file holds the commit, the exit code, the `review-gate-state:` line when that exit prints one, the finding lines, and the last line. Exits 12 and 13 have no state line. The worker returns those bytes. Issue #956 parses the file. The send-back's finding text is the finding lines. The result file sets the review's outcome: exit 0 with a 5/5 last line, in a result file that names this commit, is the only review pass, and the posted comment on GitHub must confirm it. The factory does not read either session's turn. Before a pass, the factory checks the posted 5/5 on GitHub: it reads the pull request's comments, takes the oldest `<!-- review-gate-v2:comment -->` comment by the expected poster (`review_poster().login`) and its last state block, and requires a round that is `done`, scores the integer 5, and names this head. A comment review-gate cut to fit GitHub's limit has a last state block with neither `status` nor `score`; its verdict line, the first line under the marker after any `>` warning, must then read `score **5/5** · round <N> · done`, where N is the block's round, and the block must name this head. A block that holds `status` or `score` is read alone. A result file with no such comment is a could-not-run that records the round's `review-saved` step but no `review-passed`, and leaves the pull request a draft. The next round on the head may name that saved round or the one saved before it, since review-gate reads whichever round GitHub shows (P2b, "The review state changed under the run"). Comments or a poster that cannot be read wait as `gate-unseen`, and a poster that can never be named is a could-not-run. A round already recorded `review-passed` is not checked again. The check stops a forged result file only while the poster is the project's GitHub App, whose token reaches only the worker's `prepare` and `post` steps and never a session (P2b R7). When the repo has no App and the poster is a project login, any process that holds that login's token can post a matching comment, so the check then gives no forgery protection.

Each pass asks the worker to finish the round: still running, done, or lost. A worker that holds no round for the commit, after a restart for one, answers done when `.factory/review-result.txt` names that commit, and answers with an error when that file is there but cannot be read: only the round's own steps write that file, and the start call removes an earlier result and reviewed file before it answers. A process left running that rewrites the file is the same-OS-user risk (`P1-core.md`, "Security"), and the factory checks the posted 5/5 on GitHub before a pass, so a rewritten file with no posted round on this head is a could-not-run. The factory then reads that result as usual, so a round that posted before the restart is not counted as lost and asked again. Lost, a `review` killed by a signal, a request or state file changed while the session watched, or a round open for 50 minutes is a could-not-run. A machine that does not answer the state or result read waits, as a gate's does, and is a could-not-run once it is gone. The next round, after the could-not-run backoff, is asked of that same machine, since the session runs in its gate workspace, even when the machine is still gone for `MACHINE_GONE_AFTER`. A pass is about 30 seconds, so the backoff of 1, 2, 4 and 8 passes lasts about 7.5 minutes, and a gate machine back within about 12 to 13 minutes of going away carries on with no person. One gone longer sticks `review-could-not-run`, with a reason that names the gate's machine as unreachable, and needs a re-ready. The session round left on the gone machine is ended once that machine answers again, and is written `gate-archived`. A read the worker answers with an error waits `UNSEEN_PASSES` passes, each written as `gate-unseen`, and then is a could-not-run, so one failed poll does not drop a round that is still running or has posted. Before it counts one, the factory reads the workspace's status, and a write outside `.factory/` or a commit sticks `gate-session-wrote`. A moved head, a closed issue, a stop, or an archive ends the session and stops the worker's round, so it posts nothing. The stops in P2b for rounds spent, no progress, an unchanged head, a changed `.review.md`, a disputed finding, a handoff, and a round that could not run still apply.

Issue #954's `review-round` subcommand is kept, split into the `prepare`, `review` and `post` modes above. Its separate review workspace and setup kind are gone. Issue #956 parses the result file.

## Send-back

If the gate session is still open, the factory ends it. It sends one message to the build session.

- `The acceptance receipt failed`, then the failing blocks. A receipt is sent back when at least one block names a criterion of the issue, or when the receipt file itself is too large to read. A receipt that names none of the criteria is never sent back: its turn is retried ("The gate session"). When the receipt file, or a test file it names, is too large to read, the send-back names only the files too large to read, not the failing blocks. Otherwise it lists each missing, failed, duplicate or malformed block.
- `The factory gate failed`, then the suite output or the failing check names, as today.
- `The factory review found`, then the open findings, as P2b specifies.
- `The factory arbiter ruled`, then the findings the arbiter ruled stand, with its reasons (`arbiter.md`, A8).

Once a receipt failure is recorded for a commit, a check result for that same commit sends nothing and spends nothing. The builder's next commit starts a new suite.

The build session fixes the branch and pushes, or stops `FACTORY-STOP: stuck`. It does not settle. A stop that disputes open findings asks the arbiter for a ruling when the fleet's **Disputed finding** mode is `rule` with Pause off and the project names a Director login that passes `director.md` D10 (`arbiter.md`, A1). The new commit drops the receipt, the suite result, and the review on the previous commit.

A later `FACTORY-DONE` on the same commit, after a failed receipt, a red suite, or open findings, sticks the run with `gate-no-change`. No second receipt and no second review session. After a send-back for failed required checks, the factory first reads the required checks on that commit again: when none of them is failed now, as after a CI re-run, the commit is gated again and does not stick. A read that fails decides nothing and is asked again next pass.

| Event | Spends |
|---|---|
| Suite red, CI or setup exit non-zero | 1 `gate_retries` |
| Receipt fails | 1 `review_rounds`, no `gate_retries` |
| Review findings open | 1 `review_rounds`, no `gate_retries` |
| The commit the builder pushes after a send-back | nothing |
| That new commit's suite is red | 1 `gate_retries` |
| Head or base moves while the checks that started at the push are still pending, before the review session has started, including during the receipt turn | nothing. On a CI attempt the free window ends when `review-session-started` is recorded. A cancelled run on the old commit is not a red suite. The receipt turn ends if it is open. The old receipt and suite result are dropped. The next attempt starts at "Choosing the gate". This row does not cover a move during the review session or after review-gate has posted, even when a re-read is still pending |
| Head moves during the receipt turn once checks are no longer pending, or during the receipt turn of a local attempt | 1 `gate_retries`. The receipt turn ends. The attempt is dropped. The next attempt starts at "Choosing the gate" |
| Head moves during the review session, during the local setup, or after review-gate has posted | 1 `gate_retries`, no `review_rounds`. The result is dropped. A failing setup exit on that old commit spends nothing more |
| A check result for a commit whose receipt failure is already recorded | nothing |
| An arbiter ruling | nothing |

With the default, the tenth receipt failure or open review sticks `review-rounds-spent`. When the last one is a receipt failure, the comment lists the failed blocks and has no review URL. `review-no-progress` compares saved review rounds only, not receipt failures. `gate_retries` exhausted by a red suite or a moved head sticks the run with the gate reason, as today.

## Ready

On a CI attempt the factory marks ready when, on one commit, the receipt passes, the result file is 5/5 and GitHub shows that 5/5 posted on that commit, and a check read taken after that post is green. When the suite turned green before 5/5 was posted, a pending re-read after 5/5 waits for the rest of `checks_minutes`, and at least 5 minutes, or `checks_minutes` when that is shorter. When 5/5 was posted while the suite was still pending, the wait continues within `checks_minutes` from when the CI wait began. A GitHub read error is asked again next pass inside that budget. A conflict uses the conflict send-back. A head that moves during the review session or after review-gate has posted spends 1 `gate_retries`, the result is dropped, and the next attempt starts at "Choosing the gate".

On a local attempt the factory marks ready when the receipt passes, the result file is 5/5 and GitHub shows that 5/5 posted on that commit, and the setup exit 0 was for that same commit.

It posts the results comment, including `review-gate: round <n>, 5/5`, moves the label to `factory:pr-open`, and ends the build session. The gate session has already ended.

## Changes to other documents

- `docs/specs/P2-factory.md` step 5. With `review_gate` on, the gate workspace holds the session and, on a local attempt, the setup terminal before it. The pass condition is the four artifacts.
- `docs/specs/P2b-review-stage.md`. The review workspace is replaced by G1. R2, R5, R7, R8 and R9 are amended for the review session. R10 is replaced by the counting rule above. The launch line quoted there is replaced by the line in "The build session". The posted 5/5, no factory settle, the stops, `--poster`, no `--maker-model`, and the machine's `review` field stand.
- `docs/specs/ci-gate.md`. With `review_gate` on, the factory does judge the acceptance criteria, the build session does not run `factory.gate`, a CI attempt does place a gate workspace and take a gate slot, and a local attempt does not also wait for `required_checks`. A cancelled check on a commit whose head has moved spends nothing. Renaming a required check does not end `checks-timed-out` while this key is on. With the key off, those ci-gate rules stand.
- The `factory-build` skill, in `original-solutions/factory-on-paradev`. It follows the launch line above when the line is present.

`review_gate` and `limits.review_rounds` load as issue #952 specifies. The machine field in #953 and `.review.md` in #955 still apply. The verdict rules in #956 still apply, reading the result file. #954's `review-round` subcommand is kept, in its three modes. Its Review workspace is not built. #957's "review after the suite, in a second workspace, with no receipt" is not built.

## Tests

- With `review_gate` off, a CI attempt places no gate session and no receipt.
- With `review_gate` on, a CI attempt places one gate session, runs no setup commands, and the build log does not contain the `factory.gate` list. The session environment has no `GH_TOKEN` and no `GITHUB_TOKEN`.
- An issue with no acceptance-criteria lines stops `needs-info` before placement. The comment is `The issue has no acceptance criteria.`
- A passing block that carries a `reason:` line is accepted.
- The gate session's first message tells a `reason: not seen here:` result, which something on the factory's list gives, from a `reason: needs a person:` one, which nothing on it gives. The list is the attempt's own: a CI attempt's first message names each of `factory.required_checks` as a `check:` line, and a local attempt's, a local fallback while `factory.gate_in_ci` is on included, names each command under `factory.provision` and `factory.gate` as a `command:` line, never the required checks.
- An accepted receipt with `needs a person:` blocks writes `gate-receipt-needs-person <k> <json>` before `gate-receipt-passed <k>`, on a CI and on a local attempt. One with none writes no step. A crash between the two steps, then a second read, leaves one list for that k.
- A list with a link in one text and an `@` in the next reads back whole after the ledger's hiding, and a secret in a text is hidden before the step is written.
- The gate results comment of that attempt ends with `**Needs a person before merge**`, ``The factory did not check these on `<short head>`:`` and one `- [ ] <criterion>: <what>` line per item. A comment with no list, or one for a later attempt whose receipt has none, is as before.
- An arbiter's all-`wrong` ruling on an unchanged commit opens an attempt that reuses the sent-back attempt's receipt. Its results comment ends with that receipt's needs-a-person list.
- A criterion or reason with a newline, `@name`, a Markdown link or `<!--` stays on its line and opens nothing. Each is cut at 200 characters, and an eleventh item is counted in `and <n> more`.
- A `www.` host, an issue reference (`#1`, `o/r#2`, `gh-3`) or an entity (`&#64;`) in a criterion or reason opens nothing.
- A criterion or reason with `<k>`, `#[ignore]`, `a && b` or `\n` in backticks reads as written in the comment, with no entity or backslash escape showing.
- A reason longer than the ledger keeps a step is still recorded, cut, before the pass, and listed in the comment.
- A receipt missing a criterion, naming a path not in the git tree at the commit, or carrying `result: fail` is sent back when at least one of its blocks names a criterion of the issue. The review session is not started. A later red check on that commit spends nothing.
- A receipt that names none of the issue's criteria, an empty one included, retries the turn in the same workspace, sends nothing to the build session and spends no `review_rounds`. It shares the gate's could-not-run count with a turn that writes no receipt, and the fifth sticks `gate-could-not-run`. A receipt that names none of them and names a test file too large to read is retried the same way; a receipt file too large to read is sent back.
- A passing receipt and a red suite are sent back. The review session is not started.
- A passing receipt and a pending or green CI suite open one review session in the gate workspace, after the gate session has ended. Open review findings while CI is pending send back immediately without waiting for CI. A 5/5 review while CI is pending waits for CI to turn green before marking ready, and a subsequent red CI sends back the CI failure. A red CI while the review is running stops the review session and sends back the CI failure without double-spending. The token is only in the worker's `prepare` and `post` steps. The session environment has no `GH_TOKEN` and no `GITHUB_TOKEN`, and its first message and every later message name only the live report. While `review` runs, a phase change, or a changed report three minutes after the last message, sends the session a message to read the report again. The factory reads `.factory/review-result.txt`, not either session's turn.
- The worker runs `review-round review` as its own child with no token, and it writes `.factory/review-reviewed.txt` naming the commit and the exit. `post` refuses a reviewed file for another commit. The review session's command line has `--tools Read` and `--setting-sources ""`, and a gate session's keeps `--setting-sources project,local`. A reviewed file or verdict written while `review` runs posts nothing, and a request or state file changed is a lost round.
- A worker that lost the token, or a review session open for 50 minutes, is a could-not-run and spends no review round.
- A gate machine below `REVIEW_SESSION_SINCE` at the review session's start, or gone for `MACHINE_GONE_AFTER` during the review, is a could-not-run, and the next round is asked of that same machine. No other workspace is created for the review.
- With `review_gate` on, a pass whose attempt has no gate session sticks at once with "the pass has no gate session to review in".
- A write outside `.factory/`, or a commit, during the review session sticks `gate-session-wrote`, whether the round ended done, lost, or timed out.
- Exit 0 with a posted 5/5, then a green re-read, marks ready on a CI attempt. A red re-read is sent back. A pending re-read waits inside the rest of `checks_minutes`, and at least 5 minutes, or `checks_minutes` when that is shorter.
- A local attempt runs `provision` and `gate` once. The session starts only after exit 0. Ready does not read GitHub checks.
- A write outside `.factory/`, or a commit in the gate worktree, sticks `gate-session-wrote`. The workspace is kept.
- A second `FACTORY-DONE` on the same commit after a send-back sticks `gate-no-change`. After a send-back for failed required checks it sticks only when a fresh read still finds a required check failed on that commit; when they now pass or are pending, the commit is gated again.
- With the default, the tenth receipt failure sticks `review-rounds-spent` with the failed blocks and no review URL. A red suite with no `gate_retries` left sticks with the gate reason.
- A worker that does not serve the new read is not placed.
