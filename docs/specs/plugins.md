# Plugins, stages and trackers

Product: Foundry. A person can add tools to the factory without changing Foundry: a service that hears what the factory does, a check that runs at a stage of a run, or a tracker other than GitHub that issues come from. tc-roadmap is the first such tracker.

Status: draft 2026-12-31, version 1. Written from Tom's decisions in chat on 2026-12-31, against `main` at `b1df93818`. See [docs/specs/README.md](README.md) for build status.

## Why

The factory has one way to do each thing, and each is compiled in.

- review-gate is a separate program that the factory already runs and reads a result from, yet its command, its result file and its name are written into the code. Nobody can add a second reviewer without a change to Foundry.
- Issues come from GitHub only. A team that plans its work in another tracker has to copy each issue to GitHub by hand.
- The one outside channel, the notification webhook, posts what needs a person. A tool that wants to know a pull request merged has nothing to listen to.

A general plugin system was put to a council of five models on 2026-12-31. All five said no to one plugin interface that the Director, the merge queue, Vims and the council would share: they are four different roles, and an interface wide enough for all of them would say nothing. All five named the case that would change the answer: other people want to extend one role, from outside, on their own release schedule. This spec is for that case. It opens three roles, each with a small contract of its own, and leaves the rest compiled in.

## Goal

A person who has never read Foundry's code can add a reviewer, a listener or a tracker from the guide alone.

Exit criterion:

- a listener written from the guide receives `run.merged` for a real pull request;
- a check written from the guide by someone who has not worked on Foundry runs on 10 pull requests, and its findings are on each;
- 10 tickets from tc-roadmap reach a merged pull request, with no issue on GitHub for any of them;
- in those 10, no ticket the setting leaves out was claimed, commented on or changed.

## Scope

In:

- The stages of a run and the order things run in, named once, for people and for plugins.
- Events, sent to services a person adds.
- The list of reviewers of a project, and the result every reviewer returns.
- Checks, which review beside the project's gate, and later at Intake.
- The build workflow as a choice per project.
- Trackers: the contract, whose tickets a Foundry takes, and what tc-roadmap has to offer to be the first.
- More than one Foundry on one repo, when its tracker gives exclusive claims.

Out:

- A plugin that merges, labels, posts to GitHub or holds a GitHub token. Foundry does every write.
- A check that blocks a pull request. One reviewer decides, and it is Review Gate or the council (PL4).
- Plugins for Land and Recover. The merge queue, the Release Manager and the Director stay compiled in until someone asks to replace one.
- The Gate stage. A project already names its own commands under `factory.gate`.
- The stages in another order, or a stage of a person's own.
- Workspace hosts as plugins. Vims stays behind the traits of [P2c-vims-host.md](P2c-vims-host.md).
- A code host other than GitHub.
- A marketplace, downloads by Foundry, and automatic updates of a plugin.
- Linear and Jira. The contract is checked on paper against both (see "Checked against other trackers") and neither is built here.
- Choosing whose issues are taken on a GitHub project. It takes every approved issue, as today.

## Terms

| Term | Meaning |
|---|---|
| Stage | One of the six fixed parts of a run: Intake, Build, Gate, Review, Land, Recover |
| Listener | A service that receives events. It cannot affect a run |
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
| Intake | May this issue be built | The approval rule, then triage | Checks (part 5) |
| Build | The pull request | The `factory-build` skill | Another build workflow in its place (part 4) |
| Gate | Does it work | The acceptance receipt, then the project's commands or CI | Nothing |
| Review | Should it ship | The project's reviewers: Review Gate, the council, both, or neither | Checks (part 2) |
| Land | When it merges | The merge queue, with the Release Manager's order | Nothing |
| Recover | What to do about a stop | The Director, or a person | Nothing |

Listeners hear events from every stage.

### The reviewers of a project

A project has an ordered list of reviewers. Each entry names a reviewer and says `decides` or `advises`.

1. **At most one decides.** It is Review Gate or the council. Tom, 2026-12-31, of the council's gate: "The initial role of the shadow council or the council review gate is to advise. Once we switch it on and replace the review gate skill that we currently use, then it becomes the only gate, the primary gate."
2. The one that decides runs first. Its answer moves the run at once, as today.
3. The ones that advise run after it, one at a time, in the order of the list. A person changes the order by moving them. The run never waits for them.
4. Each is given the findings of the ones that ran before it on this head, so a later one can leave out what is already said.
5. A new head starts the list again. An adviser that has not started on the old head is skipped, and one that is running is stopped.
6. A new reviewer starts as `advises`.

The council as an adviser keeps the timing its shadow review has today ([council.md](council.md), CN11). A list with nobody who decides has no review to pass, as `review: off` has today.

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
| PL1 | One plugin interface or several | Three contracts: listener, check, tracker. They share a name, a version and a place in Settings, and nothing else. There is no `Plugin` trait |
| PL2 | How Foundry reaches a plugin | A listener and a tracker are services that Foundry calls over HTTPS. A check is a program Foundry runs on the worker, since it needs the checkout. So checks are the only plugins that put someone else's code on a machine |
| PL3 | Which way calls go | Always outward from Foundry. The daemon binds only to Tailscale and localhost, so no plugin calls it. A tracker is polled |
| PL4 | What a check may do to a run | Advise. It never blocks, and its pass never stands in for the gate or for the reviewer that decides. Making a check the one that decides is left until someone wants it, and would replace the other, never join it |
| PL5 | Where a person chooses | In Settings, never in the repo. A pull request then cannot change what reviews it. The reviewers move there from `.dw/config.yml` |
| PL6 | What happens when one breaks | A listener: nothing, the run goes on. A check: its place says it could not run and why, and the run goes on. A tracker: no new claim, and work under way goes on |
| PL7 | Who installs a check | A person, on each machine, from a folder. Foundry downloads nothing. The project names the check and its digest, and a machine that holds another digest does not run it |
| PL8 | Whose tickets | Per project: **Me**, **People** or **Everyone**. Me is the default for a tracker |
| PL9 | A ticket the setting leaves out | Foundry reads it and does nothing else to it: no claim, no comment, no state, whoever pressed Ready |
| PL10 | Who is assigned under Everyone | An assigned person stays. With nobody assigned, the claim assigns the connected person |
| PL11 | Who trusts whom in a tracker | The tracker says which of its people may press Ready on a ticket. Connecting it is the act of trust, so Foundry keeps no second list. GitHub keeps `factory.instructors` |
| PL12 | What a key looks like | An optional prefix and a number: `ISS-123`. A GitHub issue has no prefix |

## Events

A listener is an HTTPS address, the events it wants, the projects it hears about, and a secret. The acting coordinator posts to it.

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
  "id": "<run id>:<seq>",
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

- **No text that a session, an issue or a person wrote is sent.** This is the webhook's rule ([unattended-work.md](unattended-work.md), "The webhook"). A listener that wants the words follows the link or asks GitHub.
- `seq` is the event's place in its run. It orders events of one run. `at` is for people to read and orders nothing.
- The body is signed: `X-Foundry-Signature: sha256=<HMAC of the body with the listener's secret>`.
- Delivery follows the webhook's rules: 10 seconds a post, at most five tries with the same waits, a synced record per try so a new coordinator carries on, and an attention item after three failures in a row. An event can arrive twice, or late, so a listener keys on `id`.
- Turning a listener on sends nothing from before that moment.
- The notification webhook is unchanged. It tells a person what needs them, and a listener tells a program what happened.

A listener's secret is held as `listener:<name>` through P3's secrets route, on each machine that can coordinate. Its address is held with it, since a chat address is itself a secret.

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
- Any other exit, a wrong `head`, an answer that does not parse, or no answer within `minutes` is a could-not-run. `minutes` is at most 30.

### What a check can reach

- A checkout and a diff of its own, taken as the council review takes its copy (`crates/foundryd/src/api/council_review.rs`), read-only, with no repo hooks and no settings of the pull request.
- A cleared environment with `PATH`, `HOME` in an empty folder that is removed after, and the secrets it named. A secret is held as `plugin:<name>:<SECRET>` on the machine, and one that is missing is a could-not-run that names it.
- No GitHub token, no gateway key, no model key and nothing under `$FOUNDRY_HOME` but its own folder.
- A sandbox: `bwrap` on Linux and `sandbox-exec` on macOS. With `network: false` it has no network. A machine that cannot start the sandbox does not run checks.

A check with `network: true` can send the code it is given anywhere. `plugin add` and Settings both say so in those words. Foundry does not claim to stop it: the person who installs a check decides whether to trust it.

### What Foundry does with an answer

- Foundry keeps one comment on the pull request for all its checks, as the round's poster ([P2b-review-stage.md](P2b-review-stage.md), R9), and edits it as each one ends: the check's name and version, the head, and its findings. The text is marked as a plugin's.
- The run's page shows the same, and how long each took.
- The build session is not given them. A person who agrees with one says so on the pull request, and that starts a feedback round as any instructor's comment does. So a check's words never reach a session as an instruction.
- A could-not-run is not tried again on that head. It spends nothing.

## The build workflow

`ProjectFactory` gains `builder`, the name of a skill. Empty means `factory-build`.

- The skill comes from the machine's skills hub ([machine-skills.md](machine-skills.md)). Foundry delivers nothing. `MachineHeld.skill` becomes the set of build skills a machine holds, and placement asks for the project's.
- The launch message starts with `/<builder>` in place of `/factory-build`, with the same arguments and the same brief file.
- A build workflow has to end its turn as `factory-build` does: a pull request with its head commit, questions, or stuck with a reason (P2, "A run"). The guide gains a page that states this contract. A turn that ends any other way is handled as today.
- The gate session's rules, the sandbox and the session's permissions are Foundry's and are the same for every build workflow.

A build session already sees every skill in the hub, so a tool the build should be able to use, and not a different way of building, is a skill and needs nothing from this spec.

## Trackers

### Issues and code come apart

`Tracker` in `crates/foundryd/src/factory/github/mod.rs` has 69 methods, and issues, pull requests, checks and merging are all in it. It becomes two traits: `IssueHost` for issues, their approval, state, comments and blockers, and `CodeHost` for branches, pull requests, checks and merging. GitHub implements both. No behaviour changes in that step.

A project then has a code host, always GitHub, and an issue host, GitHub unless a person connects a tracker.

### Keys

`RunId` holds a repo, an issue number and an attempt. Its number becomes an `IssueKey`: an optional prefix, `[A-Z][A-Z0-9]{0,9}`, and a number. A key with no prefix is written as today, so every run id on disk, every record and every GitHub project's branch names stay byte for byte the same. A key with one is `ISS-123`, and its branches are `fac/ISS-123-1`.

A build from before `TRACKERS_SINCE` cannot read a prefixed key. Records of such a run go only on links that speak it, and a project's tracker can be connected only when every machine that can coordinate or take its runs does. Settings names the ones that do not.

### The contract

The tracker serves these under the address a person gives, with `Authorization: Bearer <token>`. The address is `https`. The token is held as `tracker:<project>` on each machine that can coordinate, and the tracker knows the connected person from it.

| Call | What it does |
|---|---|
| `GET /` | The contract version, the tracker's name, its key prefix, this connection's id, and the connected person's id and name |
| `GET /scopes` | What a project can be tied to, such as a board or a roadmap, each with an id and a name |
| `GET /people?scope=` | The people a ticket can be assigned to |
| `PUT /connection` | Tells the tracker the scope and whose tickets this Foundry takes |
| `GET /issues?scope=&ready=true` | The ready tickets, in the tracker's own order |
| `GET /issues/{key}` | One ticket, whole |
| `GET /changes?scope=&after=` | The keys that changed since a cursor, and the next cursor |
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
  "ready": { "by": { "id": "…", "name": "Sam" }, "revision": "…" },
  "claim": null,
  "closed": false,
  "blocked_by": [ { "key": "ISS-41", "closed": false } ],
  "comments": [ { "id": "…", "by": { "id": "…", "name": "Sam" }, "instructs": true, "body": "…" } ]
}
```

What a tracker promises:

1. **Ready is a person's.** Only a signed-in person sets it, and no API token can, this one included. It names who and which revision.
2. **Ready holds for one revision.** Foundry builds a ticket only when `ready.revision` is its `revision`.
3. **A claim is exclusive.** Of two claims for one ticket, one succeeds and the other gets `409`.
4. **`instructs` is true** only for a comment by a person who may press Ready on that ticket. Foundry shows the build session no other comment.
5. **A write names its claim** and is refused once that claim is released.
6. **A call can be repeated.** Every write carries an idempotency key, and the same key gives the same answer.

A call has 30 seconds. `401` raises an attention item that names the tracker. `429` and `5xx` are tried on a later pass. Everything read from a tracker is bounded in size and is data, as an issue's text is today.

### Whose tickets a Foundry takes

A project on a tracker has **Take tickets from**:

| Choice | Takes | After the claim, assigned to |
|---|---|---|
| **Me** (default) | Tickets assigned to the connected person | The same person |
| **People** | Tickets assigned to one of the people chosen | The same person |
| **Everyone** | Every ready ticket, assigned or not | The same person, or the connected person when nobody was |

- Foundry never replaces an assigned person.
- Under Everyone, the claim that assigns the connected person is one call, so a ticket is never claimed with nobody assigned. If Foundry gives the ticket back before a build session starts, the tracker clears that assignment.
- A ticket the choice leaves out is not touched (PL9). Foundry judges this itself on the ticket it just read, and does not rely on the tracker's list.
- A person can be assigned with no sign-in to the tracker. Their tickets are taken under People or Everyone.
- A ticket that changes hands before its claim loses its Ready, so a click by one person never spends another's accounts. The tracker does this.
- A ticket that changes hands after its claim stays claimed. The run goes on, and its questions go to the new person.

### A ticket's run

1. A pass reads the ready tickets. One is taken when it is ready at its revision, the setting takes it, nothing in `blocked_by` is open, and placement has room. The order is the tracker's.
2. The claim is sent with the run id, the revision, and whether to assign the connected person. A refusal ends it: the ticket is someone else's, or it changed.
3. The run goes as any other. `state` is sent on each change: `building`, `needs_info`, `stuck`, `in_review` with the pull request's address, `done`, `released`. The tracker shows them as it likes, in its own columns.
4. Questions, the status comment and the stuck comment go to the ticket. The gate's and the reviewers' comments go to the pull request.
5. An answer is a comment with `instructs`. It resumes the run as an instructor's does.
6. The pull request's body names the key and links to the ticket. It has no `Closes`, which GitHub would not understand. When the pull request merges, whoever merged it, the coordinator sends `done`.
7. A ticket that closes while its run is going ends the run, as a closed issue does.

A claim has no expiry: one that ran out while its Foundry was offline would let two build the same ticket. A person who may press Ready can release it in the tracker. Foundry then finds its next write refused, and stops the run.

### A ticket that is left alone and holds up others

Foundry may be ready to build `ISS-52`, which waits for `ISS-41`, which is Sam's, and Sam is not one of the people chosen.

- Foundry shows `ISS-52` as Waiting on `ISS-41`, with Sam's name, and goes on with other work. It writes nothing to either ticket.
- The tracker sends the notices. It knows the blockers and the people, and `PUT /connection` told it whose tickets each Foundry takes. So it can tell a blocker a Foundry will build from one a person has to.
- When `ISS-41` closes, `ISS-52` is taken on the next pass.
- When every ready ticket of a project is waiting in this way, Foundry raises one attention item, "Every ready ticket is waiting on someone", which names them. It clears when one can be taken.

### More than one Foundry

The factory's lease is one ref in the project's repo, `refs/factory/lease`, and its holder is the only machine that acts there. A second person's Foundry on the same repo would see it held and never act, so Me could not split a team's work.

For a project on a tracker the lease is `refs/factory/leases/<connection id>`. Each Foundry has a lease among its own machines, and the tracker's claim keeps two Foundries off one ticket. Each acts only on the pull requests of its own runs: its gate, its reviews, its merge queue and its clean-up of branches all start from its own ledger. Two merge queues on one repo can both merge. GitHub refuses one that conflicts, and that run gets its Resolve conflicts round.

A GitHub project keeps `refs/factory/lease`, since a label is no exclusive claim. Turning a project's factory off and waiting for its runs to end is required before its tracker changes.

## tc-roadmap, the first tracker

tc-roadmap serves the contract itself, so there is no connector to run or host. What it builds is specified in its own repo. Foundry needs this of it:

| Needed | Detail |
|---|---|
| A ticket is what is built | Not an epic or a phase. A ticket has acceptance criteria and is small enough for one pull request |
| **Ready to build** on a ticket | Only a person can press it: the assigned person, or a roadmap admin. With nobody assigned, only an admin. Pressing it marks the ticket and starts nothing: a Foundry decides to take it |
| A warning on Ready | When no connected Foundry takes that person's tickets, it says "No connected Foundry takes Sam's tickets" |
| A claim of its own on the ticket | Beside the assigned person, never in their place. It shows as "Sam, via Foundry" |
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
| A roadmap admin | "ISS-52 has been blocked for 2 days" | Still blocked after 2 working days |

- A notice is sent only for a ready ticket whose blocker no connected Foundry will build.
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
| An exclusive claim | No compare-and-set | No compare-and-set |

Neither serves this contract, so each needs a small service between it and Foundry. That service keeps the claims and Ready itself, which gives it the two promises the tracker lacks. This is the reason the contract asks for them in plain words and not for a tracker's own feature. These rows are from general knowledge of both products and are checked against their documents before either is built.

## Fits with the council spec

`council-decisions.md` is being written at the same time (#2766, draft). The two share the Review stage and agree on this:

- One list of reviewers for a project, each `advises` or `decides`, with Review Gate and Council as the first two, and never two that decide.
- The council is built in and is not a plugin. It returns the result this spec defines.
- This spec moves the choice of reviewers to Settings. Until its issue E is built, CD5 of that spec stands: the file's key wins. After it, the council's state on its page and its entry in the list are one value, shown in two places.
- CD6's rule, that the council may decide only after it has advised, holds for its entry in the list.
- Asking the council a question belongs to no stage.

This spec adds one thing that one does not have: checks from outside, which only advise.

## Settings

- **Integrations → Plugins** lists listeners, checks and trackers. A listener has its address, its events, its projects and its last delivery. A check has its version, its digest and the machines that hold it. A tracker has the connected person and the projects tied to it.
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

A row that is set elsewhere links there. Changes go through the review bar, as every setting does. The words in this section are the ones the page uses.

## Protocol and mixed builds

- `LISTENERS_SINCE`, `CHECKS_SINCE`, `BUILDER_SINCE` and `TRACKERS_SINCE`, each set as the build guide says. A setting is refused while the acting coordinator is older than its constant.
- A machine older than `CHECKS_SINCE` is given no check to run. The list of reviewers can be saved only when every machine that can coordinate speaks it, since an older one would read the file. A machine older than `BUILDER_SINCE` takes no build of a project whose builder is set.
- Listeners, checks and trackers are fleet settings. Secrets do not sync, as today, and Settings says which machine lacks one.

## Changes to other documents

- `AGENTS.md`: "One binary per machine" gains checks as an exception, beside review-gate. The token invariant gains "no check, listener or tracker gets a GitHub token". A row is added to the area table.
- [P2-factory.md](P2-factory.md): the Scope line "Linear: P4" points here. F5 and F13 say what they hold for a project on a tracker. The lease section names the second form of the ref.
- [P2b-review-stage.md](P2b-review-stage.md) and [council.md](council.md): the reviewer comes from the project's list, checks may advise beside it, and `review` and `review_gate` are read only until a list is saved.
- [ADR 0113](../adr/0113-the-factory-lease.md): `REF` depends on the project's issue host.
- `docs/guide/`: a page for each contract, with a working example of a listener and of a check.

## Risks

- **A promise is hard to take back.** Each contract has a version in every message. A field may be added in a version and none is removed or changes meaning. Foundry speaks one version at a time until a second is needed.
- **A check is someone else's code on a machine that holds secrets.** The sandbox, the cleared environment and the pinned digest limit it. macOS has no supported sandbox tool for this but `sandbox-exec`, which Apple marks as deprecated. Issue D proves both with a check that tries to read `$FOUNDRY_HOME`, and if macOS cannot be held, checks run on Linux only.
- **An adviser may be ignored.** Its findings stop nothing, and with the merge queue on automatic a pull request can merge before it ends. That is what advising means here. If a check proves worth blocking on, PL4 says how it would.
- **The tracker decides who may start work.** A tracker that is broken into can start builds with any text. The builds still pass the gate and the review, and with the merge queue on automatic they merge. A project whose tracker is less trusted than its repo should keep the queue on press. Settings says this when a tracker is connected to a project whose queue is automatic.
- **Checks take a machine's time.** They run one at a time for a run, up to `minutes` each, and never hold up the run.
- **The contract is shaped by one tracker.** The table above is the guard, and Linear or Jira is the test.
- **Two Foundries on one repo is new.** Until part 3's last issue is built, a second Foundry sees the lease as held and says whose it is.

## Cut

Each part ships by itself and is useful without the next. The file splits already filed (#2715, #2703, #2690, #2708) land first, since several issues below edit the same files.

| Part | Issue | What |
|---|---|---|
| 1. Events | A | The twelve events from the ledger, with the map and its test |
| | B | Listeners: settings, secrets, signed delivery, Settings page, guide |
| 2. Checks at Review | C | The package, `foundryd plugin`, `MachineHeld`, placement |
| | D | Running a check in its sandbox, with the escape tests on Linux and macOS |
| | E | The list of reviewers and the result, read from the file until one is saved; then checks in it, and their comment. After the gate page of `council-decisions.md` |
| | F | Projects → Workflow, and the guide with an example check |
| 3. Trackers | G | `IssueHost` and `CodeHost`, with no change in behaviour |
| | H | `IssueKey` in `RunId`, with every old id unchanged |
| | I | The HTTP issue host against a fake tracker, claims and states |
| | J | Take tickets from, waiting tickets, and the settings page |
| | K | A lease for each connection |
| 4. Build workflow | L | `builder`, the held skills, and the guide page |
| 5. Intake checks | M | A check at Intake: no checkout, findings become questions. Held until someone asks for one |

Parts 1, 2 and 4 do not depend on each other. Part 3 does not depend on them. tc-roadmap can build its side against the fake tracker's tests once I has merged. review-gate stays as it is: it gives the common result at its end, and moving it onto the check contract would change who posts its comments and how its findings are settled for no gain to a user.

## Testing

- Every contract has a fake: a listener that records and fails on demand, a check that answers what it is told to, and a tracker in memory. No test calls a real one.
- The tracker's promises are one suite that runs against any address, `foundryd tracker check <address>`. The fake passes it in CI, and tc-roadmap runs it in its own.
- Events: each public event once, from a recorded run; no issue title, body, question or finding text in any payload.
- Checks: a crash, a hang, too much output, a wrong head and a missing secret are each a could-not-run, and none holds up the run. An escape test for the network, `$FOUNDRY_HOME`, the environment and the parent folder.
- Keys: every run id in the fixtures reads and writes unchanged.
- Fleet: a coordinator that takes over sends no event twice whose record reached it; a machine without a check is not given its gate; two fleets on one repo claim different tickets and never the same one.

## Acceptance criteria

1. A listener for `pull_request.merged` receives it once, signed, with no text from the issue.
2. A listener that never answers slows no run.
3. A check's findings are on the pull request and the run's page, and the run moves as it would without them.
4. A list with two reviewers that decide is refused, and so is one where a check decides.
5. A pull request that edits `.dw/config.yml`, or adds a `plugin.json`, changes nothing about its own reviewers. A project with no list saved is reviewed exactly as its file says today.
6. A project with no plugins behaves as before: the same steps in its ledger, the same comments and the same calls to GitHub.
7. Under Me, a ticket assigned to someone else is never written to, even when it is ready.
8. Under People, the same holds for everyone not chosen.
9. Under Everyone, a ticket assigned to Sam is built and stays Sam's, and one with nobody assigned is the connected person's after the claim.
10. A ticket whose text changed after Ready is not claimed.
11. A ready ticket that waits on one Foundry leaves alone shows as Waiting with the blocker's key and person, and is claimed after the blocker closes.
12. A merged pull request moves its ticket to `done`, whoever merged it.
13. Two Foundries on one repo, both on Everyone, never build the same ticket.

## Open questions

None block the first two parts. For Tom, before part 3:

1. Ready may be pressed by the assigned person or a roadmap admin. This is the spec's choice, not yet confirmed.
2. The admin notice comes after 2 working days. The number is a guess.

Later, and only if someone asks: may a check be the one that decides? Tom's rule of one gate would then make it replace Review Gate or the council on that project.
