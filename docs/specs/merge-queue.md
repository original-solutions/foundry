# The merge queue and the Release Manager's order

Product: Foundry. A change to P2's Ready for merge. A project with the queue on merges its factory pull requests one after another, each as the head that passed the gate. The Release Manager, a read-only session like the Director's, decides the order. Code does every write.

Status: built, and off for every project until a person turns it on. Amended on 2026-12-30 (#2577), as Tom decided that day: a pull request that passed its gate and its review waits for nobody under `auto`, whatever an instructor wrote, whichever files it changes and however a finding was settled (Q3, Q4 and [ADR 0181](../adr/0181-a-merge-queue-on-automatic-asks-nobody.md)). Amended on the same day (#2578) by Tom's decision: a pull request in the queue has passed its gate, so the queue merges its head directly and tests nothing again ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)). The amendment drops Q7 (the window of three), Q8 (the proof), Q9 (a stale candidate), Q10 (a required check that fails on a candidate), Q13 (a check that never finishes) and Q14 (a red default branch tests each pull request alone), with the sections "Candidates" and "A head that holds the tip" and the landing tree of "The merge". "Candidates" now says only what a machine on an older build still does. It also drops the limit of two send-backs from Q11. Amended on 2027-01-02 (#3069): a required check that fails on the gated head is run again once, and then sends the pull request back too (Q11, Q19 and [ADR 0221](../adr/0221-the-merge-queue-re-runs-a-failed-check-once-then-sends-it-back.md)). The numbers of the decisions that stay are unchanged, and Q18 is new. The first design was approved by Tom on 2026-12-24, by merging #2227, after three council rounds; #2259 was the last issue of its cut. Git history holds it. See [docs/specs/README.md](README.md) for build status.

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

The first design read this as a queue for a `main` that stays green. It put each pull request on a branch of its own, on top of the ones ahead of it, and ran `check.yml` there a second time before the merge. In use each pull request waited about 20 minutes for that second run, after a gate, a review and its own required checks had all passed.

Tom decided on 2026-12-30 that the wait costs more than it saves. So the queue does what a person who presses **Merge** down the column does, in a chosen order, and it sends a conflict back by itself.

## Goal

With the queue on `auto`, a factory pull request that passed its gate and its review reaches `main` with no person. It merges on the pass it joins when it is alone and GitHub says it merges cleanly.

**The accepted cost.** Two pull requests that merge cleanly as text can break each other: one renames what the other calls. The queue does not find that. `check.yml` on the default branch tests the newest commit without cancelling a started run (keeping only the newest waiting commit), so a red run on `main` can cover several merges while the queue continues progressing, the column says the branch is red (Q18), and a person or the next pull request repairs it.

Exit criterion: over two weeks on foundry with `merge_queue: auto`,

- each `check.yml` run on `main` that failed on a commit the queue merged is listed with its cause: a broken combination, a flaky test or something else;
- the time from Ready for merge to merged is reported, with its median and 90th percentile, beside the numbers above;
- the conflicts sent back are reported, with how many rounds each pull request took and how many ended stuck;
- the Release Manager's orders are reported: how many it gave, how many differed from the rule order, and the reasons for those. With at least 30 orders, and fewer than one in ten different, Tom decides whether to keep the session or the rules alone. Fewer than 30 is reported as not enough evidence.

## Scope

In: the queue, its rules and its merges; who may join without a person; the Release Manager's session and its order; the project's settings; the board.

Out:

- Releases. The second spec.
- Testing a pull request together with the ones it merges with.
- Pull requests with no factory run (23 of the 120). A person merges those as today.
- Merging past a ruleset or a required check. Foundry never passes an admin override.
- GitHub's own merge queue (see "Not GitHub's queue").
- Starting, stopping or reprioritising builds.
- The Release Manager holding a pull request back. Its order already says what goes after what.

## Not GitHub's queue

GitHub's merge queue is not used, for three reasons:

1. It takes no commit message. `AGENTS.md` forbids co-author trailers, and #1922 removed them by having Foundry write the squash message. A queue merge uses the repository's default message.
2. It is offered to private repositories only on Enterprise Cloud, so a private project could not turn it on.
3. It tests each pull request again before it merges, which is the wait this queue does without.

## Decisions

| # | Question | Decision |
|---|---|---|
| Q1 | The setting | One per project, in Settings → Projects, stored on `ProjectFactory` in the fleet's settings: `merge_queue`, one of `off` (the default: everything is as today), `press` (only a person's press adds a pull request) and `auto` (a pull request that passed its gate and its review joins by itself). It is not a key in `.dw/config.yml`, so no pull request can change it. A second field, `release_manager`, on by default, says whether the Release Manager orders the queue; off means the rule order of Q6 |
| Q2 | Who can be in the queue | A pull request that meets the "To be in the queue" column of the table below. It is judged when it joins, on every pass while it is in the queue, and again right before its merge. One that stops meeting it leaves at once, wherever it is, and may join again when it meets it. A conflict is not judged here: GitHub's answer right before the merge shows it (Q12) |
| Q3 | What waits for a person under `auto` | Nothing about a pull request that meets the "To be in the queue" column. Not what an instructor wrote on it or on its issue, nor an edit of the issue, nor a comment marked as a person's decision. Not which files it changes, protected paths included. Not a finding settled by a Director ruling, nor a receipt criterion that needs a person, nor a receipt or a record of the files read that is missing. Not a problem in the `merge` block of `.dw/config.yml`. The queue reads none of these. A person says no in one of the ways the queue does read: `queue:out`, a review that requests changes or a draft. A comment says no only once the feedback step has read it, and on the pull request only when it was written after the gate passed: it then starts a feedback round, and the pull request is out of the queue until that round's head has passed. See "An instructor's comment is not a veto by itself" under Risks. One case still waits for a press: a project with `review: off`, because nothing scored its diff. So does a pull request the queue put aside itself (Q4) |
| Q4 | A press | Under `press` it is what lets a pull request in: the only thing one that meets the column waits for is that nobody has pressed for this head. One press on the head is enough, whatever is written later. A new head needs a new press. A pull request the queue put aside waits for a person in either mode, and a press on that head lets it join again. **Take out of the queue** puts the label `queue:out` on the pull request, and is done only when GitHub has taken it, so it outlives the coordinator. A pull request with the label is not in the queue. A press removes it |
| Q5 | The other merge paths | While `merge_queue` is not `off`, the queue is the only path in Foundry that merges. `POST /api/factory/runs/{id}/merge` refuses, whoever calls it, with `This project merges through its queue.`, so an old page cannot go round it. The queue needs `autonomy: pr`: with `autonomy: merge` on the default branch it does not start, or stops, and says why. Then a machine on an older build, which knows nothing of the queue, never merges by itself either. With `off`, CN8, CN9 and that route are unchanged. So on a project that uses the queue, `auto` replaces `autonomy: merge` as the way to merge with no person. The two cannot both be on: CN8, 8 needs a ruleset that requires up-to-date branches, and the queue refuses one. There, council.md CN11's shadow trial decides only which review the project uses |
| Q6 | The rule order | First, one marked **Merge next**, the earliest mark first. Then any that has waited over 4 hours, the longest first. Then the number of open issues its issue blocks, by the coordinator's issue snapshot (P2d), most first. Then the longest at Ready for merge. A tie goes to the lower issue number. The first two rules hold over the Release Manager's order too, so nothing starves |
| Q11 | Sending back | Two things send a pull request back: a conflict (Q12), and under `auto` a required check that fails again on the gated head after its one re-run (Q19). Its run gets a feedback round, by the path **Resolve conflicts** uses, because its build session has ended by then. There is no limit on how many times a conflict does this: a third conflict starts a third round. The rounds a failed check starts by itself stop at `limits.gate_retries` for a run (Q19). A round whose session cannot resolve the conflict ends the run as stuck. The new head goes back to `factory:pr-open` with no second review when the round only resolved the conflict (Q12), and after one when it did more. When it is back there and may join, it joins as any new head does: by itself under `auto`, with a press under `press` |
| Q12 | A conflict | Against the default branch, as GitHub says it right before the merge. The pull request leaves the queue and its run gets the Resolve conflicts round on that pass, without a press. The ones behind it go on. A round that only resolved the conflict keeps the review its head had passed, so the new head may join once its required checks are green, with no second review (#2579, `P2b-review-stage.md`, "Feedback rounds") |
| Q15 | Who decides the order | The Release Manager, when `release_manager` is on and at least 2 wait. The queue never waits for it |
| Q16 | Pause | The factory's pause, the project's Factory switch and the coordinating machine's pause stop the queue from merging and from sending back, as CN8, 11 has it. Places and presses are kept, and it goes on from there. Turning `release_manager` off stops the sessions |
| Q17 | Who writes | The acting coordinator, with the credential the project's comments and labels use. The session holds no token |
| Q18 | A red default branch | It does not stop or slow the queue, and neither does a check there that is running or missing. While a required check has completed as a failure on the default branch's tip, the column says `{branch} is red: {checks}` |
| Q19 | A required check that fails on the gated head | The pull request is out of the queue, and its card offers `Re-run checks` and `Fix checks` in both modes. Under `auto` the queue also acts with no press: it runs the failed jobs again once for that head, and when a required check then fails on the same head it starts the `Fix checks` round. See "A failed check" |

### What each merge needs

| Condition | To be in the queue | Read again for the send |
|---|---|---|
| The factory's own pull request, open, not a draft, from a branch of the same repository, to the default branch | yes | yes |
| The run is at `factory:pr-open`, its issue is open, and no feedback or conflict round is waiting | yes | yes |
| The head is the one the gate and the pull request's review passed on, or one that review was carried to (Q12). That is the configured review, or the one the pull request stays with after a change of the council's gate ([council-decisions.md](council-decisions.md), CD5) | yes | yes |
| Every required check (CN8, 3's set) is green on the head, from a run bound to this pull request as CN8, 3 binds it | yes | yes |
| No review requests changes. An open review thread does not count: the review's own findings are scored before its head passes, and a person who wants a change requests changes, or comments after the gate passed, which starts a feedback round once it is read | yes | yes |
| Under `press`, and with `review: off`, a press on this head. Under `auto` with a review, none | yes | yes |

The project's own conditions stop the queue rather than any one pull request, and the column names the one that failed: the set of required checks is not empty; every active ruleset on the branch reports that the merging login cannot bypass it (CN8, 8); none requires branches to be up to date, because GitHub would then refuse each pull request after the first; and `autonomy` is `pr`. Settings refuses to turn the queue on while one fails. A private repository whose GitHub plan has no rulesets has none to read: GitHub answers with a 403 that says to upgrade, and that counts as no rules, so its required checks are `required_checks` alone (#2503).

CN8's other conditions are not asked: a clean council pass, `WIN: high` and `RISK: low` seats, `merge.max_lines`, no instructor's words since `factory:ready`, no protected path, no unresolved review thread, no finding settled by a person or a ruling, a build outside Vims, and a base equal to the reviewed one. They are Tom's choices of 2026-12-24 and 2026-12-30, and loosen [ADR 0148](../adr/0148-the-factory-merges-only-under-the-councils-merge-rule.md) for a project that uses the queue. `merge.protected` and the rest of the `merge` block hold `autonomy: merge` only.

Every key is read from the default branch's tip, as CN8 has it, and again before each merge. Changing the setting judges every waiting pull request again: one that joined by itself under `auto` waits for a press under `press`.

## How it works

### The merge

The queue creates nothing on GitHub for a pull request: no branch, no merge commit and no commit. It starts no new workflow run: for a required check that failed it asks GitHub to run the failed jobs of a run that is already there again ("A failed check").

On each pass on which the queue may run, the coordinator takes the pull requests that have joined, in order: Q6's first two rules, then the Release Manager's order, then the rest of Q6. For each one it reads from GitHub whether the pull request merges into the default branch.

- **It merges cleanly.** The coordinator reads the conditions of the table again. When they still hold it writes `merge-sent` and sends CN9's call: `PUT /repos/{owner}/{repo}/pulls/{n}/merge`, squash, `sha` the gated head, with Foundry's own message. Then it goes on to the next pull request on the same pass.
- **GitHub has not worked it out yet**, which is usual right after another merge. It keeps its place and is asked about again on the next pass. The ones behind it do not wait for it.
- **It conflicts.** It is sent back (Q12): the step `queue-sent-back <head> conflict`, then the round.

What the merge call answers:

- **Merged.** The run is recorded as merged, and gets CN9's comment with the revert command.
- **Refused, because the default branch moved or the pull request has come to conflict.** Nothing merged and nothing is held. GitHub's words say the base was modified or name merge conflicts, or a second read shows another tip or a pull request that is no longer mergeable. A pull request that cannot be read then counts the same way. A tip that cannot be read does not, and GitHub's words decide. The next pass reads the pull request again, and merges it or sends it back.
- **Refused for another reason.** The pull request waits for a person, with GitHub's words. The ones behind it go on.
- **The answer is lost, or the coordinator restarts after `merge-sent`.** As CN9 has it: no second merge is sent for that head before GitHub has been read and shows the pull request open and not merged. The queue sends no other merge while an answer is owed. One still open then waits for a person.

### A failed check

A card's queue record has `checks_failed: true` when the pull request is out because a required check completed as a failure on the head the gate passed. It comes from the check states the queue reads for the merge, never from the words of `why`. It is false while any required check is pending or missing, or has a later workflow attempt that has not completed.

**With no press, under `auto`.** On a pass that finds `checks_failed`:

1. The first time on a head, the queue writes `queue-checks-rerun <head> <time>` and then asks GitHub to run again the failed jobs of the newest run of each workflow on that head. A run on another head is never touched. It waits while the workflow run of a failed check has not ended.
2. When a required check has failed on the same head after that, the queue writes `queue-sent-back <head> checks` and starts the `Fix checks` round. GitHub can show the old failure for a moment after it takes a re-run, so nothing is judged for 2 minutes after the step.

Each step is written before it is acted on, so a restart or a hand-over repeats neither. A re-run that GitHub refuses, one that finds no workflow run to start, and one lost with its coordinator each count as the head's one re-run, so the next failure goes to a session. So does a re-run a person pressed for.

Nothing of this happens by itself under `press`, while the project or the fleet is paused, while GitHub does not say that the pull request merges cleanly, with the label `queue:out`, or after **Take out of the queue**. The rounds started this way stop at `limits.gate_retries` for a run. After that a new head still gets its one re-run, and the card then stays out with both buttons.

**With a press, in both modes.** `Re-run checks` posts `/api/factory/runs/{run}/rerun-checks` and does step 1. `Fix checks` posts `/api/factory/runs/{run}/fix-checks` and does step 2. Neither is limited by what was done before. A press is refused with a 409, and nothing is done, when the run is no longer waiting for merge, when the pull request's head has moved, or when no required check is failing on it. Both reach the lease holder from any machine, as `resolve-conflicts` does.

**The round.** Its session is told the commit, each required check that failed on it with its result and its link, and to merge the base branch first. It is not a conflict-only round ([ADR 0178](../adr/0178-a-review-is-carried-through-a-round-that-only-resolved-a-conflict.md)): its new head gets its gate and its review again.

### After an update from the first design

A project can have pull requests in the queue, and branches on GitHub, from a build that tested candidates.

- The old `queue-` steps still parse. A pull request that had joined is still joined, and merges by the rule above.
- What an old step put aside for a reason that no longer exists, such as a second send-back or a landing tree that never came, no longer holds the pull request. A refused merge and a lost answer still do.
- A stop recorded for a check that did not run, or for other content, no longer stops the queue.
- A `Try again` press has nothing to start here. The next pass drops it, so no later coordinator takes it for a new one.
- A pass deletes a `foundry-queue/` or `foundry-queue-build/` branch when a step in this project's ledgers names it, and cancels the push runs still going on it. Other branches of those names are left alone.

### Candidates

The queue of this build makes none. Only a coordinator on an older build still builds a candidate on a `foundry-queue-build/` branch and pushes it to a `foundry-queue/` branch. `.github/workflows/check.yml` keeps its `foundry-queue/**` push trigger for that machine alone: once every machine that can coordinate runs this build, nothing pushes there and the trigger never fires.

### State

What each pull request did is in its run's ledger, with its head: joined, and by a press or by itself; left, and why; sent back; held, and why; and CN9's merge steps. The order, the **Merge next** marks and the presses are one queue record per project. A record has one writer (ADR 0006), so it is keyed by the project and the lease's generation, and a new coordinator copies the last one into its own before it lets anything join.

A new coordinator reads both and carries on. A press made in the seconds before a coordinator dies can be lost with it, as any record can. That is the safe side: the card asks for it again. A take-out is a label on GitHub (Q4) and is not lost.

## The Release Manager

It starts as the Director's `needs_info` session does ([director.md](director.md), D3 and D14): a fresh P1 session, `--tools Read,Grep,Glob`, `--setting-sources ""`, no `GH_TOKEN`, a detached worktree at the default branch's tip, a gate slot, never on Vims. Its model is `opus`. It is stopped after 5 minutes.

**When.** At least 2 pull requests wait, and one has joined, left or changed its head since the last answer. One that merged is not a reason to ask. One session per project at a time; changes during it are taken together by the next. Pull requests that GitHub says merge cleanly do not wait, so it is asked when some are left at the end of a pass. A person's note passed on by the Director ([director-acts.md](director-acts.md), DA14) starts a request too, however few wait and whatever changed. One note at a time is held for a project, and it goes in one request only. When no machine can take a request with a note and an order is due, the request goes without the note, which keeps waiting. A note that no request could take within 8 minutes is refused, and the Director's action says so ([ADR 0203](../adr/0203-a-note-to-the-merge-queue-is-held-on-its-record.md)).

**What it is given.** One body file. For each waiting pull request: its number, title and type, its issue's title, its changed paths with line counts, the open issues it blocks, and how long it has waited. The titles are fenced as unverified text. A request that carries a note ends with it, up to 500 characters, fenced under `## Note`.

**What it answers.** Its last message ends with these lines, for the waiting ones only:

```
ORDER: 2190 2215 2211
WHY 2190: unblocks 3 issues
WHY 2215: small, and shares no file with the others
WHY 2211: rewrites carry.rs, which 2190 also edits
```

The worker checks it. `ORDER` names each waiting pull request it was given once and nothing else, and every one has a `WHY` of at most 200 characters. Anything else is no answer, and the rule order stands. The exception is a request started only for a note: when it brings no usable order, the last order stays as it was, because nothing that waits has changed. When it is applied, one that has left or changed its head is dropped, and one that joined since goes behind.

When the request carried a note, one last line answers it:

```
NOTE: 2211 goes first now
```

The reply is at most 500 characters, and the Director's action shows it as its result. It is read apart from the order, so a reply beside an order that cannot be used still counts. With no such line the action says that the Release Manager did not reply to the note. When no pull request waits, the `NOTE:` line is the whole answer.

**What it cannot do.** With a note or without one: add a pull request, remove one, put one past Q2, or go over the first two rules of Q6. A wrong order costs time and never lets in a pull request that may not merge, because what may merge does not look at the order.

**When it does not answer.** The queue uses the rule order and goes on, except that a request started only for a note leaves the last order as it was. It is asked again when the set next changes.

## The screens

- **Ready for merge column.** With the queue on, cards sort by queue order: those in the queue, then those waiting for a person, then the rest. The card's line reads one of:
  - `{k} in the queue`, `k` from 1, then the Release Manager's reason when it gave one;
  - `Ready. Add it to the queue to merge it.`, for one that only a press is missing for;
  - `Waits for you: {why}`, for one the queue put aside, or whose project has `review: off`;
  - `Not in the queue: {why}`, for one that cannot join yet and needs nobody.

  A coordinator on an older build can still send a pull request that it is testing. Its card reads `Testing · {k} in the queue`.
- **Buttons.** A card waiting for a person shows `Add to queue` in place of `Merge`, with the confirm dialog `Merge` has today. A waiting card shows `Merge next`. A card in the queue has `Take out of the queue` in its peek. A card out on a failed check, with no conflict, shows `Re-run checks` and `Fix checks`. `Open PR` stays.
- **Column head.** The queue's state when it is not simply running: `{branch} is red: {checks}`, `Paused`, `Waiting for GitHub to answer`, `Waiting: the last pass could not finish`, or the project's condition that fails. A coordinator on an older build can still send a stop with `Try again`.
- **Settings → Projects → Merge queue.** `Off`, `When I press`, `Automatic`, and the switch `Release Manager orders the queue`. Under `Automatic` the row says: `Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.`

## Protocol and mixed builds

Three constants, because two parts ship before the queue can run. `RELEASE_MANAGER_SINCE` gates the calls that start, read and stop the Release Manager's session. `QUEUE_RECORD_SINCE` gates the queue record and the project's two merge queue settings: an edit that changes them is refused towards an older coordinator, and an older peer's copy of them is ignored ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)). `MERGE_QUEUE_SINCE` comes last and says that a machine can run a queue. A fourth came later: `QUEUE_NOTE_SINCE` gates the note a person sends through the Director. Only a machine that speaks it is given a request with a note.

`MERGE_QUEUE_SINCE` gates turning the queue on. `merge_queue` can be set to `press` or `auto` only when every machine of the fleet that could take the lease, an offline one included, last reported a build that speaks it. An older build would merge outside the queue. Until then the setting shows `Waits for {machines} to update.` A build with no queue does not show the setting, unless the project already has `press` or `auto` stored by a later build: then the open project shows one switch in its place, `Merges through its queue`, that can only turn the queue off, so a person can turn off what stops the project's merges. `GET /api/projects/{id}/merge-queue` answers `{"open":false}` on such a build whatever is stored. A machine on an older build that joins later stops the queue the same way. It cannot be stopped from taking the lease, and while it holds it the project behaves as it does today: with `autonomy: pr` (Q5) it merges only on a person's press. The guide says not to downgrade a machine while a queue is on. New record fields and steps follow the invariants in `AGENTS.md`.

## Changes to other documents

| Document | Change |
|---|---|
| A new ADR, amending 0148 | `auto` merges with no person and no council evidence and names every CN8 condition it drops ([ADR 0165](../adr/0165-a-merge-queue-on-auto-merges-without-the-councils-evidence.md)) |
| A new ADR, amending 0165 | the queue merges the passed head without testing the combination, and why ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)) |
| A new ADR, amending 0165 and 0148 | `auto` waits for nobody about a pull request that passed its gate and its review, and why ([ADR 0181](../adr/0181-a-merge-queue-on-automatic-asks-nobody.md)) |
| [council.md](council.md) | CN8 and CN9 name Q5; CN11's second exit criterion does not apply to a project that uses the queue; CN10's paths do not hold the queue |
| [arbiter.md](arbiter.md), Risks | "A `wrong` ruling that is itself wrong": in a project whose queue is on, no person is put in front of it: the re-check, the review and the required checks are |
| [gate-session.md](gate-session.md), Out | "The factory never merges unasked" gains "except by a project's merge queue" |
| [unattended-work.md](unattended-work.md), B1 | the same exception |
| [flow-board.md](flow-board.md) | the Ready for merge column's order, lines and buttons |
| A new ADR, amending 0177 | the queue runs a failed check again once, then sends the pull request back, and why ([ADR 0221](../adr/0221-the-merge-queue-re-runs-a-failed-check-once-then-sends-it-back.md)) |
| [ci-gate.md](ci-gate.md) | what happens to a required check that a local attempt did not wait for |
| `AGENTS.md` | the session invariant names the Release Manager session |
| [director.md](director.md), Out | the queue is a factory path, not the Director's, and Pause Director does not stop it |
| `docs/guide/`, `docs/feature-map/` | board, factory and settings pages |
| `~/EA/skills/merge-ready-prs`, by hand | skips factory pull requests on a repo whose queue is on |

## Risks

- **`auto` removes the last person.** What is left is the gate, the review and the required checks. A pull request can change `.github/`, `.dw/` or an agent's rules and merge with nobody having looked, and one that weakens its own checks is caught only by the review that scored its diff. Tom took this risk on 2026-12-30, because the holds that were here stopped finished work over old comments and edits. A project that wants a person before each merge uses `press`.
- **An instructor's comment is not a veto by itself.** It starts a feedback round, and the pull request is out of the queue from the pass that reads it. Comments are read once every `feedback_seconds`, 10 minutes by default, and the queue does not read them for the send, so one written since the last read, or one the coordinator cannot read, does not stop a merge. A comment that was read keeps the pull request out until its round is decided or a later read finds nothing, a failed read included. A conflict round reads the comments first, carries what it finds, and does not start while that read fails. When the read or the start of a conflict round fails, it is tried again after one minute, then after twice as long each time, and never later than the next read of the comments is due. Feedback a round left for the next one, because it did not fit one message, keeps the pull request out in the same way. A comment on the pull request, or a review that only comments, written before the gate passed starts no round, and one written after it does: the feedback step reads the pull request from the gate's pass on, and the issue from the report. The pass that counts is the last one before the run reached `pr-open`: a new commit or an arbiter's ruling gates the pull request again, and a comment from before that starts no round. On a run gated in CI (`gate_in_ci`) the gate passes only once the required checks are green, and the review can run before that, so a comment made while the review runs may come before the pass. On a run gated on a machine the gate passes before the review starts, and it does not wait for the required checks. `queue:out` and a review that requests changes are read again for the send, so they are the sure way to stop one.
- **A broken combination reaches the default branch** (see "The accepted cost"). While the branch is red the queue goes on merging, so more can land before the repair. The ones behind were cut from a green branch and passed on it, and stopping them would bring back the wait. A person who wants it to stop turns **Claim new issues** or the project's **Factory** switch off.
- **A release can be cut from a red `main`.** The queue does not look at releases. Whoever cuts one reads the branch's checks, as today.
- **A conflict round without end.** A pull request that conflicts after each round is sent back each time, and each round spends a build session. A session that cannot resolve one ends the run as stuck, and that is what bounds the rounds. `Take out of the queue` stops the merge, not the rounds: a pull request that is out and conflicts still gets its round. To stop them, pause the project or the fleet, or convert the pull request to a draft on GitHub.
- **A failed check that no session can fix.** A check broken by the default branch or by an outside service fails on every head. `limits.gate_retries` bounds the rounds for one run, and each new head spends one re-run besides.
- **A session that steers the order from a title.** Titles are fenced, the answer is numbers checked against a list, and order cannot affect what may merge.
- **A build session can still merge** with its own token, as council.md's Risks says. The ruleset is the guard, and this spec does not change it. A private repository on a GitHub plan without rulesets has no such guard: GitHub accepts a merge from a build session or a person there, and Foundry's checks cover only the merges the queue sends.

## Testing

- Unit: joining, each row of "What each merge needs" on its own, with evidence missing; what Q3 lists, alone and all together, holding nothing; the rule order with ties and marks; a ruling in an earlier run of the same pull request; words after a press, which change nothing; an instructor's comment that starts a round; each setting change with pull requests in the queue; the old merge route; the answer's parser and a stale answer; the 4 hour rule; each pause; the old `queue-` steps.
- Feature, against the fake GitHub: two pull requests from joining to merged with no ref and no `POST /merges`; one whose mergeability is not known yet; a conflict, its round and its return; a third conflict; each kind of refusal; a red, running and missing check on the default branch; a coordinator that restarts at every step of a merge; a hand-over; a lost answer; a required check already red at Ready for merge that turns green on the re-run, and one that fails again; branches left by the first design; a build below `MERGE_QUEUE_SINCE`. No test spends a model call.

## Acceptance criteria

1. With `merge_queue: off`, every request to GitHub, card and button is as it is today.
2. The queue creates no ref, merge commit or commit on GitHub for a pull request.
3. A pull request that is alone and mergeable merges on the pass it joins. Several merge one after another in the queue's order, on one pass when GitHub says each is mergeable.
4. One whose mergeability is not known yet holds up nobody.
5. One that conflicts gets the Resolve conflicts round with no press, each time, and under `auto` joins again and merges with no press.
6. A merge refused because the default branch moved, or because the pull request has come to conflict, is no hold. Another refusal holds that pull request alone, with GitHub's words.
7. After a restart, a hand-over or a lost answer at any step, no head is merged twice. A take-out still holds.
8. A failed, running or missing check on the default branch does not stop the queue. A failed one is named in the column.
9. Under `auto`, a pull request that passed its gate and its review merges with no press, whatever Q3 lists is there.
10. Under `press`, nothing merges without a press. One press on a head lets it merge, whatever is written later.
11. The Release Manager's valid order is the order pull requests merge in, under Q6's first two rules; an invalid, late or missing one changes nothing.
12. A squash commit the queue made has no `Co-authored-by:` line.
13. With the queue on, `POST /api/factory/runs/{id}/merge` sends no merge.
14. A pause and its end lose no place and no press.
15. Under `auto`, an instructor's comment that starts a feedback round takes the pull request out of the queue, and the old head is not merged.
16. A project with candidates from the first design keeps working after the update, and the branches its ledgers name are deleted.
17. Under `auto`, a required check that failed on the gated head is run again once with no press. When it passes, the pull request merges. When it fails again, a build session starts on the pull request's branch.

## Turning it on

1. Every machine that can coordinate runs a release that has the queue.
2. `autonomy` is `pr`.
3. Tom sets `press`, then `auto`. No issue sets either.

## Beside the stuck-runs plan

The plan for why runs get stuck was settled with the council on the same day. Its spec, `stuck-runs.md`, is #2228. What each takes from the other:

- Its Director rules `wrong` more often, when all that is left of a finding is not owed. Since #2577 the queue does not hold a ruling for a person.
- Its **Continue** posts a person's decision under the Director login or, when that is blank, through the project's own GitHub connection ([arbiter.md](arbiter.md), A12), with a mark. The queue does not read it.
- It lets an issue back in only by an instructor's edit of the body, and since #2577 such an edit does not hold the pull request.
- Its shadow trial decides the reviewer, not automatic merging.

## Settled against the code

The check of the first design against the code at `c6d3a0d45` settled these, and they still hold:

- **A press (Q4)** is for a head, and is never compared with the time of a comment: the two times come from different clocks. Until #2577 it waived the holds that the card showed, each by a key, and words written after the card was drawn still held.
- **A pull request put aside by the queue** (refused by GitHub, a lost answer) has a key too, so a press lets it join again.
- **A fourth line on the card**, `Not in the queue: {why}`, is for one that cannot join yet and needs nobody.
- **Three protocol constants, not one.** The session's calls and the queue record each ship before the queue can run, so each has its own. `QUEUE_RECORD_SINCE` gates the project's two merge queue settings as well as the record: an edit that changes them is refused towards an older coordinator, and an older peer's copy of them is ignored ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)). `MERGE_QUEUE_SINCE` comes last and still means that a machine can run a queue.
- **The default branch's own checks** are read by workflow run and branch, so a run on another ref at the same commit never counts for them.
