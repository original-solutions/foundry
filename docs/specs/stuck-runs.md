# Stuck runs

Product: Foundry. Changes to auto-retry, the Director's rulings and its unsure path, the claim step, placement and the Linux sandbox, so that fewer factory runs end `stuck` and a person can get past the ones that do.

Status: approved by Tom on 2026-12-24. Drafted by Claude from Tom's brief in chat, against `main` at `30daa3d9d`. The council (claude, gemini, grok, codex, glmu) reviewed the plan over four rounds the same day, and all five seats accepted it. They read it as a plan with notes, not as this file. B8 has changed since, on a check against the code. No seat has voted on what aligns it with the merge queue: see "Beside the merge queue". See [docs/specs/README.md](README.md) for build status.

This is not [stuck-rounds.md](stuck-rounds.md). That spec limits how often one issue may be claimed again after it sticks. This one removes causes of sticking. Neither changes the other: a run that B1 retries and that sticks again counts there as one more stuck ending.

## Why

From 17 to 24 December 2026, across every project the fleet builds, 612 runs finished: 376 at `factory:pr-open`, 208 stuck (34%) and 28 with questions.

| Where it stopped | Stuck runs | What was behind it |
|---|---|---|
| Review | 97 | 49 were disputes with no ruling asked, 48 of them from before rulings were on. 22 rulings could not be made, most from faults since fixed. 15 left the same findings open two rounds running |
| CI checks | 33 | Of 15 read one by one, 12 went green when the same commit ran again. A label only a person can apply, and a red base, made up most of the rest |
| Acceptance receipt | 22 | Most known causes were fixed on 22 and 23 December |
| Before any gate | 18 | 9 were an iOS project placed on machines that cannot build it. 7 were issues whose pull request had already merged |
| Time limit | 11 | 7 had a pull request open and were on a later round |
| Gateway outage | 7 | One outage |
| Everything else | 20 | No shared cause |

Behind those counts:

- **Auto-retry has never sent a retry.** Of 104 `stuck_retry` records, 100 were not drafted, 4 died and none was sent. Most of the 100 are exclusions director.md asks for. Two faults explain every wrong outcome (B1).
- **A ruling can leave the build session nothing to do.** On #2220 a finding was ruled `stands`, with a reason that said the only part left was out of scope. The session had nothing to change, reported the same commit, and stopped on `gate-no-change`. #2008 stopped the same way.
- **An unsure Director leaves no clear way on.** All four `unsure` rulings so far were a choice only a person could make, such as whether to widen the issue. Neither the card nor the comment says how to answer, and setting `factory:ready` starts a run with the question still open.
- **A merged issue is built again.** Seven runs were on issues whose pull request had merged with `Refs #N`, so the issue stayed open. In the five issues read, an owner's login had set `factory:ready` again. Two of the seven runs began about a quarter of an hour after the same login had commented that the issue was out of the factory.

## Goal

More issues reach `factory:pr-open` with nobody touching them, and a run that needs a person says exactly what it needs, in one place. The Director goes on ruling.

"Measures" says how this is judged.

## Scope

In: the five settings steps A1 to A5, the seven build issues B1, B2a, B2b, B3, B6, B7 and B8, and the two held items B4 and B5. B8 has since been dropped: see the end of [Cut](#cut).

Out, each with what would bring it back:

| Not now | Taken up when |
|---|---|
| Waiting on a red base, or pausing on a gateway outage | A second outage, or red-base stops that B1 does not recover |
| A review record too large for a pull request comment (2 runs) | Two more within two weeks |
| A ruling lost when a worker restarts (1 run) | A second one |
| Acceptance receipts | A rejection caused by the receipt machinery and not by missing work |
| Filing a ruling's follow-ups as issues | A named follow-up is lost and the work is done again |

## Settings steps

These need no Foundry code.

| # | Step |
|---|---|
| A1 | **Shadow council on foundry.** `review: shadow` beside `review_gate: true` ([council.md](council.md), CN11), until 20 distinct pull requests with a completed shadow review have reached `factory:pr-open`. Then it is turned off. Before the first: check that shadow steps are recorded, that every machine that reviews supports it, and that a failed shadow does not stop or slow a run. Write the comparison down first. For each head, sent-back heads included, it holds both reviews' findings, the overlap, missed defects, findings nobody needed, likely stops for a person, cost and time. Tom judges it. A Director's ruling is evidence, never the right answer. It reports how many disputes the sample held, and says so if there were none. If 20 will take over six weeks, Tom is told then |
| A2 | **A check that waits for a person's label stops failing the build.** On a project whose required checks include one that fails until a person applies a label, make that check required in GitHub on its own first, and confirm it blocks a merge. Only then take it out of what the factory waits for. In the other order, a change nobody approved could merge. A project that has `review_gate` on needs no Director login: with the field blank, rulings post through its own GitHub connection (arbiter.md, A12). One that names a login needs its token on every machine that can coordinate. Then ready the issues that stuck on either, once |
| A3 | **Re-run failed test jobs once.** A project whose records show flaky tests gets a workflow that re-runs the failed test jobs of a pull request's run, once, on the same commit, and keeps the first failure visible. It acts on pull request runs only. Confirm that `checks_minutes` covers the second attempt. Foundry gets one only when its own records show a flake |
| A4 | **Time limits.** `limits.minutes: 600` on the projects whose timed-out runs were still working. Waits on a server error are already left out of that clock |
| A5 | **The iOS project stays out of the factory until B7.** After B7 its machines are set, its limit goes to 600, and its stuck issues are set ready once |

Before A2 or A5 sets a stuck issue ready, skip any whose factory pull request has merged: B6 may not be live yet.

## Decisions

### B1. Auto-retry works

- **One identity for the stop comment.** `newest_own_id` (`runs/mod.rs`) looks for one marker, and `is_factory_comment` (`github/read.rs`) accepts any of the factory's. The recorded id is 0 in 632 of 879 stops. The claim or status comment is then taken for the stop comment, the real one counts as somebody else's, and the draft dies. Recorder and reader use one rule, for stuck and for needs-info, which is what [director.md](director.md) D9b already describes.
- **A server error is judged first.** `never_retried` (`runs/directing.rs`) drops every run last sent back by a review before `classify` looks at the cause. A run whose stop is `session-api-error` with `server_error` is retried even then. Every other exclusion stays.
- `answers_per_issue` stays the cap. There is no second one.
- A retry never readies an issue whose factory pull request has merged.

### B2a. The question, its choices and the comment

- The council's members vote on an `unsure` finding first, and a person is asked only when they do not decide it ([arbiter.md](arbiter.md), A6).
- For `unsure`, the Director writes one question and its own choices, each a short sentence tagged `settle` or `fix`. With no usable choices, two plain ones stand in: no change is needed, or send it back with an instruction.
- Certain rulings made beside an `unsure` one are kept. Only the `unsure` findings are asked about.
- While a question is open, `factory:ready` alone starts no run. The factory answers with a pointer to the question.
- The issue comment holds the question, the choices, a link to the pull request the answer goes on, and one line per choice, ready to paste. A `fix` choice has a real form as well as `settle <id>: <reason>`. The issue that builds this names that form, and limits it to instructors.
- The comment and the screen say that the issue itself is not edited. A person who wants to widen its scope edits it.

### B2b. The screen

- The same control is on the card, in the peek and in **One by one**.
- It shows together the finding and its file, the Director's reasoning, the build session's objection and a link to the pull request. The session's report is collapsed. Kept rulings show as already decided.
- The Director's sentences are the buttons, with **Other** and a text box. **Other** says whether it settles the finding or asks for a fix. Then there is one **Continue**.
- **Continue** saves the decision, posts it, and then resumes the run. If the resume fails, **Retry** does not ask again. A `settle` choice posts the settle line. A `fix` choice or **Other** reaches the build session as its instruction. Continue never edits the issue.
- **Continue** posts as the project's Director login or, when that is blank, through the project's own GitHub connection (arbiter.md, A12). review-gate counts a settle from a named login, because it is not the login that posts the reviews (P2b, R9). One posted through the connection counts because the factory hands it to the next review. The comment carries a hidden marker, defined in B2a, that says a person decided.

### B3. A ruling names what is owed

The Director's instructions and [arbiter.md](arbiter.md) A27 change. No code reads the reason. The Director is told whether the ruled head has commits the last review did not see. The first line that fits is the ruling:

1. Something in scope is still missing: `stands`, naming it.
2. Nothing in scope is left, and part of the finding is not owed (it does not apply, is out of scope, or is a follow-up): `wrong`, naming what is not owed and any follow-up. This is #2220.
3. The head has commits the review did not see, and they fix all the finding asks: `stands`, saying so. That head is gated and reviewed as a new commit, so the review checks the fix and no commit is needed.
4. The review already saw this head, and nothing in scope is missing: `wrong`.

A fix the Director cannot confirm is `stands`, naming what the review must check. When line 2 settles a finding whose owed part was fixed on an unreviewed head, the reason says the Director read that fix in the files.

### B6. No claim after a merge

- An issue whose factory pull request has merged is not claimed. It moves to `factory:proposed` with one comment that names the pull request and says to edit the issue's body to what is still owed, then set `factory:ready`.
- Only an instructor's edit of the body, made after GitHub's merge time, lifts this. Comments and labels never do. Both times are GitHub's.
- The issue also finds what writes `Refs #N` on a pull request that covers its whole issue, and corrects it there.

### B7. Allowed machines

Settings → Projects gains **Allowed machines**, any by default, for builds and local gates. It does not apply to review or Director sessions. When none of them can take the issue, it waits, the card says why, and it does not overflow to a host.

### B8. Writing to `/tmp` by name

Dropped on 2026-12-24, with nothing for Foundry to build: see the end of [Cut](#cut). The text below is as approved.

A build session on Linux already has a private temporary folder as its `TMPDIR` ([session-permissions.md](session-permissions.md) SP2, ADR 0136). A program that writes to `/tmp` by name still fails, because `/tmp` itself is read-only in the sandbox. One project's server tests could not start their database there: 1,680 of 1,784 failed.

What B8 owes is that such a program works, in a place private to the session and removed with it. How is open. The council chose a private mount at `/tmp`, before it was checked that the sandbox is Claude Code's and that Foundry only passes it settings. The issue starts by finding out whether those settings can give such a mount, and what it does to the `/tmp/foundry-<session id>` link that ADR 0136 puts there. If they cannot, B8 comes back to Tom with what can be done. Making the shared `/tmp` writable is not the fallback, because sessions would then see each other's files.

The same run also hung when it kept its database inside the worktree, and nobody has found out why. So `/tmp` may not be the whole cause.

### Held until the A1 trial reports

- **B5. The Director rules on council findings**, with B2 and B3 as for review-gate's. It is filed only if Tom picks the council. Today a disputed council finding waits for a person (council.md, CN5). #2100 stays postponed until B5 is built, and its text changes to keep the rulings and the Director login. The config change goes first and the removal of review-gate second.
- **B4. The Director may ask the council.** Allowed, never required, and the Director decides. It may ask once per ruling, when it doubts what the code does, and never about a choice that is a person's. It uses the council's read-only seats. Their time has its own limit and is outside the ruling's. When they cannot run, the Director rules without them. A ruling they helped is marked, and is never used to judge the council.

### B9. One more try before the same findings stop a run

This was under "Not now" until the records showed that one more attempt would have closed the finding. They now do. Up to 31 December 2026 runs stopped with `review-no-progress` 45 times, 24 of them since 24 December. In 32 of the 45 the issue's next run got a review, and its first review had closed the finding in 27.

- A review that leaves open exactly the findings the last one sent back goes back to the build session once more. The next review in a row with those same findings stops the run with `review-no-progress`. It holds for review-gate ([P2b-review-stage.md](P2b-review-stage.md), "Stops") and for the council ([council.md](council.md), CN5).
- The message that sends a repeat back says that the last push did not close the findings, and to finish the fix or dispute it. A session that thought its push was enough never disputed, so no ruling was asked. #2763 stopped that way.
- `review_rounds` still counts every open review, and still wins.
- The cost is at most one more fix turn, gate and review for each set of findings that repeats.

## Beside the merge queue

The merge queue spec is #2227. The council has not voted on this section. Since [ADR 0181](../adr/0181-a-merge-queue-on-automatic-asks-nobody.md), a ruling, a **Continue** and an edit of the issue hold no pull request in the queue, in either mode.

- **B3 has no hold in the queue.** B3 makes `wrong` rulings more common. [council.md](council.md) CN8, 4 keeps `autonomy: merge` from merging a pull request with a settled finding. The queue does not read rulings, so under `auto` a pull request with a finding a ruling settled merges with no press (ADR 0181). A project that wants a person before each merge uses `press`.
- **Continue is a person's words.** The queue reads no one's words and not B2a's marker, so a **Continue** does not make the pull request wait for a press (ADR 0181).
- **B6.** The body edit that reopens an issue holds its pull request under `autonomy: merge` only (ADR 0148). In the queue it holds nothing (ADR 0181).
- **B1.** A retry is a new run on the same pull request. The queue sends a pull request back for every conflict and keeps no count ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)), so a retry changes nothing there.
- **A1 picks the reviewer only.** Automatic merging goes through the queue, not `autonomy: merge`.
- **A2.** A required check that runs only on pull requests is enough for the queue, which merges on the checks of the pull request's own head ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)).
- **A3.** The re-run leaves the `foundry-queue/` branches of an older build alone. This build makes none.
- **Timing.** Both baselines below are recorded before the queue's `press` starts on foundry.

## Measures

| Measure | How it is read |
|---|---|
| Main: issues at `factory:pr-open` within seven days of the claim with nobody touching them, as a share of distinct issues | A person touched it if, between the claim and `factory:pr-open`, an instructor commented or changed a label, or anyone used an app action on it. The factory's own activity does not count |
| Second: finished runs that ended stuck | Under 15%, from 34% |
| Retries | Sent, out of those due, and how many then reached `factory:pr-open` |
| Director questions | Answered, the time to resume, and how many reached `factory:pr-open` without sticking on the same finding |
| Ready issues unclaimed for over seven days, by project | So that waiting does not pass for improvement |

- **Baselines.** One is the issues claimed from 17 to 23 December. The other is those claimed from 23 December until A1 to A5 take effect. The second is there because fixes merged that week already ended about 100 of the first window's stops. Who is in each is fixed first, and the figures are read once every issue has had seven days.
- **Target.** Tom sets the main target from the baselines before any later result is read.
- **Comparison.** Issues claimed in the two weeks after B1 and B2a ship, and again two weeks after the last of B2b, B6, B7 and B8.
- **What is left out.** Runs stopped by hand, or ended because the issue was closed or its label removed, are not failures (12 of the 208). Figures are given with and without the outage.
- **By cause.** Every comparison lists stuck runs by cause, and "sent back by the merge queue" is one. The settings steps alone could bring the second measure under 15%, so it does not show that the build issues worked. These weekly checks do: B1's retries sent out of those due, no `gate-no-change` after a `stands` (B3), no unauthorised claim on a merged issue (B6), and no stop for a missing toolchain on the iOS project (B7).

## Changes to other documents

| Document | Change |
|---|---|
| [arbiter.md](arbiter.md) | A27 takes B3's rule. `unsure` carries a question and choices, and certain rulings beside it are kept. The Director login, or the project's own connection when that is blank, may also settle for a person's decision |
| [P2b-review-stage.md](P2b-review-stage.md) | The same exception to "no settle by Foundry except on a ruling, under the Director login or, when that is blank, through the project's own connection" |
| [director.md](director.md) | D2: a server error is retried though the run was last sent back by a review. D9b names the one identity rule |
| [session-permissions.md](session-permissions.md), ADR 0136 | SP2, with what B8 finds |
| [council.md](council.md) | With B5, CN5's "After a stop" |
| [P2-factory.md](P2-factory.md) | B6 at the claim, B7 at placement |
| [flow-board.md](flow-board.md), `docs/guide/`, `docs/feature-map/` | The screens and the setting |

## Risks

- **A `wrong` ruling settles something that mattered.** The reason is on the pull request, the new head is still reviewed, and a project that wants a person before each merge sets the queue to `press`. Under `auto` nothing about the ruling waits for a person (ADR 0181).
- **B2 improves nothing the main measure sees.** An answered question is a person touching the issue. That is why questions have their own measure.
- **Allowed machines hides work.** An issue that waits is not stuck. The unclaimed count is there for it.
- **B6 stops a second build somebody wanted.** One had only comments and no body edit. It would now need one edit, and the comment says so.
- **B3 and B2 reach only part of the review bucket.** The runs that asked for a ruling since 21 December and did not reach `factory:pr-open` were read on 24 December, 20 of them. In 10 the ruling could not be made, for a fault in the machine or in posting it. 4 were `unsure` (B2a) and 2 were `gate-no-change` after a `stands` (B3). The other 4 stopped for reasons of their own.

## Testing

- B1: a recorded id of 0; a claim or status comment around the stop; a person's comment between the stop and the retry; a run stopped twice; a server error after a review send-back; a merged pull request.
- B2a: a ruling with one `unsure` and two certain findings; no usable choices; `factory:ready` with a question open; both pasted forms.
- B2b: a failed resume that does not ask again; each place the control appears.
- B3: #2220 and #2008 as fixtures, and a finding fixed in full on an unreviewed head, ruled `stands`, that passes review with no new commit.
- B6: a comment, a label and an instructor's body edit after the merge, and an edit by somebody else.
- B7: no allowed machine free, and none that could ever take it.
- B8 (dropped, see the end of [Cut](#cut)): a sandboxed process writes a file and opens a socket under `/tmp` by name. By hand, once: the server test suite that failed passes in the Linux sandbox.

## Acceptance criteria

1. A run stopped by a server error after a review send-back is drafted, posted and set ready with no person, with the `stuck_retry` mode at `send`.
2. A person's comment between the stop and the retry stops the retry. The factory's own comments do not.
3. A person who has not read the docs answers each of the four recorded `unsure` rulings from one screen. The run resumes, does not raise a settled finding again, and receives a fix instruction.
4. The same four can be answered on GitHub alone, by pasting a line from the comment.
5. Setting `factory:ready` while a question is open starts no run and points to the question.
6. The three B3 fixtures end without `gate-no-change`.
7. An issue whose factory pull request merged is not claimed until an instructor edits its body after the merge.
8. An issue whose project names machines is never built or gated on another.
9. (B8, dropped: see the end of [Cut](#cut).) A program in a Linux build session can write to `/tmp` by name, sees nothing of another session's, and leaves nothing behind.

## Cut

Each is one issue, filed on 2026-12-24 as `factory:proposed`. Nothing builds until Tom sets `factory:ready`.

| Order | Issue | Waits for |
|---|---|---|
| 1 | B1 (#2230) | Nothing |
| 2 | B3 (#2231) | Nothing |
| 3 | B2a (#2232) | Nothing |
| 4, side by side where they share no file | B7 (#2233), B6 (#2234), B2b (#2235), B8 (#2236) | B2b waits for B2a |
| Held | B5, then B4 | The A1 trial and Tom's choice for B5, and the trial for B4 |

B8 (#2236) was closed as not planned on 2026-12-24, because the fix belongs to the test suite's own database package and Foundry has nothing to build. B4 and B5 wait for a person's choice and have no issue.
