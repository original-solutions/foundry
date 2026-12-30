# The merge queue and the Release Manager's order

Product: Foundry. A change to P2's Ready for merge. A project with the queue on merges its factory pull requests one after another, each as the head that passed the gate. The Release Manager, a read-only session like the Director's, decides the order. Code does every write.

Status: built, and off for every project until a person turns it on. Amended on 2026-12-30 (#2578) by Tom's decision: a pull request in the queue has passed its gate, so the queue merges its head directly and tests nothing again ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)). The amendment drops Q7 (the window of three), Q8 (the proof), Q9 (a stale candidate), Q10 (a required check that fails on a candidate), Q13 (a check that never finishes) and Q14 (a red default branch tests each pull request alone), with the sections "Candidates" and "A head that holds the tip" and the landing tree of "The merge". "Candidates" now says only what a machine on an older build still does. It also drops the limit of two send-backs from Q11. The numbers of the decisions that stay are unchanged, and Q18 is new. The first design was approved by Tom on 2026-12-24, by merging #2227, after three council rounds; #2259 was the last issue of its cut. Git history holds it. See [docs/specs/README.md](README.md) for build status.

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

With the queue on, a ready factory pull request reaches `main` with no person, unless it is one a person must see. It merges on the pass it joins when it is alone and GitHub says it merges cleanly.

**The accepted cost.** Two pull requests that merge cleanly as text can break each other: one renames what the other calls. The queue does not find that. `check.yml` on the default branch finds it after the merge, the column says the branch is red (Q18), and a person or the next pull request repairs it.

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
| Q1 | The setting | One per project, in Settings → Projects, stored on `ProjectFactory` in the fleet's settings: `merge_queue`, one of `off` (the default: everything is as today), `press` (only a person's press adds a pull request) and `auto` (a ready pull request joins by itself, unless Q3 holds it). It is not a key in `.dw/config.yml`, so no pull request can change it. A second field, `release_manager`, on by default, says whether the Release Manager orders the queue; off means the rule order of Q6 |
| Q2 | Who can be in the queue | A pull request that meets the "To be in the queue" column of the table below. It is judged when it joins, on every pass while it is in the queue, and again right before its merge. One that stops meeting it leaves at once, wherever it is, and may join again when it meets it. A conflict is not judged here: GitHub's answer right before the merge shows it (Q12) |
| Q3 | What waits for a person under `auto` | Four things. Its diff touches a protected path (CN10). Its passing receipt lists an acceptance criterion that needs a person (CN8, 12). An instructor wrote on the pull request, or on the issue since it was first set to `factory:ready` (ADR 0148's rule, unchanged). A finding on the pull request was settled by a Director ruling, in any run (CN8, 4's read of rulings). An instructor's words include an edit of the issue's body, and any comment marked as a person's decision, whichever login posted it: the Director login is never an instructor, so its login alone would not show it. Evidence that cannot be read, a `merge` block in `.dw/config.yml` with any problem, and a project with `review: off` hold it too. They are judged as Q2 is, so an instructor who writes while the pull request is in the queue takes it out until a press. The card says which hold it is |
| Q4 | A press | It waives the holds that the card showed, each by its key, for that head only. Any other hold still holds, such as an instructor's words written or edited after the card was drawn. When it cannot be read whether there are any words, the pull request waits, and no press waives that. A pull request the queue put aside has a key too, so a press lets it join again. A new head needs a new press. **Take out of the queue** puts the label `queue:out` on the pull request, and is done only when GitHub has taken it, so it outlives the coordinator. A pull request with the label is not in the queue. A press removes it |
| Q5 | The other merge paths | While `merge_queue` is not `off`, the queue is the only path in Foundry that merges. `POST /api/factory/runs/{id}/merge` refuses, whoever calls it, with `This project merges through its queue.`, so an old page cannot go round it. The queue needs `autonomy: pr`: with `autonomy: merge` on the default branch it does not start, or stops, and says why. Then a machine on an older build, which knows nothing of the queue, never merges by itself either. With `off`, CN8, CN9 and that route are unchanged. So on a project that uses the queue, `auto` replaces `autonomy: merge` as the way to merge with no person. The two cannot both be on: CN8, 8 needs a ruleset that requires up-to-date branches, and the queue refuses one. There, council.md CN11's shadow trial decides only which review the project uses |
| Q6 | The rule order | First, one marked **Merge next**, the earliest mark first. Then any that has waited over 4 hours, the longest first. Then the number of open issues its issue blocks, by the coordinator's issue snapshot (P2d), most first. Then the longest at Ready for merge. A tie goes to the lower issue number. The first two rules hold over the Release Manager's order too, so nothing starves |
| Q11 | Sending back | Only a conflict sends a pull request back (Q12). Its run gets a feedback round, by the path **Resolve conflicts** uses, because its build session has ended by then. There is no limit on how many times: a third conflict starts a third round. A round whose session cannot resolve the conflict ends the run as stuck. The new head goes back to `factory:pr-open` with no second review when the round only resolved the conflict (Q12), and after one when it did more. When it is back there and may join, it joins as any new head does: by itself under `auto`, with a press under `press` |
| Q12 | A conflict | Against the default branch, as GitHub says it right before the merge. The pull request leaves the queue and its run gets the Resolve conflicts round on that pass, without a press. The ones behind it go on. A round that only resolved the conflict keeps the review its head had passed, so the new head may join once its required checks are green, with no second review (#2579, `P2b-review-stage.md`, "Feedback rounds") |
| Q15 | Who decides the order | The Release Manager, when `release_manager` is on and at least 2 wait. The queue never waits for it |
| Q16 | Pause | The factory's pause, the project's Factory switch and the coordinating machine's pause stop the queue from merging and from sending back, as CN8, 11 has it. Places and presses are kept, and it goes on from there. Turning `release_manager` off stops the sessions |
| Q17 | Who writes | The acting coordinator, with the credential the project's comments and labels use. The session holds no token |
| Q18 | A red default branch | It does not stop or slow the queue, and neither does a check there that is running or missing. While a required check has completed as a failure on the default branch's tip, the column says `{branch} is red: {checks}` |

### What each merge needs

| Condition | To be in the queue | Read again for the send |
|---|---|---|
| The factory's own pull request, open, not a draft, from a branch of the same repository, to the default branch | yes | yes |
| The run is at `factory:pr-open`, its issue is open, and no feedback or conflict round is waiting | yes | yes |
| The head is the one the gate and the configured review passed on, or one that review was carried to (Q12) | yes | yes |
| Every required check (CN8, 3's set) is green on the head, from a run bound to this pull request as CN8, 3 binds it | yes | yes |
| No unresolved review thread and no review requesting changes (CN8, 10). As there, a `review-gate-v2` finding thread whose one comment is by the project's own GitHub App bot does not count when the finding is a `nit` or is marked `fixed in <sha>` or `settled:`. Any reply counts, and so does an open `action` or `blocker` | yes | yes |
| Under `press`, a press on this head. Under `auto`, a press only when Q3 holds it. No instructor's words that the press did not name | yes | yes |

The project's own conditions stop the queue rather than any one pull request, and the column names the one that failed: the set of required checks is not empty; every active ruleset on the branch reports that the merging login cannot bypass it (CN8, 8); none requires branches to be up to date, because GitHub would then refuse each pull request after the first; and `autonomy` is `pr`. Settings refuses to turn the queue on while one fails. A private repository whose GitHub plan has no rulesets has none to read: GitHub answers with a 403 that says to upgrade, and that counts as no rules, so its required checks are `required_checks` alone (#2503).

CN8's other conditions are not asked: a clean council pass, `WIN: high` and `RISK: low` seats, `merge.max_lines`, no finding settled by a person, a build outside Vims, and a base equal to the reviewed one. They are Tom's choice of 2026-12-24, and loosen [ADR 0148](../adr/0148-the-factory-merges-only-under-the-councils-merge-rule.md) for a project that sets `auto`.

Every key is read from the default branch's tip, as CN8 has it, and again before each merge. Changing the setting judges every waiting pull request again: one that joined by itself under `auto` waits for a press under `press`.

## How it works

### The merge

The queue creates nothing on GitHub for a pull request: no branch, no merge commit and no commit. It starts no workflow run.

On each pass on which the queue may run, the coordinator takes the pull requests that have joined, in order: Q6's first two rules, then the Release Manager's order, then the rest of Q6. For each one it reads from GitHub whether the pull request merges into the default branch.

- **It merges cleanly.** The coordinator reads the conditions of the table again. When they still hold it writes `merge-sent` and sends CN9's call: `PUT /repos/{owner}/{repo}/pulls/{n}/merge`, squash, `sha` the gated head, with Foundry's own message. Then it goes on to the next pull request on the same pass.
- **GitHub has not worked it out yet**, which is usual right after another merge. It keeps its place and is asked about again on the next pass. The ones behind it do not wait for it.
- **It conflicts.** It is sent back (Q12): the step `queue-sent-back <head> conflict`, then the round.

What the merge call answers:

- **Merged.** The run is recorded as merged, and gets CN9's comment with the revert command.
- **Refused, because the default branch moved or the pull request has come to conflict.** Nothing merged and nothing is held. GitHub's words say the base was modified or name merge conflicts, or a second read shows another tip or a pull request that is no longer mergeable. A pull request that cannot be read then counts the same way. A tip that cannot be read does not, and GitHub's words decide. The next pass reads the pull request again, and merges it or sends it back.
- **Refused for another reason.** The pull request waits for a person, with GitHub's words. The ones behind it go on.
- **The answer is lost, or the coordinator restarts after `merge-sent`.** As CN9 has it: no second merge is sent for that head before GitHub has been read and shows the pull request open and not merged. The queue sends no other merge while an answer is owed. One still open then waits for a person.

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

**When.** At least 2 pull requests wait, and one has joined, left or changed its head since the last answer. One that merged is not a reason to ask. One session per project at a time; changes during it are taken together by the next. Pull requests that GitHub says merge cleanly do not wait, so it is asked when some are left at the end of a pass.

**What it is given.** One body file. For each waiting pull request: its number, title and type, its issue's title, its changed paths with line counts, the open issues it blocks, and how long it has waited. The titles are fenced as unverified text.

**What it answers.** Its last message ends with these lines, for the waiting ones only:

```
ORDER: 2190 2215 2211
WHY 2190: unblocks 3 issues
WHY 2215: small, and shares no file with the others
WHY 2211: rewrites carry.rs, which 2190 also edits
```

The worker checks it. `ORDER` names each waiting pull request it was given once and nothing else, and every one has a `WHY` of at most 200 characters. Anything else is no answer, and the rule order stands. When it is applied, one that has left or changed its head is dropped, and one that joined since goes behind.

**What it cannot do.** Add a pull request, remove one, put one past Q2 or Q3, or go over the first two rules of Q6. A wrong order costs time and never lets in a pull request that may not merge, because what may merge does not look at the order.

**When it does not answer.** The queue uses the rule order and goes on. It is asked again when the set next changes.

## The screens

- **Ready for merge column.** With the queue on, cards sort by queue order: those in the queue, then those waiting for a person, then the rest. The card's line reads one of:
  - `{k} in the queue`, `k` from 1, then the Release Manager's reason when it gave one;
  - `Waits for you: {what Q3 found, or why it was put aside}`;
  - `Not in the queue: {why}`, for one that cannot join yet and needs nobody.

  A coordinator on an older build can still send a pull request that it is testing. Its card reads `Testing · {k} in the queue`.
- **Buttons.** A card waiting for a person shows `Add to queue` in place of `Merge`, with the confirm dialog `Merge` has today. A waiting card shows `Merge next`. A card in the queue has `Take out of the queue` in its peek. `Open PR` stays.
- **Column head.** The queue's state when it is not simply running: `{branch} is red: {checks}`, `Paused`, `Waiting for GitHub to answer`, `Waiting: the last pass could not finish`, or the project's condition that fails. A coordinator on an older build can still send a stop with `Try again`.
- **Settings → Projects → Merge queue.** `Off`, `When I press`, `Automatic`, and the switch `Release Manager orders the queue`. Turning on `Automatic` says what still waits for a person.

## Protocol and mixed builds

Three constants, because two parts ship before the queue can run. `RELEASE_MANAGER_SINCE` gates the calls that start, read and stop the Release Manager's session. `QUEUE_RECORD_SINCE` gates the queue record and the project's two merge queue settings: an edit that changes them is refused towards an older coordinator, and an older peer's copy of them is ignored ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)). `MERGE_QUEUE_SINCE` comes last and says that a machine can run a queue.

`MERGE_QUEUE_SINCE` gates turning the queue on. `merge_queue` can be set to `press` or `auto` only when every machine of the fleet that could take the lease, an offline one included, last reported a build that speaks it. An older build would merge outside the queue. Until then the setting shows `Waits for {machines} to update.` A build with no queue does not show the setting, unless the project already has `press` or `auto` stored by a later build: then the project's row shows one switch in its place, `Merges through its queue`, that can only turn the queue off, so a person can turn off what stops the project's merges. `GET /api/projects/{id}/merge-queue` answers `{"open":false}` on such a build whatever is stored. A machine on an older build that joins later stops the queue the same way. It cannot be stopped from taking the lease, and while it holds it the project behaves as it does today: with `autonomy: pr` (Q5) it merges only on a person's press. The guide says not to downgrade a machine while a queue is on. New record fields and steps follow the invariants in `AGENTS.md`.

## Changes to other documents

| Document | Change |
|---|---|
| A new ADR, amending 0148 | `auto` merges with no person and no council evidence, except for Q3's four, and names every CN8 condition it drops ([ADR 0165](../adr/0165-a-merge-queue-on-auto-merges-without-the-councils-evidence.md)) |
| A new ADR, amending 0165 | the queue merges the passed head without testing the combination, and why ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)) |
| [council.md](council.md) | CN8 and CN9 name Q5; CN11's second exit criterion does not apply to a project that uses the queue; CN10's paths also hold the queue; the diff facts are recorded by the review round of whichever review the project runs, not only the council's |
| [arbiter.md](arbiter.md), Risks | "A `wrong` ruling that is itself wrong": in a project whose queue is on, Q3's hold is what puts a person in front of it, in place of CN8, 4 |
| [gate-session.md](gate-session.md), Out | "The factory never merges unasked" gains "except by a project's merge queue" |
| [unattended-work.md](unattended-work.md), B1 | the same exception |
| [flow-board.md](flow-board.md) | the Ready for merge column's order, lines and buttons |
| `AGENTS.md` | the session invariant names the Release Manager session |
| [director.md](director.md), Out | the queue is a factory path, not the Director's, and Pause Director does not stop it |
| `docs/guide/`, `docs/feature-map/` | board, factory and settings pages |
| `~/EA/skills/merge-ready-prs`, by hand | skips factory pull requests on a repo whose queue is on |

## Risks

- **`auto` removes the last person.** What is left is the gate, the review, the required checks and Q3. `press` gives everything here but that. The four holds, and a protected-path list that includes `.github/` and `.dw/`, keep a pull request from weakening its own checks unseen. Foundry's own `merge.protected` is empty today: set it before `auto`.
- **A broken combination reaches the default branch** (see "The accepted cost"). While the branch is red the queue goes on merging, so more can land before the repair. The ones behind were cut from a green branch and passed on it, and stopping them would bring back the wait. A person who wants it to stop turns **Claim new issues** or the project's **Factory** switch off.
- **A release can be cut from a red `main`.** The queue does not look at releases. Whoever cuts one reads the branch's checks, as today.
- **A protected path that git reaches by a rename.** Git can carry an edit into a protected file when another pull request has renamed the file it edits. The first design compared each candidate for that. Now the reviewed diff alone is judged.
- **A conflict round without end.** A pull request that conflicts after each round is sent back each time, and each round spends a build session. A session that cannot resolve one ends the run as stuck, and that is what bounds the rounds. `Take out of the queue` stops the merge, not the rounds: a pull request that is out and conflicts still gets its round. To stop them, pause the project or the fleet, or convert the pull request to a draft on GitHub.
- **A session that steers the order from a title.** Titles are fenced, the answer is numbers checked against a list, and order cannot affect what may merge.
- **A build session can still merge** with its own token, as council.md's Risks says. The ruleset is the guard, and this spec does not change it. A private repository on a GitHub plan without rulesets has no such guard: GitHub accepts a merge from a build session or a person there, and Foundry's checks cover only the merges the queue sends.

## Testing

- Unit: joining, each row of "What each merge needs" and each hold of Q3 on its own, with evidence missing; the rule order with ties and marks; a ruling in an earlier run of the same pull request; a marked decision posted by the Director login; words after a press; each setting change with pull requests in the queue; the old merge route; the answer's parser and a stale answer; the 4 hour rule; each pause; the old `queue-` steps.
- Feature, against the fake GitHub: two pull requests from joining to merged with no ref and no `POST /merges`; one whose mergeability is not known yet; a conflict, its round and its return; a third conflict; each kind of refusal; a red, running and missing check on the default branch; a coordinator that restarts at every step of a merge; a hand-over; a lost answer; branches left by the first design; a build below `MERGE_QUEUE_SINCE`. No test spends a model call.

## Acceptance criteria

1. With `merge_queue: off`, every request to GitHub, card and button is as it is today.
2. The queue creates no ref, merge commit or commit on GitHub for a pull request.
3. A pull request that is alone and mergeable merges on the pass it joins. Several merge one after another in the queue's order, on one pass when GitHub says each is mergeable.
4. One whose mergeability is not known yet holds up nobody.
5. One that conflicts gets the Resolve conflicts round with no press, each time, and under `auto` joins again and merges with no press.
6. A merge refused because the default branch moved, or because the pull request has come to conflict, is no hold. Another refusal holds that pull request alone, with GitHub's words.
7. After a restart, a hand-over or a lost answer at any step, no head is merged twice. A take-out still holds.
8. A failed, running or missing check on the default branch does not stop the queue. A failed one is named in the column.
9. Under `auto`, a ready pull request with none of Q3's holds merges with no press, and one with any of them waits and says why.
10. Under `press`, nothing merges without a press. An instructor's words that the press did not name stop that merge.
11. The Release Manager's valid order is the order pull requests merge in, under Q6's first two rules; an invalid, late or missing one changes nothing.
12. A squash commit the queue made has no `Co-authored-by:` line.
13. With the queue on, `POST /api/factory/runs/{id}/merge` sends no merge.
14. A pause and its end lose no place and no press.
15. Under `auto`, a pull request with a finding settled by a Director ruling, or with a person's marked decision, waits for a press.
16. A project with candidates from the first design keeps working after the update, and the branches its ledgers name are deleted.

## Turning it on

1. Every machine that can coordinate runs a release that has the queue.
2. `autonomy` is `pr`, and `merge.protected` names foundry's sensitive paths.
3. Tom sets `press`, then `auto`. No issue sets either.

## Beside the stuck-runs plan

The plan for why runs get stuck was settled with the council on the same day. Its spec, `stuck-runs.md`, is #2228. What each takes from the other:

- Its Director rules `wrong` more often, when all that is left of a finding is not owed. Q3's hold on a ruling is what it relies on for a person to look.
- Its **Continue** posts a person's decision under the Director login or, when that is blank, through the project's own GitHub connection ([arbiter.md](arbiter.md), A12), with a mark. Q3 reads the mark.
- It lets an issue back in only by an instructor's edit of the body, so under `auto` those pull requests always wait for a press.
- Its shadow trial decides the reviewer, not automatic merging.

## Settled against the code

The check of the first design against the code at `c6d3a0d45` settled these, and they still hold:

- **A press (Q4)** waives the holds that the card showed, each by a key, in place of comparing the time of the press with the time of a comment. The two times come from different clocks. Words written after the card was drawn still hold.
- **Words that cannot be read** are never waived by a press.
- **A pull request put aside by the queue** (refused by GitHub, a lost answer) has a key too, so a press lets it join again.
- **A fourth line on the card**, `Not in the queue: {why}`, is for one that cannot join yet and needs nobody.
- **Three protocol constants, not one.** The session's calls and the queue record each ship before the queue can run, so each has its own. `QUEUE_RECORD_SINCE` gates the project's two merge queue settings as well as the record: an edit that changes them is refused towards an older coordinator, and an older peer's copy of them is ignored ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)). `MERGE_QUEUE_SINCE` comes last and still means that a machine can run a queue.
- **The default branch's own checks** are read by workflow run and branch, so a run on another ref at the same commit never counts for them.
