# The built-in Review Gate

Product: Foundry. Foundry reviews a pull request itself, with personas a person can switch off and rewrite in Settings. This replaces the review-gate checkout that [P2b-review-stage.md](P2b-review-stage.md) runs.

Status: draft, awaiting Tom's approval. Written by Claude on 2027-01-01 from Tom's direction in chat. Not read by the council. See [docs/specs/README.md](README.md) for build status.

## Why

The factory's review runs a Python program from a private checkout on each machine that reviews. That has three costs:

- A machine needs the checkout, its version and Python 3.11, so it is an exception to "one binary per machine, with no runtime to install" (P2b, R6), and only people with access to that private repo can have a review at all.
- Nobody can see or change what the reviewers look for without editing another repo and updating every machine.
- Its reviewer of the spec never runs here, because Foundry has no spec to give it.

Of the blockers and actions it raised on foundry between #392 and #942, 41% were settled as not applying (P2b, Why). A better review raises fewer of those and loses none of the rest.

## Goal

- Foundry's binary does the whole review. No machine needs Python or a checkout for it.
- Settings → Review Gate lists every persona with a switch and its prompt, which a person can edit and put back.
- What follows a review stays as it is: send-backs, settles, rulings, stops, the posted comment and the merge queue.
- It is at least as good as the program it replaces, shown on real pull requests before the switch.

## Out

- The council, its review gate and its settings. They stay as they are, [#2788](#changes-to-other-work) apart.
- A docs persona. Tom left it out on 2027-01-01.
- New personas made in Settings. A repo adds its own in `.review.md`, as today.
- Settings per project, a model per persona, and an order in which personas run.
- The `review-gate` skill and its GitHub Action. They live on in their own repo, for use outside Foundry. The prompts here and there are separate from now on.

## Decisions

| # | Question | Decision |
|---|---|---|
| RG1 | What is replaced | Only the three places where `review-round` calls the Python program: reading the state, the review, and the post (`crates/foundryd/src/workspaces/review.rs`). Its modes, exit codes, result file and everything that reads them stay, so the rest of the factory does not change |
| RG2 | Where the prompts and code come from | Both are new. No text or code is copied from `tc-review-gate`, which is a private repo of another organisation, while this one is public. The one thing shared is the form of the posted comment (RG9) |
| RG3 | The personas | Eleven, in this order: bug analyst, blind reader, test coverage, test integrity, design system, spec traceability, technical quality, security, reliability, API contract, adversarial. All start on except test integrity. Their prompts are in [review-gate/personas/](review-gate/personas/) |
| RG4 | How they run | All personas that are on start together, one process each, as review-gate's reviewers do today: `claude` with Read, Grep and Glob, no project settings, no GitHub token, and an environment cut to model access (P2b, R7). They run on `opus`, as now. They are not sessions (P2b, R8) |
| RG5 | What can be edited | The persona's own prompt. The rules every persona gets, which say what is data, when a finding counts and how to answer, are fixed ([review-gate/shared.md](review-gate/shared.md)), and the page shows them to read. An edit to them could let a pull request give orders, or make every answer unreadable |
| RG6 | After the personas | One more process, the checker, gets every finding. It joins duplicates, drops what it can show to be wrong, and says which earlier findings are fixed ([review-gate/checker.md](review-gate/checker.md)). What it drops is listed in the comment with its reason, so a person can see a wrong drop |
| RG7 | The spec | Spec traceability checks the change against its issue, with the instructors' comments that a council review gets (council.md, CN2). It gives findings as the others do |
| RG8 | Where the settings are kept | In the fleet's shared settings, for all projects. Only what differs from the default is stored, so a persona nobody edited follows a better default when Foundry updates |
| RG9 | The comment | It keeps today's marker and state block, so a pull request that is open during the switch keeps its findings and settles, and the tools that read it still can |
| RG10 | The switch-over | A switch on the page, off at first. The Python program stays until the built-in review has passed "Proof", and then goes with the switch |

## A review

`prepare` and `post` keep their steps (P2b, "A round"; [gate-session.md](gate-session.md), "The review session"). In `review`, with no token:

1. **The patch.** On a first review, it is the pull request's whole change. On a later one, it is the change since the last reviewed head. After a rebase, or a merge of the base, it is still only the pull request's own later change. When that cannot be worked out, it is the whole change again. Nothing in the pull request can hide a change from it: no `.gitattributes`, diff driver, text conversion, replace ref or symlink. A binary file is named and not shown. When the patch is over 600 KB, the largest files are left out of it until it fits. Those files are listed for the personas to open, and named in the comment.
2. **The personas.** Each gets its prompt, the shared rules, the patch, the list of changed files and the repo's `.review.md`. Each but the blind reader also gets the pull request's text, the issue, and the open and settled findings. The blind reader gets none of those, and not `.review.md` either.
3. **The checker** gets the same material and every finding. With no new finding and none open, it does not run.
4. **The result.** New findings are numbered `f<n>` after the highest id the pull request has used. An id is never reused, and a finding keeps its id when its words change.

Every piece of text from the pull request, the issue or the repo sits between tags that end in a random mark, drawn for each review.

**Which personas.** A review uses the personas and prompts as they were when it started. The coordinator sends them in the start call, and `.factory/review-request.json` keeps them. Personas in `.review.md` run beside them, whatever Settings says, and its `## Test integrity` section turns test integrity on for that repo. An earlier finding is checked again even when its persona is now off.

**The score** comes from the open findings. A nit never changes it.

| Open | Score |
|---|---|
| no blocker, no action | 5 |
| one or two actions | 4 |
| three actions or more | 3 |
| one blocker | 2 |
| two blockers or more | 1 |

Only 5 passes, as today. There is no door or risk call any more: nothing in Foundry reads them, and the severity of each finding says how bad it is. The state block never held them. Its `class` and `domain`, which the old program needs to read it, are written as the persona's id and `other`.

**When one fails.** A persona or checker that exits badly, runs past its time or gives no readable answer is run once more. When that fails too, the review is `incomplete`, names which one and why, posts nothing, and is a could-not-run (P2b, exit 11). It never passes on the answers of the others. A persona has 12 minutes and the checker 8, so two tries of each take 40 of the round's 50, which leaves room for its other steps. An answer that leaves out a finding the checker was given is not readable. A finding with no scenario, or no site inside the repo, is dropped and counted in the comment.

**Settled findings.** A settled finding is not raised again unless the lines it names change. Who may settle, and how, does not change (P2b, R2 and R11).

**What a person watches.** The review session still reads `.factory/review-out/report.md`, which now names each persona as waiting, reading, done or failed, with its findings as they arrive.

## The comment

The marker, the state block, the verdict line that `factory/review.rs` reads, and the finding threads keep their form. Under them the comment has:

- each open finding: id, severity, title, scenario, fix, sites, and the personas that raised it;
- **Left out**, folded: what the checker dropped, with its reason and quote;
- the personas that ran, the ones switched off, and the ones whose prompt is edited.

An edited prompt's text is never posted. Known secrets are hidden first, as everywhere.

## Which machines can review

With the built-in review on, a gate workspace for a project that review-gate decides on goes to a machine that can run a Claude session and speaks `BUILT_IN_REVIEW_SINCE`. `MachineHeld.review` is not read. With it off, placement is as today.

## Settings → Review Gate

The page is first in the menu's **Review Gates** group, above Council Review Gate. Its summary reads `10 of 11 personas`, or `off` when no project has a review that review-gate decides.

- **Header.** "Review Gate" and "Each persona reads every pull request with its own question. All of them run at the same time."
- **Built-in review**, until the switch-over ends (RG10): a switch with "Foundry reviews pull requests itself. Off uses the review-gate checkout on each machine."
- **Personas.** One row each: the name, its question, **Edited** when its prompt differs from the default, and a switch. A row opens to its prompt in a text box, with **Reset to default**. An edit of a prompt or a switch goes through the review bar, like every shared setting.
- **Shared rules**, folded at the foot: "Every persona gets these rules after its own prompt. They cannot be edited." and the text.

The question in the row is the prompt's first bold line, so an edit to it shows. Without one, the row shows the prompt's first line.

Refusals, at the route and on the page:

- the last persona that is on: "Keep at least one persona on."
- a prompt with no text: "This persona needs a prompt."
- a prompt over 16 KB: "A prompt can be 16 KB at most."

The board has no frame for this. The frame `review-gate` in [council-decisions/](council-decisions/) shows a review in progress, which belongs to a pull request and not to Settings. Before the page is built, its frames are drawn in `foundry-board.pen`, desktop and phone, light and dark, with a row open and an edited one, and exported to `docs/specs/review-gate/`.

## Wire

- `SharedSettings.review_gate`, its own family with its own stamp: `built_in` (a boolean) and `personas`, a map from a persona's id to `on` and `prompt`, each optional. A prompt equal to the default is stored as none.
- An id this build does not know, saved by a later one, is kept and passed on, and not run.
- `BUILT_IN_REVIEW_SINCE` gates saving any of it. A save is refused while a listed machine is below it.
- The review start call gains the personas that are on, each with an id, a name and a prompt. A call without them is a review by the Python program.

## Proof

The new prompts have not been measured yet. The built-in review replaces the old one only when it does at least as well on the same pull requests.

`foundryd review-round try <request>` runs one review and prints it. It reads no token and posts nothing. It is run by hand, because it spends model calls, on:

- 20 merged foundry pull requests, each at the head of its first review-gate round, half of them with a finding that was later fixed;
- 11 small branches with one planted defect each, one for each persona, with all eleven on.

Each finding of either review is marked real or wrong by what happened to it: fixed later, settled, or, when it is new, judged by the council and sampled by Tom. The built-in review is ready when:

1. it finds every blocker that was fixed in those 20;
2. it finds at least as many real defects as the old one in total;
3. a smaller share of its findings is wrong;
4. it finds at least 10 of the 11 planted defects.

A prompt that fails is rewritten and run again. So that the prompts are not fitted to the test, the last run uses 10 pull requests that no earlier run used. The results go in `docs/specs/review-gate/proof.md`.

## Risks

- **The checker drops a real finding.** It must quote what makes a finding wrong, and the comment lists every drop. The second test under "Proof" counts what that costs.
- **An edited prompt makes the gate weak.** A persona told to find nothing passes everything, and the merge queue may then merge with no person. The page marks edited prompts, and the comment names them.
- **Stale docs go unseen.** They were among the kinds of finding that review-gate fixed most (P2b, Why), and no persona looks for them now. Technical quality catches a broken rule of the repo, and spec traceability a document that the issue names. A repo that wants more adds a persona in `.review.md`.
- **Cost** is about what it was: up to 10 personas and one checker for each review by default.

## Changes to other work

- **#2788** builds a Review Gate page that only lists projects (council-decisions.md, CD7). Once this spec is approved, that page comes from here, and #2788 adds one panel to it, naming the projects where the council replaced it.
- **Documents.** Each issue changes what it makes untrue: the exception for a review machine in `AGENTS.md`, P2b (R4 to R8, "Which machines can review", "A round"), gate-session.md ("The review session"), council-decisions.md (CD7), P3-settings.md, `docs/guide/factory.md`, `docs/guide/settings.md` and the feature map.
- **An ADR** records RG1, RG2 and RG6.

## Tests

With a fake `claude`, and no model calls:

- Each persona that is on starts once, all before any ends. One that is off does not start. An edited prompt reaches its persona, and a change during a review does not.
- The blind reader's input holds no word of the title, the body, the issue or `.review.md`.
- A pull request whose `.gitattributes`, diff driver, symlink or replace ref would hide a change still shows it in the patch.
- A tag, an answer or an order planted in the diff, the issue or a file is not read as Foundry's own.
- One failed answer is asked again. Two make the review `incomplete`, with nothing posted.
- A checker that forgets a finding, answers for one it was not given, or marks one fixed with no quote is not readable.
- Each row of the score table. A nit alone scores 5.
- A state block that the Python program wrote, with open, fixed and settled findings, is read, and the next review goes on from it with the same ids. A block written here passes `posted_pass`, and a copy kept as a fixture is read by `review_gate pr-state`, checked by hand.
- The existing tests of `gating`, `resume`, `feedback` and `ruling` pass unedited with the built-in review on.
- Each refusal of the page at the route. Settings from before this spec read as the defaults, and an unknown persona survives a save and a merge.
- No token, secret or edited prompt in a log, an error, the report or the comment.

By hand: a contract test that the real `claude` runs a persona with only the three tools and answers in the form above. Before the switch-over, one foundry pull request goes from findings to fixed to 5/5 with the built-in review on.

## Cut

1. **The review as a library.** The patch, the personas, the checker, the score, ids and the report, with `review-round try`. New `crates/foundryd/src/review_gate/`. Nothing uses it yet.
2. **State and post in Rust.** Reading the comment, its settles and its threads, and writing them. After 1.
3. **The settings.** The family, its routes, refusals and constant. `built_in` is refused until 4.
4. **The factory uses it.** `review-round` picks the built-in review when the start call has personas, and placement follows. After 2 and 3.
5. **The frames.** Drawn by hand, so no factory label.
6. **The page.** After 3 and 5.
7. **Proof.** The runs, `proof.md`, and any prompt it changes. By hand. After 1.
8. **The switch-over.** Tom turns the switch on. After 4, 6 and 7, and 20 foundry pull requests reviewed with it on, one issue removes the Python calls, `MachineHeld.review`, `built_in` and its switch, and the exception in `AGENTS.md`.
