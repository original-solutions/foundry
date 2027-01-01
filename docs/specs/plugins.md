# Plugins, stages and trackers

Product: Foundry. A person can add tools to the factory without changing Foundry: a script that hears what the factory does, a check that runs at a stage of a run, or a tracker other than GitHub that issues come from. tc-roadmap is the first such tracker. The Director, the Council and Vims are plugins too, built in.

Status: approved 2026-12-31 by Tom, who merged it that day (#2767), and version 4 by merging #2845. Written from Tom's decisions in chat on 2026-12-31, against `main` at `b1df93818`. Reviewed by the council over three rounds that day (claude, gemini, grok, codex and glmu). In the last, claude, grok and glmu were ready, and gemini and codex asked for four more points in the tracker contract: finding a lost claim, no Ready while claimed, removing the repo's tracker ref safely, and a true promise in criterion 13. All four are written in, and no seat has read them since. Version 2 adds Tom's decision, after that review, that the Director, the Council and Vims are plugins (PL15). Version 3 splits the work into issues, names the exported screens, and changes two points that a check against the code found: a machine's skills are already in `MachineHeld.hub`, and the build workflow is set beside Model and Effort. Version 4, approved by Tom by merging #2845, takes in [plugin-architecture.md](plugin-architecture.md): scripts in place of listeners, an event's `id`, the groups of the menu, and boundaries for the built-in plugins. See [docs/specs/README.md](README.md) for build status.

## Why

The factory has one way to do each thing, and each is compiled in.

- review-gate is a separate program that the factory already runs and reads a result from, yet its command, its result file and its name are written into the code. Nobody can add a second reviewer without a change to Foundry.
- Issues come from GitHub only. A team that plans its work in another tracker has to copy each issue to GitHub by hand.
- The one outside channel, the notification webhook, posts what needs a person. A tool that wants to know a pull request merged has nothing to listen to.

A general plugin system was put to a council of five models on 2026-12-31. All five said no to one plugin interface that the Director, the merge queue, Vims and the council would share: they are four different roles, and an interface wide enough for all of them would say nothing. All five named the case that would change the answer: other people want to extend one role, from outside, on their own release schedule. This spec is for that case. It opens three roles, each with a small contract of its own, and leaves the rest compiled in.

Tom decided afterwards that the Director, the Council and Vims are plugins. They are the built-in ones: a person finds and sets them in the same place as the ones they add, and their code gets no shared interface, which is what the council advised against.

## Goal

A person who has never read Foundry's code can add a reviewer, a script or a tracker from the guide alone.

Exit criterion:

- a script written from the guide is given `pull_request.merged` for a real pull request;
- a check written from the guide by someone who has not worked on Foundry runs on 10 pull requests, and its findings are on each;
- 10 tickets from tc-roadmap reach a merged pull request, with no issue on GitHub for any of them;
- in those 10, no ticket the setting leaves out was claimed, commented on or changed while it was left out.

## Scope

In:

- The stages of a run and the order things run in, named once, for people and for plugins.
- The Director, the Council and Vims as built-in plugins, listed on the Plugins page.
- Events, given to scripts a person adds.
- The list of reviewers of a project, and the result every reviewer returns.
- Checks, which review beside the project's gate.
- The build workflow as a choice per project.
- Trackers: the contract, whose tickets a Foundry takes, and what tc-roadmap has to offer to be the first.
- More than one Foundry on one repo, when its tracker gives exclusive claims.

Out:

- An added plugin that merges, labels, posts to GitHub or holds a GitHub token. Foundry does every write.
- A check that blocks a pull request. One reviewer decides, and it is Review Gate or the council (PL4).
- Added plugins for Land and Recover. The merge queue and the Release Manager are not plugins. Nobody can replace the Director with their own.
- Checks at Intake. `stage` in a check's file leaves room for them.
- Checks on macOS, which has no supported sandbox for a plain program. A Mac runs everything else.
- The Gate stage. A project already names its own commands under `factory.gate`.
- The stages in another order, or a stage of a person's own.
- Workspace hosts that a person adds. Vims is a built-in plugin and stays behind the traits of [P2c-vims-host.md](P2c-vims-host.md).
- A code host other than GitHub.
- A marketplace, downloads by Foundry, and automatic updates of a plugin.
- Linear and Jira. The contract is checked on paper against both (see "Checked against other trackers") and neither is built here.
- Choosing whose issues are taken on a GitHub project. It takes every approved issue, as today.

## Terms

| Term | Meaning |
|---|---|
| Stage | One of the six fixed parts of a run: Intake, Build, Gate, Review, Land, Recover |
| Plugin | A part of the factory listed on Settings → Plugins: built in or added |
| Built-in plugin | The Director, the Council, Council Review Gate, Vims or Roadmap. It ships in Foundry's binary |
| Added plugin | A script, a check or a tracker that a person adds |
| Script | A program that is given events and shows a result on a run. It changes no step of one ([plugin-architecture.md](plugin-architecture.md)) |
| Reviewer | What looks at a change at the Review stage: Review Gate, the council, or a check |
| Check | A reviewer a person adds: a program that answers pass or findings |
| Tracker | A service that issues come from and that a run reports back to |
| `decides` | The one reviewer whose findings send a pull request back |
| `advises` | A reviewer whose findings are shown and stop nothing |
| Assigned | The person a ticket belongs to, in the tracker |
| Claimed | A ticket one Foundry has taken to build |
| Connected person | The person whose token connects a Foundry to a tracker |

## Stages

A run goes through the stages in this order. The order is fixed: every safety rule of the factory would otherwise have to hold in every arrangement a person could draw.

```
Intake → Build → Gate → Review → Land
            ↑       │       │
            └───────┴───────┘   findings and failures go back to Build
        Recover: from any stage that stops
```

| Stage | What it settles | Runs today | A person can add |
|---|---|---|---|
| Intake | May this issue be built | The approval rule, then triage | Nothing |
| Build | The pull request | The `factory-build` skill | Another build workflow in its place (part 4) |
| Gate | Does it work | The acceptance receipt, then the project's commands or CI | Nothing |
| Review | Should it ship | The project's reviewers: Review Gate, the council, both, or neither | Checks (part 2) |
| Land | When it merges | The merge queue, with the Release Manager's order | Nothing |
| Recover | What to do about a stop | The Director, or a person | Nothing |

Scripts hear events from every stage.

### The reviewers of a project

A project has an ordered list of reviewers. Each entry names a reviewer and says `decides` or `advises`.

1. **At most one decides.** It is Review Gate or the council. Tom, 2026-12-31, of the council's gate: "The initial role of the shadow council or the council review gate is to advise. Once we switch it on and replace the review gate skill that we currently use, then it becomes the only gate, the primary gate."
2. The one that decides runs first. Its answer moves the run at once, as today.
3. Checks run once it has passed, or at once when nobody decides: one at a time, in the order of the list. A person changes the order by moving them. The run never waits for them. When it sends the change back they do not run, since the head is about to change.
4. Each check is given the findings of the reviewers that ran before it on this head, so a later one can leave out what is already said. Review Gate and the council are never given a check's.
5. A new head starts the list again. A check that has not started on the old head is skipped, and one that is running is stopped.
6. A new reviewer starts as `advises`.

Rules 3 to 5 are for checks. The council as an adviser keeps the timing of its shadow review ([council.md](council.md), CN11): it runs beside Review Gate and finishes on its head. A list with nobody who decides is `review: off` to every rule that asks, the merge queue's and `autonomy: merge`'s included.

### The result every reviewer returns

| Field | What it holds |
|---|---|
| `reviewer` | `review-gate`, `council`, or a check's name and digest |
| `head` | The commit it looked at |
| `result` | `pass`, `findings` or `could_not_run` |
| `findings` | Each with an id, a path and a line when it has a site, what is wrong, and a fix when it has one |
| `reason` | A fixed code, for `could_not_run` |

Review Gate and the council keep their own rounds, ids, settling and comments, and each gives this result at its end. The run's page and the events read the result and nothing else. Only the council's votes, Review Gate's score and the like stay on their own pages.

### Where the choice is kept

The list is a setting of the project. It replaces `review` and `review_gate` in `.dw/config.yml`:

| The file says | The list it reads as |
|---|---|
| `review: off`, or neither key | empty |
| `review: review-gate`, or `review_gate: true` alone | Review Gate decides |
| `review: shadow` | Review Gate decides, the council advises |
| `review: council` | The council decides |

- Until a person saves a list for a project, the file is read as above, or as `council-decisions.md` CD5 has it when that is built. Once one is saved, the list wins, and the page says the keys in the file are not read any more and can go.
- Both the file's default branch and Settings are out of a pull request's reach, so this loosens nothing.
- Rules that ask for `review: council`, such as `autonomy: merge` ([council.md](council.md), CN8), ask for the council as the one that decides.

## Decisions

| # | Question | Decision |
|---|---|---|
| PL1 | One plugin interface or several | For added plugins, three contracts: script, check, tracker. They share a name, a version and a place in Settings, and nothing else. There is no `Plugin` trait |
| PL2 | How Foundry reaches an added plugin | A tracker is a service that Foundry calls over HTTPS. A check is a program Foundry runs on the worker, since it needs the checkout. A script is a program too, on the machine that coordinates ([plugin-architecture.md](plugin-architecture.md)) |
| PL3 | Which way calls go | Always outward from Foundry. The daemon binds only to Tailscale and localhost, so no plugin calls it. A tracker is polled |
| PL4 | What a check may do to a run | Advise. It never blocks, and its pass never stands in for the gate or for the reviewer that decides. Making a check the one that decides is left until someone wants it, and would replace the other, never join it |
| PL5 | Where a person chooses | In Settings, never in the repo. A pull request then cannot change what reviews it. The reviewers move there from `.dw/config.yml` |
| PL6 | What happens when one breaks | A script: nothing, the run goes on. A check: its place says it could not run and why, and the run goes on. A tracker: no new claim, a session that is running goes on, and nothing new starts or merges until the claim has been read again |
| PL7 | Who installs a check | A person, on each machine, from a folder. Foundry downloads nothing. The project names the check and its digest, and a machine that holds another digest does not run it |
| PL8 | Whose tickets | Per project: **Me**, **People** or **Everyone**. Me is the default for a tracker |
| PL9 | A ticket the setting leaves out | Foundry reads it and does nothing else to it: no claim, no comment, no state, whoever pressed Ready. One that is reassigned out of the setting while claimed is given up, and that release is the last write |
| PL10 | Who is assigned under Everyone | An assigned person stays. With nobody assigned, the claim assigns the connected person |
| PL11 | Who trusts whom in a tracker | The tracker says which of its people may press Ready on a ticket. Connecting it is the act of trust, so Foundry keeps no second list. GitHub keeps `factory.instructors` |
| PL12 | What a key looks like | An optional prefix and a number: `ISS-123`. A GitHub issue has no prefix |
| PL13 | Who counts attempts on a ticket | The tracker. Two Foundries share no ledger, so only it can keep their runs and branches apart |
| PL14 | One repo, two kinds of issue | Never. A repo's factory takes its issues from GitHub or from one tracker |
| PL15 | Are the Director, the Council and Vims plugins | Yes, built in (Tom, 2026-12-31). "Built-in plugins" says what that changes in Settings, and [plugin-architecture.md](plugin-architecture.md) what it changes in their code |

## Built-in plugins

| Plugin | What it does | Where it is turned on and off | Its rules |
|---|---|---|---|
| Director | Helps a stopped run, at Recover | **Run the Director**, for the fleet | [director.md](director.md) |
| Council, with Council Review Gate | Council answers questions. Council Review Gate reviews at Review | Council: its own page. Council Review Gate: its place in a project's list of reviewers | [council.md](council.md), and [council-decisions.md](council-decisions.md) |
| Vims | Extra machines for Build | **Overflow to Vims**, for each project | [P2f-overflow.md](P2f-overflow.md) |

- Each is listed on the Plugins page as built in, which links to its settings page. In the menu it has an entry of its own, not one under Plugins (see [Settings](#settings)). It has no version of its own and cannot be installed or removed.
- Their code moves behind a boundary for each, as [plugin-architecture.md](plugin-architecture.md) has it, which also makes plugins of Council Review Gate and Roadmap. Nothing else about them changes: not their switches, their stored settings, their secrets or what they may do. The limits on scripts, checks and trackers are for added plugins. The Director still answers, Council Review Gate may still be the reviewer that decides, and Vims still builds.
- **The council in a project's list of reviewers is Council Review Gate,** wherever this spec says that the council reviews, advises or decides, and in `council` as a reviewer's name. Council itself is in no list. The Plugins page has one row for the two, named Council, until [plugin-architecture.md](plugin-architecture.md)'s issue H gives each its own.
- They share no interface with each other or with added plugins (PL1). Being built in is a fixed list in the web, not a setting or a wire type: these three with #2800, and then the one table of [plugin-architecture.md](plugin-architecture.md), "A page of Foundry's own".
- Review Gate, the merge queue and the Release Manager are not plugins.

## Events

Foundry gives these events to scripts. [plugin-architecture.md](plugin-architecture.md) says how one is run, tried again and turned on.

| Event | When |
|---|---|
| `run.claimed` | An issue was taken |
| `run.needs_info` | The run stopped with questions |
| `run.stuck` | The run stopped for a person, with its code |
| `run.ended` | The run ended without a merge |
| `build.started` | A build session started |
| `build.pull_request` | The run's pull request was opened |
| `gate.passed` | The gate passed on a head |
| `gate.failed` | The gate failed on a head |
| `review.passed` | The Review stage passed on a head |
| `review.findings` | The Review stage sent a head back |
| `pull_request.ready` | The pull request reached Ready for merge |
| `pull_request.merged` | The pull request merged |

These twelve are a promise. The ledger's own steps are not: there are far more, they change often, and they are never sent. One table in the code maps a ledger event to its public event, and a test fails when a public event has no ledger event behind it.

```json
{
  "contract": 1,
  "id": "<the key of the event's ledger line>",
  "event": "gate.failed",
  "seq": 14,
  "at": "<RFC 3339>",
  "project": "<name>",
  "repo": "<owner>/<repo>",
  "issue": "ISS-123",
  "run": "<run id>",
  "head": "<sha>",
  "pull_request": "<url>",
  "code": "<a fixed code, for run.stuck>",
  "link": "<the run's page in Foundry>"
}
```

- **No text that a session, an issue or a person wrote is sent.** This is the webhook's rule ([unattended-work.md](unattended-work.md), "The webhook"). A script that wants the words follows the link or asks GitHub. `head`, `pull_request` and `code` are left out when there is none.
- `id` never changes, and no two events have the same one. An event can arrive twice, or late, so a script keys on `id`.
- `seq` is the event's place in its run when it is sent. It moves when an older coordinator's lines sync late, so it names no event. `at` is for people to read and orders nothing.
- The notification webhook is unchanged. It tells a person what needs them, and an event tells a program what happened.

## Checks

### The package

A folder with a `plugin.json` at its root:

```json
{
  "name": "acme-security",
  "version": "1.2.0",
  "contract": 1,
  "stage": "review",
  "run": ["./check"],
  "minutes": 10,
  "network": true,
  "secrets": ["ACME_KEY"]
}
```

`foundryd plugin add <folder>` checks the file, shows the name, the command, the network use and the secrets it asks for, and copies the folder to `$FOUNDRY_HOME/plugins/<name>/<digest>/`. The digest covers every file and its mode. A link that leaves the folder is refused. `foundryd plugin list` and `foundryd plugin remove <name>` do the rest. A machine reports the checks it holds in `MachineHeld`, and a check is run on any machine that holds it at the digest the project lists and is under its limits. When none does, its place says which machines lack it, and the run goes on.

A new version is a new `plugin add` on each machine and then a change of digest in the project. Both are a person's.

### A run of a check

The worker starts the command with an argument list, never through a shell, in the check's own folder. One JSON object is on its standard input:

```json
{
  "contract": 1,
  "stage": "review",
  "repo": "<owner>/<repo>",
  "issue": { "key": "ISS-123", "title": "…", "body": "…" },
  "pull_request": { "number": 57, "title": "…", "body": "…" },
  "base": "<sha>",
  "head": "<sha>",
  "checkout": "<path>",
  "diff": "<path>",
  "earlier": [ { "from": "council", "id": "c2", "text": "…" } ]
}
```

It answers with one JSON object on its standard output and exits 0:

```json
{
  "contract": 1,
  "head": "<sha>",
  "result": "findings",
  "findings": [
    { "id": "sql-injection:src/db.rs", "path": "src/db.rs", "line": 41,
      "title": "…", "fix": "…" }
  ]
}
```

- `result` is `pass` or `findings`. `pass` has no findings and `findings` has at least one.
- An `id` is the check's own, and the same finding keeps it from one head to the next, so the page can show what is new.
- At most 50 findings and 1 MiB of output.
- Any other exit, a wrong `head`, an answer that does not parse, or no answer within `minutes` is a could-not-run. `minutes` is at most 30. A file with no `network` means `false`.

### What a check can reach

A check runs on Linux in `bwrap`, with a list of what it may see and nothing else:

- its own folder, a checkout and a diff, all read-only. The checkout is a copy taken as the council review takes its own (`crates/foundryd/src/api/council_review.rs`), with no repo hooks and no settings of the pull request;
- the system's programs and libraries, read-only;
- an empty `HOME` and temporary folder, removed after;
- the secrets it named, in its environment. A secret is held as `plugin:<name>:<SECRET>` on the machine. One that is missing is a could-not-run that names it.

It cannot see the user's home, `$FOUNDRY_HOME`, a GitHub token, a gateway key or a model key. It always runs in a network namespace of its own, which has no way out. With `network: true` it is given `HTTP_PROXY` and `HTTPS_PROXY`, carried over a Unix socket to a proxy in the daemon. The proxy looks at the address it is about to connect to and refuses this machine, private addresses and Tailscale's, so a check cannot call Foundry. Nothing but HTTP and HTTPS gets out. A machine that cannot start this sandbox runs no checks.

`plugin add` and Settings say in these words what a person agrees to: "This check is given the code, the issue's text and the secrets you set for it. What it finds is posted on the pull request, and it can put any of these there." With `network: true` it adds "It can also send them to anyone." A secret's exact value is hidden in its findings and its logs, as Foundry's own are, which stops a slip and not a check that means to.

### What Foundry does with an answer

- Foundry keeps one comment on the pull request for all its checks, as the round's poster ([P2b-review-stage.md](P2b-review-stage.md), R9), and edits it as each one ends: the check's name and version, the head, and its findings. The text is marked as a plugin's.
- The run's page shows the same, and how long each took.
- The build session is not given them. A person who agrees with one says so on the pull request, and that starts a feedback round as any instructor's comment does. So a check's words never reach a session as an instruction. The comment carries a marker, and nothing that reads instructions, settles or commands reads a comment with it, even when the login that posted it is an instructor's.
- A could-not-run is not tried again on that head. It spends nothing.

## The build workflow

`ProjectFactory` gains `builder`, the name of a skill. Empty means `factory-build`.

- The skill comes from the machine's skills hub ([machine-skills.md](machine-skills.md)). Foundry delivers nothing. `MachineHeld.hub` already names every skill a machine holds, and placement asks it for the project's. `skill` stays the flag for `factory-build`, which older machines read.
- It is set in Settings → Projects, beside the project's Model and Effort.
- The launch message starts with `/<builder>` in place of `/factory-build`, with the same arguments and the same brief file.
- A build workflow has to end its turn as `factory-build` does: a pull request with its head commit, questions, or stuck with a reason (P2, "A run"). The guide gains a page that states this contract. A turn that ends any other way is handled as today.
- A project's `builder` can be saved only when every machine that can coordinate speaks `BUILDER_SINCE`.
- The gate session's rules, the sandbox and the session's permissions are Foundry's and are the same for every build workflow.

A build session already sees every skill in the hub, so a tool the build should be able to use, and not a different way of building, is a skill and needs nothing from this spec.

## Trackers

### Issues and code come apart

`crates/foundryd/src/factory/github/mod.rs` has two traits: `IssueHost` for issues, their approval, state, comments and blockers, and `CodeHost` for branches, pull requests, checks and merging. GitHub implements both. The split changed no behaviour.

A project then has a code host, always GitHub, and an issue host, GitHub unless a person connects a tracker.

### Keys

`RunId` holds a repo, an issue's key and an attempt. The key is an `IssueKey`: an optional prefix, `[A-Z][A-Z0-9]{0,9}`, and a number ([ADR 0202](../adr/0202-an-issue-is-named-by-a-key-that-can-carry-a-prefix.md)). A key with no prefix is written as a bare number, so every run id on disk, every record and every GitHub project's branch names stay byte for byte as they were. A key with one is `ISS-123`, and its branches are `fac/ISS-123-1`.

`TRACKERS_SINCE` covers only the stored connection: a build that speaks it may still be unable to read a prefixed key. `ISSUE_KEYS_SINCE`, a later constant, says a build reads one. So a tracker can be connected only when every machine of the fleet speaks `ISSUE_KEYS_SINCE`, and Settings names the ones that do not. From then on the fleet links to no machine below `ISSUE_KEYS_SINCE`, as it refuses one below the floor today ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)), and an attention item names it. Run records are an old kind, so one with a prefixed key would otherwise stop the sync of every factory record on that link. The floor holds while the fleet keeps any such record.

The attempt in a run id comes from the tracker (PL13), so a ticket that one Foundry gave up and another took never has the same branch twice.

### The contract

The tracker serves these under the address a person gives, with `Authorization: Bearer <token>`. The address is `https`. The token is held as `tracker:<project>` on each machine that can coordinate, and the tracker knows the connected person from it.

Connecting makes a connection id in Foundry, a UUID kept in the project's settings with the connected person's id. Every call carries it. A machine whose token belongs to anyone else does not act for the project and says so, so a move of the coordinator never changes who Me is.

| Call | What it does |
|---|---|
| `GET /` | The contract version, the tracker's name, and the connected person's id and name |
| `GET /scopes` | What a project can be tied to, such as a board or a roadmap, each with an id, a name and its key prefix |
| `GET /people?scope=` | The people a ticket can be assigned to |
| `PUT /connection` | Tells the tracker the scope and whose tickets this Foundry takes. Sent when either changes, and again each day |
| `DELETE /connection` | This Foundry has gone. The tracker also stops counting one it has not heard from for 7 days when it decides on notices. Its claims stay until a person releases them |
| `GET /issues?scope=&ready=true` | The ready tickets, in the tracker's own order |
| `GET /issues?scope=&claimed=true` | The tickets this connection has claimed, so a claim whose answer was lost is found again |
| `GET /issues/{key}` | One ticket, whole |
| `POST /issues/{key}/claim` | Takes the ticket, or is refused |
| `POST /issues/{key}/release` | Gives it back |
| `POST /issues/{key}/state` | Reports where the run is |
| `POST /issues/{key}/comments` | Posts a comment |
| `PUT /issues/{key}/comments/{id}` | Edits a comment Foundry posted |

A ticket:

```json
{
  "key": "ISS-123",
  "url": "https://…",
  "title": "…",
  "body": "<Markdown, with the acceptance criteria>",
  "revision": "<changes when the title or the body changes>",
  "assignee": { "id": "…", "name": "Sam" },
  "ready": { "id": "<new for each press>", "by": { "id": "…", "name": "Sam" }, "revision": "…" },
  "claim": { "id": "…", "connection": "<uuid>", "attempt": 2, "title": "…", "body": "<as claimed>" },
  "closed": false,
  "blocked_by": [ { "key": "ISS-41", "closed": false, "assignee": { "id": "…", "name": "Sam" } } ],
  "comments": [ { "id": "…", "by": { "id": "…", "name": "Sam" }, "instructs": true, "body": "…" } ]
}
```

`ready` and `claim` are `null` when there is none.

What a tracker promises:

1. **Ready is a person's.** Only a signed-in person sets it, and no API token can, this one included. It names who and which revision, and each press has a new id.
2. **Ready is for one text and one person.** An edit of the title or the body clears it, and so does a change of the assigned person. It cannot be set while the ticket is claimed, so a press made before a run got stuck never starts the next one.
3. **A claim is one step.** It is sent with the Ready id, the revision and the assigned person that Foundry read, or nobody. The tracker takes it only when all three are still so, nothing it waits for is open, it is open itself, and no one has claimed it. Otherwise it answers `409` and changes nothing. Of two claims, one is taken.
4. **A claim uses up its Ready**, gives the ticket's next attempt number, keeps the title and the body as they were claimed for as long as the claim stands, and under Everyone assigns the connected person when nobody was. All of it happens or none does.
5. **A write names its claim and the assigned person** that Foundry last read. The tracker refuses it once that claim has ended, and answers `409` when the ticket has changed hands. Only `release` needs no assigned person. A `409` makes Foundry read the ticket again and judge it by the setting before it writes.
6. **`instructs` is true** only for a comment that a signed-in person wrote and who could press Ready on that ticket when they wrote it. A comment made with a token never has it.
7. **A call can be repeated.** Every write carries an idempotency key, and the same key gives the same answer. The answer to a repeated claim says what was done, not that the claim still stands: the ticket says that.

A call has 30 seconds. `401` raises an attention item that names the tracker. `429` and `5xx` are tried on a later pass. Everything read from a tracker is bounded in size and is data, as an issue's text is today.

### Whose tickets a Foundry takes

A project on a tracker has **Take tickets from**:

| Choice | Takes | After the claim, assigned to |
|---|---|---|
| **Me** (default) | Tickets assigned to the connected person | The same person |
| **People** | Tickets assigned to one of the people chosen | The same person |
| **Everyone** | Every ready ticket, assigned or not | The same person, or the connected person when nobody was |

- Foundry never replaces an assigned person.
- If Foundry gives a ticket back before it has reported `building`, the tracker clears the assignment the claim made, unless a person has changed it since.
- A ticket the choice leaves out is not touched (PL9). Foundry judges this itself on the ticket it just read, and does not rely on the tracker's list.
- A person can be assigned with no sign-in to the tracker. Their tickets are taken under People or Everyone.
- A ticket that changes hands before its claim loses its Ready, so a click by one person never spends another's accounts.
- A ticket that changes hands after its claim stays claimed when the setting takes the new person too. The run goes on, and its questions go to them.
- When the setting does not take the new person, or nobody is assigned any more and the setting is not Everyone, Foundry stops the run, releases the claim and leaves the pull request open for them. The same holds when a person narrows the setting.

### A ticket's run

1. A pass reads the ready tickets and the ones this connection has claimed. One is taken when it is ready at its revision, the setting takes it, nothing it waits for is open, and placement has room. The order is the tracker's.
2. The claim is sent. The run id is made from the attempt in the answer, and written to the ledger. A coordinator that finds a claim of its own connection with no run in the ledger, because the one before it stopped in between, carries on from that claim, with the text the claim kept.
3. The brief carries the ticket's text at the claimed revision and its `instructs` comments. The build, the receipt and the reviewers read them from there. The `factory-build` skill reads its issue with `gh` today, so it changes to take the text from the brief when it is there.
4. The run goes as any other. `state` is sent on each change: `building`, `needs_info`, `stuck`, `in_review` with the pull request's address, `done`. The tracker shows them as it likes, in its own columns.
5. Questions, the status comment and the stuck comment go to the ticket. The gate's and the reviewers' comments go to the pull request, where `factory.instructors` says whose words count, as today.
6. `needs_info` keeps the claim. A new `instructs` comment answers it and resumes the run.
7. `stuck` sends its state and its comment and then releases the claim. Trying again takes a person's new press of Ready. The board's **Retry** opens the ticket. The Director drafts no answer and no retry for a ticket in this version, since neither can press Ready or write a comment that instructs.
8. An edit of the ticket after the claim does not reach the session. What changes the work is a comment that instructs.
9. The pull request's body names the key and links to the ticket. It has no `Closes`, which GitHub would not understand. When the pull request merges, whoever merged it, the coordinator sends `done`, and the tracker closes the ticket. A run that no longer holds its claim sends nothing: when a person merges a pull request that was left open by a stuck run, a person closes the ticket too.
10. A ticket that closes while its run is going ends the run, as a closed issue does.

**The issue in the brief.** The launch line is `/<build skill> <owner>/<repo>#ISS-123 <path>`, the form a GitHub issue has, with the key in place of the number. The brief at the path, on a first launch, a run started again and a feedback round, ends with this section ([ADR 0205](../adr/0205-after-the-claim-a-runs-text-comes-from-its-issue-host.md)). The build skill copies this form. A GitHub issue's brief has no such section.

`````text
## The issue

Key: ISS-123
Address: https://tracker.example.com/ISS-123
Title: The ticket's title, on one line

This issue is not on GitHub. The pull request names the key ISS-123 and the address above, and has no `Closes` line. The body and the comments below are the issue's own text, each in a fence.

### Body

```text
The ticket's body.
```

### Comment by Sam

```text
A comment that instructs. There is one such heading for each, oldest first.
```
`````

- A fence is three backticks, or one more than the longest run of backticks in its text. It ends at the first line that is only that many backticks. Nothing inside it is a heading of the brief.
- The section is always the last of the brief. With no comment that instructs, it ends after the body.
- When the brief is too long for its message, the comments get the room the whole body leaves, or half of the section's room when that is more. The newest are kept first, and older ones that do not fit are left out. The body is then cut to what remains. A line in square brackets, outside the fence, says what was cut and to read the rest at the address. Before the kept comments it is `[The factory left out 2 older comments that instruct, to fit its message. Read the issue at the address above.]`

**Owning the claim.** A claim has no expiry: one that ran out while its Foundry was offline would let two build the same ticket. A person who may press Ready can release it in the tracker. Foundry reads the ticket on each pass, and again right before it starts a session, a gate or a review, and before it merges. A claim that is gone or is another's ends the run. When the tracker does not answer, none of these starts until it does, and after 15 minutes an attention item says so. A release in the moment between the last read and GitHub's merge can still see that merge land: Foundry starts nothing more once it has read that the claim is gone. A session that is still running for a lost claim pushes only to its own attempt's branch, which no other run uses, and Foundry never merges it.

### A ticket that is left alone and holds up others

Foundry may be ready to build `ISS-52`, which waits for `ISS-41`, which is Sam's, and Sam is not one of the people chosen.

- Foundry shows `ISS-52` as Waiting on `ISS-41`, with Sam's name, and goes on with other work. It writes nothing to either ticket.
- The tracker sends the notices. It knows the blockers and the people, and `PUT /connection` told it whose tickets each Foundry takes. So it can tell a blocker a Foundry will build from one a person has to.
- When `ISS-41` closes, `ISS-52` is taken on the next pass.
- When every ready ticket of a project is waiting in this way, Foundry raises one attention item, "Every ready ticket is waiting on someone", which names them. It clears when one can be taken.

### More than one Foundry

The factory's lease is one ref in the project's repo, `refs/factory/lease`, and its holder is the only machine that acts there. A second person's Foundry on the same repo would see it held and never act, so Me could not split a team's work.

A project on a tracker has its lease at `refs/factory/leases/<connection id>`, from its first day. The id is Foundry's own UUID, so every machine of one fleet uses the same ref. Each Foundry has a lease among its own machines, and the tracker's claim keeps two Foundries off one ticket.

- Each acts only on the pull requests of its own runs. Its gate, reviews, merge queue and clean-up of branches start from its own ledger.
- Two merge queues on one repo can both merge. GitHub refuses one that conflicts, and that run gets its Resolve conflicts round. A queue already merges a passed head without testing the combination ([ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md)), so a second queue adds no new kind of risk.
- A GitHub project keeps `refs/factory/lease`, since a label is no exclusive claim.
- **One kind of issue for a repo** (PL14) is kept by one ref, `refs/factory/issues`. Connecting a tracker creates it, with the tracker's address and scope, in a push that succeeds only when it is not there. One that is there and says the same is joined, and one that says another tracker is refused. The project then starts once `refs/factory/lease` is gone or has gone a full take-over time with no renewal. A GitHub project looks for the ref each time it takes or renews its lease, in the same read, and stops when it is there. A project on a tracker looks the same way and stops when it is gone or says something else.
- Disconnecting leaves `refs/factory/issues` in place. A person who moves the repo back to GitHub issues removes it in Settings, which refuses while any lease under `refs/factory/leases/` is fresh. A GitHub project then starts only once each of those has gone a full take-over time with no renewal, so one that was joining at that moment has seen the ref go and stopped.
- A Foundry from before this change does not look for that ref. Moving a repo to a tracker therefore means turning its factory off in every Foundry that has it, and the page says so.
- A repo whose rules allow a push to `refs/factory/lease` needs the same for `refs/factory/leases/*` and `refs/factory/issues`. A push that is refused shows as it does today.
- A project's issue host changes only while its factory is off and its runs have ended.

## tc-roadmap, the first tracker

tc-roadmap serves the contract itself, so there is no connector to run or host. What it builds is specified in its own repo. Foundry needs this of it:

| Needed | Detail |
|---|---|
| A ticket is what is built | Not an epic or a phase. A ticket has acceptance criteria and is small enough for one pull request |
| **Ready to build** on a ticket | Only a person can press it: the assigned person, or a roadmap admin. With nobody assigned, only an admin. Pressing it marks the ticket and starts nothing: a Foundry decides to take it |
| A warning on Ready | When no connected Foundry takes that person's tickets, it says "No connected Foundry takes Sam's tickets" |
| A claim of its own on the ticket | Beside the assigned person, never in their place. It shows as "Sam, via Foundry", with a control to release it |
| Assignment on a claim | Under Everyone, with nobody assigned, the claim sets the connected person as the ticket's resource. No separate Foundry resource is made, so an agent never appears among people or in capacity |
| Places for `needs_info` and `stuck` | Shown on the ticket, whatever its column |
| Comments | From people and from Foundry, on the ticket |
| Blockers between tickets | One ticket can wait for another |
| A roadmap as the scope | A Foundry project is tied to one roadmap, which stands for one repo |
| A token of its own kind | It can read, claim, comment and report state. It cannot press Ready, assign anyone but the connected person on a claim, or change a plan |

### The notices it sends

| Who | What | When |
|---|---|---|
| The person assigned the blocking ticket | "ISS-41 is holding up ISS-52" | When a ready ticket starts waiting on it |
| The person assigned the waiting ticket | "ISS-52 is waiting on Sam's ISS-41" | At the same time |
| A roadmap admin | "ISS-52 has been blocked for 24 hours" | Still blocked after 24 hours, the default, which a roadmap admin can change |

- A notice is sent only for a ready ticket whose blocker no connected Foundry will build: nobody has claimed it, and it is not both ready and taken by one.
- One person gets one notice for a blocking ticket, which lists everything it holds up. It is sent once for each time the block starts, and clears when the block ends.
- A blocking ticket with nobody assigned goes to a roadmap admin at once.

## Checked against other trackers

| The contract needs | Linear | Jira |
|---|---|---|
| A key with a prefix and a number | Yes | Yes |
| An assignee | Yes, one | Yes, one |
| Blockers | Yes | Yes, as an issue link |
| Who marked it ready | From the issue's history | From the changelog |
| Ready that no token can set | No: an API key acts as its person | No: the same |
| A key prefix for each scope | Yes, by team | Yes, by project |
| An exclusive claim | No compare-and-set | No compare-and-set |

Neither serves this contract, so each needs a small service between it and Foundry. That service keeps the claims and Ready itself, which gives it the two promises the tracker lacks. This is the reason the contract asks for them in plain words and not for a tracker's own feature. These rows are from general knowledge of both products and are checked against their documents before either is built.

## Fits with the council spec

[council-decisions.md](council-decisions.md) was written at the same time. The two share the Review stage and agree on this:

- One list of reviewers for a project, each `advises` or `decides`, with Review Gate and Council as the first two, and never two that decide.
- The council is a built-in plugin (PL15): its seats are Foundry sessions, and it uses none of the contracts for added plugins. It returns the result this spec defines.
- This spec moves the choice of reviewers to Settings. Until its issue E is built, CD5 of that spec stands: the file's key wins. After it, the council's state on its page and its entry in the list are one value, shown in two places.
- CD6's rule, that the council may decide only after it has advised, holds for its entry in the list.
- Asking the council a question belongs to no stage.

This spec adds one thing that one does not have: checks from outside, which only advise.

## Settings

- **The menu** is grouped by what a person comes to do. No entry is indented under Plugins: Director and Council are entries under Intelligence, and Vims is one beside Plugins. Review Gates shows once one of its pages is built.

  | Group | Entries, in order |
  |---|---|
  | Operations | Factory, Projects, Schedules, Machines |
  | Intelligence | AI accounts, Skills, Director, Council |
  | Review Gates | Review Gate, Council Review Gate |
  | Integrations | Credentials, Plugins, Vims, then each script |
  | Personal | This browser, Labs |

  The pages keep their addresses, so a saved link still opens. `/settings/integrations`, which listed only Vims, opens the Plugins page.
- **Integrations → Plugins** lists the built-in plugins first, then checks, scripts and trackers. A built-in plugin shows whether it is on and the projects that use it, and opens its page. A script has its version, its projects and its state, and opens its page. A check has its version, its digest and the machines that hold it. A tracker has the connected person and the projects tied to it.
- **Projects → a project → Workflow** shows the stages in order:

```
Intake    Approval, triage
Build     factory-build                      Change
Gate      5 commands from .dw/config.yml
Review    Review Gate        decides
          Council            advises         ↑ ↓  Remove
          acme-security      advises         ↑ ↓  Remove
          Add a reviewer
Land      Merge queue: automatic
Recover   Director
Issues    tc-roadmap · Platform roadmap      Change
          Take tickets from: Me · People · Everyone
```

A row that is set elsewhere links there, Build included. Changes go through the review bar, as every setting does. The words in this section are the ones the page uses.

## The screens

Designed in `~/Documents/foundry-board.pen` and exported to [plugins/](plugins/) as a PNG and as pen.dev's `html-css`, named `<name>-light` and `<name>-dark`. The HTML holds the layer names as `data-pencil-name`.

| Name | Frame | Shows |
|---|---|---|
| `plugins` | `Settings · Plugins` | the built-in plugins, checks, listeners and trackers. A Scripts section takes the place of its Listeners section |
| `workflow` | `Settings · os-people-hub · Workflow` | a project's stages, reviewers and issues |
| `add-reviewer` | `Workflow · Add a reviewer` | the dialog |
| `connect-tracker` | `Workflow · Connect a tracker` | the dialog |
| `waiting` | `Flow · Waiting on people` | tickets that wait for someone, and the attention item |
| `check-findings` | `Flow · Issue workspace · Check findings` | a check's findings |
| `mobile-plugins`, `mobile-workflow` | `Mobile · Plugins`, `Mobile · os-people-hub · Workflow` | the same pages on a phone |

Where this spec and a frame disagree on looks, the frame wins. Where they disagree on behaviour, this spec wins. Names, versions and counts in the frames are samples.

- The drawn menu is not the app's. The groups and entries under [Settings](#settings) are: where a frame puts Director, Council and Vims under Plugins, that table wins.
- `check-findings` is drawn as a page of its own. The app shows a run in a peek, so its content goes there.
- Not drawn: a script's page and the Scripts section, which [plugin-architecture.md](plugin-architecture.md) has drawn before their issues are filed, and the confirmations for disconnecting a tracker and for going back to GitHub Issues.

## Protocol and mixed builds

- `CHECKS_SINCE`, `REVIEWERS_SINCE`, `BUILDER_SINCE` and `TRACKERS_SINCE`, each set as the build guide says. A setting is refused while the acting coordinator is older than its constant. `SCRIPTS_SINCE` is in [plugin-architecture.md](plugin-architecture.md).
- `ISSUE_KEYS_SINCE`, set the same way. `TRACKERS_SINCE` says a build keeps a stored connection. `ISSUE_KEYS_SINCE` says it reads a prefixed key, and it is the one that connecting a tracker and the link floor ask for.
- A list of reviewers and a builder can be saved only when the machines named in their sections speak the constant. A tracker can be connected only when every machine speaks `ISSUE_KEYS_SINCE`.
- **A machine that is older later.** One can join, or go back to an old build, after the setting is saved. An old coordinator would then review as the file says, build with `factory-build`, or act without the tracker's lease. So a project with a saved list, a builder or a tracker is written so that a build that does not know the setting reads its factory as off. That project then waits until a newer machine coordinates, and does nothing wrong. The change that adds the first of the three proves it against the oldest build a link accepts.
- A save by an older machine keeps the settings it does not know, as the merge of shared settings does today ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)).
- A machine older than `CHECKS_SINCE` is given no check to run. One older than `BUILDER_SINCE` takes no build of a project whose builder is set.
- Scripts, checks and trackers are fleet settings. Secrets do not sync, as today, and Settings says which machine lacks one.

## Changes to other documents

- `AGENTS.md`: "One binary per machine" gains checks as an exception, beside review-gate. The token invariant gains "no check or tracker gets a GitHub token". What it says of scripts is in [plugin-architecture.md](plugin-architecture.md). A row is added to the area table.
- [P2-factory.md](P2-factory.md): the Scope line "Linear: P4" points here. F5 and F13 say what they hold for a project on a tracker. The lease section names the second form of the ref.
- [P2b-review-stage.md](P2b-review-stage.md) and [council.md](council.md): the reviewer comes from the project's list, checks may advise beside it, and `review` and `review_gate` are read only until a list is saved.
- [director.md](director.md), [P2c-vims-host.md](P2c-vims-host.md) and [P1-core.md](P1-core.md) change with this spec: the first two say that the Director and Vims are built-in plugins, and the third no longer says that Foundry never has plugins. [council-decisions.md](council-decisions.md) says it of the council.
- [ADR 0113](../adr/0113-the-factory-lease.md): `REF` depends on the project's issue host.
- `docs/guide/`: a page for each contract, with a working example of a script and of a check.

## Risks

- **A promise is hard to take back.** Each contract has a version in every message. A field may be added in a version and none is removed or changes meaning. Foundry speaks one version at a time until a second is needed.
- **A check is someone else's code on a machine that holds secrets.** The sandbox, the cleared environment and the pinned digest limit it, and issue D proves them with a check that tries to get out. A person who installs one still trusts it with what it is given.
- **A ticket's text can be private and the repo public.** A build writes from the ticket, and its pull request and commits are as public as the repo. The page says so when a tracker is connected to a project whose repo is public.
- **An adviser may be ignored.** Its findings stop nothing, and with the merge queue on automatic a pull request can merge before it ends. That is what advising means here. If a check proves worth blocking on, PL4 says how it would.
- **The tracker decides who may start work.** A tracker that is broken into can start builds with any text. The builds still pass the gate and the review, and with the merge queue on automatic they merge. A project whose tracker is less trusted than its repo should keep the queue on press. Settings says this when a tracker is connected to a project whose queue is automatic.
- **Checks take a machine's time.** They run one at a time for a run, up to `minutes` each, and never hold up the run.
- **The contract is shaped by one tracker.** The table above is the guard, and Linear or Jira is the test.
- **Two Foundries on one repo is new.** The suite in Testing runs two fleets against one repo before the first ticket is built for real.

## Cut

Each part ships by itself and is useful without the next. The file splits already filed (#2715, #2703, #2690, #2708) land first, since several issues below edit the same files.

| Part | Issue | On GitHub | What |
|---|---|---|---|
| 1. Events | A | #2801 | The twelve events from the ledger, with the map and its test |
|  | B | #2802 | Replaced by scripts, [plugin-architecture.md](plugin-architecture.md) |
|  |  | #2803 | Replaced, as #2802 is |
| 2. Checks at Review | C | #2804 | The package, `foundryd plugin` and `MachineHeld` |
|  | D | #2805 | Running a check in its sandbox, with the escape tests |
|  | E | #2806 | The list of reviewers and the result, read from the file until one is saved. Also what [council-decisions.md](council-decisions.md) asks of a saved list (its CD5 and CD6, and "Fits with the plugins spec"), with its tests. After issue 5 of that spec (#2788) |
|  |  | #2807 | Checks in the list: placement, running them in order, their comment and the peek |
|  | F | #2808 | Projects → Workflow, which shows the stages and links to their settings |
|  |  | #2809 | Editing the reviewers there, the Checks section of the Plugins page, and the guide with an example check |
| 3. Trackers | G | #2811 | `IssueHost` and `CodeHost`, with no change in behaviour |
|  | H | #2812 | `IssueKey` in `RunId`, with every old id unchanged |
|  | I | #2813 | The contract's client, its fake tracker and `foundryd tracker check` |
|  | J | #2814 | A lease for each connection, and `refs/factory/issues` |
|  |  | #2815 | The stored connection, and the rule for whose tickets |
|  |  | #2818 | Claims, states and comments, from Ready to the merge, not yet reachable |
|  |  | #2819 | Owning the claim, two Foundries, and connecting a project |
|  | K | #2816 | The brief carries the ticket, and the receipt, review-gate and the council read it from there |
|  |  | #2817 | `factory-build` reads its issue from the brief. Done by a person, outside this repo |
|  | L | #2820 | Take tickets from, waiting tickets, and the pages |
| 4. Build workflow | M | #2810 | `builder`, its setting, and the guide page |
| 5. Built-in plugins | N | #2800 | The Plugins page, with Director, Council and Vims as built in, and the menu's groups, on the phone too |

Parts 1, 2, 4 and 5 do not depend on each other. N adds the Plugins page, and the sections of parts 1 to 3 join it. Part 3 does not depend on them. tc-roadmap can build its side against the fake tracker's tests once I has merged. review-gate stays as it is: it gives the common result at its end, and moving it onto the check contract would change who posts its comments and how its findings are settled for no gain to a user.

## Testing

- Every contract has a fake: a script that does what it is told to, a check that answers what it is told to, and a tracker in memory. No test calls a real one.
- The tracker's promises are one suite that runs against any address, `foundryd tracker check <address>`. The fake passes it in CI, and tc-roadmap runs it in its own. It covers a reassignment followed by a new Ready between the read and the claim, a claim whose answer was lost and is found again with an empty ledger, Ready pressed while the ticket is claimed, a release while a run is going, a write after the ticket changed hands, the claimed text after an edit, and a second connection. It shows that its own token cannot press Ready. That no other token can is the tracker's word.
- Events: each public event once, from a recorded run; no issue title, body, question or finding text in any payload.
- Checks: a crash, a hang, too much output, a wrong head and a missing secret are each a could-not-run, and none holds up the run. An escape test for the network, the daemon's own port, the user's home, `$FOUNDRY_HOME`, the environment and a write to its own folder.
- Keys: every run id in the fixtures reads and writes unchanged.
- Fleet: a coordinator that takes over sends no event twice whose record reached it; a machine without a check is not given its gate; two fleets on one repo claim different tickets and never the same one.

## Acceptance criteria

1. A script on for `pull_request.merged` is given it, with no text from the issue, and once when no try failed and no other machine took over.
2. A script that never answers slows no run.
3. A check's findings are on the pull request and the run's page, and the run moves as it would without them.
4. A list with two reviewers that decide is refused, and so is one where a check decides.
5. A pull request that edits `.dw/config.yml`, or adds a `plugin.json`, changes nothing about its own reviewers. A project with no list saved is reviewed exactly as its file says today, or as CD5 of [council-decisions.md](council-decisions.md) has it.
6. A project with no added plugins behaves as before: the same steps in its ledger, the same comments and the same calls to GitHub.
7. Under Me, a ticket assigned to someone else is never written to, even when it is ready.
8. Under People, the same holds for everyone not chosen.
9. Under Everyone, a ticket assigned to Sam is built and stays Sam's, and one with nobody assigned is the connected person's after the claim.
10. A ticket whose text or assigned person changed after Foundry read it is not claimed, even when it was made ready again in between.
11. A ready ticket that waits on one Foundry leaves alone shows as Waiting with the blocker's key and person, and is claimed after the blocker closes.
12. A merged pull request closes its ticket while its run holds the claim, whoever merged it.
13. Two Foundries on one repo, both on Everyone, never hold a claim on the same ticket at once. A ticket that a person releases and another Foundry takes has a new branch, and the first Foundry starts nothing more for it and does not merge it.
14. A run never merges after Foundry has read that its claim is gone, and none merges while the tracker does not answer.
15. A ticket reassigned to someone the setting leaves out ends its run, and gets one last write, the release.
16. A run that ended stuck starts again only after a new press of Ready.
17. Settings → Plugins lists Director, Council and Vims as built in, and the menu has the groups and entries under [Settings](#settings), with nothing indented under Plugins, on a computer and on a phone. Their old addresses open the same pages, and their settings and what they do are as before.

## Open questions

None block the first two parts. For Tom, before part 3:

1. Ready may be pressed by the assigned person or a roadmap admin. This is the spec's choice, not yet confirmed.

Later, and only if someone asks: may a check be the one that decides? Tom's rule of one gate would then make it replace Review Gate or the council on that project.
