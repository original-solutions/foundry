# P2b: The review stage

Product: Foundry. A change to P2's gate.

Status: approved 2026-12-03 after three council rounds (Claude, Gemini, Grok), from a chat about factory pull requests that arrive at `factory:pr-open` and then fail review-gate. Tom settled R1, R2, R3 and R11 in that chat. Tracking issue: #948. See [docs/specs/README.md](README.md) for build status.

## Why

`P1-core.md` deferred "the review loop to 5 out of 5" to P2b. P2b was never written, so the gate only runs tests and CI. The only review a factory pull request gets is the persona panel inside the `factory-build` skill. The session that wrote the change runs that panel, drops and settles its findings, and writes the score into the pull request body.

A second review always follows. Tom runs `babysit-prs`, which runs review-gate rounds on every pull request before it merges. Its merge rule ignores the factory's `## Review` section on purpose. On foundry, 175 factory pull requests went through it between #392 and #942:

- 73 (42%) were clean on review-gate's first round.
- 79 (45%) needed at least one fix review-gate found.
- 23 (13%) had only findings that the lead settled as not applying.

review-gate raised 419 blockers and actions on them. 59% were fixed and 41% settled. The other factory repos are worse: from 17% to 37% of their factory branches had no blocker or action.

The two reviews disagree for four reasons:

1. The panel seats fewer lenses. `docs` only sits when docs changed, so no seat looks for docs a code change made stale. `maintainability` only sits at 200 changed lines. A weight-S issue gets no panel at all. The classes review-gate fixed most were untested branches and error paths, stale docs and duplicated logic.
2. The panel's own author grades it. 105 of 181 receipts settle at least one finding, and a few ship with a last cycle below 5/5.
3. review-gate never sees the issue. Most of its settled findings were "pinned by the issue" or "outside the files the issue names".
4. Two independent LLM panels never agree exactly. A 5/5 from one does not predict a 5/5 from the other.

## Goal

A factory pull request reaches `factory:pr-open` only with a saved review-gate round of 5/5 on its head, posted on the pull request, in which no finding was settled by the factory, except by the project's arbiter login on a ruling (`arbiter.md`). It is the round `babysit-prs` and a person would run, by the same tool, so nobody reviews it again before merging.

Exit criterion: on foundry, of the first 10 pull requests that reach `factory:pr-open` through the review stage after `babysit-prs` reads Foundry's review (see "Foundry's own config"), none gets a code commit after `pr-open` other than a merge of the base, before it merges.

## Scope

In:

- A `review_gate` key in `.dw/config.yml` that adds the review stage, and `limits.review_rounds`.
- The review stage: after a gate attempt passes, Foundry runs one review-gate round on the gated head, in a workspace on a fleet machine that can run one. With `review_gate` on, that workspace is the gate workspace (`gate-session.md`, G1).
- Open findings sent back to the build session, the way a gate failure is.
- The stops: rounds spent, no progress, an unchanged head, a changed `.review.md`, review state changed under the run, a round handed to a person, a round that cannot run.
- A machine record field that says whether a machine can run a round.
- One change to review-gate: a `--poster` option.
- Foundry's own `.review.md`, its factory login, and its config turning the key on.
- The `factory-build` skill: when the factory reviews, never settle a finding or edit `.review.md` or `.dw/config.yml`, and answer a review send-back. It skips its persona panel and `factory.gate` when the launch line says so (`gate-session.md`, "The build session").

Out:

- Any settle by a factory session, or by Foundry under any login but the project's arbiter (R2, `arbiter.md`).
- The council, in any form. Its seats exist on one machine only.
- Reviews on a Vims host. A Vims project's review runs on a fleet machine.
- A new lane on the board. A run under review stays in the "gate" lane.
- Turning the key on for any repo but foundry. Each repo does that in its own config change, with its own `.review.md` and its own factory login.

## Decisions

| # | Question | Decision |
|---|---|---|
| R1 | Where the round runs | In Foundry, after the gate passes, in its own workspace on a fleet machine. `gate-session.md` G1 replaces that workspace: the round runs as the review session in the gate workspace, after a passing receipt and a green suite. The GitHub Action was ruled out: it lives in a private Trilogy-Care repo that `original-solutions` repos cannot call, its job stays green when findings are open, and it skips drafts. Factory pull requests are drafts until they reach `pr-open` |
| R2 | Who settles a finding the session disputes | A person, or, when the project names `factory.arbiter`, the arbiter's ruling (`arbiter.md`). No session settles a finding, and Foundry settles one only by posting the arbiter's `wrong` rulings as the arbiter login. A finding the build session disagrees with, or cannot fix without more information, ends the run `FACTORY-STOP: stuck` with the finding ids and its reasons. With an arbiter, that asks for a ruling (`arbiter.md`, A1); without one, or when the ruling is not clear, a person settles them on the pull request and readies the issue again |
| R3 | How many rounds a run may spend | At most `limits.review_rounds` (10 when absent) rounds per round of the run. When the last allowed round ends `open`, the run is stuck. A round whose open finding ids are exactly those of the last round of the same run round that went back to the build session also ends it stuck |
| R4 | What the reviewers see | The pull request's title, and its body followed by the issue's body under `## Issue #<N>`, so findings that the issue already decided are not raised. Plus the repo's `.review.md`, which review-gate reads from the reviewed head, so a pull request that changes it is not reviewed by the factory (see Stops) |
| R5 | Which model reviews | The review session's model is the fleet model. Foundry still passes no `--maker-model` to review-gate. The reviewers stay on review-gate's default. Passing the fleet model (`opus`) would move the reviewers to `sonnet` (`runner.py`, `pick_model`) and make the factory's review weaker than the one a person runs |
| R6 | What a review machine needs | The review-gate checkout behind `~/.claude/skills/review-gate`, at a version with `--poster`, and Python 3.11 or later. This copies the `factory-build` install check (`MachineHeld.skill`). The CLI is not part of Foundry's binary, and its checkout is a private repo the factory login cannot fetch. It is the second exception to "One binary per machine, with no runtime to install", beside V2, and `AGENTS.md` says so |
| R7 | The token and the review session | The coordinator mints a fresh installation token of the repo's GitHub App for each round, or, for a project that acts as a login, takes that login's token. It travels only in the start call's body to the worker and lives only in the worker's memory and in the two steps that need it, `prepare` (which runs `pr-state`) and `post`, as `GITHUB_TOKEN`. The review session never holds it: its environment is model access only, with no `GH_TOKEN` and no `GITHUB_TOKEN`, and it only watches the live report. It starts with `--tools Read` and `--setting-sources ""`, so it can run no command and write no file, and the pull request's settings and hooks do not load. The worker runs the tokenless `review` step itself, through `foundryd` with an argument vector, so the session never writes the verdict the worker posts. The workspace's marker never holds the token, and no `Debug` of the setup or the call shows it. Foundry runs no code of the pull request on purpose: the session has only Read and loads no project settings, and every CLI call is `python3 -P`, so a `review_gate/` folder in the pull request is never imported. The token steps still run in the pull request's worktree, with the request, state and result files there; for the review session's round, their git reads and the tokenless `review` read a repository of the round's own, copied by git's transport from the shared clone before the round ("A round"), so tampering a session left in the shared `.git` before the round does not change what is reviewed. review-gate's reviewers run `claude` with only Read, Grep and Glob, `--restricted`, and an environment cut to model access (`review_gate/runner.py`, `ENV_ALLOW`), so the token never reaches them. Every known secret is hidden from the session's visible tail before Foundry uses it. The gate session still gets no token (G5). The token steps run as the same OS user as the machine's builds and gates, so the token and the review-gate checkout are only as safe as every other process of that user on the machine (`P1-core.md`, "Security") |
| R8 | Is the review a session | The review round is watched by a visible P1 session in the gate workspace, not a setup terminal and not the build or gate session. A person can see it in the Foundry UI, showing the report as it moves: while `review` runs, the worker asks the session to read the report again when review-gate's phase changes, and otherwise at most every three minutes when the report has changed, each one model call through the gateway. The worker, not the session, runs the round. The `claude` processes review-gate starts as reviewers stay processes, not Foundry sessions: they still run with only Read, Grep and Glob, `--restricted`, and the cut environment from R7. `AGENTS.md`'s session invariant names the reviewers, not the review session, as an exception beside V2 |
| R9 | Who posts the round | Foundry's worker, not the review session, through review-gate's `post`, as the App's bot login (`<slug>[bot]`) for a repo the App is installed on, else as the project login. review-gate recognises its comment only by its author, today always `github-actions[bot]` (`review_gate/pr.py`, `BOT`). It gains `--poster <login>`, which replaces `BOT` everywhere it is read: the tool's comment and threads are that login's, and a settle or command from that login is ignored, as one from `github-actions[bot]` is today. The default stays `github-actions[bot]`, so the Action is unchanged |
| R10 | Slots and time | `limits.minutes` counts the gate session's receipt turn. It does not count the suite wait, and it does not count the review session. The review session is stopped at 50 minutes, and that stop is a could-not-run, not a spent review round. If `limits.minutes` runs out during the receipt turn, the run sticks the way a hung build session does today. The gate workspace keeps its gate slot for the review session (`gate-session.md`, G9). What a send-back spends, `gate_retries` or `review_rounds`, is the counting rule under "Send-back" in `gate-session.md` |
| R11 | The factory's login | A project with `review_gate` runs under a GitHub login that no person settles from, and a person's settles from their own login count. For a project that acts as that login, the round posts as it, so review-gate ignores every settle and command from it (R9) and a build session cannot settle its own findings. For a repo the App is installed on, the round posts as the App's bot, so review-gate ignores only the bot's: a settle from the factory's login, which a build session holds as `GH_TOKEN` (P2, G12), is not ignored by review-gate and is caught only by the review-state-changed check ("What a round decides"). On foundry the login moves from `tomkaczocha` to a factory account. Foundry cannot check who settles from which login, so this is a rule for whoever sets the login. The arbiter login (`arbiter.md`, A2) is a second login no person settles from, and the config refuses it when it is the factory login or the poster. Its settles count, and only the worker's arbiter post step acts as it |

With `review_gate` on, `gate-session.md` changes this spec. Its G1 replaces the review workspace, and #1276 removed that workspace: a review that cannot run in the gate workspace is a review that could not run. R2, R5, R7, R8 and R9 above are amended for its review session. Its counting rule under "Send-back" replaces R10's counting. Its launch line replaces the one under "Config". The posted 5/5, no factory settle, the stops, `--poster`, no `--maker-model`, and the machine's `review` field stand.

## How it works

### Config

```yaml
factory:
  review_gate: true            # optional, false when absent
  limits: { review_rounds: 10 } # optional, 10 when absent, at least 1
```

The coordinator reads both from the default branch's `.dw/config.yml`, like every other key, so a pull request cannot turn the stage off. Without `review_gate` nothing changes. With it, every launch message (a new run, a resume and a feedback round) gains this line, and the session reads that line, not the worktree's config:

> The factory's gate session checks the acceptance criteria. The suite and review-gate run outside your session. Do not run `factory.gate`. Do not run the persona panel. Never settle a finding, and never edit `.review.md` or `.dw/config.yml`.

The line tells the session to skip the persona panel and the `factory.gate` list. The gate session checks the acceptance criteria instead (`gate-session.md`, "The build session").

The `factory-build` skill matches the line's first sentence, so both repos quote it as written here.

### Which machines can review

A machine writes `review: true` in its `MachineHeld` record when `~/.claude/skills/review-gate` resolves (following links) to a folder two levels below a checkout that holds `review_gate/__main__.py`, that checkout's `pr-state --help` names `--poster`, and `python3 --version` is 3.11 or later. The Python and CLI checks run when the daemon starts and once an hour after, not on every record tick. The field is `#[serde(default)]`, skipped when false, and optional in TypeScript. A record from an older build reads `false`, so that machine is never picked. A build from P2b's first cut also writes `true` but cannot take a review. The review runs only as the review session in the gate workspace, on the gate's machine, which must speak `REVIEW_SESSION_SINCE` (`gate-session.md`). A gate machine below it is a review that could not run, with a reason that names the constant. `REVIEW_SETUP_SINCE` named the protocol for P2b's own review setup, which #1276 removed. It stays with nothing placed on it, and its number is never reused (ADR 0110).

Nothing places a review on a machine of its own any more. The review session holds the gate workspace's gate slot (`gate-session.md`, G9).

### A round

With `review_gate` on, the round runs as the review session in the gate workspace (`gate-session.md`, G1 and "The review session"), and the worker runs `review-round` in its `prepare`, `review` and `post` modes. Steps 1 to 8 below are what those modes run. No separate workspace or setup is built: an attempt with no gate session sticks at once (`gate-session.md`).

When a gate attempt passes (the local gate and its required checks, or an attempt gated in CI), a project with `review_gate` does not mark the pull request ready. The run records that the gated head waits for review, and asks the gate workspace's worker for the round.

The gate workspace is detached at the gated head. Its create's own fetch of every `origin` branch (`workspaces/git.rs`) leaves `origin/<base>` current, so the round fetches nothing more than the base's tip it was sent.

The round's fields, the poster and the token travel in the worker's review start call (R7). The worker resolves the review-gate checkout, writes the request file to `.factory/review-request.json` in the workspace, and runs `[<its own foundryd>, review-round, <mode>, .factory/review-request.json]` as one argument vector for each mode. A repo no App or login can post on (no App and no login held, the App not installed, its key refused, or GitHub refusing the token with a 4xx) is a review that could not run. A request that cannot be made now is not counted at once: a mint GitHub does not answer (the network, its rate limit, a 5xx, an answer that does not read), a secret store that cannot be read, or the pull request's text or the issue that cannot be read. The review waits `UNSEEN_PASSES` passes for it, each written as `gate-unseen`, as a created gate waits for its record, and then it could not run, with GitHub's error as the reason. While the App's mints back off after such a failure, the review waits the same way: it never posts as the login on a repo the App reaches, so every round of a repo is posted by one poster and found by the next. The request file holds the repo, the pull request's number and base, the base's commit when the factory sent one, the gated head, the title, the body as R4 says, the poster login (the App's bot, else the project login, as R9 says), the CLI's checkout path and the output folder. `review-round` runs each program below with an argument vector, never through a shell, so no text from the pull request or the issue is ever parsed as a command. It is stopped after 50 minutes, the Action's budget for one round. Every CLI call is `python3 -P -m review_gate`, with the checkout on `PYTHONPATH` and `git_auth`'s hardening in its environment (`harden_env`: its config, hooks and fsmonitor off among it, set through `GIT_CONFIG_COUNT`, `GIT_NO_REPLACE_OBJECTS=1`, no system or global config), with `GIT_GRAFT_FILE` naming a path that cannot exist, so no git call the CLI makes runs a hook or reads a replaced object or a graft. Every git call `review-round` makes itself runs with `git_auth`'s hardened config and environment (no hooks, no fsmonitor, no replace objects, no system or global config), with the same `GIT_GRAFT_FILE`, and with no `GITHUB_TOKEN`, `GH_TOKEN` or `FOUNDRY_GIT_TOKEN`, and the tokenless `review` step runs with none of the three. The gate session shares the clone and has Bash, so a request with the base's commit (the review session's round, gate-session.md) is never read from the shared clone. Before step 1, `review-round` makes an empty repository under the daemon's data folder with `git init --template=` and copies the two commits into it by SHA: `git fetch --no-tags <gate worktree> <base-commit> <head>`, hardened, with no token, with `GIT_NO_LAZY_FETCH=1`, and with `GIT_ALLOW_PROTOCOL=file` on that call only. The copy is by git's transport only, never alternates, hardlinks, `--local` or a file copy, so each object is hashed again on the way in and no ref, replace ref, grafts file, shallow file, config, attributes or hook comes with it. The cost is disk and time: each round copies every object reachable from the base and the head into its own repository, and holds that copy until the round's folder is removed at the round's end. A fetch that fails (a missing, forged or overwritten object), a repository that ends up shallow, or two commits with no merge base is exit 3, a review that could not run, and the fetch's failure names both SHAs. The repository's `origin` is set to `https://github.com/<owner/repo>` with `.git` appended, for review-gate to read the repo's name from; nothing is fetched from it. When the state's head (step 2) is neither commit and the round's repository lacks it, as after a rebase, a second fetch of that one SHA from the gate worktree, under the same rules, copies it in. A second fetch that fails is a log line, and the round goes on without that commit. Steps 1, 4 and 5 then run in a detached worktree of that repository at the head, and the request, state, output and result files stay in the gate workspace. The worker makes the folder at `<data dir>/reviews/<workspace>/<id>`, passes `<folder>/tree` to each step as an argument, removes the folder when the round ends however it ends, and removes any folder a crashed worker left there before the next round in that workspace starts, and the whole `reviews` folder before the first round after the daemon starts. Only the three split steps take a tree: `review-round <request>` with one refuses to start. This closes what a session left in the shared `.git` before the round, not a same-user process acting during it (`P1-core.md`, "Security"). Every request the factory sends carries the base's commit, so the worker always makes the folder and passes the tree; `review-round` refuses to start a request with none, a review that could not run.

1. Check `git diff --name-only --no-renames <base-commit>...<head>` for `.review.md`. Found: exit 13. `<base-commit>` is the base's commit in the request, copied into the round's own repository as above, or `origin/<base>` for a request with none. The review session's round (gate-session.md) sends the base's tip, read from GitHub when the factory starts the round, so a ref moved in the shared clone during the receipt turn does not change what is reviewed. A tip the clone has not fetched yet is a review that could not run, tried again on the next pass after the background fetch.
2. `pr-state --repo <owner/repo> --pr <N> --poster <login>`, always written to a state file, which is empty when it prints nothing. Exit 3 from `pr-state`: exit 12. Its JSON is `round`, `head`, and `findings[]`, each with `severity` (`blocker`, `action` or `nit`) and `status` (`open`, `fixed` or `settled`). It has no `counts`, unlike `verdict.json`. When it names a saved round, it also carries that round's `score`, `status` and `comment` (the comment's URL), and each open finding's `title`, `fix` and `sites`; step 7 reads them for a saved round on the gated head that it does not post over, and posts nothing when one of the three is missing. A saved round has no `status` or `score` when its review-gate checkout predates them, or when its report was too long for one comment and review-gate cut them. An open blocker or action is a finding whose `status` is `open` and whose `severity` is `blocker` or `action`.
3. When the state's head is the gated head: if the state has an open blocker or action, exit 14 and run nothing more. When that round is `open` and step 7 can print it, the round prints it as step 7 does, step 2's state line, its open findings and its last line, with exit 14: it may be a round review-gate posted that the run never read. Any other such round prints step 2's state line alone. With no open blocker or action, go on. When that round is `open`, every finding it left open was settled by a person, and the round runs `review` on an empty narrow diff, which rechecks nothing and adds a finding only if the panel raises one (see "After a stop"). A round on the gated head that is `done`, or has any other `status`, and that step 7 can print ends the round here, at step 3, with that round's result, in both the split round (`prepare`) and the whole round (`review-round <request>`): steps 4 to 7 do not run, so no branch is made, no `review` runs and `pr-state` is not read again. The round prints that saved round as step 7 does: step 2's state line, its open findings and its last line, with exit 0 for `done` at 5/5 and 7 otherwise. `prepare` writes it to the result file, and the review session's worker then opens no session (`api/review_round.rs`, gate-session.md step 1). Step 7 cannot print such a round when it has no comment URL or `score`. That round still runs steps 4 to 6, and step 7 posts nothing, whatever the `review` in step 5 ends as, so it ends as a lost round with nothing posted, on this run and on every retry of the head: exit 7 when the `review` in step 5 finished with a verdict to post, and the review's own exit code when it ended `incomplete` (11), failed (6) or ran out of time (8).
4. Make the local branch `review/<N>-<attempt>-<k>` at the head, replacing one of that name. It is not the pull request's branch, which the build workspace may have checked out on the same machine. With `--pr` and `--state-file`, the name only keys the round.
5. `review --format plain --base <base-commit> --head review/<N>-<attempt>-<k> --pr <N> --state-file <file> --out <dir> --title=<title> --body=<body>`.
6. Read `<dir>/verdict.json`: `status` (`done`, `open` or `incomplete`), `round`, `score`, `head`, `counts.blocker`, `counts.action`, and each finding's `id`, `severity`, `status`, `title`, `fix` and first `sites` entry. `review` exits 1 for both `open` and `incomplete`, so `status` decides. `incomplete`: exit 11, nothing posted. A `done` verdict below 5/5, which review-gate does not write, and any other `status` exit 6 with nothing posted. Step 7's read still runs after each of these, and after a `review` that failed or ran out of time.
7. Read `pr-state --repo <owner/repo> --pr <N> --poster <login>` again, without rewriting the state file. A failed read exits as step 2's does (12 for a handoff, 8 when its minute runs out, 4 otherwise) and posts nothing. It has a minute: the steps before it stop three minutes before the round's limit, and `post` keeps the last two. When it names a saved round on the gated head, run no `post`, unless it is the round step 2 read and that round is `open` (every blocker or action in it settled, step 3) or has no `status` (an older checkout or a cut report, which posts as before). A round other than step 2's (another round number, or a round where step 2 read none or one on another head) means another review posted this head while this one ran, as a gate machine that only looked gone does. Step 2's own round that is not `open`, such as a `done` at 5/5, was posted before this round began. Either way, print that saved round's open findings and last line as step 8 does, exit 0 for `done` at 5/5, 10 for `open` and 7 otherwise. Such a round with no comment URL, `status` or `score`, or one that is `open` with no open blocker or action, cannot be printed, so it is a lost round: run no `post`, exit 7 and print no findings and no last line. The read runs even when steps 5 and 6 ended without a verdict to post (`incomplete`, a failed `review`, one out of time, exit 6). A saved round it can print is then the result all the same, so a review that fails on a head that already passed does not hide the pass. With none it can print, or a read that fails, the exit is the review's own and nothing is posted. That saved round is then a posted round the run never read, the known gap (#1148) below, so a person may have to act. Otherwise run `post --repo <owner/repo> --pr <N> --poster <login> --out <dir>`. Its stdout starts with the comment's URL. Output that says `stale` or `superseded` means the pull request moved: exit 15. Output that says `superseded`, or that a newer round is already posted, means `post` wrote nothing, so step 8 prints no findings and no last line.
8. Print one line per open blocker or action, `<id> | <severity> | <file>:<line> | <title> | fix: <fix>` (`-` for a finding with no site), with newlines in any field turned to spaces. Then, last, `review-gate: <status> round <n> score <s>/5 head <sha> open <blockers>/<actions> settled <settled> comment <url>`, where `<settled>` is the verdict's `counts.settled`, or its findings whose `status` is `settled` when it has no such count. Exit 0 for `done` at 5/5, 10 for `open`.

Any other failure exits with its own code. Foundry reads the verdict from the exit code. From the tail, after hiding every known secret in it, Foundry reads only the `review-gate-state:` line, the last line, and the findings just above the last line. `review-round` writes all of them after each program it ran has exited, on every exit after step 2: first `review-gate-state: round <n> head <sha> settled <s>` from the state, `<s>` being its findings whose `status` is `settled`, or `review-gate-state: none`, then the findings and the last line when step 8 ran. An exit before step 2 finished prints no `review-gate-state:` line.

### What a round decides

Each pass while a review runs reads its terminal, as a gate's is read. In the gate workspace, the factory reads `.factory/review-result.txt` instead, by the same rules (`gate-session.md`, "The review session"). Then, the first that holds:

- **The head moved** while the review ran (exit 15 is one way to see it). The result is dropped, and the new head is gated again before it is reviewed. This spends one of `gate_retries`, as a moved head does today, and no review round. When the last line names a comment URL, `post` already saved that round, so the run records its round and head as its last saved round even though it drops the result.
- **The review state changed under the run.** The tail has a `review-gate-state:` line, and it does not name the round and head this run last saved, or it counts more settled findings than that saved round did plus the settles this run's arbiter posted since (`arbiter.md`, A9): stuck, `review-state-changed`. When the run's last saved round is a pass GitHub did not show (saved with no `review-passed`), the line may name it or the round saved before it, going back past every such pass, and the line is not checked when no other round is saved. Within one run a settle can only come from the run's arbiter or from someone acting mid-run, such as the build session settling as the project login (R11): a person settles after a stop, and readying the issue starts a new run. A line or a saved round from an older `review-round` with no settled count reads as 0. A tail with no such line is read by its exit code below. A first review of a run, or of a feedback round, has nothing to compare and is not checked: a person may change the review state while the pull request is open. The first review of a run compares with nothing, including the first after a ready from stuck: the comparison with the previous attempt's last saved round is not built.
- **Exit 0.** The run records the pass with the round and score, marks the pull request ready, ends the build session, posts the results comment and moves the label to `factory:pr-open`, as a gate pass does today. The results comment gains one line, `review-gate: round <n>, <s>/5`, linking review-gate's comment. In the gate workspace on a CI attempt, ready also needs a check read taken after the post to be green (`gate-session.md`, "Ready"). That read waits, and a GitHub read error is asked again, for the rest of `checks_minutes` from the post: `checks_minutes` less the time the CI wait spent from its start to the gate pass, and never less than 5 minutes, or `checks_minutes` when that is shorter, so the review's own time is not counted and a pass whose green read came late can still be asked again.
- **Exit 10.** The open findings go back to the build session (below). This spends one review round.
- **A round review-gate already saved for the reviewed head.** Any exit not above, and not 12, 13, 14 or 15, whose tail's last line names a saved round (it has a comment URL) on the reviewed head: the run acts on that round as its outcome, whatever the exit code. A `done` round of 5/5 is a pass, as exit 0 is, and an `open` round goes back to the build session, as exit 10 does. review-gate has posted that round on the head, and it is the round a person's later run reads. A round saved on another head is not this one, and the review could not run (below).
- **Exit 11, 15 with an unmoved head, or any other code.** The review could not run. Exit 15 says the pull request's head is not the reviewed head, so its round is never a pass or findings. When its last line names a round, `post` wrote that round into its comment, marked stale, and the run records it as its last saved round, as it does for a moved head. A superseded `post` found a newer round there and wrote nothing, so `review-round` prints no last line for it and the run records nothing. It is tried again after 1 pass, then 2, 4 and 8, as a gate that could not run is, with its own count kept the way the gate's is. The fifth time the run is stuck with `review-could-not-run` and the tail.
- **Exit 12.** Stuck, `review-handed-off`: review-gate's state no longer fits in a pull request comment.
- **Exit 13.** Stuck, `review-file-changed`.
- **Exit 14 on a posted round the run never read.** The last line names an `open` round on the reviewed head, and the run has saved no round for that head other than this review's own (saved on a pass whose send-back had to wait) and passes GitHub did not show (saved with no `review-passed`, `gate-session.md`, "The review session"): review-gate posted that round, but the run never read its result. The run saves it and its open findings go back to the build session, as exit 10's do. This spends one review round and is compared for progress, as exit 10 is.
- **Exit 14.** Any other exit 14 is stuck, `review-no-change`.

Each saved round's round, head and pair of open blockers and actions go in the run's events. The gate workspace is archived by force when the review's result is read, as a gate's is. When the build session is interrupted while a review runs, the resume waits for the review to exit, and the round it leaves is acted on as above. A review whose gate machine has been unreachable for 5 minutes could not run, with a stuck reason that names the machine, and the next round is asked of the same machine after the backoff (`gate-session.md`).

### Sending findings back

It goes as a gate failure goes (F12): a typed line, `The factory review found open findings. Read <path>`, and a body file that starts with the line every gate failure starts with (`END_WITH_DONE` in `messages.rs`), then:

> review-gate round <n> scored <s>/5 on commit <sha>. Fix each finding you agree with, commit and push. Do not settle a finding, and do not edit `.review.md`. If you disagree with a finding, or cannot fix it without more information, push what you fixed first, then end with `FACTORY-STOP: stuck` and name each such finding's id with your reason. Otherwise reply `FACTORY-DONE: <PR URL>`. The full review is at <comment URL>.

The open findings from the tail follow, cut as a failed check's lines are cut (`messages.rs`).

It takes the gate failure's path, interruptions and resumes included. A head the session pushes in answer is gated again. That gate spends nothing from `gate_retries`: a send-back is counted in `review_rounds` alone. A reply with no new head is reviewed on an unchanged head, which `review-round` refuses (exit 14). With the gate session, the counting rule under "Send-back" in `gate-session.md` applies instead: a red suite on the new head spends one of `gate_retries`, and a later `FACTORY-DONE` on the same commit sticks `gate-no-change`.

### Stops

Each stop makes the run stuck. When a saved round exists, the stuck comment names its open finding ids and links review-gate's comment.

- **Rounds spent.** The `review_rounds`-th round of this run round ends `open`: `review-rounds-spent`.
- **No progress.** A saved round whose set of open finding ids is exactly the set of the last round of the same run round that went back to the build session: `review-no-progress`. Order does not matter. A round with other ids, fewer ids or ids added to the earlier set is sent back, a new blocker included. A round's ids are the first ` | ` field of each `finding: ` line in its result, and its `review-saved` step records them. When either round has no ids recorded, such as a `review-saved` step written before ids were recorded, the round is not stuck for no progress; `review-rounds-spent` still bounds it. A round saved for a head that moved never reached the session, so it is no baseline. The comparison rests on review-gate's ids being stable: across the rounds of one pull request it keeps a finding's id when it rewords the title or changes its severity, marks a fixed finding `fixed` so it leaves the open set, and numbers a new finding after the highest id it has used. The posted state of pull requests 1390, 1409 and 1431 shows each of these, and `workspaces/review.rs` tests the comparison on their rounds.
- **Unchanged head** with open findings: `review-no-change`, unless it is a posted round the run never read (exit 14 above). A round on a head already reviewed can mark open findings fixed that nobody fixed (`review.py` warns of it), so none runs.
- **`.review.md` changed**: `review-file-changed`, before any round. Its reviewers would read the session's own instructions to them. A person reviews it.
- **Review state changed under the run**: `review-state-changed`.
- **The session disputes a finding, or needs more information.** It ends `FACTORY-STOP: stuck`. When the project names an arbiter and the message names an open finding id, the run asks for a ruling (`arbiter.md`), with its own stops `arbiter-ruled-again`, `arbiter-could-not-rule` and `arbiter-unsure`. Otherwise it makes the run stuck with its message in the comment.
- **Handed off, or could not run**: above.
- **The same commit reported again** after a send-back, with the gate session: `gate-no-change`. With it, a failed receipt also counts toward `review-rounds-spent`, and `review-no-progress` compares saved review rounds only (`gate-session.md`, "Send-back").

Known gap (#1148): review-gate can post a round whose result the run never reads, because its machine went away before the tail was read or `review-round` could not write its result. The retry on the same head finds that round, though its findings never reached the session. When that round is `open` with an open blocker or action and the run has no earlier saved round, the retry prints it with exit 14 (step 3) and the run sends its findings back, as it would have on reading it at once. What this leaves: with an earlier saved round in the run, the retry still stops as `review-state-changed`, because the posted round is newer than the last round the run saved and `verdict` in `factory/review.rs` checks the state line before the exit code. A round that is not `open` but holds an open blocker or action stops the retry as `review-no-change` with no earlier saved round, and as `review-state-changed` with one. When it holds none, step 3 lets the retry go on. A round that passed (`done` at 5/5) is then printed as the retry's result, with no second post: with no earlier saved round in the run the retry passes, and with one it stops as `review-state-changed`. A round that is not `open` but has no comment URL or `score` (a report cut to fit one comment) cannot be printed, so every retry reviews the head again and is a lost round again with nothing posted, exit 7 when its review finished with a verdict to post and the review's own exit code when it ended `incomplete` (11), failed (6) or ran out of time (8), until the fifth is stuck with `review-could-not-run`. A round that is `open` with every blocker or action settled, or that has no `status`, gets a second round posted on the head; with an earlier saved round in the run the retry then stops as `review-state-changed`. When it stops on an open blocker or action, a person recovers as after any stop (below): settle or fix the open findings, then ready the issue. Readying alone sends a printable `open` round's findings back once (After a stop), and stops on any other round the same way again. When it stops with nothing open, readying the issue is enough: the new run's first review compares with no saved round and goes on. That cut round is the exception: readying the issue ends as a lost round again, so a person has to act on the pull request.

### After a stop

A person settles the disputed findings on the pull request from their own login (a `settle <id>: <reason>` comment, or the extension's button), or fixes them, and readies the issue again. That starts a new run on the open pull request, as readying any stuck issue does. Its session reports, the head is gated and then reviewed:

- A head the session or the person changed is reviewed as any head. `pr-state` brings the settles in, so a settled finding is not raised again unless its lines change.
- An unchanged head whose open findings a person has all settled runs one round on an empty narrow diff (step 3). It saves `done` unless the panel raises a new blocker or action.
- An unchanged head with findings still open is `review-no-change` again, except when its saved round is `open` and step 3 can print it: the new run has saved no round for that head, so it sends that round's open findings back once and spends a review round (exit 14 above). To avoid that, settle or fix the findings first.

### Feedback rounds

A feedback round's new head is gated and then reviewed the same way. `review_rounds` and the no-progress comparison start again for the round, as `gate_retries` does.

## review-gate's change

In `Trilogy-Care/tc-review-gate`, `pr-state`, `post` and `needs-round` take `--poster <login>`, default `github-actions[bot]`, and use it wherever `BOT` is read today (`review_gate/pr.py`, `_mine`; `review_gate/ghguard.py`). Both of `BOT`'s roles move with it: finding the tool's comment and threads, and ignoring settles and commands from that login. The Action passes nothing and is unchanged. Tests cover a comment by the poster found as the tool's, and a settle by the poster ignored while a settle by another writer counts.

## Foundry's own config

Before foundry sets the key:

- foundry's factory login moves to an account no person settles from (R11), which every fleet machine holds a token for (`foundryd secret set github:<login>`), with write access to the repo.
- `.review.md` at the repo root gives the reviewers the rules a factory build works under, quoted from `AGENTS.md`: edit only the files the issue names, so a stale doc in a file the issue does not name belongs in a follow-up issue, not this pull request. No code comments (ADR 0001). A protocol is named by its `*_SINCE` constant. A new wire field is `#[serde(default)]`. Generated files are regenerated in the change that makes them stale.
- Every fleet machine that should review runs a build with this spec, has the review-gate checkout with `--poster` behind `~/.claude/skills/review-gate`, and has Python 3.11 or later. At least one machine must say `review: true`, or every review is stuck as could not run.

Then a person sets `review_gate: true` in foundry's `.dw/config.yml` on `main`. A factory session may not change that file. The first runs are the canary: one of them should get findings sent back and then pass, to show the loop closes.

Before the 10 runs of the exit criterion are counted, `babysit-prs` reads a factory repo's review with `pr-state --poster <poster>`, the poster being the App's bot (`<slug>[bot]`) on a repo the App is installed on, else the factory login, and merges a pull request whose saved round on its head is `done` at 5/5 and whose CI is green, without starting a worker. That is a change to Tom's skill, outside this repo.

## Cut

Each line is one issue. All are blocked by #948. Each also fixes every full literal, exhaustive match and test fixture its change breaks (`AGENTS.md`); the lists name the ones known today.

1. **The machine record says whether it can review.** `crates/foundry-proto/src/factory.rs` (`MachineHeld.review`), `crates/foundryd/src/factory/held.rs`, `web/src/generated/wire.ts`. Known literals: `coordinator.rs`, `api/factory.rs`, `api/tests.rs`, `foundry-proto/src/messages.rs`. The field is optional in TypeScript, so web fixtures need no change.
2. **Config loads `review_gate` and `limits.review_rounds`.** `crates/foundryd/src/factory/config.rs`. Known literals: `factory/gate.rs`, `factory/vims/gate.rs`, `factory/runs/mod.rs`.
3. **The `Review` setup and `review-round`** (the setup was removed by #1276; `review-round` stays for the gate workspace's modes). `crates/foundryd/src/workspaces/mod.rs` and `workspaces/create.rs` (the `Setup` match and the setup's environment, with the gateway passed to `Workspaces` from `crates/foundryd/src/daemon.rs`), a new `crates/foundryd/src/workspaces/review.rs` for `review-round` (steps 1 to 8), and its subcommand in `crates/foundryd/src/main.rs`. Model access is what a session on that machine gets on `main` when this is built. A gate setup's environment is unchanged.
4. **The round as a pure module.** A new `crates/foundryd/src/factory/review.rs`: the request, the verdict from the exit code and the tail's lines, the progress rule, the stuck reasons. The send-back text in `crates/foundryd/src/factory/messages.rs`. `docs/code-map.md` names the new module. Blocked by 2.
5. **The gate runs the round.** `crates/foundryd/src/factory/runs/gating.rs` and its tests (with `gate_running` and `gate_holds_slot` covering a running review), `runs/progress.rs` (a send-back's gate spends no gate retry, review time is not worked time, `live_workspaces` includes `-v<k>`, which it still matches after #1276 so the sweeps archive a leftover), `factory/pass.rs` (`gate_retries_used`), new steps in `ledger/steps.rs`, the results line in `factory/gate.rs`, the pull request's title and body in `factory/github/read.rs`, the launch message's review line in `messages.rs` and in its three callers, `runs/start.rs`, `runs/resume.rs` and `runs/feedback.rs` (with `start.rs`'s private check of a checked-out gate joined by `gating::gate_running`, so a running review counts), and the secret hiding of a review tail where Foundry reads it (`api/factory.rs`). Also `docs/specs/P2-factory.md` ("Repo config", the workspace names, "A run" step 5, and G5), the user guide's gate section in `docs/guide/factory.md`, and the invariant exceptions in `AGENTS.md` (R6, R7, R8). Blocked by 1, 3, 4 and the review-gate issue.
6. **Foundry's `.review.md`.** The file only.

In `original-solutions/factory-on-paradev`, one issue: the `factory-build` skill takes the launch message's review line, quoted under "Config". With it, the skill never settles a finding, never edits `.review.md` or `.dw/config.yml`, and skips its persona panel and `factory.gate` as the line says (`gate-session.md`). Gate takes a message that starts `The factory review found` as it takes a gate failure: it fixes and pushes, then reports, or stops `stuck` with the disputed ids, and never settles. Without the line, nothing changes.

In `Trilogy-Care/tc-review-gate`, one issue: `--poster`, as above.

## Changes to other documents

- `docs/specs/P2-factory.md`, "Repo config": add `review_gate` and `limits.review_rounds`. "A run", step 5: with `review_gate`, a pass is reviewed before it is marked ready. G5: no factory terminal gets a token; the round's token lives only in the worker's `prepare` and `post` steps (cut item 5; the `-v<k>` workspace name and its review terminal were removed by #1276).
- `AGENTS.md`, "Invariants": R6 and R8 as exceptions, beside V2 (cut item 5).
- `docs/specs/README.md`: this spec's row.

## Testing

Unit tests in `factory::config`:

- `review_gate` absent or false loads as today. `review_rounds` absent is 10, and 0 does not load.

Unit tests in `factory::review`:

- Exit 0, 10, 11, 12, 13, 14, 15 and others map to their outcomes. A terminal that has not exited gives no verdict.
- Only the tail's last line is read as the verdict. A `review-gate:` line above the findings, as an echoed title could write, is ignored.
- Progress: the same open ids in any order are no progress; other, fewer or added ids are sent back, a new blocker included; a round with no ids recorded is never no progress; a `review-saved` line without ids still parses.
- The body is the pull request's body, then `## Issue #<N>` and the issue's body.

Tests of `review-round`, against a stub CLI that records its argument vectors and prints canned output:

- A title of `$(touch x)` and a body starting with `-` reach `review` as text, and nothing runs them.
- `--state-file` is passed on every round, empty on the first.
- A `review_gate/` folder in the checked-out head is not imported: every call has `-P`.
- `.review.md` among the changed files exits 13, a renamed one included, before `pr-state` runs.
- A state whose head is the gated head exits 14 with an open finding (`status` `open`, `severity` `blocker` or `action`), and runs `review` when every such finding is `settled`. When that round is `open` and has a comment URL and `score`, exit 14 also prints its open findings and its last line. A state with no `counts` object is read from its findings.
- Exits 12 and 13 print no `review-gate-state:` line, and every exit after step 2 prints it before the findings and the last line.
- `incomplete` exits 11 and runs no `post`. `post` printing `stale` exits 15.
- The final lines are written after every program exited, from a sample `verdict.json`.

Workspace tests:

- A gate setup's terminal has no `GITHUB_TOKEN` and no model access.
- With `review_gate` on, the review session in the gate workspace has model access and no `GH_TOKEN` and no `GITHUB_TOKEN`. Only the worker's `prepare` and `post` steps get the token, and the worker runs `review` with neither.
- A review tail that prints a held token reaches Foundry with it hidden.

Gating tests, through the fake tracker:

- A project without `review_gate` gates exactly as before. The existing gating tests pass unchanged.
- A passed gate starts the review on the gated head in its gate workspace, holding that workspace's gate slot. No other workspace is created for it.
- Exit 0 marks the pull request ready and moves it to `pr-open`, and the results comment has the review line.
- Exit 10 sends the findings back once and spends one review round. The gate after the session's push spends no gate retry.
- With the default, the tenth round ending `open` is stuck with `review-rounds-spent`, and the ninth is sent back.
- A round whose open ids are exactly those of the run round's last one sent back is stuck with `review-no-progress`, and a round dropped for a moved head is not compared with. A feedback round's first open round is not compared with the round before `pr-open`.
- Exit 11 backs off 1, 2, 4 and 8 passes, and the fifth is stuck with `review-could-not-run`. So is a review whose gate machine is gone or speaks below `REVIEW_SESSION_SINCE` five times. Neither spends a gate retry.
- Exits 12, 13 and 14 are stuck with their reasons.
- A review that exits 9 after review-gate posted an `open` round, then exits 14 on the same head with that round's findings and last line, sends the findings back and is not stuck, and so does a new run's first exit 14 on that head after a stop. A send-back held up after the round is saved (the gate workspace not yet archived) still sends it on the next pass. When that is the run's last review round, the run is stuck as `review-rounds-spent` and sends nothing. Exit 14 on a head the run already saved a round for stays `review-no-change`. A saved pass GitHub did not show does not make the head's exit 14 `review-no-change`: GitHub's open round is sent back as findings.
- A `review-gate-state:` line that does not match the run's last saved round, unless that round is a pass GitHub did not show and the line names the round saved before it, is stuck with `review-state-changed`. Exits 12 and 13 with no such line stop with their own reasons.
- A head that moves while a review runs drops its result, spends one gate retry and no review round, and is gated again. When its last line named a comment URL, the next round on the new head is not stuck with `review-state-changed`.
- Every launch message carries the review line with `review_gate`, and none does without it.
- A review's time is not counted in `limits.minutes`.

On foundry, the canary runs are read from their run records: one run with findings sent back and then passing, and the exit criterion over 10 runs.

## Acceptance criteria

- A project without `review_gate` gates exactly as before.
- With `review_gate`, no pull request is marked ready or labelled `factory:pr-open` without a saved review-gate round of 5/5 on its head, posted on the pull request by the factory's login.
- Open findings reach the build session, and every stop with a saved round names its open ids.
- A settle from the factory's login is never counted. A settle from the arbiter login is counted, and is posted only by the worker's arbiter step.
- No round runs on a head already reviewed while findings are open on it.
- No text from the pull request or the issue is run as a command.
- The exit criterion above holds over 10 foundry runs.
