# The built-in Review Gate

Product: Foundry. Foundry reviews a pull request itself, with personas a person can switch off and rewrite in Settings. This replaces the review-gate checkout that [P2b-review-stage.md](P2b-review-stage.md) runs.

Status: approved 2027-01-01, version 5. Read by the council in four rounds (Claude, Gemini, Grok, Codex and GLMu; GLMu missed the first). On version 4, four approved it as written, and Codex asked for four more rules with nothing blocking. Version 5 adds those, and two small ones the others offered. Tom then decided that a person can type to a persona while it reviews, and that users get more power, with a warning that what they break is theirs, so RG5 opens the shared rules and the checker's prompt. Written by Claude on 2027-01-01 from Tom's direction in chat. Version 2 answers the council's first round and adds Tom's decisions of that day: each persona has its own session, a pull request keeps the sessions of its last finished review, and a review can be started by hand. Versions 3 and 4 answer the second and third. See [docs/specs/README.md](README.md) for build status.

## Why

The factory's review runs a Python program from a private checkout on each machine that reviews. That has three costs:

- A machine needs the checkout, its version and Python 3.11, so it is an exception to "one binary per machine, with no runtime to install" (P2b, R6), and only people with access to that private repo can have a review at all.
- Nobody can see or change what the reviewers look for without editing another repo and updating every machine.
- Its reviewer of the spec never runs here, because Foundry has no spec to give it.

Of the blockers and actions it raised on foundry between #392 and #942, 41% were settled as not applying (P2b, Why). A better review raises fewer of those and loses none of the rest.

## Goal

- Foundry's binary does the whole review. No machine needs Python or a checkout for it.
- Settings → Review Gate lists every persona with a switch and its prompt. A person can edit every prompt the review uses, and put it back.
- Each persona is a session a person can open, and resume after it has closed.
- A person can review any pull request, in any state, from wherever Foundry shows it.
- In a run, what follows a review stays as it is: send-backs, settles, rulings, stops, the posted comment and the merge queue.
- It is at least as good as the program it replaces, shown on real pull requests before the switch.

## Out

- The council, its review gate and its settings. They stay as they are, [#2788](#changes-to-other-work) apart.
- A docs persona. Tom left it out on 2027-01-01.
- New personas made in Settings. A repo adds its own in `.review.md`, as today.
- Settings per project, a model per persona, and an order in which personas run.
- Limits on a machine's memory, a queue for each machine and pausing work. They are for the whole app and get their own spec.
- The `review-gate` skill and its GitHub Action. They live on in their own repo, for use outside Foundry. The prompts here and there are separate from now on.

## Decisions

| # | Question | Decision |
|---|---|---|
| RG1 | What is replaced | The three places where `review-round` uses the Python program: reading the state, the review and the post (`crates/foundryd/src/workspaces/review.rs`). The exit codes, the result file and everything that reads them stay, so the rest of the factory does not change. The personas' sessions are started, confined, watched and ended by the code that does it for council seats (council.md, CN2). Nothing else of the council is used: no second turn, no vote, none of its finding ids |
| RG2 | Where the prompts and code come from | Both are new. No text or code is copied from `tc-review-gate`, which is a private repo of another organisation, while this one is public. The one thing shared is the form of the posted comment (RG9) |
| RG3 | The personas | Eleven: bug analyst, blind reader, test coverage, test integrity, design system, spec traceability, technical quality, security, reliability, API contract, adversarial. All start on except test integrity. Their prompts are in [review-gate/personas/](review-gate/personas/) |
| RG4 | How they run | Each persona that is on is a read-only session in the review's workspace, and all start together. Each of them, and the checker, has Read, Grep and Glob, no project settings, no skills, no GitHub token, and reads only the workspace and its own message files. They run on `opus`, as now. The sessions count against no machine's session limit: the review holds one gate slot, as a council review does, and a machine's count of live sessions leaves them out. One that a person resumes after the review is that person's session, and counts |
| RG5 | What can be edited | Everything the sessions are told: each persona's prompt, the rules every persona gets ([review-gate/shared.md](review-gate/shared.md)) and the checker's prompt ([review-gate/checker.md](review-gate/checker.md)). This is a tool for engineers. The page warns what an edit to the last two can break, and every one can be put back. What Foundry does in code is not a prompt and does not change with one: tagging the data, reading the answers, looking up quotes and the score |
| RG6 | After the personas | One more session, the checker, gets every finding. It joins duplicates, drops what it can show to be wrong, and says which earlier findings are fixed ([review-gate/checker.md](review-gate/checker.md)). It cannot hide a finding quietly: Foundry looks up every quote it gives, and the comment lists every drop, every lowered severity and every fix |
| RG7 | The spec | Spec traceability checks the change against its issue, with the instructors' comments that a council review gets (council.md, CN2). It gives findings as the others do |
| RG8 | Where the settings are kept | In the fleet's shared settings, for all projects. Only what differs from the default is stored, so a persona nobody edited follows a better default when Foundry updates |
| RG9 | The comment | It keeps today's marker and state block, so a pull request that is open during the switch keeps its findings and settles, and the tools that read it still can |
| RG10 | The switch-over | A switch on the page, off at first. The Python program stays until the built-in review has passed "Proof", and then goes with the switch |
| RG11 | Which sessions are kept | Those of the pull request's last finished review, for 7 days. An earlier review's go when a newer one finishes |
| RG12 | A review by hand | **Review now**, on any pull request of a project. The review gate never changes code. What it finds goes to the builder when the pull request has one |

## A review

A review runs in a workspace at the pull request's pushed head, on any machine that can take it ("Which machines can review"). In a run that is the gate workspace. Reading the state and posting keep their steps, and only they have the token (P2b, "A round"; [gate-session.md](gate-session.md), "The review session"). In between:

1. **The patch.** Foundry writes the pull request's whole change against its base. On a later review it also writes what changed in it since the last reviewed head, and the personas review that, with the whole change beside it. Lines that only came in with the base are in neither. Three cases make a later review read the whole change as a first one does: the part since then cannot be worked out, the personas or their prompts are not those of the last review, or a person started it. Nothing in the pull request can hide a change from the patch: no `.gitattributes`, diff driver, text conversion, replace ref or symlink. A binary file is named and not reviewed, and the comment says so. A text file is never left out or cut short: when the change cannot be given whole, the review is `incomplete` and names what is missing.
2. **The personas.** Each gets its prompt, the shared rules, the patch and the list of changed files. Each but the blind reader also gets the repo's `.review.md` as the base has it, the pull request's text, the issue with its instructors' comments, and the open and settled findings, where a settled one whose lines have changed since is marked as one to look at again. All of this is in the session's own message files, so the blind reader has no path to what it must not see. The review's own files in the worktree (`.factory/review-request.json`, the state files and the earlier findings) and the gate session's receipt (`.factory/ac-receipt.txt`, which quotes the issue's criteria) are taken out before the personas start and put back after the last session ends. The request of a built-in review never holds the title or the body.
3. **The checker** gets the same material, every finding, and the earlier ones that are fixed, or settled on lines that have changed since, with their ids. With no new finding and none open, it does not run.
4. **The result.** A new finding is numbered `f<n>` after the highest id the pull request has used. A defect that was raised before keeps its id, also when it moved, was reworded or had been fixed. When two open findings turn out to be one, the lower id stays.

Every piece of text from the pull request, the issue or the repo sits between tags that end in a random mark, drawn for each review. It is too long to guess, and another is drawn when the material holds it.

**Which personas.** A review uses the engine, personas and prompts as they were when it started, retries included. A machine that cannot run them refuses the review, and never falls back to other ones. A machine that does not know a persona that is on refuses too. Personas in `.review.md` run beside them, whatever Settings says, and its `## Test integrity` section turns test integrity on for that repo. Such a persona is a section headed `## Persona: <name>`, and the text of the section is its prompt ([ADR 212](../adr/0212-a-review-persona-is-a-seat-and-the-gate-holds-its-checker.md)). An earlier finding is checked again even when its persona is now off.

**What the checker may do.** Foundry holds it to these rules in code:

- Every finding it was given comes back exactly once. It adds none.
- A drop quotes the code that prevents the defect, or the sentence of the issue that asks for exactly this. Only a drop as settled needs no quote: it names a finding that Foundry still lists as settled in this review, and that has a site at the lines the settled one names. A lowered severity and a `fixed` have a quote too. Foundry looks each one up, word for word: code in that file at the head, the issue's words in its body or in an instructor's comment, never in the pull request's own text. A quote is at least one whole line with more than brackets in it. A `fixed` may quote lines the change removed instead: Foundry checks that they were at the last reviewed head and are gone from that file. When the quote is not there, the finding stays as it was.
- It may raise a severity, and lower a blocker to an action. It may not lower anything to a nit. Joined findings take the highest severity among them, and keep every site and each one's title and scenario, in the comment and in what the builder gets. A fixed finding whose detail was left out so the comment fits ("The comment", below) keeps only its title. When a new finding is joined to it, it takes that one's sites, scenario and fix.
- A finding is `fixed` only when all that was joined into it is, with a quote for each. One that any other finding, new or open, was joined to in this review is open, whatever the checker says.

**The score** comes from the open findings of a complete review, the first row that fits. A nit never changes it, and never goes to the builder.

| Open | Score |
|---|---|
| two blockers or more | 1 |
| one blocker | 2 |
| three actions or more | 3 |
| one or two actions | 4 |
| no blocker, no action | 5 |

Only 5 passes, as today. There is no door or risk call any more: nothing in Foundry reads them, and the severity of each finding says how bad it is. The state block never held them. Its `class` and `domain`, which the old program needs to read it, are written as the persona's id and `other`.

**When one fails.** An answer is readable only when every finding in it is whole: a title, a scenario, a known severity and a site inside the repo. A session that gives an unreadable answer is asked once more. One that ends or runs past its time is started once more. When that fails too, the review is `incomplete`, names which one and why, posts nothing, and is exit 11, which counts toward the five tries of a review that could not run (P2b). It never passes on the answers of the others. A persona has 12 minutes and the checker 8, so two tries of each take 40 of the review's 50.

**Settled findings.** A settled finding is not raised again while the lines it names are unchanged. When they change, Foundry no longer lists it as settled, so a persona can raise it again, under its id. Who may settle, and how, does not change (P2b, R2 and R11).

## The sessions

- A review's sessions show in one place: a line on the pull request's card and peek, such as `Review · round 3 · 2 findings`, that opens to the personas and the checker, each with its state and its number of findings. Each opens its terminal. They are in no other list of sessions.
- They take the place of the one review session that showed the report ([gate-session.md](gate-session.md)), which the built-in review does not start.
- Every review starts new ones. A persona that carried on from the last round would defend what it said there.
- A person can type to a persona or the checker at any time, while the review runs too, as in any Foundry session. The review takes the answer the session ends with, and its time limit does not change.
- They close when the review ends, and can be resumed for 7 days, as other sessions can ([settled-sessions.md](settled-sessions.md)), with the same read-only bounds. The workspace is made again at the reviewed head when it is gone. A resumed session is for asking about its review. What is said in it changes no finding and no score.
- When a review finishes, the sessions of the one before it are deleted with their transcripts, each by the machine that ran them, once that machine is online. A start deletes nothing, and a review that is incomplete or stopped replaces nothing: its own sessions go when the next review starts. One that a person has open is deleted when it ends. What is left goes 7 days after it ended.

Foundry deletes no transcript today, because they belong to Claude Code. This is an exception, only for sessions the review gate started. Foundry deletes a transcript only when it is a plain file and no link, lies in Claude Code's own transcript folder, and carries the id of such a session. Anything else is left, and logged.

## Review now

**Review now** is on a pull request's card and its peek on the Flow page, and in every other place that shows a pull request of a project: the workspace's pull request line, a project's runs and Jump to. It reviews the pushed head with the personas that are on. When the pull request has no workspace, Foundry makes one at that head.

One review runs for a pull request at a time. While one runs, or is queued, the button reads **Open review** and opens it. It asks nothing first, because it changes no code. It is as open as Stop, and the project's lease holder answers it.

A review by hand always reads the whole change, also on a head that has been reviewed. It posts as every review does, spends none of a run's review rounds and resets none of its counts, and its findings go by the state the pull request is in when the review ends:

| The pull request | An open blocker or action |
|---|---|
| A run's, at its gate, ready or in the merge queue | goes back to the builder, which ends the gate or takes the pull request out of the queue |
| A run's, being built | goes to the builder when its session next reports, before that head is gated |
| A run's, stuck | is given to the builder by the next **Resume** or **Retry** |
| Not a run's, open | is listed, with **Fix findings** |
| Merged or closed | is listed in Foundry only, and nothing is posted |

- The findings are handed over by Foundry, as a run's are. They are not read back from GitHub, where feedback skips the review's own comment on purpose.
- A run takes the round as its own last saved one, so its next review does not stop on a state it did not expect. A head whose findings the builder has not had yet does not stop as `review-no-change`.
- From the press until the result has been acted on, the merge queue does not merge the pull request, also while the review waits for a machine. The lease holder decides both, one after the other, so a press and a merge cannot cross.
- Foundry records a review's result before it posts it or acts on it. After a restart it finishes from that record, before it merges the pull request or reviews it again, so the builder gets a finding once and an old pass is not used beside a new blocker.
- A pass by hand is that head's review, the same as any other, and a run does not review the head again. It stands in for nothing else: the acceptance receipt and the checks are still needed, and it releases no pull request that waits for a person, such as one that changes `.review.md`. A queued pull request keeps its place.
- An open blocker or action ends the pass the head had, also when Foundry could not post the findings. A review that could not run ends nothing.
- When the head moves during the review, the result is dropped, as in a run.
- **Fix findings** starts a session in the pull request's workspace, on its branch, with the open findings as its first message. It is a session of the person who pressed it, and settles nothing. It is not offered when Foundry cannot push to the branch, as for a fork.
- When the council decides for the project, the findings are listed in Foundry only, nothing is posted, and a clean review is no pass. The council's own findings are what its runs act on.
- When Foundry cannot post on the repo, the findings are listed in Foundry, which says so.
- For a project whose built-in review is off (RG10), the button is not shown.

## The comment

The marker, the state block, the verdict line that `factory/review.rs` reads, and the finding threads keep their form. Under them the comment has:

- each open finding: id, severity, title, scenario, fix, sites, and the personas that raised it;
- **Fixed** and **Left out**, both folded: what the checker marked fixed, dropped or lowered, each with its reason and quote;
- **Rounds**: one line for each, such as `Round 2 · 3/5 · 4 found · 2 fixed`, since every review rewrites this one comment;
- the personas that ran, the ones switched off, and which prompts are edited, the shared rules and the checker's included.

An edited prompt's text is never posted. Known secrets are hidden first, as everywhere.

What the old state block cannot hold (the last line of a site, a finding's personas, each round's counts) is in a second hidden block, `foundry-review:more`, just before it. It also holds a hash of the shared rules, the checker's prompt and the personas that ran. The next review shows its own new part only when its hash is the same, and a review by the Python program has none. The block counts only while it names the same round and head as the state block ([ADR 215](../adr/0215-the-built-in-review-keeps-the-python-program-s-comment-form.md)).

The comment, its hidden blocks included, is never longer than 65,536 characters, which is what GitHub takes. Characters are counted, not bytes, after known secrets are hidden. One that fits is posted as it is. One that does not loses old detail in this order, and stops at the first step after which it fits:

1. the quotes and reasons under **Fixed** and **Left out**. Each entry keeps its id, severity and title;
2. in the hidden blocks, the scenario, fix and sites of the findings that are fixed, and the other words a fixed finding was told in, one finding at a time, the one raised first before the others;
3. the entries under **Left out**. Their count stays.

A comment that lost detail says so under its verdict line: "Older detail was left out so this comment fits."

These are never cut to make the comment fit: the marker, the verdict line, the head, the round, the score, the status, every open and every settled finding in the text and in the state block, who settled it and why, and the id, title, severity and status of every fixed finding. So an id that was used is never given to a new finding. The names of the personas and of the binary files no one read, up to 200, stay too.

Two rules hold at any length. The text shows at most 4,000 characters of each title, scenario, fix and reason. The state block always has the whole title of each finding in it, the whole scenario and fix of an open one, and the whole scenario and reason of a settled one. It has the whole scenario of a fixed finding only until step 2 cuts it, and never its fix. A longer reason under **Fixed** or **Left out**, or title of a dropped finding, has no other copy. A settled finding whose lines changed is listed in the state block only.

When the comment is still too long after the last step, the post answers that it does not fit, and a person takes over. An earlier review's comment is left as it is. Without an earlier one, a short comment says that a person takes over ([ADR 218](../adr/0218-a-review-comment-that-is-too-long-loses-old-detail-only.md)).

## Which machines can review

Any machine that can run a Claude session and speaks `BUILT_IN_REVIEW_SINCE`, with a free gate slot and inside its limits. It need not be the one that built the pull request. A review by hand waits for a slot like any other, and goes before new issues are claimed. `MachineHeld.review` is not read. With the built-in review off, placement is as today.

## Settings → Review Gate

The page is first in the menu's **Review Gates** group, above Council Review Gate. Its summary reads `10 of 11 personas`.

- **Header.** "Review Gate" and "Each persona reads every pull request with its own question. All of them run at the same time."
- **Built-in review**, until the switch-over ends (RG10): a switch with "Foundry reviews pull requests itself. Off uses the review-gate checkout on each machine." While the daemon refuses to turn it on, the switch is disabled with the daemon's reason under it.
- **Replaced by Council**, a panel that names and links each project where the council decides (council-decisions.md, CD7), under "In these projects Council Review Gate decides, so this gate does not review." It lists projects whose factory is on. With none, there is no panel. When the read of a project's config fails and its setting is not stored, the project is named in a line of its own: "Could not check which review decides for <project>." A config that is missing or does not load is an answer, not a failed read: with no stored setting, the page says nothing of that project.
- **Personas.** One row each: the name, its question, **Edited** when its prompt differs from the default, and a switch. A row opens to its prompt in a text box, with **Reset to default**. An edit of a prompt or a switch goes through the review bar, like every shared setting. A row whose setting moved under an edit says "This changed elsewhere since you edited it." and does not show the new text; **Discard** shows it. While the page cannot read the settings again, the edits stay and Save is closed with "These settings could not be read again. Press Try again at the top of the page before you save."; while that read runs, with "Reading these settings again…".
- **Shared rules** and **Checker**, folded at the foot, each with its text in a box, **Edited** and **Reset to default**, as a persona has. Over each box: "Every review depends on this text. An edit can let bad changes merge or stop reviews from finishing. If it breaks, reset it."

The question in the row is the prompt's first bold line, so an edit to it shows. Without one, the row shows the prompt's first line.

Refusals, at the route and on the page:

- the last persona that is on: "Keep at least one persona on."
- a text with nothing in it: "This needs a prompt."
- a prompt over 16 KB: "A prompt can be 16 KB at most."

The frames are in `foundry-board.pen`, Section 30, and exported to [review-gate/](review-gate/), named `<name>-light` and `<name>-dark`. Tom approved them on 2027-01-01. They are prepared and tested as [settings-design.md](settings-design.md) says.

| Frame | What it shows |
|---|---|
| `settings-prompt`, `mobile-settings-prompt` | the page with one persona's prompt open and edited |
| `settings-shared`, `mobile-settings-shared` | the page with the shared rules open, and their warning |
| `flow-running` | the review line on a card, and open in the peek while the review runs, with **Open review** |
| `flow-finished` | the same after the review, with **Resume** and **Review now** |
| `flow-fix` | a pull request that is not a run's, with the line closed, its findings, **Fix findings** and **Review now** |

The names and numbers in them are sample data. The Flow frames show only what this spec adds: where they differ from [flow-board/](flow-board/) in anything else, flow-board wins. The frame `review-gate` in [council-decisions/](council-decisions/) is not built.

## Wire

- `SharedSettings.review_gate`, its own family with its own stamp: `built_in` (a boolean) `personas`, a map from a persona's id to `on` and `prompt`, each optional, and `shared` and `checker`, the two other texts, each optional. A text equal to the default is stored as none.
- `GET /api/review-gate/settings` answers every persona in order with its id, name, default prompt, prompt in effect, whether it is on and whether it is edited, and the two other texts the same way. `POST` takes only what changes, and null resets a text ([ADR 207](../adr/0207-the-review-prompts-are-compiled-in-from-one-generated-file.md)).
- An id this build does not know, saved by a later one, is kept and passed on. A machine that does not know one that is on refuses the review. The family is taken whole from one copy when two meet, so a merge cannot leave no persona on.
- Three constants. Each refuses what it gates while a listed machine is below it. `REVIEW_PERSONAS_SINCE` gates saving personas. `BUILT_IN_REVIEW_SINCE`, raised by the issue that makes it work, gates turning `built_in` on and a review's placement. `REVIEW_NOW_SINCE` gates a review by hand.
- The review's start call gains the shared rules, the checker's prompt and every built-in persona, each with an id, a name, a prompt and whether it is on, so that a repo that turns test integrity on gets the coordinator's prompt for it. A call without them is a review by the Python program.
- A session's record says which pull request, round and persona it is for.
- Turning `built_in` on or off counts from the next review. A retry of a review keeps its engine and its texts ([ADR 218](../adr/0218-a-review-keeps-the-engine-and-texts-it-started-with.md)).

## Proof

The new prompts have not been measured yet. The built-in review replaces the old one only when it does at least as well on the same pull requests.

`foundryd review-round try` runs one review of a given head through the machine's daemon, and prints it. It reads no token and posts nothing. It runs the default prompts of the installed build, whatever Settings says, and `--persona <id>` runs only the ones named: `.review.md` then turns on and adds none. `--pull-request <number>` says which pull request the review is of: its sessions can then be resumed, and once it finishes, those of that pull request's earlier reviews are deleted. Without it, no later review could replace this one, so its sessions are not kept and cannot be resumed. It is run by hand, because it spends model calls, on:

- 20 merged foundry pull requests, each at the head of its first review-gate round, half of them with a finding that was later fixed. Prompts may be changed between these runs;
- 11 small branches with one planted defect each, one for each persona, with that persona on;
- 10 later heads of pull requests that had an open finding: five where it was fixed and five where it was not;
- then 10 merged pull requests that no earlier run used, chosen the same way before any run. The prompts do not change any more once this set starts, and every other set is run with those same prompts before its bar is read.

Each finding a persona gave, before the checker, and each of the old review's is marked real or wrong by someone who is not told which review it came from: the council, with a sample checked by Tom. What happened to it later is evidence and not the answer. Reports of one defect count once. The reviews are given only what the issue, its comments and the review state held at that head. Bars 1 to 3 are read from what each review reports in the end, and bar 4 from what the personas gave the checker. A nit does not count, and neither does a finding that is only about docs. The built-in review is ready when, on the 20 and again on the last 10 alone:

1. it finds every blocker that was fixed;
2. it finds at least as many real defects as the old one in total;
3. a smaller share of its findings is wrong, or none is;
4. the checker loses no real finding, whether by a drop, a join or a `fixed`, and lowers no blocker that is one;

and when it finds at least 10 of the 11 planted defects, and the checker is right about all 10 later heads. The results go in `docs/specs/review-gate/proof.md`, with the time and cost of a review beside the old one's. This is enough to decide the switch. It does not prove which review is better in general.

## Risks

- **The checker drops a real finding.** A quote that exists does not prove that it answers the finding. The comment lists every drop, and the fourth bar under "Proof" allows none. A second reading of each drop was considered and left out: it doubles the step to guard against what that bar measures. If the bar fails, it comes back.
- **An edited prompt makes the gate weak.** A persona or a checker told to find nothing passes everything, and the merge queue may then merge with no person. That is the choice of whoever edits it. The page warns and marks edited prompts, and the comment names them. An edit that breaks the form of an answer makes reviews `incomplete`, never a pass.
- **The gate lives in the repo it guards.** A pull request cannot change the review it gets, because the installed build and the fleet's settings give that. One that merges does change later reviews of every project, and foundry's queue merges with no person. Tom decided on 2026-12-30 that a pull request that passed its review is not held for one, so this spec adds no hold. The ADR records it as a choice that can be turned round: a hold on `crates/foundryd/src/review_gate/` would be one rule.
- **Stale docs go unseen.** They were among the kinds of finding that review-gate fixed most (P2b, Why), and no persona looks for them now. Technical quality catches a broken rule of the repo, and spec traceability a document that the issue names. A repo that wants more adds a persona in `.review.md`.
- **Memory.** Ten sessions run at once for each review, as ten processes do today. Gate slots bound it until the spec on machine capacity does.
- **Cost** is about what it was: up to 10 personas and one checker for each review by default.

## Changes to other work

- **#2788** had a Review Gate page that only lists projects (council-decisions.md, CD7), and a panel on it. [#2901](https://github.com/original-solutions/foundry/issues/2901) builds both, as "Settings → Review Gate" says. #2788 keeps `decides`, its confirmation and what the Director page says.
- **Documents.** Each issue changes what it makes untrue: the exception for a review machine in `AGENTS.md`, P2b (R4 to R8, "Which machines can review", "A round"), gate-session.md ("The review session"), settled-sessions.md (S2 and S4), flow-board.md, council-decisions.md (CD7), P3-settings.md, `docs/guide/factory.md`, `docs/guide/settings.md` and the feature map.
- **An ADR** records RG1, RG2, RG6, the deletion of transcripts, and that the gate's own code gets no hold ("Risks").

## Tests

With the fake agent, and no model calls:

- Each persona that is on starts once, all before any ends. One that is off does not start. An edited prompt reaches its persona, edited shared rules reach every persona and an edited checker prompt the checker, and a change during a review reaches none. Shared rules that no longer ask for the answer's form end in `incomplete`.
- The blind reader's files hold no word of the title, the body, the issue or `.review.md`, and a read of another session's files is refused.
- A pull request whose `.gitattributes`, diff driver, symlink or replace ref would hide a change still shows it in the patch. One with the base merged in, and a rebased one, show only its own change.
- A tag, an answer or an order planted in the diff, the issue or a file is not read as Foundry's own.
- One failed answer is asked again. Two make the review `incomplete`, with nothing posted.
- A checker that leaves a finding out, gives one twice or adds one is not readable. One whose quote is not found, or is found only in the pull request's text, drops, lowers and fixes nothing. A defect fixed by deleting its file can be marked fixed.
- Each row of the score table. A nit alone scores 5.
- A state block that the Python program wrote, with open, fixed and settled findings, is read, and the next review goes on from it with the same ids. A block written here passes `posted_pass`, and the Python program goes on from it, checked by hand in both directions.
- The existing tests of `gating`, `resume`, `feedback` and `ruling` pass with the built-in review on, unedited except where they name the review session or its report.
- Ten reviews of one pull request leave one review's sessions and transcripts. An incomplete one, and one still running, leave the last finished one's alone. An open session is not deleted under its reader. A persona a person typed to during the review still gives its answer, and the review ends as any other. No transcript of any other session is ever deleted.
- **Review now** for each row of its table, on a head that was reviewed already, with no workspace, and pressed twice. One that changes `.review.md` does not become ready by a pass. A restart at each step between the result, the post and the hand-over loses no finding and sends none twice. A queued pull request does not merge between the press and the result, nor after findings that could not be posted. A run being built does not stop with `review-state-changed` or `review-no-change` after one.
- Each refusal of the page at the route. Settings from before this spec read as the defaults, and an unknown persona survives a save and a merge.
- No token, secret or edited prompt in a log, an error or the comment.

By hand: a contract test that the real `claude` runs a persona with only the three tools, inside its bounds, and answers in the form asked for. Before the switch-over, one foundry pull request goes from findings to fixed to 5/5 with the built-in review on.

## Cut

1. **The review.** The patch, the personas as sessions, the checker and its rules, the score and the ids, with `review-round try`. New `crates/foundryd/src/review_gate/`. Nothing else uses it yet.
2. **State and post in Rust.** Reading the comment, its settles and its threads, and writing them. After 1.
3. **The settings.** The family, its routes and refusals, and `REVIEW_PERSONAS_SINCE`. `built_in` was refused until 4.
4. **The factory uses it.** A start call with personas runs the built-in review, placement follows, and `BUILT_IN_REVIEW_SINCE` is raised. After 2 and 3.
5. **Which sessions are kept.** Resuming, and deleting the sessions of an earlier review. After 1.
6. **The frames.** The settings page, the review line on the card and peek, and **Review now**, in `foundry-board.pen`. Drawn by hand, so no factory label.
7. **The settings page.** After 3 and 6.
8. **The review on the Flow page.** The line and its personas. After 4, 5 and 6.
9. **Review now.** The route, the hand-over for each state, the hold on the queue and the buttons. After 8.
10. **Proof.** The runs, `proof.md`, and any prompt it changes. By hand. After 1.
11. **The switch-over.** Tom turns the switch on. After 4, 7, 8 and 10, and 20 foundry pull requests reviewed with it on, and once every listed machine speaks `BUILT_IN_REVIEW_SINCE` and no Python review or retry of one is left, one issue removes the Python calls, `MachineHeld.review`, `built_in` and its switch, and the exception in `AGENTS.md`. It raises a constant of its own: while a listed machine is at it, turning the built-in review off is refused, and it joins only a fleet that has it on. Its pull request names the last release the fleet can go back to.
