# The merge queue and the Release Manager's order

Product: Foundry. A change to P2's Ready for merge. A project with the queue on merges its factory pull requests one after another, each tested on top of what lands before it. The Release Manager, a read-only session like the Director's, decides the order. Code does every write.

Status: draft, version 2, 2026-12-24. Drafted by Claude from Tom's brief in chat, against `main` at `d834c4ad9`. See [docs/specs/README.md](README.md) for build status.

This is the first of two specs. The second gives the Release Manager releases: when to cut one, its notes, and watching it reach the fleet. Nothing here depends on it.

## Why

Measured on `original-solutions/foundry` on 2026-12-24.

| What | Number |
|---|---|
| `check.yml` runs on `main`, from 2026-12-19, that failed | 22 of 200 |
| Last required check finished to merged, the last 120 merged pull requests | median 2 minutes, 90th percentile 1.2 hours |
| Opened to merged, the same 120 | median 2.3 hours, 90th percentile 9 hours |
| One `check.yml` run on a pull request, the same 120 | median 19 minutes, 90th percentile 30 minutes |
| Merges less than 20 minutes after the one before | 70 of 119 |
| Merges that were factory branches (`fac/`) | 97 of 120 |

Two things follow.

- **The queue is for a `main` that stays green, not for a shorter wait.** Pull requests that are green alone break `main` together: the runs opened for this spec failed to compile, one because two changes declared the same field, one because a struct had gained a field that another change's literal did not set. A red `main` then holds the next release and shows as a red check on every branch built from it. Not all 22 failures have been classed; some are flaky tests, which a queue does not fix.
- **Order matters only when pull requests overlap in time**, which they do here in bursts. The rest of the time the queue holds one and there is nothing to order.

A replay of the 97 factory merges, each taking the time its own checks took (at most 45 minutes), shows what testing before each merge costs:

| Tested at once | Added wait, median | 90th percentile | Longest |
|---|---|---|---|
| 1 | 59 minutes | 264 minutes | 307 minutes |
| 2 | 22 minutes | 60 minutes | 79 minutes |
| 3 | 20 minutes | 34 minutes | 47 minutes |

So the queue tests three at once (Q7). One at a time is simpler, and too slow for the days that matter.

## Goal

With the queue on, a ready factory pull request reaches `main` with no person, unless it is one a person must see. The queue sends a merge only when the exact result it is about to make has passed every required check.

One gap stays open. GitHub's merge call can pin the pull request's head and not the base, so a person who merges in the second between the queue's last read and its send can still make an untested combination. The queue finds that at once, says so on the board, and tests everything behind it again.

Exit criterion: over two weeks on foundry with `merge_queue: auto`,

- no commit the queue merged has a `check.yml` run on `main` that fails, other than by a flaky test or through the gap above; each failed one is listed with its cause;
- the time from Ready for merge to merged is reported, with its median and 90th percentile, beside the numbers above;
- pull requests sent back by the queue are reported by cause, with how many were flaky;
- the Release Manager's orders are reported: how many it gave, how many differed from the rule order, and the reasons for those. With at least 30 orders, and fewer than one in ten different, Tom decides whether to keep the session or the rules alone. Fewer than 30 is reported as not enough evidence.

## Scope

In: the queue, its rules, its candidate branches and its merges; who may join without a person; the Release Manager's session and its order; the project's settings; the board.

Out:

- Releases. The second spec.
- Pull requests with no factory run (23 of the 120). A person merges those as today; Q9 says what the queue does when they do.
- Merging past a ruleset or a required check. Foundry never passes an admin override.
- GitHub's own merge queue (see "Not GitHub's queue").
- Batches that merge several pull requests on one check run.
- Starting, stopping or reprioritising builds.
- The Release Manager holding a pull request back. Its order already says what goes after what.
- Merging without a candidate when the head already contains the tip. It saves one check run, and can be added once the queue has run.

## Not GitHub's queue

GitHub's merge queue was the first design. It is not used, for two reasons:

1. It takes no commit message. `AGENTS.md` forbids co-author trailers, and #1922 removed them by having Foundry write the squash message. A queue merge uses the repository's default message.
2. It is offered to private repositories only on Enterprise Cloud, so a private project could not turn it on.

The price is the gap in Goal: GitHub's queue owns the last step and has no such gap.

What Foundry needs is small: a branch for each pull request being tested, and a check that `main` is where the test began.

## Decisions

| # | Question | Decision |
|---|---|---|
| Q1 | The setting | One per project, in Settings → Projects, stored on `ProjectFactory` in the fleet's settings: `merge_queue`, one of `off` (the default: everything is as today), `press` (only a person's press adds a pull request) and `auto` (a ready pull request joins by itself, unless Q3 holds it). It is not a key in `.dw/config.yml`, so no pull request can change it. A second field, `release_manager`, on by default, says whether the Release Manager orders the queue; off means the rule order of Q6 |
| Q2 | Who can be in the queue | See the table "What each merge needs". It is judged when a pull request joins, on every pass while it is in the queue, and right before its merge. One that stops meeting it leaves at once, and may join again when it meets it. Mergeability GitHub has not worked out yet is waited for, as CN8, 9 has it |
| Q3 | What waits for a person under `auto` | Three things. Its diff touches a protected path (CN10). Its passing receipt lists an acceptance criterion that needs a person (CN8, 12). An instructor wrote on the pull request, or on the issue since it was first set to `factory:ready` (ADR 0148's rule, unchanged). Evidence that cannot be read, a `merge` block in `.dw/config.yml` with any problem, and a project with `review: off` hold it too. The card says which |
| Q4 | A press | It waives the holds of Q3 that stood when it was made, for that head only. An instructor's words after it hold the pull request again. A new head needs a new press. **Take out of the queue** holds that head until a press |
| Q5 | The other merge paths | While `merge_queue` is not `off`, the queue is the only path in Foundry that merges. `autonomy: merge` is not acted on, and Settings says so. `POST /api/factory/runs/{id}/merge` refuses, whoever calls it, with `This project merges through its queue.`, so an old page cannot go round it. With `off`, CN8, CN9 and that route are unchanged |
| Q6 | The rule order | First, one marked **Merge next**, the earliest mark first. Then any that has waited over 4 hours, the longest first. Then the number of open issues its issue blocks, by the coordinator's issue snapshot (P2d), most first. Then the longest at Ready for merge. A tie goes to the lower issue number. The first two rules hold over the Release Manager's order too, so nothing starves |
| Q7 | The window | The first 3 in order are being tested. It is one constant. An order, or **Merge next**, changes what enters the window next, and never moves one that is in it |
| Q8 | The proof | A pull request merges only when the exact commit content the merge will make has passed every required check. See "How it works" |
| Q9 | Someone else moves the default branch | When the tip is any commit other than the one the queue last tested from or made, every candidate is stale and the window is built again. A merge on GitHub, a release bump and a pushed commit are all this one case. A result from a stale candidate is thrown away |
| Q10 | A required check fails | Only a check that completed as a failure counts. The candidate is built once more, because some failures are flaky. On a second failure the pull request leaves the window and those behind it are built again without it. If what it was tested on is known to pass that check, it is sent back (Q11). If that is not known yet, it waits for the answer: passing sends it back, anything else returns it to its place |
| Q11 | Sending back | The run gets a feedback round, by the path **Resolve conflicts** uses today, because its build session has ended by then. The message names the failed checks, links the candidate's run, and tells the session to merge the default branch in first, because the failure may only show in combination. A run is sent back by the queue at most twice, counted over the whole run and not reset by a feedback round. After that it waits for a person, and its card says why |
| Q12 | A conflict | Against the default branch alone, the run gets the Resolve conflicts round without a press, and it counts under Q11. Against one ahead of it in the window, it steps out, and is tried when that one has merged or left |
| Q13 | A check that never finishes | A required check that is missing, cancelled or unfinished `checks_minutes` after the push is nobody's fault. The candidate is built once more. If it happens again the queue stops for that project and the column says `Stopped: {check} did not finish on a foundry-queue/ branch.`, with a **Try again** button. A tip that moves also starts it again. A branch or merge call that GitHub refuses for another reason holds that pull request for a person, with GitHub's words |
| Q14 | A red default branch | The tip is red when a required check has completed as a failure on it. While it is, each candidate is built on the tip alone. One that fails only checks that are red on the tip is not blamed and not built twice: it gives its place in the window to the next one not yet tried on this tip. The first one that is green merges, which the pull request that fixes the branch will be. When all have been tried, the queue waits for the tip to move or a pull request to join. The column says `main is red: {checks}` |
| Q15 | Who decides the order | The Release Manager, for places behind the window, when `release_manager` is on and at least 2 wait there. The queue never waits for it |
| Q16 | Pause | The factory's pause, the project's Factory switch and the coordinating machine's pause stop the queue from building or merging, as CN8, 11 has it. Turning `release_manager` off stops the sessions |
| Q17 | Who writes | The acting coordinator, with the credential the project's comments and labels use. The session holds no token |

### What each merge needs

| Condition | `press` | `auto` |
|---|---|---|
| The factory's own pull request, open, not a draft, from a branch of the same repository, to the default branch | yes | yes |
| The run is at `factory:pr-open`, its issue is open, and no feedback or conflict round is waiting | yes | yes |
| The head is the one the gate and the configured review passed on | yes | yes |
| Every required check (CN8, 3's set, not empty) is green on the head, from a run bound to this pull request as CN8, 3 binds it | yes | yes |
| Every active ruleset on the branch reports that the merging login cannot bypass it (CN8, 8) | yes | yes |
| No unresolved review thread and no review requesting changes (CN8, 10) | yes | yes |
| Nothing in Q16 is paused | yes | yes |
| A person's press on this head, with no instructor's words since | yes | only when Q3 holds it |
| The candidate proof (Q8) | yes | yes |

CN8's other conditions are not asked: a clean council pass, `WIN: high` and `RISK: low` seats, `merge.max_lines`, no settled finding, a build outside Vims, a base equal to the reviewed one, and a ruleset that requires up-to-date branches. The proof stands in for the last two. The rest are Tom's choice of 2026-12-24, and loosen [ADR 0148](../adr/0148-the-factory-merges-only-under-the-councils-merge-rule.md) for a project that sets `auto`.

Every key is read from the default branch's tip, as CN8 has it, and again before each merge. Changing the setting judges every waiting pull request again: one that joined by itself under `auto` waits for a press under `press`.

## How it works

### Candidates

A candidate is one commit with one parent: what the default branch will hold once this pull request is squashed onto it. The coordinator makes it with GitHub's API and no clone:

1. Create the ref `foundry-queue-build/<n>-<k>` at the commit it builds on. `k` counts the builds of pull request `n`.
2. `POST /repos/{owner}/{repo}/merges` into that ref, with `head` the gated commit. 201 gives a merge commit and its tree. 409 is a conflict (Q12). 204 means it adds nothing to what it is built on: against the tip it waits for a person, and against another candidate it steps out as in Q12.
3. `POST /repos/{owner}/{repo}/git/commits` with that tree and one parent, the commit of step 1.
4. Create the ref `foundry-queue/<n>-<k>` at the new commit, and delete the ref of step 1.

The first candidate is built on the default branch's tip, the second on the first candidate, the third on the second.

One parent matters twice. A merge commit would carry the pull request's own commits into the next candidate's history, and git would then merge a stacked branch differently in the test than in the real squash: one that reverts part of the branch below it could test one result and land another. And the branch the workflow watches is pushed once, at a commit nothing else has, so it cannot cancel another commit's run through `check.yml`'s concurrency group, which is the commit.

The project's workflows run on a push to `foundry-queue/**`, for every required check; `check.yml` gains it under `push: branches:`. A candidate's check counts only from a push run on that ref and that commit. `success` is green. `skipped` and `neutral` are what CN8, 3 makes of them.

### The merge

The front candidate is green. On one pass the coordinator reads the conditions of "What each merge needs" again, then, as its last read before the send, the default branch's tip. The tip must be the commit the candidate was built on or, when it was built on another candidate, the commit the queue made by merging that one, which was seen to match it.

Then it writes `merge-sent` and sends CN9's call: `PUT /repos/{owner}/{repo}/pulls/{n}/merge`, squash, `sha` the gated head, with Foundry's own message. A refusal, a lost answer and a restart are handled as CN9 has them, and it never sends a second merge for a head. Either way the pull request leaves the window for a person, and the queue goes on from the tip as it finds it.

After the merge it reads the new commit. It matches when its parent is the commit the tip was read at and its tree is the candidate's. Then the candidates behind it stand, because each was built on the same content and history, and the tip counts as green. When it does not match, someone merged in the gap: the merge stands, the window is built again, and the board says `#{n} landed on a commit it was not tested on` until the default branch's own checks finish on it.

A merged run posts CN9's comment with the revert command.

### State

What each pull request did is in its run's ledger, with its head: joined, and by a press or by itself; candidate building, written before the first call; candidate built, with its commit, its tree and what it was built on; its result; left, and why; sent back; and CN9's merge steps. The order, the **Merge next** marks, the presses and the take-outs are one queue record per project, kept and handed over as the Director's records are.

A new coordinator reads both and carries on. A candidate that was being built and has no built step is built again under the next `k`. It merges on no candidate whose built step it does not hold. A branch is deleted when its pull request leaves the window, and a pass deletes a `foundry-queue/` or `foundry-queue-build/` branch only when a step in this project's ledgers names it and nothing in the window uses it. Waits are measured as `checks_minutes` is today, never by comparing machines' clocks.

## The Release Manager

It starts as the Director's `needs_info` session does ([director.md](director.md), D3 and D14): a fresh P1 session, `--tools Read,Grep,Glob`, `--setting-sources ""`, no `GH_TOKEN`, a detached worktree at the default branch's tip, a gate slot, never on Vims. Its model is `opus`. It is stopped after 5 minutes.

**When.** At least 2 pull requests wait behind the window, and one has joined, left or changed its head since the last answer. One moving into the window is not a reason to ask. One session per project at a time; changes during it are taken together by the next.

**What it is given.** One body file. For each waiting pull request: its number, title and type, its issue's title, its changed paths with line counts, the open issues it blocks, and how long it has waited. The same for those in the window, marked as already being tested. The titles are fenced as unverified text.

**What it answers.** Its last message ends with these lines, for the waiting ones only:

```
ORDER: 2190 2215 2211
WHY 2190: unblocks 3 issues
WHY 2215: small, and shares no file with the others
WHY 2211: rewrites carry.rs, which 2190 also edits
```

The worker checks it. `ORDER` names each waiting pull request it was given once and nothing else, and every one has a `WHY` of at most 200 characters. Anything else is no answer, and the rule order stands. When it is applied, one that has left or changed its head is dropped, and one that joined since goes behind.

**What it cannot do.** Add a pull request, remove one, put one past Q2 or Q3, move one that is in the window, or go over the first two rules of Q6. A wrong order costs time and never correctness, because the proof does not look at the order.

**When it does not answer.** The queue uses the rule order and goes on. It is asked again when the set next changes. 

## The screens

- **Ready for merge column.** With the queue on, cards sort by queue order: the window first, then waiting, then those waiting for a person. The card's line reads one of:
  - `Testing · {k} in the queue`, `k` from 1;
  - `{k} in the queue`, then the Release Manager's reason when it gave one;
  - `Waits for you: {what Q3 found, or why it was put aside}`.
- **Buttons.** A card waiting for a person shows `Add to queue` in place of `Merge`, with the confirm dialog `Merge` has today. A waiting card shows `Merge next`. A card in the queue has `Take out of the queue` in its peek. `Open PR` stays.
- **Column head.** The queue's state when it is not simply running: `main is red: {checks}`, `Paused`, Q13's stop with `Try again`, or the untested landing.
- **Settings → Projects → Merge queue.** `Off`, `When I press`, `Automatic`, and the switch `Release Manager orders the queue`. Turning on `Automatic` says what still waits for a person.

## Protocol and mixed builds

`MERGE_QUEUE_SINCE` gates the settings fields and the button routes. `merge_queue` can be set to `press` or `auto` only when every machine of the fleet that could take the lease, an offline one included, last reported a build that speaks it. An older build would merge outside the queue. Until then the setting shows `Waits for {machines} to update.` A machine on an older build that joins later stops the queue the same way. New record fields and steps follow the invariants in `AGENTS.md`.

## Changes to other documents

| Document | Change |
|---|---|
| A new ADR, amending 0148 | `auto` merges with no person and no council evidence, except for Q3's three, and names every CN8 condition it drops; the candidate proof stands in for "base is the tip" |
| [council.md](council.md) | CN8 and CN9 name Q5; CN10's paths also hold the queue; the diff facts are recorded by the review round of whichever review the project runs, not only the council's |
| [gate-session.md](gate-session.md), Out | "The factory never merges unasked" gains "except by a project's merge queue" |
| [unattended-work.md](unattended-work.md), B1 | the same exception |
| [flow-board.md](flow-board.md) | the Ready for merge column's order, lines and buttons |
| `AGENTS.md` | the session invariant names the Release Manager session |
| [director.md](director.md), Out | the queue is a factory path, not the Director's, and Pause Director does not stop it |
| `docs/guide/`, `docs/feature-map/` | board, factory and settings pages |
| `~/EA/skills/merge-ready-prs`, by hand | skips factory pull requests on a repo whose queue is on |

## Risks

- **`auto` removes the last person.** What is left is the gate, the review, the required checks, the candidate and Q3. `press` gives everything here but that. The three holds, and a protected-path list that includes `.github/` and `.dw/`, keep a pull request from weakening its own checks unseen. Foundry's own `merge.protected` is empty today: set it before `auto`.
- **Each merge waits for a second check run.** The replay in Why puts that at 20 minutes in the middle and 34 at the 90th percentile.
- **CI load.** Up to 3 more runs at once, each with one macOS job. The plan runs at most 5 macOS jobs at a time. If the trial shows checks queueing, change the window to 2 by hand.
- **A flaky test costs more here**, because it rebuilds the window. A second build of the same content leaves the candidates behind it standing, and a second failure does not. The trial counts these.
- **A session that steers the order from a title.** Titles are fenced, the answer is numbers checked against a list, and order cannot affect what may merge.
- **A build session can still merge** with its own token, as council.md's Risks says. The ruleset is the guard, and this spec does not change it.

## Testing

- Unit: joining, each row of "What each merge needs" and each hold of Q3 on its own, with evidence missing; the rule order with ties and marks; blame with a base that is green, red, pending and gone; the red default branch with the fix fourth in line; a check that never starts; conflicts against the tip and a neighbour; a stacked branch that reverts part of the one below; a tip that moved; words after a press; each setting change with pull requests in the queue; the old merge route; the answer's parser and a stale answer; the 4 hour rule; the send-back limit; each pause.
- Feature: a coordinator that restarts at every ledger step; a hand-over; a lost answer to the merge; a build below `MERGE_QUEUE_SINCE`.
- Against the fake GitHub, which gains refs, branch merges, commits and trees. No test spends a model call.
- By hand, as the first issue of the cut, because the design rests on it. On a scratch repository with foundry's ruleset and the App's credential: the four calls work, also for a change under `.github/workflows/`; the push starts Actions once and cancels nothing; a squash merge's tree equals its candidate's, for a stacked branch too; the message has no trailer; and what GitHub answers when the tip moves before the send.

## Acceptance criteria

1. With `merge_queue: off`, every request to GitHub, card and button is as it is today.
2. Two pull requests that are green alone and break together: the first merges, the second goes back to its build session naming the failed check, and the default branch stays green.
3. No merge is sent unless the tip, as last read before the send, is the commit the green candidate was tested on, or the queue's own matching merge of it.
4. Under `auto`, a ready pull request with none of Q3's holds merges with no press, and one with any of them waits and says why.
5. Under `press`, nothing merges without a press. An instructor's words after a press stop that merge.
6. A pull request merged on GitHub by a person while three are being tested causes a rebuild, and no blame.
7. With the default branch red and the pull request that fixes it fourth in line, it merges, and no other is sent back for that check.
8. The Release Manager's valid order is the order pull requests enter the window, under Q6's first two rules; an invalid, late or missing one changes nothing.
9. A required check that never runs on a candidate stops the queue with its name, and sends nothing back.
10. A squash commit the queue made has no `Co-authored-by:` line.
11. After a restart or a hand-over at any step, no head is merged twice and none is merged without its proof.
12. With the queue on, `POST /api/factory/runs/{id}/merge` sends no merge.
13. A run the queue has sent back twice waits for a person.

## Turning it on

1. The scratch-repository checks pass and every machine that can coordinate runs the release.
2. `check.yml` runs on `foundry-queue/**`, and `merge.protected` names foundry's sensitive paths.
3. Tom sets `press` for a week, then `auto`. No issue sets either.
