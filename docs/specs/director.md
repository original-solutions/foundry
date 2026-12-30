# The Director

Product: Foundry. A change to P2's stops. When a run ends `needs-info`, a fresh session drafts the answer a person would give. When a run ends `stuck` on a fault the factory can show is not the run's own, the factory drafts a retry. A person sends, edits or declines a draft. A retry can later be trusted to go without them.

Status: approved 2026-12-18, version 6. Drafted by Claude from Tom's brief in chat, against `main` at `2cd1517f2`. Reviewed by the council over five rounds on 2026-12-18 (claude, gemini, grok, astra and glmu): approve with changes, and version 5 has the changes. One dissent stands, on `session-stuck` stops (see "Where the council stands"). Approved by Tom on 2026-12-18. Checked against `main` at `15dce0bf3` before the cut: version 6 writes what that check found into the rows it corrects, and changes no decision (see "Checked against the code, 2026-12-18"). See [docs/specs/README.md](README.md) for build status.

## Why

A stopped run waits for a person.

Label events on `original-solutions/foundry` from 2026-11-17 to 2026-12-18:

| Stop | Episodes | Issues | Cleared | Moved to `factory:ready` | Wait, median | Wait, 90th | Hours waited |
|---|---|---|---|---|---|---|---|
| `factory:needs-info` | 111 | 102 | 96 | 83 | 0.6 h | 9.8 h | 260 |
| `factory:stuck` | 297 | 245 | 214 | 140 | 0.8 h | 8.1 h | 577 |

Every label was cleared under Tom's login. Many of the answers read as written by an agent working under that login ("Decided by council, so Tom can reverse it"), so part of this work is already delegated, outside Foundry, with no draft a person sees first and no record of how often the answer was right.

The numbers show what waiting costs. They do not show that the answers are predictable. That is what the trial in Goal tests.

The newest 60 cleared `stuck` stops, by the reason the factory posted:

| Reason | Count | Who can answer |
|---|---|---|
| The session stopped on review findings | 38 | The arbiter for a dispute ([arbiter.md](arbiter.md)). The rest need an issue edit or a product call |
| A red `main` or a flaky check in a file the pull request does not touch | 8 | A retry when the check is red on `main` too. A flake that is green on `main` stays with a person |
| The session reported the same commit again | 5 | A person |
| A gate or receipt fault | 4 | A person, then a retry |
| Stopped by hand | 2 | The person who stopped it |
| The model request failed | 2 | A retry when it was a server error |
| Already built | 1 | A person closes it |

The factory recorded 44 of those 60 as "the session stopped and said it was stuck" (`session-stuck`), the 8 red-`main` and flaky stops among them. None was `checks-timed-out`, `checks-retries-used-up` or `gate-could-not-run`.

The newest 36 cleared `needs-info` stops: 31 were the run's numbered questions and 5 were "The issue has no acceptance criteria". 34 were cleared by an answer in a comment.

Two things follow.

- The arbiter is built and is off in this repo: `.dw/config.yml` has no `factory.arbiter` key. It covers the largest `stuck` class. Turning it on is a person's step: Settings → Director, **Disputed finding** → `Rule` ([one-director.md](one-director.md), M2). It comes before `stuck_retry` is measured, because it changes what is left stuck. The `needs_info` work does not wait for it.
- `needs-info` and the retry class have no owner but a person. They are this spec.

## Goal

A run that stops for a person gets one draft: an answer from a session no build session controls, or a retry the factory wrote from its own data. The person sees the draft on the card that already says the run needs them. Sending it is one click. A correction can teach the next draft. A retry the person keeps sending unchanged can be set to go without them.

Exit criterion: over two weeks on Tom's fleet with `needs_info: draft` and `stuck_retry: draft`, reported for each kind,

- every eligible `needs_info` stop (D1, D2) shows a draft or a "left for you" reason on its card within 10 minutes of a director slot being free, and a stop that waits for a slot says so;
- every eligible `stuck_retry` stop shows its draft on the pass that classifies it;
- of at least 20 drafts a person decided, counting Send, Edit and Leave, at least 60% were sent unchanged. A kind with fewer than 20 is reported as not enough evidence: it does not fail the trial, and its `send` stays off;
- the share of eligible stops that got a draft rather than "left for you" is reported;
- the share of sent answers whose next run stopped again on the same issue is reported;
- drafts dropped by D9b's read before posting, and retries held for the default branch, are reported as their own counts;
- stops left for a person are reported by stop code, and `stuck_retry` drafts by stop code;
- no answer is posted that a person did not send.

## Scope

In:

- The director's fleet settings and the project's **Director** login.
- The director session, its workspace, its slot and its protocol constant.
- The draft, the card and peek that show it, and Send, Edit and Leave.
- The comment the coordinator posts, the label move after it, and how the next run gets the answer.
- Learnings: a list a person writes, and Settings → Director.
- The count of drafts sent unchanged, per kind.

Out:

- A text answer to a run stuck on review findings (`stuck_answer`). Decide it after the arbiter has run here for two weeks.
- `needs_info: send`. A later spec, after the trial, with its numbers.
- Editing an issue's body, title, file list or acceptance criteria.
- Opening an issue, closing an issue, or merging. A merge under [council.md](council.md) CN8 is a factory path, not the Director's, and Pause Director does not stop it (D15). A project's merge queue ([merge-queue.md](merge-queue.md)) is one too, and Pause Director does not stop it either.
- Scanning past answers for learnings.
- Fleet alerts: Factory idle, Foreign claim, Gate could not run, a machine alert.
- A session that waits for a person in a workspace the person started.
- Runs on Vims.

## Decisions

| # | Question | Decision |
|---|---|---|
| D1 | The kinds of stop | Three. The factory fixes the kind from the run's recorded stop and its own data. The session's words decide nothing. `needs_info`: the run ended `FACTORY-STOP: needs-info` with questions. Its mode is `off` or `draft`. `stuck_retry`: the run is `factory:stuck`, the factory marks it retryable (the flag behind the **Retry** button), and one of two things holds. Either its stop code is `session-api-error` and the stuck turn's `api_error` kind is `server_error`. Or it has a pull request, at least one required check completed as a failure on that head, and every such failure is also failing on the default branch head, whatever stop code was recorded. A pending or missing check is not a failure. Its mode is `off`, `draft` or `send`. `disputed_finding`: the stop [arbiter.md](arbiter.md) A1 names, with A24's limit on a stop after a ruling's own send-back: a build session answers a review send-back with `FACTORY-STOP: stuck` and names open finding ids. Its mode is `off` or `rule`. In `rule` the ruling runs with no person, as built: `wrong`, `stands` or `unsure`, one ruling per finding per run, 30 minutes. The pass asks for a ruling only when the mode is `rule` and Pause is off, and the effective `review` ([council.md](council.md), CN11) is `review-gate` or `shadow` and the project's Director login holds, as A1 says; the `factory.arbiter` key in `.dw/config.yml` no longer turns rulings on. All three default to `off`. A stop whose kind is `off` gets no draft and no ruling. The `api_error` kind is recorded on the stuck stop from this build on. A stop recorded before that has none and gets no draft. A `session-api-error` stop on a server error has usually been retried 12 times inside its session already. The checks test applies only to a pull request whose base is the default branch, which narrows the test to the safer reading. A pull request the session opened and never reported is found by the run's recorded branch. The test is made once, when the stop is first classified |
| D2 | Stops it never takes | "The issue has no acceptance criteria": a comment cannot add them. It is told from the cause recorded on the run's `questions_posted` line (`no-acceptance-criteria`), never from its text. A run stopped by hand. A stop that answers a review send-back, told from the run's recorded steps and never from the session's words, whether or not the arbiter is on, was asked, ruled, was unsure or could not rule. A council review's send-back is a review send-back ([council.md](council.md), CN5): a stop that answers it is never drafted, the server error below aside, and under `review: council` it asks no ruling either. It waits for a person (council.md, CN5, "After a stop"). This holds for the two drafting kinds, `needs_info` and `stuck_retry`: such a stop is `disputed_finding`'s, which rules and never drafts. One stop is judged before this exclusion: a `session-api-error` stop on a `server_error` is retried though a review, a council's included, sent the run back, because the server failed and the session answered nothing. Every other exclusion here still covers it. A session that reported the same commit again, or a round with no change. A gate that could not run (`gate-could-not-run`): a person finds the cause and retries, as today. This list wins over D1. An issue that `stuck_rounds` would hold once this run's ending is counted. An issue on which the director has already posted `answers_per_issue` comments (default 1), counted over the issue's life as the count of director records that hold a comment (D7). A draft a person left and a post that failed do not count |
| D3 | Who drafts | For `stuck_retry`, the coordinator. It writes the draft from the recorded stop code, the `api_error` kind, or the check names and the default branch commit they were failing on. No session starts, no slot is taken and nothing waits. For `needs_info`, one fresh P1 session, started as the arbiter's is ([arbiter.md](arbiter.md), A3 and A18): the `fable` model, the Read, Grep and Glob tools, `--setting-sources ""`, no `GH_TOKEN`. Its worktree is detached, with no branch and no token, at the run's branch head, or at the default branch when the run has no branch. As the arbiter's: the session's start, model, tools, setting sources and environment, the detached worktree, the 30 minute limit (D13) and the search for a lost post by its marker and author (D9c). Not as the arbiter's: the director's token is held on every machine that can coordinate, and travels to a worker only for a ruling's post; for an answer or a retry the coordinator posts itself, and that path is new (D10; [one-director.md](one-director.md), M4) |
| D4 | What the session is given | One body file the coordinator's worker writes. The issue's body and the comments by the project's instructors, each with its author: these are the intent. Every other comment, the pull request's title, body and changed paths when there is one, and the build session's text, each fenced as unverified. The project's learnings, numbered |
| D5 | What the session answers | Its last message ends with one line: `FACTORY-DIRECTOR: answer` or `FACTORY-DIRECTOR: person: <reason>`. An `answer` is the text above the line, with one `learning <n>`, `read <path>` or `issue` line per claim; `issue` cites the issue's body or an instructor's comment. The worker checks the answer is not empty and has at least one citation, each learning number exists and each path is a file inside the worktree. Anything else is `person` |
| D6 | When it must answer `person` | When the answer would change an acceptance criterion, add a file to the issue's list, settle or waive a review finding, need a new issue, or contradict the issue text. When no learning, no approved issue text, no instructor's comment and no text in the repo supports it. When the question is a product choice between options the issue does not rank. A learning never overrides the issue |
| D7 | `draft` | The draft is written by the coordinator into the stop's director record. A stopped run's ledger is closed: it refuses every write (`LedgerError::AlreadyFinished`). So the draft, the person's decision, the post, the label move and every reason a card shows are kept in one director record per stopped run, beside the ledger, and none of them is written to the stopped run. The next attempt's run records, as steps of its own, that it was accepted on the director's label and the answer it was launched with. The card in **Need you** shows an answer with **Send answer**, **Edit** and **Leave**, and a retry with **Retry** and **Leave**. At most one of them is recorded in a director record. Send posts it (D9b, D9c). Edit opens the text, and the person's text is what is sent. After an edited send, one empty text field offers to add a learning; the person types it or skips it. Leave hides the draft and the card is as it is today |
| D8 | `send` | For `stuck_retry` only. The coordinator posts the reason and readies the issue with no person, on the same path as a person's Send. The comment says no person sent it. Setting a kind to `send`, or lifting Pause, never sends a draft that already exists |
| D9a | Authority | An answer or a retry posts under the project's own GitHub connection (D10), and the comment gives no authority by itself, even when that login is an instructor. Whether a `factory:ready` is the director's is decided from the director record, never from which login applied it (D9c). A label by the project's own identity with no record that authorises it is judged as any other: an ordinary approval by its App's bot or by a login that is an instructor, and refused by one that is not. A comment carrying the director's marker never starts a feedback round |
| D9b | The read before posting | Just before posting, the coordinator reads the issue again. The draft is dead, with its reason on the card, unless the stop's label is still in force, no newer run of the issue has started, no pull request of any of the issue's runs has merged (`stuck_retry` only; one that no run recorded counts too, when it came from a branch a run's ledger names, and a fork's does not), nobody but the factory has commented after the factory's stop comment, the issue's title and body are as they were when the draft was made, and the issue's last approval by an instructor or the project's GitHub App bot still holds under P2's rule. The stop comment's id is not recorded, so one rule finds it, for the coordinator that reads here and for the run that posts the stuck comment. It is the newest comment that is by the factory's own login or App, ends with the factory's marker (`<!-- softfac -->`), opens as that kind of stop comment does ("The factory needs answers before it can build this." or "The factory could not finish this issue and has released it."), and has an id above the one the run's `questions-commenting` step holds, or its `stuck-commenting` step for a stuck stop. That id is 0 when the factory had posted no such marked comment before, so a claim or a status comment can stand above it, and neither is ever the stop comment. A comment the factory itself writes after the stop does not end the draft. When the only match is by a GitHub App and the machine does not know the project's own App, the draft stays, with that reason, and the issue is read again. Separately, the post is refused and the draft stays on its card, with the reason, while Pause is on, the kind's mode does not allow the action, or the project has no connection that can post (D10). A retry that rests on D1's checks test, with the mode at `send`, is held, and the card says what it waits for, until every check the test named has passed on the default branch head. A pending, missing or unreadable result keeps it held. Once they have passed it is sent after this row's read is made again. A person's Send is not held by that |
| D9c | The post and the label | The coordinator posts one comment on the issue through the project's own GitHub connection (D10): the answer or the retry reason, the learnings it used, and who sent it. Foundry holds no person's identity, so "who sent it" means this: the comment says a person sent it and names the machine the Send came from, or says no person sent it (D8). The comment ends with a hidden marker, `<!-- foundry-director <N>-<attempt> -->`, and the director record holds the post and, from before each write, the login the write goes out under. The record also keeps every GitHub App that acted for the project on this stop: the App that gave the approval, the project's App as the coordinator knew it when the record was made and at each write, and the App a write went out as. A later write adds to these and never drops one. When an attempt the Director answered stops again, the record of the new stop starts with every App the answered stop's record names. A machine that cannot read the project's App, or whose project has another App by then, counts each App the record names as the project's own bot in these reads and no others: D9b's read, the search for a lost post, the claim of the next attempt, that attempt's text checks before its launch and during its build, and the text check before a person resumes the run. Before the first label move and before each later try, D9b's read is made again, passing over the director's own comment for this stop, by its marker and either the comment id the record holds or one of the authors the lost-post search names below; a read that fails stops the move and the card says why. The director record holds the authorisation before the label is moved, so a move whose result is lost is still accepted, and a move that failed is tried again from the record. The label is then moved to `factory:ready` through the same connection. The pass takes the newest `factory:ready` as the director's when the stopped run's director record is `readied` for the next attempt and the label was applied by the project's own identity, which is its App's bot or one of its logins, by the login or an App that record names, or by the project's stored **Director** login. It accepts that label once, for that attempt only, when the approval in D9b still holds, and the title and body are still as they were when the draft was made. The next attempt's `approved` step keeps the stopped run's approval time and the login that gave it, and a second step records the director's authorisation. Every later text check counts from the original approval, so an edit made between that approval and the director's label is still seen. An edit by the project's App, or by an App the record names, is the factory's own and changes nothing. When the pass refuses the director's `factory:ready` for a stop that has a director record, it moves the label back to the stop's own label (`factory:needs-info` or `factory:stuck`), posts no comment, and the record's reason shows on the card; an instructor readies the issue as today. Today a refused label goes to `factory:proposed`, which takes the card off **Need you**. One refusal differs, for an answer and a retry alike: when a pull request of any of the issue's runs has merged and no instructor has edited the issue's body since, the claim ends the authorisation and marks the record refused, posts the merged-hold comment once for that pull request, and moves the issue to `factory:proposed` ([P2-factory.md](P2-factory.md), "A run", step 1; [ADR 0152](../adr/0152-a-merged-pull-request-holds-its-issue-until-an-instructor-edits-the-body.md)). D9b looks for a merge only before a retry, so an answer is held this way whether the merge came before or after it was sent, and a retry when the merge came after. A `factory:ready` by the project's own identity with no such record is judged as D9a says, and one by any other instructor is an ordinary approval. The stored **Director** login counts only beside such a record, for an answer sent by a Foundry from before answers moved to the project's connection: with no record its label is judged as any other login's. The login and the Apps the record names let a machine that cannot read the project's App, because the role moved or the read failed, know the App's own post and label. A run taken over before it recorded its approval, whose label is the director's for that attempt, is stuck and says the approval could not be confirmed: it is never recorded as an ordinary approval, and never launched without the answer. A post whose result is lost is found by its marker under the login the record names, any of the project's logins, its App's bot, an App the record names or the stored Director login, so one posted before answers moved to the project's connection is found too, and never posted twice. When the record names no login and no App, the marker is a GitHub App's and this machine cannot read the project's App, the record stays as it is with the reason, and the next pass looks again. When the comment landed and the label move failed, only the label move is tried again. When the post failed and the marker read shows it did not land, no pass posts again; the draft stays on the card with the reason, and a person's later Send tries again |
| D9d | The next run | The next run gets the answer in its launch message, copied from the director record, marked as the director's and naming who sent it (D9c). That message is the only instruction, and only on the one attempt the pass accepted. A session that resumes the same attempt after an interruption gets the answer in its launch message too. When a person resumes a run the Director answered, the next attempt carries the authorisation step on for the text checks of D9c alone, and no launch message of that attempt gives the answer again. The daemon's paragraph in the launch message tells the session how to treat the answer, so the build does not wait for the skill. The comment on GitHub is the public record of the same text. A retry reason is never given to the next run as an instruction |
| D10 | The connection, and the login for rulings | **Answers and retries** post, and move the label, with the credential the project's own comments and label moves use: the GitHub App's bot where the App serves the repo, else the first of the project's logins the acting coordinator holds a token for. They need no second GitHub account and no Director login, so a project whose **Director** field is blank drafts and sends, and no `github:<director login>` secret is read for them. The coordinator posts them itself. While no connection can post, the draft waits or stays on its card with the reason. **Rulings** post under the project's Director login when it names one, because review-gate ignores a settle by the login that posts its reviews. When the **Director** field is blank, rulings, and an answer given on the Foundry board, post under the project's own GitHub connection, the one that posts its reviews: the GitHub App's bot where the App serves the repo, else the first of the project's logins the acting coordinator holds a token for. review-gate ignores a settle in that comment, so the comment is the public record only, and the daemon hands each `wrong` settle to `review-round` itself (`ReviewSetup.settles`), which a review machine reads from `REVIEW_SETTLES_SINCE`. So with a blank field a ruling is asked, or sent again, and an answer given on the board is posted, only when a machine that can take the project's reviews speaks `REVIEW_SETTLES_SINCE`, and the review that owes the settle keeps to such a machine while one is online or has been away for less than `MACHINE_GONE_AFTER`; with none left it runs without the settle, which stays owed to the next round. A ruling waits while every such machine is offline and one of them has been for less than `MACHINE_GONE_AFTER`. With none, a dispute is stuck as it was before the arbiter, and its reason names `REVIEW_SETTLES_SINCE`. A ruling that would post as a login a build session can hold also needs a machine that speaks `RULING_UNNAMED_SINCE` for its session ([arbiter.md](arbiter.md), A12). A field that names a login never falls back: only `github:<login>` is read for it. One Director login per project: a **Director** field in Settings → Projects and a fleet secret `github:<login>` ([one-director.md](one-director.md), M3 and M4). The login is a GitHub user's (`secrets::is_login`), so never one ending `[bot]`. It posts a ruling's settle comment on the pull request, so it needs write access to the repo ([arbiter.md](arbiter.md), A12). The save takes a blank field, and refuses a login equal, ignoring case, to one of the project's factory logins, because review-gate ignores a settle by the factory's own logins, or to one of the instructors in the default branch's config. The **Arbiter** field is retired, and the rule that the arbiter is not the Director goes with it: a stored arbiter login still parses and is kept, and nothing reads it. The instructors can change after the save, so the pass makes the same test before it asks for a ruling. A blank field passes it. A director login that fails the test at the pass stops rulings for that project only: its answers and retries, its config and its runs carry on. While the test fails a dispute there is stuck as it was before the arbiter, and its reason ends `no ruling was asked:` and the test's reason. The token is `github:<login>`, read from the acting coordinator's secret store, bound to the project's director login. It is held on every machine that can coordinate, and travels to a worker only for a ruling's post, where it lives in that worker's memory for its post step, as the review token does ([arbiter.md](arbiter.md), A12). The coordinator also posts with it, itself, the rulings kept with a question once a person has answered it ([arbiter.md](arbiter.md), A28), and the answer itself when the person gives it on the Foundry board ([flow-board.md](flow-board.md), "The Director's question"). A person sets it on each such machine. No session holds it |
| D11 | Learnings | A numbered list per project in the fleet's settings. Only a person writes one: in Settings → Director, or in the field offered after an edited send (D7). A person can edit or delete one. A number is never reused. A draft records the numbers and the text of the learnings it cited |
| D12 | Trust | For each project and kind, Settings → Director shows how many of the last 20 drafts a person decided were sent unchanged, with Edit and Leave in the count and the sample size shown. It is worked out from the director records. It does not lock `send` |
| D13 | Limits and failures | A draft spends no `gate_retries` and no `review_rounds`. The session is stopped after 30 minutes. A write or a commit in the director workspace ends as `person`. With no free slot a `needs_info` draft waits for a later pass, as a feedback round does, and the card says so. While the project has no connection that can post (D10) no session starts, no retry draft is made and no gate slot is taken; the card says why, and a later pass carries on once it has one. A blank **Director** field or a missing Director token holds no answer and no retry. A ruling on disputed findings waits the same way while the acting coordinator holds no token for the Director login ([arbiter.md](arbiter.md), A19 and A25): it starts no session and takes no gate slot, the card says why, and a later pass asks it once the token is set or the role moves to a machine that holds it. A session that ends with no last message, or a stop at 30 minutes, leaves the run as it is today, with a reason of its own in the director record |
| D14 | Slot and machine | For `needs_info` only. The stopped run has ended and its build slot is free. The director session is placed exactly as the arbiter session is ([arbiter.md](arbiter.md), A15): it takes a gate slot, a machine whose `max_sessions` is 0 is refused, and any other `max_sessions` value does not refuse it. This narrows "a `max_sessions` place", as version 5 had it, to what the arbiter's placement does. Never a Vims host |
| D15 | Pause | One fleet switch, **Run the Director**. It is on while the Director works and reads `Running`; off means paused, and it reads an amber `Paused`. "Pause Director" elsewhere in the specs means this switch being off. While it is off, no session starts, no retry draft is made, nothing is posted and no label is moved, a person's Send included. A label move that was waiting stays on its card. Drafts already made stay on their cards. It covers rulings on disputed findings too: no ruling is asked while it is off, and turning it off ends a ruling already running. The factory asks the ruling's machine to stop it before its post, saves a ruling that was already posting or had finished, and otherwise searches the pull request for the ruling's comment before it sticks the run `session-stuck` with `; the Director was paused` ([arbiter.md](arbiter.md), A19). It is built before `stuck_retry: send` |
| D16 | Where the settings live | The modes of the three kinds, `answers_per_issue`, Pause, the login and the learnings are fleet settings, changed in Settings. There is no key in `.dw/config.yml`, so no pull request can change them |

## The screens

Designed in `~/Documents/foundry-board.pen`, page **Director**.

- [Need you, with drafts](director/need-you.png): a drafted answer with Send answer, Edit and Leave; a stop left for the person with the reason; a retry with Retry and Leave; and, in Up next, an issue the director answered.
- [Card peek](director/peek.png): what the run asked, the drafted answer with the learning and the file each part rests on, and the edit that can become a learning.
- [Settings → Director](director/settings.png): Pause, the kinds with their modes and their count, the learnings, and the limit.

## Changes to other documents

- `AGENTS.md`: the token bullet says the director's token is read only for a ruling or for a person's decision on one, and the session bullet names the director session.
- [P2-factory.md](P2-factory.md): the approval rule gains D9c's one exception; "When an instructor answers and sets `factory:ready`" gains the director's answer; "Retry stays an instructor's" gains `stuck_retry`.
- [arbiter.md](arbiter.md): A23 is retired in favour of D10 ([one-director.md](one-director.md), M3).
- The `factory-build` skill, whose source is `~/EA/skills/factory-build` (see [install.md](../install.md#the-factory-build-skill)): the launch message carries the director's answer and says how to treat it.
- [flow-board.md](flow-board.md): the Need you column's drafted-answer actions (D7).
- `docs/guide/factory.md`, `docs/guide/board.md` and `docs/guide/settings.md`.

## Risks

- **An invented requirement.** A `needs-info` stop often means the issue is under-specified. D6 sends those to a person, and every text answer is sent by a person. The pull request is still gated, and a person merges it except under [council.md](council.md) CN8.
- **A loop.** The director answers, the run stops again. `answers_per_issue` bounds it for both kinds, and `stuck_rounds` for a retry.
- **A retry for the wrong reason.** A session can end itself for one reason while `main` is red for another. D2 keeps review stops out, a server error aside, a wrong retry costs one run, `draft` puts a person in front of each one, and the trial reports how many retried runs stopped again.
- **A stale answer.** Half of all stops are cleared within an hour. D9b's read before posting drops a draft he has already overtaken.
- **Text from the build session steering the director.** D4 fences it, the session has no token and no write tool, D5's check is the worker's, and only the coordinator posts.
- **Authority that outlives its stop.** D9c ties the label move to one director record and the next attempt, on unchanged issue text.

## Checked against the code, 2026-12-18

Before the issues were cut, every row that says "as the arbiter's is", and the two links version 5 did not verify (D9d's launch message and D1's checks read), were checked against `main` at `15dce0bf3`. Several rows could not be built as written. Version 6 writes each finding into the row it corrects. It changes no decision the council or Tom made about the kinds, the modes, who may send, the login rule or the limits. Two corrections, in D1 and D14, narrow a decision's wording to the safer reading, and those rows say so.

| What was found | Where it was read | Rows |
|---|---|---|
| The ledger refuses every write to a finished run, so what happens after the stop is kept in the director record | `Ledger::write` in `crates/foundryd/src/factory/ledger/mod.rs`; `end_needs_info` in `crates/foundryd/src/factory/runs/building.rs` | D2, D7, D9c, D9d, D12, D13 |
| A refused restart goes to `factory:proposed`; the approval a run records; the launch message, and the session that resumes an attempt | `claim`, `refuse_start`, `record_approval`, `launch_message` and `continuation` in `crates/foundryd/src/factory/runs/start.rs` | D9c, D9d |
| The stop comment's id is not recorded, only the id it is posted above | the `questions-commenting` and `stuck-commenting` steps; `newest_opening` finds the comment | D9b |
| The arbiter session is refused only by a `max_sessions` of 0 | the `Need::Arbiter` arm of `place_check` in `crates/foundryd/src/factory/placing.rs` | D14 |
| The arbiter's token travels to the worker, which posts | `Job::post` in `crates/foundryd/src/api/arbiter.rs` | D3, D10 |
| The arbiter's login test fails the project's config | `arbiter_refusal` in `crates/foundryd/src/factory/config.rs` and its call in `read_config` in `crates/foundryd/src/factory/pass.rs` | D10 |
| The no-criteria stop records its own cause | `no_criteria` in `crates/foundryd/src/factory/runs/gating.rs` | D2 |
| A stuck stop records no `api_error` kind | `StuckStop` in `crates/foundryd/src/factory/runs/mod.rs` | D1 |

## Where the council stands, 2026-12-18

Five seats, five rounds. Every seat's verdict was approve with changes, and this version has the changes.

All five seats held each of these from round 3 to round 5:

1. Each kind has its own mode.
2. `stuck_answer` is not in this build.
3. Learnings are per project.
4. The count is shown and never locks `send`.
5. The director login is only for rulings ([one-director.md](one-director.md), M3). Answers and retries post through the project's own connection (D10).
6. The director login is never an instructor; the coordinator authorises one restart.
7. The modes are fleet settings with no repo key.
8. A person can add a learning after an edited send.
9. `needs_info: send` waits for a later spec.
10. A gate that could not run stays with a person.
11. A retry needs no session: the factory writes the draft from its own data.

Decided by majority in round 5, four seats to one:

12. A `session-stuck` stop is a retry when D1's checks test passes. Astra dissents: failing checks that are also red on `main` do not show why the session stopped, and the chair did not check the actual check states of the eight sampled stops. Astra would leave these stops with a person and report their count in the trial.

## Cut

The Director's issues, in the order they are built. Pause is built with the fleet settings, in #1718, before anything can post.

1. #1717: this spec is approved and says what the code check found.
2. #1718 the fleet settings and the Settings page, with Pause; #1719 the project's director login; #1720 the text module; #1721 the recorded error kind and the checks read.
3. #1722 the director record; #1723 posting as the director login; #1724 the session and the worker's routes; #1725 placement.
4. #1726 which stops get a draft; #1728 the drafting session; #1727 the next run.
5. #1729 Send and Leave on the coordinator; #1730 the card and peek; #1732 the other documents.
6. #1733 learnings; #1734 the counts; #1736 Edit.
7. #1731 the retry draft; #1735 the retry on the card.
8. #1737 `stuck_retry: send`.

Items 1 to 5 were step 1 of the Cut before version 6, item 6 its step 2, item 7 its step 3 and item 8 its step 4.

The `factory-build` skill is changed by hand at its source, with no issue: it reads the director's answer in its launch message. It waits for nothing.

Once the code is on every fleet machine, a person's step is to set the modes in Settings → Director. Answers and retries need no login. For rulings on review-gate findings, first create the director login, make it a dedicated account that is no person's, give it write access to the repo, set its token with `foundryd secret set github:<login>`, and name it in Settings → Projects.
