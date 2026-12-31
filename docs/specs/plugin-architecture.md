# Plugin architecture

Product: Foundry. A person can add a script of their own that hears what the factory does, shows a result on a run and gives it a button. Director, Council, Council Review Gate, Vims and Roadmap become plugins in fact: each sits behind a boundary of its own, and the factory's core stops naming them.

Status: draft 2026-12-31, version 3. Written from Tom's decisions in chat on 2026-12-31, against `main` at `8cb382a92`. Version 1 gave every plugin one shared API. Four of the council's five seats refused that, version 2 took their design, and all five then backed it. Version 3 answers what they found in it. In the third round all five (claude, gemini, grok, codex and glmu) said nothing blocks it. The clauses that round asked for are written in, and no seat has read them since. Awaiting Tom's approval. It replaces parts of [plugins.md](plugins.md), which is approved and being built: "What this replaces" names them. See [docs/specs/README.md](README.md) for build status.

## Why

- **Most plugins will be private.** A person builds one for their own machine and never publishes it. Under plugins.md, to hear one event they have to host an HTTPS service, and it can show nothing in Foundry.
- **Foundry's own features are to be plugins in fact.** Today the core names them. Outside the council's own modules, 25 files of `crates/foundryd/src/factory/` say `council`. For the Director it is 39, and for Vims 19.
- **The trust question is settled.** Foundry runs on a person's own machine, a fleet is joined over Tailscale, and a person chooses each plugin. So a script is trusted as any program that person installs.

These are two pieces of work. The first is for people who build plugins. The second is for Foundry's own code. They share the word, the page in Settings and nothing else, because they need different things: a script wants to put a badge on a card, and a reviewer has to supply the evidence that lets a pull request merge with no person.

## Goal

Scripts are done when a person who has not worked on Foundry has a script of their own showing a badge on a real run's card, from an empty folder, in 10 minutes, with one manifest and one script and no build step, and a script that hangs, crashes or is removed changes no step of any run.

The five are done one at a time, each when it passes "What makes one a plugin".

## Scope

In:

- Scripts: the package, how one is run, what it shows, its actions, and the tools to build one.
- What makes one of Foundry's five a plugin, and the order they move in.
- Two optional fields in the tracker contract.

Out, each until someone needs it:

- **A page of a script's own inside Foundry.** "Later" keeps what was settled about it.
- A program that stays running, and any way for a script to call Foundry. Two real scripts that need the same call would change this.
- Installing from git, a registry, a marketplace, and any update a person did not ask for.
- A script that changes a value on its way through the factory, blocks a run, or replaces one of Foundry's screens.
- A second reviewer that decides, a second Director, or a workspace host from outside. plugins.md closed the last two, and they stay closed.

## Decisions

| # | Question | Decision |
|---|---|---|
| PA1 | How far a script is trusted | Fully. It runs as the user Foundry runs as, with no sandbox, and can do what that user can. Foundry says so and does not claim to limit it |
| PA2 | How a script runs | Once for each event or press. One JSON object in, one out, and it ends. It can be in any language |
| PA3 | How a script shows things | It answers with data and Foundry draws it. It sends no HTML |
| PA4 | One interface for all plugins | No. Scripts, checks and trackers have a contract each, and each of Foundry's five has a boundary made for its own job |
| PA5 | Foundry's five | All five move behind their boundaries. They are Rust in Foundry's binary, follow its version, and cannot be added or removed |
| PA6 | Checks | Stay as plugins.md has them, sandbox included. A check runs on code from a pull request, which nobody has trusted yet |

# Scripts

## The package

A folder with a `plugin.json` at its root:

```json
{
  "kind": "script",
  "contract": 1,
  "name": "preview-link",
  "version": "0.1.0",
  "run": ["./main.py"],
  "minutes": 2,
  "events": ["build.pull_request"],
  "actions": [
    { "id": "rebuild", "label": "Rebuild preview", "confirm": "Build the preview again?" }
  ],
  "link": { "label": "Previews", "url": "https://…" },
  "secrets": ["PREVIEW_KEY"]
}
```

- `kind`, `contract`, `name`, `version` and `run` are required. A file with no `kind` is a check. The two contracts have their own version numbers.
- `events` are from the twelve in plugins.md. `minutes` is 1 to 30, and 1 when it is missing. At most 5 actions.
- `link` is an entry under **Plugins** in the menu. It opens in a new tab.
- A script and a check cannot have the same name.

## A run of a script

The acting coordinator starts the command with an argument list, never through a shell, in the script's kept folder. It starts one only for a project it is on for, and only while it holds that project's lease. The environment has `PATH` as a session on that machine gets it, `HOME`, `LANG`, a `TMPDIR` that is new for each start and removed after, and the secrets the script named. It has nothing else of the daemon's.

On its standard input, for an event:

```json
{ "contract": 1, "event": { "…": "the payload in plugins.md, Events, as it is" } }
```

For a press, the run as it is now. `pull_request` and `head` are `null` when there is none:

```json
{
  "contract": 1,
  "action": { "id": "rebuild", "press": "<uuid>" },
  "run": { "id": "…", "project": "…", "repo": "…", "issue": "ISS-123", "pull_request": "<url>", "head": "<sha>", "link": "…" }
}
```

On its standard output, and it exits 0:

```json
{
  "badge": { "text": "Preview ready", "tone": "good" },
  "facts": [ { "name": "Preview", "value": "pr-57", "link": "https://…" } ],
  "message": "Built in 40 seconds"
}
```

| Field | What it does | Limit |
|---|---|---|
| `badge` | One badge on the run's card. `null` takes it away | 24 characters. `tone` is `neutral`, `good`, `warn` or `bad` |
| `facts` | Lines in the run's peek, with the script's name over them. They replace the ones before. `[]` takes them away | 8, a name of 24 characters and a value of 120 |
| `message` | What this one did. It is shown to the person who pressed, and in Settings | 200 characters |

- Every field is optional. One that is missing leaves what is shown as it is, and an empty output is a good answer.
- Foundry draws all of it as text. A link is `http` or `https`, since a page of your own on the tailnet is often plain `http`.
- What it writes to standard error is its log. The machine that ran it keeps the last 20 starts of each script, each with what started it, its answer and the last 64 KiB of its log. `foundryd plugin log <name>` prints them. The values of its secrets are hidden before anything is kept.
- **A failure** is another exit, output over 64 KiB or past a limit, output that does not parse, or no answer within `minutes`. Foundry then stops the whole process group.
- A script that waits for something, such as a preview that takes a minute, waits. `minutes` is for that.

**One run at a time, in order.** For one script and one run, events go one at a time in the order of `seq`, and a later one waits until the earlier one is settled: answered, or dropped. Over all runs, at most 2 starts of one script go at once. A script shares no lock, thread pool or queue with the factory's pass. The pass only writes its ledger, as today, and deliveries are read from there.

**Events.**

- A failed start is tried again by the webhook's rule ([unattended-work.md](unattended-work.md), "The webhook"): at most five tries, 1, 2, 4 and 8 minutes apart, and then the event is dropped.
- An event waits while the script cannot run: the coordinator does not hold it or lacks one of its secrets, or safe mode is on. It is dropped once its `at` is 24 hours old.
- After three failures in a row, and for events that were dropped, one attention item names the script and the reason. The next good answer clears it.
- **An event can arrive more than once** with the same `id`: after a try that failed or was stopped, and when coordinators change. A script that does something outside Foundry has to make a repeat of that `id` safe, and the guide's examples do.

**Presses.**

- A press goes to the acting coordinator. It never waits for one: when the script cannot run there, its buttons are off and say why.
- A press runs once and is never tried again, since Foundry cannot know what it already did. It has its id before it is sent, and names the machine that coordinates. Another machine refuses it, and so does that one when it has seen the id. The record is written before the script starts.
- It answers the browser at once. The buttons of that script on that run are off for everyone until it ends, and then the peek shows its message or its failure.
- It starts after an event that is running, and does not wait for one that will be tried again.

**When it is stopped.** A machine that no longer holds the lease stops the process groups of its scripts for that project. So does turning a script off, taking a project away from it, changing its version, and safe mode. A press that was stopped shows "It is not known if this finished". So does one whose record says it is running on a machine that does not hold the lease. The buttons then come back, and it is not run again.

**What is kept.** For each script and run, a machine writes one record, and only its own. It syncs as the factory's records do. It holds

- the id the script's entry for that project had ("Adding one"). A record with any other id is not read;
- the last event settled, by its `seq`, and the number of tries at the next one;
- the badge and the facts, each with its place;
- the last press, and whether it is running, ended or failed, and the ids of the ones before it.

A place is a `seq` and a press number. What an event gave has that event's `seq` and the number 0. What a press gave has the highest `seq` of the script's events that is known for the run when it starts, settled or not, and one more than the highest number read at that `seq` over all machines. So an event that was waiting to be tried again does not cover a press that came after it.

Foundry reads these records over all machines. The last event settled is the highest. The badge shown is the one with the highest place, and so are the facts, and "none" given by `null` or `[]` has a place as any other. The machine's id breaks a tie. So a message with no badge changes no badge, an answer to an older event never covers a newer one, and a new coordinator goes on from what has reached it. The records go when the run's do.

**Nothing a script shows is given to a session.** It is in no brief, no Director question and no digest.

## Where it shows

| Place | What |
|---|---|
| A run's card | The badge of each script, with the script's name when pointed at. The first 2, then "+1" |
| A run's peek, and Jump to | Its facts and its actions |
| The menu, under **Plugins** | Its link |
| Settings → Plugins → the script | Its switch, projects, digest, the machines that hold it, which secrets are missing where, and the last 20 starts on the machine that coordinates |

A merged run has no card on the board. What a script answers to `pull_request.merged` is seen in Settings.

## Adding one

1. `foundryd plugin add <folder>`, the command #2804 is building, shows the name, the version, the command and the secrets, and says: "This script runs as you, with no sandbox. It can read and change anything you can." After a yes it copies the folder to `$FOUNDRY_HOME/scripts/<name>/<digest>/`, read-only. Checks stay in `plugins/`. The digest and the rule about links are those of plugins.md, "The package".
2. A person turns it on in Settings, for the projects they choose. The fleet's settings hold its name, its digest, its switch, and its projects, each with an id and a time that are new whenever the script starts to run there.

- **It starts from now.** Turning it on, adding a project and changing its version each give a new id and time. Events with an `at` before that time are not sent, and nothing from before is shown. So a new version starts with no badges, and never gets an event the old one failed. These two times, this one and the 24 hours, decide only what is still sent. They order nothing.
- **Turned off,** it hides everything it shows and gets no events.
- `foundryd plugin remove <name>`, which #2804 builds for checks, stops a script and removes it and its secrets from that machine, after a yes. Taking it off the list in Settings turns it off for the fleet.
- A new version is another `plugin add`, and then **Use this version** in Settings. A machine that holds another digest does not run it.
- On a fleet it is added on each machine that can coordinate. Settings names the ones that lack it. While one of those coordinates, the script waits, and its row says why.
- No skill Foundry ships adds or turns on a script, and the Director cannot. Foundry cannot prove that a person ran a command, and does not claim to.

**Safe mode.** `foundryd plugin safe-mode on` stops every script on this machine at once and then across the fleet, and hides what scripts show, buttons and links included. `off` brings back both, with each script's own switch as it was. It works when the web does not, and prints the machines that have not confirmed. Checks, trackers and Foundry's own plugins are not touched.

## Building one

- `foundryd plugin new <name>` writes a folder whose script sets a badge when a pull request opens. It is Python and needs nothing but `python3`.
- `foundryd plugin try <folder> [--event <event>] [--action <id>]` runs it once on a sample event, prints what each place would show, its log, and any field that breaks a rule by name. It needs no install and no daemon, and Foundry touches no run. The environment is made by the code that makes the real one, with the machine's secrets for that script when they are set, and it names the ones that are not. The script itself runs as you, so what it does outside Foundry is real, and the command says so first.
- `docs/guide/contracts/` holds a JSON Schema for the manifest, the input and the answer, made from the Rust types. A test fails when one is stale.
- The guide has three examples: a badge, a script that sends each event on to an HTTPS address with a signature, and one that waits for a preview.

# Foundry's five

## What makes one a plugin

One of the five is a plugin when all of these hold:

1. **The core reaches it only through its boundary.** One table in the binary says what fills each boundary, and nowhere else does the core name it. `crates/foundryd/tests/module_graph.rs` holds this.
2. **A fake can take its place** in the core's tests, with no change to the core.
3. **Turned off, it leaves no path of its own** through the factory.
4. **The core keeps what matters:** the ledger, each step of a run, and the decision to merge. The plugin keeps its method and its own state.
5. **Nothing a person sees has changed.** Settings, comments, records and the wire are as they were. The recorded runs that exist today give the same ledger before and after.

Names already on disk and on the wire, such as the ledger's council steps, stay. The test lists them.

Moving a branch behind a general dispatcher passes 1 and fails 2 and 4, so it does not count.

## The boundaries

Each is made for its own job. None is shared with another, and a script gets none of them.

| Plugin | Its job | There today | What is in the way | Chosen by |
|---|---|---|---|---|
| Roadmap | What is there to build | The tracker contract and its client (#2813 to #2820) | Nothing: it is built behind its boundary from the start | The project's tracker connection |
| Council Review Gate | Is this head fit to merge | `CouncilHost`, and the common result (#2806) | The merge rule reads each seat's vote, whether the pass was clean, and the CI attempt. The common result holds none of these | The project's list of reviewers |
| Vims | Run this work somewhere else | `Worker`, `HostWorker`, `HostSource` | `Worker` also starts the council, the Director, the arbiter and the Release Manager | **Overflow to Vims**, for each project |
| Council | What should we decide | Nothing yet ([council-decisions.md](council-decisions.md)) | It shares its seats with Council Review Gate | Its members and its settings |
| Director | What now, for a stopped run | `SessionHost`, and the Director's modules | It is in the store, the runs and the sync, with a token and threads of its own | **Run the Director**, for the fleet |

- How each is chosen and turned on does not change.
- **Council Review Gate's evidence.** Where today's rule for merging with no person asks for the council's evidence, Council Review Gate gives it beside the common result, tied to the head, the base and the attempt it looked at. With any of it missing, that pull request is not merged with no person. Review Gate, the shadow review, `review: off` and a merge by a person stay as they are, and so does the rule, in the core.
- **Council and Council Review Gate** are two plugins that use one module for seats. The council in a project's list of reviewers is Council Review Gate. Council answers questions and does not review.
- **Vims** fills the part of `Worker` that runs work on a machine, and not the part that starts Foundry's own sessions. Its spec says where the cut goes.
- **When one fails,** the run does what that plugin's spec says today.

## The order

Roadmap, Council Review Gate, Vims, Council, Director. Roadmap and Vims have most of their boundary. Council Review Gate waits for #2788 and #2806, which are still changing it.

- Roadmap is not moved, but it takes the same test, in an issue of its own.
- Each move has a short spec of its own, with its boundary's types, before its issue is filed. Each ships by itself.
- When a move fails "What makes one a plugin", its boundary is drawn again. The others go on.
- Once #2806 has merged, `module_graph.rs` lists the files of the core that name each of the five. A change that adds a file to the list has to say why. Each move empties its own list.

## Roadmap

Roadmap is the tracker contract's client, as plugins.md has it, so any tracker gets the same. Two optional fields join that contract:

| Call | Field | Shown |
|---|---|---|
| `GET /` | `home`: an `https` address | An entry under **Plugins** in the menu with the tracker's name. It opens in a new tab |
| `GET /issues/{key}` | `facts`: as a script's, with the same limits | In the run's peek, under the tracker's name, beside the ticket's state, assignee and blockers |

Facts from a tracker are not given to a session. Neither field changes what #2813 to #2820 build.

## What this replaces in plugins.md

| There | Here |
|---|---|
| PL2: only a check is a program Foundry runs | A script is one too |
| PL15 and "Built-in plugins": nothing in their code changes, and there are three | "Foundry's five". That they share no interface stands |
| Listeners (#2802, #2803) | Scripts. An example in the guide sends events on to an address. The two issues are held by #2843, and close when that example works |
| A digest is changed for each project | Still so for a check. A script has one digest for the fleet |

Everything else stands: PL1, PL3, the stages, the list of reviewers, the common result, the twelve events, checks, the build workflow and trackers. No issue being built changes. The draft in #2830 is dropped.

## Changes to other documents

- `AGENTS.md`: "One binary per machine" gains scripts as an exception. The token invariant says that Foundry hands no script a GitHub token, and that a script runs as the user and could find one. A row is added to the area table.
- [P1-core.md](P1-core.md) and `docs/guide/`: scripts in place of listeners.

## Protocol and mixed builds

- `SCRIPTS_SINCE` gates the fleet's list of scripts and their records. The list cannot be changed while the acting coordinator is older.
- A save by an older machine keeps the scripts it does not know ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)).
- An older machine that comes to coordinate runs no script and no run depends on one. Events wait as they do for any machine that lacks the script.
- A move of one of the five changes no wire type.

## Risks

- **A script can do harm.** A bad one can read every secret on the machine and use up its CPU. The pinned digest, no updates by themselves and safe mode limit how far that spreads, not what it can do.
- **Starting a program for each event is slower than keeping one running.** Events come minutes apart. If a script needs to stay running, that is a new contract version.
- **The contract is a promise.** A field may be added to it, and none is removed or changes meaning within a version.
- **A script's own files are on one machine.** One that keeps a file loses sight of it when another machine coordinates. The guide says so.
- **A script cannot change its badge between events.** It can wait, up to `minutes`. A script that needs more shows a link.
- **People who build Foundry do not use the script contract for its own features,** so they will not feel what it lacks. The 10-minute test with a person from outside is what shows it.
- **The moves cost work and show nothing new,** and the first touches the code that decides what merges. That is why each has its own spec and the recorded runs.

## Later

A page of a script's own waits until a script needs more than facts and a link. What was settled for it:

- It is HTML in a frame with `sandbox` and no `allow-same-origin`. Its files are served with `GET` only and a `Content-Security-Policy: sandbox` header, so opening the address by itself gives it no more than the frame does.
- It talks to its own script through the page around it, and to nothing of Foundry's. No secret reaches it.
- `guard.rs` goes on refusing `Origin: null` on every API route.

## Cut

| Issue | What | After |
|---|---|---|
| A | The package, `plugin add` for a script, `plugin new`, `plugin try`, the schemas | #2804 |
| B | Running one: events, tries, records, safe mode, the attention item | A, #2801 |
| C | The badge, the facts, the menu link and the script's page in Settings | B, #2800 |
| D | The guide with its three examples, and the 10-minute test | C |
| E | Actions | D |
| F | `home` and `facts` from a tracker | C, #2819 |
| G | The list of files that name the five, in `module_graph.rs` | #2806 |
| H | Roadmap takes the test: a fake issue source in the tracker client's place, with the claim and Ready rules held | #2819, #2820 |
| I | Council Review Gate's spec, then its move | G, #2788 |
| J | Vims's spec, then its move | I |
| K | Council's spec, then its move | J |
| L | Director's spec, then its move | K |

A to E ship with none of F to L. C and E need drawn frames before they are filed.

## Testing

- A fake script does what it is told to: a hang, a crash, bad JSON, too much output, a child process left behind, a late answer. With each, a recorded run has the same steps as with no script.
- A coordinator that takes over sends each event that is not settled, goes on with the count of tries, and shows the badge.
- One that takes over with only some of the records answers a newer event, and the older machine comes back: every machine shows the newer badge, and a badge that was taken away stays away.
- An event that fails and is tried again never covers the answer to a later one, or to a press made while it waited. After a takeover, a later press covers an earlier one.
- A machine that loses the lease stops its scripts, and a press it was running is not run again. When it dies in the middle of a press, the buttons come back and say what is not known.
- The environment a script gets has only the names listed. Its secrets are in no log, record or answer.
- No brief or Director question has a script's text in it.
- For `plugin try`, Foundry itself opens no connection and reads only that script's secrets in `$FOUNDRY_HOME`.

## Acceptance criteria

1. `plugin new` then `plugin try` prints a badge with nothing edited.
2. A script of one manifest and one file, once added and turned on, puts a badge on a real run's card. It is not started for a project it is not on for.
3. A script that hangs or crashes changes no run's steps, and its page says it is failing and why.
4. A press runs the script once and shows its message. A press that fails is not run again.
5. A badge is still there after another machine takes over.
6. When a machine without the script coordinates, its row says so, and events under 24 hours old are sent once a machine that has it coordinates again.
7. Safe mode from the command line stops every script and hides what they show, and nothing else changes.
8. A folder with no `kind` is still read as a check.
9. A ticket's `facts` are in the peek, and a tracker with neither new field works as before.
10. A project with no script behaves as before.
11. A script that is turned off or removed shows nothing, and one that is turned on gets nothing from before.
12. Each of the five passes "What makes one a plugin", Roadmap in H and the others in the change that moves them.

## Open questions

None block A to H.
