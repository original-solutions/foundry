# The merge queue and the Release Manager's order

Product: Foundry. A change to P2's Ready for merge. A project with the queue on merges its factory pull requests one after another, each tested on top of what lands before it. The Release Manager, a read-only session like the Director's, decides the order. Code does every write.

Status: built (#2259 was the last issue of the cut), and off for every project until a person turns it on. Approved by Tom on 2026-12-24, by merging #2227, at version 5. Amended on 2026-12-30 (#2577), as Tom decided that day: a pull request that passed its gate and its review waits for nobody under `auto`, whatever an instructor wrote, whichever files it changes and however a finding was settled (Q3, Q4 and [ADR 0177](../adr/0177-a-merge-queue-on-automatic-asks-nobody.md)). Amended on 2026-12-29 (#2517): a front pull request whose head already holds the default branch's tip is its own candidate, with no branch and no second check run (see "A head that holds the tip"). The sections below also say what the check against the code settled after that, listed under "Cut". Amended on 2026-12-24 after the scratch-repository checks (#2247): the proof before a merge no longer reads GitHub's test merge, which does not follow the default branch. Merging the pull request that made this change approves it. Drafted by Claude from Tom's brief in chat, against `main` at `d834c4ad9`. Reviewed by the council over three rounds on 2026-12-24 (claude, gemini, grok, codex, glmu): on version 3 one seat said ready and four said ready with changes, and version 4 has the changes. Version 5 aligns it with the stuck-runs plan of the same day, at Tom's request (see "Beside the stuck-runs plan"). No seat has read version 4 or 5 (see "Where the council stands"). See [docs/specs/README.md](README.md) for build status.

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

With the queue on, a factory pull request that passed its gate and its review reaches `main` with no person. The queue sends a merge only when the exact result it is about to make has passed every required check.

One gap stays open. GitHub's merge call can pin the pull request's head and not the base, so a person who merges in the second between the queue's last read and its send can still make an untested combination. The queue finds that at once, says so on the board, and tests everything behind it again.

Exit criterion: over two weeks on foundry with `merge_queue: auto`,

- no commit the queue merged has a `check.yml` run on `main` that fails, other than by a flaky test or through the gap above; each failed one is listed with its cause;
- the time from Ready for merge to merged is reported, with its median and 90th percentile, beside the numbers above;
- pull requests sent back by the queue are reported by cause, conflicts apart from failed checks, with how many were flaky. A run that sticks after the queue sent its pull request back is reported as stuck by that cause;
- the Release Manager's orders are reported: how many it gave, how many differed from the rule order, and the reasons for those. With at least 30 orders, and fewer than one in ten different, Tom decides whether to keep the session or the rules alone. Fewer than 30 is reported as not enough evidence.

## Scope

In: the queue, its rules, its candidate branches and its merges; who may join without a person; the Release Manager's session and its order; the project's settings; the board.

Out:

- Releases. The second spec.
- Pull requests with no factory run (23 of the 120). A person merges those as today; Q9 says what the queue does when they do.
- Merging past a ruleset or a required check. Foundry never passes an admin override.
- GitHub's own merge queue (see "Not GitHub's queue").
- A project with a required check that runs only for a pull request. It never runs on a candidate's branch, so Q13 stops the queue at the first candidate built on one. One example is a job with `if: github.event_name == 'pull_request'` that a ruleset requires or `required_checks` names. How such a check counts is left to a later change.
- Batches that merge several pull requests on one check run.
- Starting, stopping or reprioritising builds.
- The Release Manager holding a pull request back. Its order already says what goes after what.

## Not GitHub's queue

GitHub's merge queue was the first design. It is not used, for two reasons:

1. It takes no commit message. `AGENTS.md` forbids co-author trailers, and #1922 removed them by having Foundry write the squash message. A queue merge uses the repository's default message.
2. It is offered to private repositories only on Enterprise Cloud, so a private project could not turn it on.

The price is the gap in Goal: GitHub's queue owns the last step and has no such gap.

What Foundry needs is small: a branch for each pull request being tested, and a check that `main` is where the test began.

## Decisions

| # | Question | Decision |
|---|---|---|
| Q1 | The setting | One per project, in Settings → Projects, stored on `ProjectFactory` in the fleet's settings: `merge_queue`, one of `off` (the default: everything is as today), `press` (only a person's press adds a pull request) and `auto` (a pull request that passed its gate and its review joins by itself). It is not a key in `.dw/config.yml`, so no pull request can change it. A second field, `release_manager`, on by default, says whether the Release Manager orders the queue; off means the rule order of Q6 |
| Q2 | Who can be in the queue | A pull request that meets the "To be in the queue" column of the table below. It is judged when it joins, on every pass while it is in the queue, and again right before its merge. One that stops meeting it leaves at once, wherever it is, and may join again when it meets it. A conflict is not judged here: building the candidate finds it (Q12) |
| Q3 | What waits for a person under `auto` | Nothing about a pull request that meets the "To be in the queue" column. Not what an instructor wrote on it or on its issue, nor an edit of the issue, nor a comment marked as a person's decision. Not which files it or its candidate changes, protected paths included. Not a finding settled by a Director ruling, nor a receipt criterion that needs a person, nor a receipt or a record of the files read that is missing. Not a problem in the `merge` block of `.dw/config.yml`. The queue reads none of these. A person says no in one of the ways the queue does read: `queue:out`, a review that requests changes or a draft. A comment says no only once the feedback step has read it, and on the pull request only when it was written after the gate passed: it then starts a feedback round, and the pull request is out of the queue until that round's head has passed. See "An instructor's comment is not a veto by itself" under Risks. One case still waits for a press: a project with `review: off`, because nothing scored its diff. So does a pull request the queue put aside itself (Q4) |
| Q4 | A press | Under `press` it is what lets a pull request in: the only thing one that meets the column waits for is that nobody has pressed for this head. One press on the head is enough, whatever is written later. A new head needs a new press. A pull request the queue put aside waits for a person in either mode, and a press on that head lets it join again. **Take out of the queue** puts the label `queue:out` on the pull request, and is done only when GitHub has taken it, so it outlives the coordinator. A pull request with the label is not in the queue. A press removes it |
| Q5 | The other merge paths | While `merge_queue` is not `off`, the queue is the only path in Foundry that merges. `POST /api/factory/runs/{id}/merge` refuses, whoever calls it, with `This project merges through its queue.`, so an old page cannot go round it. The queue needs `autonomy: pr`: with `autonomy: merge` on the default branch it does not start, or stops, and says why. Then a machine on an older build, which knows nothing of the queue, never merges by itself either. With `off`, CN8, CN9 and that route are unchanged. So on a project that uses the queue, `auto` replaces `autonomy: merge` as the way to merge with no person. The two cannot both be on: CN8, 8 needs a ruleset that requires up-to-date branches, and the queue refuses one. There, council.md CN11's shadow trial decides only which review the project uses |
| Q6 | The rule order | First, one marked **Merge next**, the earliest mark first. Then any that has waited over 4 hours, the longest first. Then the number of open issues its issue blocks, by the coordinator's issue snapshot (P2d), most first. Then the longest at Ready for merge. A tie goes to the lower issue number. The first two rules hold over the Release Manager's order too, so nothing starves |
| Q7 | The window | The first 3 in order are being tested. It is one constant. An order, or **Merge next**, changes what enters the window next, and never moves one that is in it |
| Q8 | The proof | A pull request merges only when the exact commit content the merge will make has passed every required check. See "How it works" |
| Q9 | A stale candidate | One rule. A candidate is good only while what it was built on is the default branch's tip, a good candidate in the window while the tip is not red, or a candidate whose merge is the tip and matched it. Otherwise it is stale: its result is thrown away and it is built again. So a merge on GitHub, a release bump, a pull request ahead that leaves for any reason, and a tip that turns red (Q14) are all this one case. A candidate built again with the same tree stands in for the one it replaces, so those behind it stay good |
| Q10 | A required check fails | Only a check that completed as a failure counts. The candidate is built once more, because some failures are flaky. On a second failure the pull request leaves the window and waits. It is sent back (Q11) only for a failure against what is on the default branch: it was built on the tip, or everything it was built on has since merged and matched, and that tip is known to pass the check. If one ahead of it left instead, or the tip moved otherwise, the failure is forgotten and it returns to its place. Before it is sent back, the landing tree (see "The merge") must be the failed candidate's, as for a merge; if not, the failure is forgotten and it is built again on the tip. A tip the queue made and matched is known to pass every check until its own push run says otherwise. For any other tip, its own push run says; when that run gives no answer, Q13 applies to it |
| Q11 | Sending back | The run gets a feedback round, by the path **Resolve conflicts** uses today, because its build session has ended by then. The message names the failed checks, links the candidate's run, and tells the session to merge the default branch in first, because the failure may only show in combination. A pull request is sent back by the queue at most twice, counted over every run that has worked on it. Neither a feedback round nor a retry, which is a new run, resets the count. After that `auto` does not add it again on any head: it waits for a press, and its card says why |
| Q12 | A conflict | Against the default branch alone, the run gets the Resolve conflicts round without a press, and it counts under Q11. Against one ahead of it in the window, it steps out, and is tried when that one has merged or left |
| Q13 | A check that never finishes | One that is queued or running is waited for. After `checks_minutes` the column says `Waiting for {check} for {n} minutes`. One that was cancelled or timed out, one missing from a push run that has completed, and one with no run at all after `checks_minutes`, are nobody's fault. The candidate is built once more. If it happens again the queue stops for that project and the column says `Stopped: {check} did not run on a foundry-queue/ branch.`, with a **Try again** button. A tip that moves also starts it again. A branch or commit call that GitHub refuses for another reason holds that pull request for a person, with GitHub's words. A build call that gets no answer, or an error that is not a refusal, is no refusal: it is tried again, at least 2 minutes apart after the first two tries. After 10 minutes of tries the pull request steps aside with no hold, and the ones behind it are built and tested. It keeps its place in the order, and its card says `GitHub is not answering`. No sooner than 10 minutes after it stepped aside it is tried once more by itself. If it stepped aside while it was built once more after a failure, that failure counts only when the next candidate has the same content as the one that failed. When the content differs, because the pull request came back behind another one or because what it was built on is gone, the failure is forgotten and it can be built once more again. When GitHub answers it is in the window again, with no press. When GitHub does not, it steps aside for another 10 minutes. A new coordinator counts those 10 minutes from its own start |
| Q14 | A red default branch | The tip is red when a required check has completed as a failure on it. While it is, each candidate is built on the tip alone. One that fails only checks that are red on the tip is not blamed and not built twice: it gives its place in the window to the next one not yet tried on this tip. The first one that is green merges, which the pull request that fixes the branch will be. When all have been tried, the queue waits for the tip to move or a pull request to join. The column says `main is red: {checks}` |
| Q15 | Who decides the order | The Release Manager, for places behind the window, when `release_manager` is on and at least 2 wait there. The queue never waits for it |
| Q16 | Pause | The factory's pause, the project's Factory switch and the coordinating machine's pause stop the queue from building or merging, as CN8, 11 has it. Places, presses and candidates are kept, and it goes on from there. Turning `release_manager` off stops the sessions |
| Q17 | Who writes | The acting coordinator, with the credential the project's comments and labels use. The session holds no token |

### What each merge needs

| Condition | To be in the queue | Read again for the send |
|---|---|---|
| The factory's own pull request, open, not a draft, from a branch of the same repository, to the default branch | yes | yes |
| The run is at `factory:pr-open`, its issue is open, and no feedback or conflict round is waiting | yes | yes |
| The head is the one the gate and the configured review passed on | yes | yes |
| Every required check (CN8, 3's set) is green on the head, from a run bound to this pull request as CN8, 3 binds it | yes | yes |
| No review requests changes. An open review thread does not count: the review's own findings are scored before its head passes, and a person who wants a change requests changes, or comments after the gate passed, which starts a feedback round once it is read | yes | yes |
| Under `press`, and with `review: off`, a press on this head. Under `auto` with a review, none | yes | yes |
| The proof (Q8) | | yes |

The project's own conditions stop the queue rather than any one pull request, and the column names the one that failed: the set of required checks is not empty; every active ruleset on the branch reports that the merging login cannot bypass it (CN8, 8); none requires branches to be up to date, because GitHub would then refuse each pull request after the first; and `autonomy` is `pr`. Settings refuses to turn the queue on while one fails. A private repository whose GitHub plan has no rulesets has none to read: GitHub answers with a 403 that says to upgrade, and that counts as no rules, so its required checks are `required_checks` alone (#2503).

CN8's other conditions are not asked: a clean council pass, `WIN: high` and `RISK: low` seats, `merge.max_lines`, no instructor's words since `factory:ready`, no protected path, no unresolved review thread, no finding settled by a person or a ruling, a build outside Vims, and a base equal to the reviewed one. The proof stands in for the base. The rest are Tom's choices of 2026-12-24 and 2026-12-30, and loosen [ADR 0148](../adr/0148-the-factory-merges-only-under-the-councils-merge-rule.md) for a project that uses the queue. `merge.protected` and the rest of the `merge` block hold `autonomy: merge` only.

Every key is read from the default branch's tip, as CN8 has it, and again before each merge. Changing the setting judges every waiting pull request again: one that joined by itself under `auto` waits for a press under `press`.

## How it works

### Candidates

A candidate is one commit with one parent: what the default branch will hold once this pull request is squashed onto it. The one exception is "A head that holds the tip", below. The coordinator makes it with GitHub's API and no clone:

1. Create the ref `foundry-queue-build/<n>-<k>` at the commit it builds on. `k` counts the builds of pull request `n`.
2. `POST /repos/{owner}/{repo}/merges` into that ref, with `head` the gated commit. 201 gives a merge commit and its tree. 409 is a conflict (Q12). 204, or 201 with the tree of what it is built on, means it adds nothing to that: against the tip it leaves the queue and waits for a person, and against another candidate it steps out as in Q12.
3. `POST /repos/{owner}/{repo}/git/commits` with that tree, one parent, the commit of step 1, and the message `foundry-queue/<n>-<k>`, which gives every build a commit of its own.
4. Create the ref `foundry-queue/<n>-<k>` at the new commit, and delete the ref of step 1.

The first candidate is built on the default branch's tip, the second on the first candidate, the third on the second.

**A head that holds the tip.** Before step 1 of a build on the default branch's tip, the coordinator asks GitHub to compare the tip with the gated head. When the head already holds the tip, so the two are the same commit or the head is only ahead of it, the squash will have the head's own tree. The gated head is then what the build made: its commit and its tree, with no ref, merge or commit made on GitHub. It is recorded as built and is the candidate, unless its tree is the tip's own. Its checks are the pull request's own required checks on that head, the ones the gate read, so one that is green merges on the pass that first reads them, with no push run. Everything else is as for any candidate:

- A head whose tree is the tip's own, the tip itself included, adds nothing. The build is recorded as one with nothing to merge, so the head is never merged: it leaves the queue and waits for a person, as in step 2.
- Only the default branch's tip counts. A pull request built on another candidate is always built on a branch, also when its head holds that candidate's commit.
- The one behind it is built on the gated head, as it would be on a candidate's commit.
- When the tip moves before the merge, it is stale and is built again. The new tip is compared in the same way, and a head that does not hold it is built on a branch. One that holds the new tip too is the same commit built on another parent.
- When GitHub does not answer the comparison, nothing is built, and it is asked again as for any step of a build.

One parent matters twice. A merge commit would carry the pull request's own commits into the next candidate's history, and git would then merge a stacked branch differently in the test than in the real squash: one that reverts part of the branch below it could test one result and land another. And the branch the workflow watches is pushed once, at a commit nothing else has, so it cannot cancel another commit's run through `check.yml`'s concurrency group, which for a push is its ref and its commit, and `main` and a candidate at the same commit do not cancel each other. Deleting a branch starts no workflow run (#2247), so `check.yml` needs no rule for it.

The project's workflows run on a push to `foundry-queue/**`, for every required check; `check.yml` gains it under `push: branches:`. No workflow runs on `foundry-queue-build/**`: a project whose workflow has a bare `on: push` narrows it first, and `foundryd factory check` says so. A candidate's check counts only from a push run on that ref and that commit, or, for a head that holds the tip, as the pull request's own check on that head. `success` is green. `skipped` and `neutral` are what CN8, 3 makes of them.

### The merge

The front candidate is green. On one pass the coordinator reads the conditions of the table again. Then it reads two things last:

1. **The landing tree**, which is what GitHub makes of the gated head on the default branch's tip. A candidate built on the tip itself is that merge, so its own tree is the landing tree. So is a head that holds the tip: squashed onto it, it gives its own tree. For one built on another candidate, the coordinator asks GitHub: it creates the ref `foundry-queue-build/<n>-<k>-tip` at the tip, `<n>-<k>` being the candidate's, sends `POST /merges` into it with the gated head, reads the tree and deletes the ref. A ref of that name left by an earlier try is deleted first. The tree must be the candidate's. 409 is a conflict against the default branch (Q12), and a pull request that adds nothing to it is seen as in step 2 above. A tree that differs makes the candidate stale, and it is built again on the tip. When GitHub gives no answer, or a server error, it is asked again on the next pass, and the column says `Waiting for GitHub to merge #{n} onto {branch}`. After 10 minutes the pull request leaves for a person.
2. **The tip**, which must still be the commit the landing tree was made on.

This is the proof: the content GitHub is about to make is the content that was tested. It does not rest on how the candidate was built. That matters because a pull request that joins the window after the first has merged may have been cut from the new `main`, whose history the candidates ahead of it do not hold, and git can then merge it differently. #2247 made that happen: a pull request that took back part of the one just merged was tested with the change still there, and the squash took it out. The landing tree was the squash's tree.

The pull request's own `merge_commit_sha` cannot serve here. GitHub does not make it again when the default branch moves, as long as the pull request still merges cleanly: more than an hour and several merges later it still had the old parent, and in the case above its tree was wrong.

Then it writes `merge-sent` and sends CN9's call: `PUT /repos/{owner}/{repo}/pulls/{n}/merge`, squash, `sha` the gated head, with Foundry's own message.

- **GitHub refuses, and the tip has moved since the last read:** nothing merged. The pull request keeps its place and its candidate is stale. This is the one change to CN9's one send for a head.
- **GitHub refuses otherwise:** it leaves for a person, with GitHub's reason.
- **The answer is lost, or the coordinator restarts:** as CN9 has it. It is read back, and one still open leaves for a person.

In each case the queue goes on from the tip as it finds it.

After the merge it reads the commit GitHub's answer names, not the tip, which someone may have moved since. It matches when its parent is the commit the tip was read at and its tree is the candidate's. The right parent with another tree would mean that GitHub's squash is not its merge of the same two commits: the queue stops for that project and says so. Then the candidates behind it stand, because each was built on the same content and history, and the tip counts as green. When it does not match, someone merged in the gap: the merge stands, the window is built again, and the board says `#{n} landed on a commit it was not tested on` until the default branch's own checks finish on it.

A merged run posts CN9's comment with the revert command.

### State

What each pull request did is in its run's ledger, with its head: joined, and by a press or by itself; candidate building, written before the first call; candidate built, with its commit, its tree and what it was built on; its result; left, and why; sent back; and CN9's merge steps. The order, the **Merge next** marks and the presses are one queue record per project. A record has one writer (ADR 0006), so it is keyed by the project and the lease's generation, and a new coordinator copies the last one into its own before it lets anything join.

A new coordinator reads both and carries on. A press made in the seconds before a coordinator dies can be lost with it, as any record can. That is the safe side: the card asks for it again. A take-out is a label on GitHub (Q4) and is not lost. A candidate that was being built and has no built step is built again under the next `k`. It merges on no candidate whose built step it does not hold. A branch is deleted when its pull request leaves the window, and a pass deletes a `foundry-queue/` or `foundry-queue-build/` branch only when a step in this project's ledgers names it and nothing in the window uses it. A `<n>-<k>-tip` branch counts as named by the steps of candidate `<n>-<k>`, so one left by a coordinator that died is deleted too. Waits are measured as `checks_minutes` is today, never by comparing machines' clocks.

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

**What it cannot do.** Add a pull request, remove one, put one past Q2, move one that is in the window, or go over the first two rules of Q6. A wrong order costs time and never correctness, because the proof does not look at the order.

**When it does not answer.** The queue uses the rule order and goes on. It is asked again when the set next changes. 

## The screens

- **Ready for merge column.** With the queue on, cards sort by queue order: the window first, then waiting, then those waiting for a person. The card's line reads one of:
  - `Testing · {k} in the queue`, `k` from 1;
  - `{k} in the queue`, then the Release Manager's reason when it gave one, or `GitHub is not answering` (Q13);
  - `Ready. Add it to the queue to merge it.`, for one that only a press is missing for;
  - `Waits for you: {why}`, for one the queue put aside, or whose project has `review: off`;
  - `Not in the queue: {why}`, for one that cannot join yet and needs nobody.
- **Buttons.** A card waiting for a person shows `Add to queue` in place of `Merge`, with the confirm dialog `Merge` has today. A waiting card shows `Merge next`. A card in the queue has `Take out of the queue` in its peek. `Open PR` stays.
- **Column head.** The queue's state when it is not simply running: `main is red: {checks}`, `Paused`, the wait for a landing tree, Q13's stop with `Try again`, or the untested landing.
- **Settings → Projects → Merge queue.** `Off`, `When I press`, `Automatic`, and the switch `Release Manager orders the queue`. Under `Automatic` the row says: `Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.`

## Protocol and mixed builds

Three constants, because two parts ship before the queue can run. `RELEASE_MANAGER_SINCE` gates the calls that start, read and stop the Release Manager's session. `QUEUE_RECORD_SINCE` gates the queue record and the project's two merge queue settings: an edit that changes them is refused towards an older coordinator, and an older peer's copy of them is ignored ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)). `MERGE_QUEUE_SINCE` comes last and says that a machine can run a queue.

`MERGE_QUEUE_SINCE` gates turning the queue on. `merge_queue` can be set to `press` or `auto` only when every machine of the fleet that could take the lease, an offline one included, last reported a build that speaks it. An older build would merge outside the queue. Until then the setting shows `Waits for {machines} to update.` A build with no queue does not show the setting, unless the project already has `press` or `auto` stored by a later build: then the project's row shows one switch in its place, `Merges through its queue`, that can only turn the queue off, so a person can turn off what stops the project's merges. `GET /api/projects/{id}/merge-queue` answers `{"open":false}` on such a build whatever is stored. A machine on an older build that joins later stops the queue the same way. It cannot be stopped from taking the lease, and while it holds it the project behaves as it does today: with `autonomy: pr` (Q5) it merges only on a person's press. The guide says not to downgrade a machine while a queue is on. New record fields and steps follow the invariants in `AGENTS.md`.

## Changes to other documents

| Document | Change |
|---|---|
| A new ADR, amending 0148 | `auto` merges with no person and no council evidence, and names every CN8 condition it drops; the candidate proof stands in for "base is the tip" |
| [council.md](council.md) | CN8 and CN9 name Q5; CN11's second exit criterion does not apply to a project that uses the queue; CN10's paths do not hold the queue |
| [arbiter.md](arbiter.md), Risks | "A `wrong` ruling that is itself wrong": in a project whose queue is on, no person is put in front of it: the re-check, the review and the required checks are |
| [gate-session.md](gate-session.md), Out | "The factory never merges unasked" gains "except by a project's merge queue" |
| [unattended-work.md](unattended-work.md), B1 | the same exception |
| [flow-board.md](flow-board.md) | the Ready for merge column's order, lines and buttons |
| `AGENTS.md` | the session invariant names the Release Manager session |
| [director.md](director.md), Out | the queue is a factory path, not the Director's, and Pause Director does not stop it |
| `docs/guide/`, `docs/feature-map/` | board, factory and settings pages |
| `~/EA/skills/merge-ready-prs`, by hand | skips factory pull requests on a repo whose queue is on |

## Risks

- **`auto` removes the last person.** What is left is the gate, the review, the required checks and the candidate. A pull request can change `.github/`, `.dw/` or an agent's rules and merge with nobody having looked, and one that weakens its own checks is caught only by the review that scored its diff. Tom took this risk on 2026-12-30, because the holds that were here stopped finished work over old comments and edits. A project that wants a person before each merge uses `press`.
- **An instructor's comment is not a veto by itself.** It starts a feedback round, and the pull request is out of the queue from the pass that reads it. Comments are read once every `feedback_seconds`, 10 minutes by default, and the queue does not read them for the send, so one written since the last read, or one the coordinator cannot read, does not stop a merge. A comment that was read keeps the pull request out until its round is decided or a later read finds nothing, a failed read included. A conflict round reads the comments first, carries what it finds, and does not start while that read fails. When the read or the start of a conflict round fails, it is tried again after one minute, then after twice as long each time, and never later than the next read of the comments is due. Feedback a round left for the next one, because it did not fit one message, keeps the pull request out in the same way. A comment on the pull request, or a review that only comments, written before the gate passed starts no round, and one written after it does: the feedback step reads the pull request from the gate's pass on, and the issue from the report. The pass that counts is the last one before the run reached `pr-open`: a new commit or an arbiter's ruling gates the pull request again, and a comment from before that starts no round. On a run gated in CI (`gate_in_ci`) the gate passes only once the required checks are green, and the review can run before that, so a comment made while the review runs may come before the pass. On a run gated on a machine the gate passes before the review starts, and it does not wait for the required checks. `queue:out` and a review that requests changes are read again for the send, so they are the sure way to stop one.
- **Each merge waits for a second check run**, except that of a front pull request whose head already holds the tip. The replay in Why puts that at 20 minutes in the middle and 34 at the 90th percentile, at best.
- **CI load.** `check.yml` is ten jobs: `changes`, then eight Linux jobs and `macos-check`, which takes a macOS runner when a changed path needs one, or when every suite runs. Every suite runs, whatever the paths, when a check did not pass, or none ran, on the commit the candidate is built on, or when that commit is `main`'s tip and not every required check has passed on it yet. GitHub runs at most 20 jobs at once here, 5 of them macOS. Three candidates are 30 jobs before any pull request's own, though a job with nothing to check ends in seconds. The replay ignores that, so its numbers are the best case. The `press` week reports how long candidate jobs sat queued. If it costs more than the third place saves, the window goes to 2 by hand.
- **Work thrown away in a long burst.** A pull request cut from `main` during a burst can meet a false conflict with one ahead of it, or be found stale at the send. A stale candidate's run also keeps its runners until it ends. Both are safe and cost time. The trial counts them.
- **A check that reads history**, such as a commit message lint, is outside the proof, which compares content. Foundry has none.
- **Two retries of one failure.** A workflow that re-runs failed jobs acts on pull request runs only. On `foundry-queue/` branches it and Q10's second build would both retry the same failure.
- **A flaky test costs more here**, because it rebuilds the window. A second build of the same content leaves the candidates behind it standing, and a second failure does not. The trial counts these.
- **A session that steers the order from a title.** Titles are fenced, the answer is numbers checked against a list, and order cannot affect what may merge.
- **A build session can still merge** with its own token, as council.md's Risks says. The ruleset is the guard, and this spec does not change it. A private repository on a GitHub plan without rulesets has no such guard: GitHub accepts a merge from a build session or a person there, and Foundry's checks cover only the merges the queue sends.

## Testing

- Unit: joining, each row of "What each merge needs" on its own, with evidence missing; what Q3 lists, alone and all together, holding nothing; the rule order with ties and marks; blame with a base that is green, red, pending and gone; the red default branch with the fix fourth in line; a check that never starts; conflicts against the tip and a neighbour; a stacked branch that reverts part of the one below; send-backs counted across two runs; a tip that moved; words after a press, which change nothing; an instructor's comment that starts a round; each setting change with pull requests in the queue; the old merge route; the answer's parser and a stale answer; the 4 hour rule; the send-back limit; each pause.
- Feature: a coordinator that restarts at every ledger step; a hand-over; a lost answer to the merge; a build below `MERGE_QUEUE_SINCE`.
- Against the fake GitHub, which gains refs, branch merges, commits and trees. No test spends a model call.
- By hand, as the first issue of the cut, because the design rests on it. On a scratch repository with foundry's ruleset and the App's credential: the four calls work, also for a change under `.github/workflows/`; the push starts Actions once, and neither it nor deleting the branch cancels a run on `main`; the candidate's tree and the squash's are the same, for a stacked branch too; the landing tree is the squash's tree; one cut from `main` after the first of three merged is caught when its tree differs, and one that then conflicts answers 409; the message has no trailer; and what GitHub answers when the tip moves before the send.

## Acceptance criteria

1. With `merge_queue: off`, every request to GitHub, card and button is as it is today.
2. Two pull requests that are green alone and break together: the first merges, the second goes back to its build session naming the failed check, and the default branch stays green.
3. No merge is sent unless GitHub's merge of the gated head onto the tip, as last read before the send, has the tree of a candidate that passed every required check.
4. Under `auto`, a pull request that passed its gate and its review merges with no press, whatever Q3 lists is there.
5. Under `press`, nothing merges without a press. One press on a head lets it merge, whatever is written later.
6. A pull request merged on GitHub by a person while three are being tested causes a rebuild, and no blame.
7. With the default branch red and the pull request that fixes it fourth in line, it merges, and no other is sent back for that check.
8. The Release Manager's valid order is the order pull requests enter the window, under Q6's first two rules; an invalid, late or missing one changes nothing.
9. A required check that never runs on a candidate's branch stops the queue with its name, and sends nothing back.
10. A squash commit the queue made has no `Co-authored-by:` line.
11. After a restart or a hand-over at any step, no head is merged twice and none is merged without its proof. A take-out still holds.
12. With the queue on, `POST /api/factory/runs/{id}/merge` sends no merge.
13. A pull request the queue has sent back twice waits for a person, also when a retry has given it a new run.
14. When a pull request in the window leaves for any reason, those built on it are tested again and none is stuck.
15. A pull request whose failure is only in combination with one ahead is sent back after that one has merged, not before.
16. A pause and its end lose no place and no press.
17. A front pull request that GitHub says conflicts, or whose landing tree GitHub does not give within 10 minutes, leaves the front, and the next one goes on.
18. Under `auto`, an instructor's comment that starts a feedback round takes the pull request out of the queue, and the old head is not merged.

## Turning it on

1. The scratch-repository checks pass and every machine that can coordinate runs the release.
2. `check.yml` runs on `foundry-queue/**` as "Candidates" says, and `autonomy` is `pr`.
3. The stuck-runs plan's two baselines are recorded, with the seven days each needs.
4. Tom sets `press` for a week, then `auto`. No issue sets either.

## Where the council stands

Three rounds on 2026-12-24. All five seats hold: Foundry's own queue; three tested at once; candidates of one parent; GitHub's test merge as the proof (replaced after #2247, see "The merge"); no strict up-to-date ruleset, which would give every waiting pull request a new head to gate and review after each merge; the scratch-repository issue first, blocking the rest.

Cut on their advice: the Release Manager holding a pull request back, its view of the runs at the gate, a fleet switch to pause it, joining by CN8 under `press`, and merging with no candidate when the head holds the tip (added later by #2517, see "A head that holds the tip").

Two seats noted that with three places the Release Manager is asked only when five pull requests are ready at once, so it will order seldom. It is here because Tom chose it, and the trial counts what it changes.

## Beside the stuck-runs plan

The plan for why runs get stuck was settled with the council on the same day. Its spec, `stuck-runs.md`, is #2228. What each takes from the other:

- Its Director rules `wrong` more often, when all that is left of a finding is not owed. Since #2577 the queue does not hold a ruling for a person.
- Its **Continue** posts a person's decision under the Director login or, when that is blank, through the project's own GitHub connection ([arbiter.md](arbiter.md), A12), with a mark. The queue does not read it.
- It lets an issue back in only by an instructor's edit of the body, and since #2577 such an edit does not hold the pull request.
- Its automatic retry is a new run on the same pull request. Q11 counts across them.
- Its shadow trial decides the reviewer, not automatic merging.

## Cut

Each is one issue, filed on 2026-12-24. Nothing builds until #2247 has passed.

| Order | Issue | Waits for |
|---|---|---|
| 1, by hand, never `factory:ready` | #2247 the scratch-repository checks | A person |
| 2, side by side | #2248 the project's settings, shut; #2249 the diff facts of every review; #2250 the rules; #2251 the Release Manager's session; #2252 the records and routes; #2253 the board; #2256 `check.yml` | #2247 |
| 2 | #2254 who may be in the queue, and the holds | #2247; #2232, which defines the mark of a person's decision |
| 2 | #2255 the GitHub calls | #2247 |
| 3 | #2257 testing the candidates | #2250, #2252, #2254, #2255 |
| 4 | #2258 the merge | #2257 |
| 5 | #2259 the setting opens, the order is used, the documents | #2248, #2249, #2251, #2253, #2256, #2258 |

Everything waits for #2247, because the design rests on it: if one of its checks fails, the design is open again and work built before it may be lost. It ran on 2026-12-24 and its results are on the issue. One fact was false, GitHub's test merge, and "The merge" has the change.

The check against the code at `c6d3a0d45` settled these, and the issues say them:

- **A press (Q4)** is for a head, and is never compared with the time of a comment: the two times come from different clocks. Until #2577 it waived the holds that the card showed, each by a key, and words written after the card was drawn still held.
- **A pull request put aside by the queue** (sent back twice, refused by GitHub, a lost answer) has a key too, so a press lets it join again.
- **A fourth line on the card**, `Not in the queue: {why}`, is for one that cannot join yet and needs nobody.
- **Three protocol constants, not one.** The session's calls and the queue record each ship before the queue can run, so each has its own. `QUEUE_RECORD_SINCE` gates the project's two merge queue settings as well as the record: an edit that changes them is refused towards an older coordinator, and an older peer's copy of them is ignored ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)). `MERGE_QUEUE_SINCE` comes last and still means that a machine can run a queue.
- **The default branch's own checks** are read by workflow run and branch, so a run on another ref at the same commit never counts for them.
