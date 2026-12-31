# Plugin architecture

Product: Foundry. A person can add a script of their own that hears what the factory does, shows a result on a run and gives it a button. Director, Council, Council Review Gate, Vims and Roadmap become plugins in fact: each sits behind a boundary of its own, and the factory's core stops naming them.

Status: approved by Tom, by merging #2845, version 5. Written from Tom's decisions in chat on 2026-12-31, against `main` at `8cb382a92`. Version 1 gave every plugin one shared API. Four of the council's five seats refused that, version 2 took their design, and all five then backed it. Version 3 answers what they found in it. In the third round all five (claude, gemini, grok, codex and glmu) said nothing blocks it. The clauses that round asked for are written in, and no seat has read them since. Version 4 adds "Settings pages", which Tom asked for on 2026-12-31 from the pages drawn in `~/Documents/foundry-board.pen`. The council has not read it. Version 5 answers review-gate's rounds on #2845: a script's event has an id that never changes, a press that a restart cut off ends, a dropped event stays in sight until a person dismisses it, and a new version gets the events the old one had not answered, which it did not before. It replaces parts of [plugins.md](plugins.md), which is approved and being built: "What this replaces" names them. See [docs/specs/README.md](README.md) for build status.

## Why

- **Most plugins will be private.** A person builds one for their own machine and never publishes it. Under plugins.md, to hear one event they have to host an HTTPS service, and it can show nothing in Foundry.
- **Foundry's own features are to be plugins in fact.** Today the core names them. Outside the council's own modules, 25 files of `crates/foundryd/src/factory/` say `council`. For the Director it is 39, and for Vims 19.
- **The trust question is settled.** Foundry runs on a person's own machine, a fleet is joined over Tailscale, and a person chooses each plugin. So a script is trusted as any program that person installs.

These are two pieces of work. The first is for people who build plugins. The second is for Foundry's own code. They share the word, their place in Settings and nothing else, because they need different things: a script wants to put a badge on a card, and a reviewer has to supply the evidence that lets a pull request merge with no person.

## Goal

Scripts are done when a person who has not worked on Foundry has a script of their own showing a badge on a real run's card, from an empty folder, in 10 minutes, with one manifest and one script and no build step, its settings can be changed on a page of its own, and a script that hangs, crashes or is removed changes no step of any run.

The five are done one at a time, each when it passes "What makes one a plugin".

## Scope

In:

- Scripts: the package, how one is run, what it shows, its settings page, its actions, and the tools to build one.
- A settings page and a menu entry for each plugin that has settings, from the first release.
- What makes one of Foundry's five a plugin, and the order they move in.
- Two optional fields in the tracker contract.

Out, each until someone needs it:

- **A page of a script's own HTML inside Foundry.** Its settings page is drawn by Foundry and is in. "Later" keeps what was settled about it.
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
| PA7 | Settings pages | Every plugin with settings has a page and an entry of its own in the Settings menu. Foundry's own bring their React page. A script lists its settings in its manifest and Foundry draws them |

# Scripts

## The package

A folder with a `plugin.json` at its root:

```json
{
  "kind": "script",
  "contract": 1,
  "name": "preview-link",
  "version": "0.1.0",
  "about": "Shows where a pull request can be tried.",
  "run": ["./main.py"],
  "minutes": 2,
  "events": ["build.pull_request"],
  "actions": [
    { "id": "rebuild", "label": "Rebuild preview", "confirm": "Build the preview again?" }
  ],
  "link": { "label": "Previews", "url": "https://…" },
  "settings": [
    { "id": "size", "label": "Preview size", "help": "How much of the app is built.",
      "type": "choice", "options": ["Small", "Full"], "default": "Small", "per_project": true },
    { "id": "days", "label": "Days to keep a preview", "type": "number",
      "min": 1, "max": 30, "unit": "days", "default": 7 }
  ],
  "secrets": ["PREVIEW_KEY"]
}
```

- `kind`, `contract`, `name`, `version` and `run` are required. A file with no `kind` is a check. The two contracts have their own version numbers.
- `events` are from the twelve in plugins.md. `minutes` is 1 to 30, and 1 when it is missing. At most 5 actions.
- `about` is one line of at most 120 characters. `settings` is in "Settings pages".
- `link` is an entry under **Plugins** in Jump to, and a button on its settings page. It opens in a new tab.
- A script and a check cannot have the same name.

## A run of a script

The acting coordinator starts the command with an argument list, never through a shell, in the script's kept folder. It starts one only for a project it is on for, and only while it holds that project's lease. The environment has `PATH` as a session on that machine gets it, `HOME`, `LANG`, a `TMPDIR` that is new for each start and removed after, and the secrets the script named. It has nothing else of the daemon's.

On its standard input, for an event:

```json
{
  "contract": 1,
  "event": { "…": "the payload in plugins.md, Events, as it is" },
  "settings": { "size": "Full", "days": 7 }
}
```

For a press, the run as it is now:

```json
{
  "contract": 1,
  "action": { "id": "rebuild", "press": "<uuid>" },
  "run": { "id": "…", "project": "…", "repo": "…", "issue": "ISS-123", "pull_request": "<url>", "head": "<sha>", "link": "…" },
  "settings": { "size": "Full", "days": 7 }
}
```

`settings` has every setting in the manifest, with its value for that project. In both, `head`, `pull_request` and an event's `code` are left out when there is none. They are never `null`.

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

**One run at a time, in order.** For one script and one run, events go one at a time in the ledger's order, and a later one waits until the earlier one is settled: answered, or dropped. An event that syncs late from a machine that coordinated before is sent when it arrives, though later ones have gone. Over all runs, at most 2 starts of one script go at once. A script shares no lock, thread pool or queue with the factory's pass. The pass only writes its ledger, as today, and deliveries are read from there.

**Events.**

- A failed start is tried again by the webhook's rule ([unattended-work.md](unattended-work.md), "The webhook"): at most five tries, 1, 2, 4 and 8 minutes apart, and then the event is dropped.
- An event waits while the script cannot run: the coordinator does not hold it or lacks one of its secrets, or safe mode is on. It is dropped once its `at` is 24 hours old.
- After three failures in a row, one attention item names the script and the reason. The next good answer clears it.
- Dropped events have an attention item of their own, which names the script, the events and their runs. A good answer does not clear it, since nothing sends those events again. It stays until a person dismisses it or the runs' records go, through a new version and a turn off and on, and another drop is a new card ([flow-board.md](flow-board.md), "Dismiss"). Removing the script from the list in Settings ends it. The script's page lists them too.
- **An event can arrive more than once** with the same `id`: after a try that failed or was stopped, and when coordinators change. A script that does something outside Foundry has to make a repeat of that `id` safe, and the guide's examples do.

**Presses.**

- A press goes to the acting coordinator. It never waits for one: when the script cannot run there, its buttons are off and say why.
- A press runs once and is never tried again, since Foundry cannot know what it already did. It has its id before it is sent, and names the machine that coordinates. Another machine refuses it, and so does that one when it has seen the id. The record is written before the script starts.
- It answers the browser at once. The buttons of that script on that run are off for everyone until it ends, and then the peek shows its message or its failure.
- It starts after an event that is running, and does not wait for one that will be tried again.

**When it is stopped.** A machine that no longer holds the lease stops the process groups of its scripts for that project. So does turning a script off, taking a project away from it, changing its version, and safe mode. A start stopped in one of these ways is not one of the five tries. Its event is sent again, by the machine that coordinates then, unless the script was turned off or the project taken away. A press that was stopped shows "It is not known if this finished". So does one whose record says it is running on a machine that does not hold the lease. In each case the buttons come back, and it is not run again.

**When the daemon itself stops,** its scripts stop with it. Foundry starts each script through a small keeper, a process of its own that is not in the script's process group. It holds a pipe to the daemon, and a lock for that script and run. When the pipe closes, however the daemon ended, the keeper kills the script's process group, waits until it is gone, and only then lets go of the lock. A start takes that lock first, so on one machine two starts of a script for one run are never alive together. No process number is written down, since by the next start it can belong to something else.

- A start is written to the record before the script runs. A daemon that starts, whether or not it holds a lease, writes each start its own records call running as cut off. For an event, that start was one of the five tries, and the event is sent again or dropped by the same rule. A press ends as "It is not known if this finished".
- A daemon that sees a keeper end before its script kills that script's group itself.
- A script that leaves its process group, or a keeper killed at the same moment as the daemon, is not followed. A repeat of the event's `id` then has to be safe, as it does anyway.

**What is kept.** For each script and run, a machine writes one record, and only its own. It syncs as the factory's records do. It holds

- the `id` of each event answered, and of each one dropped, with a short reason. These belong to the script and the run, and are read under every id below;
- the id the script's entry for that project had ("Adding one"). What follows belongs to that entry. Under any other id it is not read, and a machine that writes under a new id starts it afresh. A press that was cut off is the one exception, below;
- the number of tries at the next event, each counted before its script starts;
- the start that is running, if one is;
- the badge and the facts, each with its place;
- the last press, whether it is running, ended, failed or cut off, its message or the reason it failed, and the ids of the ones before it. A press that was cut off belongs to the script and the run and is read under every id, so a new version does not hide "It is not known if this finished".

A reason is one of Foundry's own fixed texts, such as "no answer in 2 minutes", and never the script's log, which stays on its machine.

**An event is named by its ledger line, not by where that line stands.** `seq` is a position. When lines of an older coordinator sync late they go in before newer ones, and every `seq` after them moves. So an event's `id` is the key of its ledger line: the run, the machine that wrote it and that machine's version. The ledger's order is the lease's generation, then the version, then the machine. All of these are fixed when the line is written.

A place is an event's position in that order, kept as those three values, and a press number. What an event gave has that event's position and the number 0. What a press gave has the position of the last of the script's events that is known for the run when it starts, settled or not, and one more than the highest number read at that position over all machines. So an event that was waiting to be tried again does not cover a press that came after it.

Foundry reads these records over all machines. An event is settled when any of them has its `id` as answered or as dropped, and one that any has as answered is not shown as dropped. The badge shown is the one with the highest place, and so are the facts, and "none" given by `null` or `[]` has a place as any other. The machine's id breaks a tie. So a message with no badge changes no badge, an answer to an older event never covers a newer one, and a new coordinator goes on from what has reached it. The records go when the run's do.

**Nothing a script shows is given to a session.** It is in no brief, no Director question and no digest.

## Where it shows

| Place | What |
|---|---|
| A run's card | The badge of each script, with the script's name when pointed at. The first 2, then "+1" |
| A run's peek, and Jump to | Its facts and its actions |
| Its settings page, and Jump to | Its link |
| Settings | Its page, its entry in the menu, and its row on the Plugins page ("Settings pages") |

A merged run has no card on the board. What a script answers to `pull_request.merged` is seen on its settings page.

## Adding one

1. `foundryd plugin add <folder>`, the command #2804 is building, shows the name, the version, the command and the secrets, and says: "This script runs as you, with no sandbox. It can read and change anything you can." After a yes it copies the folder to `$FOUNDRY_HOME/scripts/<name>/<digest>/`, read-only. Checks stay in `plugins/`. The digest and the rule about links are those of plugins.md, "The package".
2. A person turns it on, on its settings page, for the projects they choose. The fleet's settings hold its name, its digest, the manifest of that digest, its switch, its settings' values, and its projects. Each project has an id, which is new whenever the script is turned on or added there and at each new version, and for each event the script asks for, the time from which it is sent.

- **It starts from now.** Turning it on and adding a project give a new time, and events with an `at` before it are not sent. An event that a new version asks for and the old one did not has the time of that change. These times and the 24 hours decide only what is still sent. They order nothing.
- **A new version goes on where the old one was.** It gets the events the old one had not settled, with five tries of its own, and those that sync late. It never gets one the old one answered, or failed until it was dropped. Its badge, facts and presses start empty.
- **Turning it off, or taking a project away, gives up what it had not answered.** Those events are not sent, then or when it is turned on again, and are not counted as dropped. The page says so, and how many it knows of, before the change is saved.
- **Turned off,** it hides everything it shows on runs and gets no events. Its page and the item for dropped events stay.
- `foundryd plugin remove <name>`, which #2804 builds for checks, stops a script and removes it and its secrets from that machine, after a yes. Taking it off the list in Settings turns it off for the fleet.
- **Any machine can draw it.** A machine reports each script it holds in `MachineHeld`, as it does a check, with the digest and the manifest. That record syncs, so a machine without the script has what the menu, the page and **Use this version** need. Turning a script on, and **Use this version**, copy the manifest into the fleet's settings. From then on its page, its buttons, its link and the check of a saved value are made from that copy, on every machine, even when no machine that holds the script can be reached. `plugin add` refuses a `plugin.json` over 32 KB.
- A new version is another `plugin add`, and then **Use this version** in Settings. A machine that holds another digest does not run it.
- On a fleet it is added on each machine that can coordinate. Settings names the ones that lack it. While one of those coordinates, the script waits, and its row says why.
- No skill Foundry ships adds or turns on a script, and the Director cannot. Foundry cannot prove that a person ran a command, and does not claim to.

**Safe mode.** `foundryd plugin safe-mode on` stops every script on this machine at once and then across the fleet, and hides what scripts show, buttons and links included. `off` brings back both, with each script's own switch as it was. It works when the web does not, and prints the machines that have not confirmed. Checks, trackers and Foundry's own plugins are not touched.

## Building one

- `foundryd plugin new <name>` writes a folder whose script sets a badge when a pull request opens. It is Python and needs nothing but `python3`.
- `foundryd plugin try <folder> [--event <event>] [--action <id>] [--set <id>=<value>]` runs it once on a sample event with its settings' defaults, prints what each place would show, its settings page as a list, its log, and any field that breaks a rule by name. It needs no install and no daemon, and Foundry touches no run. The environment is made by the code that makes the real one, with the machine's secrets for that script when they are set, and it names the ones that are not. The script itself runs as you, so what it does outside Foundry is real, and the command says so first.
- `docs/guide/contracts/` holds a JSON Schema for the manifest, the input and the answer, made from the Rust types. A test fails when one is stale.
- The guide has three examples: a badge, a script that sends each event on to an HTTPS address with a signature, and one that waits for a preview.

# Settings pages

Drawn in `~/Documents/foundry-board.pen`, sections 03, 07, 08, 09 and 15. A plugin's page is reached in two ways: its own entry in the Settings menu, and its row on **Integrations → Plugins**.

## The menu

| Group | Plugins in it |
|---|---|
| Intelligence | Director, Council |
| Review Gates | Council Review Gate |
| Integrations | Vims, then each script that a machine holds or the fleet lists, by name |

- An entry has the plugin's name and one line on its state. For a script that is "On · 2 projects", "Off", "Failing" or "Not on the machine that coordinates".
- Roadmap has no page of its own. Its settings are where they are drawn: the Trackers table on the Plugins page, and **Issues** in a project's Workflow.
- Review Gate is not a plugin, and keeps its page.

## A page of Foundry's own

Each of the five that has a page keeps the one drawn for it, as a React component: Director's responses and limits, Council's members, Council Review Gate's seats and lenses, Vims's pool and tokens. #2784, #2787, #2788 and #2800 build them, and this spec changes nothing they build.

What changes is how Settings finds them. Each plugin registers its page in one table: its name, its group, its address, its line of state, what Jump to finds in it, and its component. The menu, the Plugins page, the dialog on the phone and Jump to are made from that table, and no other part of Settings names a plugin.

## A script's page

Foundry draws it from the manifest, the fleet's copy or the one a machine reports ("Adding one"), with the parts those pages use. The script sends no HTML and writes no code for it. From the top:

1. **The name,** `about`, and the switch.
2. **Its state:** the version and digest, the machines that hold it, the last failure, and **Use this version** when a newer one was added.
3. **Projects** it is on for.
4. **Its settings,** in the order of the manifest, each with its label and `help`.
5. **Secrets by machine,** when it names any: each machine that can coordinate, whether each secret is set there, and **Set** or **Manage**, as Vims has for its tokens. A value is never shown.
6. **The events that were dropped,** when there are any, each with its run and why.
7. **The last 20 starts** on the machine that coordinates, each with what started it, its message, and its log.

A script with no `settings` has the same page without part 4.

| `type` | Drawn as | Rules |
|---|---|---|
| `switch` | On and Off | `default` is `true` or `false` |
| `choice` | Buttons side by side for up to 4 options, a menu for more | 2 to 20 `options`, each at most 40 characters |
| `number` | A number with − and +, and its `unit` | Whole, from `min` to `max` |
| `text` | One line | At most 500 characters |

- A setting needs `id`, `label`, `type` and `default`, and the default has to pass its own rules. An `id` is letters, digits and `_`. At most 20 settings, a label of 40 characters and a `help` of 120.
- `"section": "Limits"` puts a heading over a setting and those after it.
- `"per_project": true` lets a project have its own value. The page then has **Project overrides**, as the Director's has: the projects on the left with their value, and **Use default** to take one away.
- Values are saved through the review bar, as every setting is. They are in the fleet's settings, so they are the same whichever machine coordinates. The daemon checks each against the manifest and refuses one that breaks it, by name.
- A saved value reaches the script at its next start. It starts nothing, and does not make the script start afresh.
- A new version keeps each value whose `id` is still there and still passes. For any other the default is used, and the page says which.
- **A secret is never a setting.** Settings sync and are shown. Secrets stay on their machine, under `secrets`.

What this cannot draw is a table that grows, such as Council's members, or a diagram. A script that needs one waits for "Later".

## On a phone

The same parts in one column, as the `Mobile ·` frames have them, with no sideways scroll.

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
| Roadmap | What is there to build | The tracker contract and its client (#2813 to #2820) | None: its client starts out behind its boundary | The project's tracker connection |
| Council Review Gate | Is this head fit to merge | `CouncilHost`, and the common result (#2806) | The merge rule reads each seat's vote, whether the pass was clean, and the CI attempt. The common result holds none of these | The project's list of reviewers |
| Vims | Run this work somewhere else | `Worker`, `HostWorker`, `HostSource` | `Worker` also starts the council, the Director, the arbiter and the Release Manager | **Overflow to Vims**, for each project |
| Council | What should we decide | Nothing yet ([council-decisions.md](council-decisions.md)) | It shares its seats with Council Review Gate | Its members and its settings |
| Director | What now, for a stopped run | `SessionHost`, and the Director's modules | It is in the store, the runs and the sync, with a token and threads of its own | **Run the Director**, for the fleet |

- How each is chosen and turned on does not change.
- **Council Review Gate's evidence.** Where today's rule for merging with no person asks for the council's evidence, Council Review Gate gives it beside the common result, tied to the head, the base and the attempt it looked at. With any of it missing, that pull request is not merged with no person. Review Gate, the shadow review, `review: off` and a merge by a person stay as they are, and so does the rule, in the core.
- **Council and Council Review Gate** are two plugins that use one module for seats. The council in a project's list of reviewers is Council Review Gate. Council answers questions and does not review. Until H gives each its own row on the Plugins page, the Council row there covers both.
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
| `GET /` | `home`: an `https` address | A link on the tracker's row on the Plugins page, and in Jump to, with the tracker's name. It opens in a new tab |
| `GET /issues/{key}` | `facts`: as a script's, with the same limits | In the run's peek, under the tracker's name, beside the ticket's state, assignee and blockers |

Facts from a tracker are not given to a session. Neither field changes what #2813 to #2820 build.

## What this replaces in plugins.md

| There | Here |
|---|---|
| PL2: only a check is a program Foundry runs | A script is one too |
| Events: `id` is the run and `seq` | `id` is the key of the event's ledger line ("What is kept"). `seq` stays, as the event's position when it is sent. #2801 built the old `id`, and #2847 changed it before anything was sent with it |
| PL15 and "Built-in plugins": nothing in their code changes, and there are three | "Foundry's five". That they share no interface stands |
| Listeners (#2802, #2803): their contract, their secret, `LISTENERS_SINCE`, their fake, their guide page, the exit criterion and acceptance criteria 1 and 2 | Scripts, with `SCRIPTS_SINCE`, "Testing" and acceptance criteria 2 and 3 here. An example in the guide sends events on to an address. #2802 and #2803 were closed as replaced, and #2843, which held them, with them |
| Settings, and criterion 17: Director, Council and Vims sit under Plugins in the menu | "The menu". #2800 builds it this way, and plugins.md now has the same groups |
| The Listeners section on the Plugins page | A Scripts section in its place: the name, version, projects and state, and a row opens the script's page |
| A digest is changed for each project | Still so for a check. A script has one digest for the fleet |

plugins.md is changed to match in the pull request that brings this spec. Everything else stands: PL1 with a script in a listener's place, PL3, the stages, the list of reviewers, the common result, the twelve events and the rest of their payload, checks, the build workflow and trackers. No issue being built changes. The draft in #2830 is dropped.

## Changes to other documents

- `AGENTS.md`: "One binary per machine" gains scripts as an exception. The token invariant says that Foundry hands no script a GitHub token, and that a script runs as the user and could find one. A row is added to the area table.
- `docs/guide/` gains a page on scripts. There is none on listeners to replace.
- [director.md](director.md), [P2c-vims-host.md](P2c-vims-host.md) and [council-decisions.md](council-decisions.md) change with this spec: each gives its page's place in the menu as "The menu" has it. The menu in [P3-settings.md](P3-settings.md) (S1 and its routes) changes with #2800, which builds it.

## Protocol and mixed builds

- `SCRIPTS_SINCE` gates the fleet's list of scripts with their manifests, the scripts in `MachineHeld`, and their records. The list cannot be changed while the acting coordinator is older.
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

A page of a script's own HTML waits until a script needs more than facts, a link and its settings page. What was settled for it:

- It is HTML in a frame with `sandbox` and no `allow-same-origin`. Its files are served with `GET` only and a `Content-Security-Policy: sandbox` header, so opening the address by itself gives it no more than the frame does.
- It talks to its own script through the page around it, and to nothing of Foundry's. No secret reaches it.
- `guard.rs` goes on refusing `Origin: null` on every API route.

## Cut

| Issue | What | After |
|---|---|---|
| A | The package with its settings, `plugin add` for a script, its manifest in `MachineHeld`, `plugin new`, `plugin try`, the schemas | #2804 |
| B | Running one: the event's `id` from its ledger line, events, tries, records, safe mode, the two attention items | A, #2801 |
| C | The badge, the facts and the link | B |
| D | A script's settings page, its entry in the menu, project overrides, secrets by machine, and the Scripts section of the Plugins page | B, #2800 |
| E | The guide with its three examples, and the 10-minute test | C, D |
| F | Actions | E |
| G | `home` and `facts` from a tracker | C, #2819 |
| H | The one table that the menu, the Plugins page and Jump to are made from, with the pages of Foundry's own in it | D, #2784, #2787, #2788 |
| I | The list of files that name the five, in `module_graph.rs` | #2806 |
| J | Roadmap takes the test: a fake issue source in the tracker client's place, with the claim and Ready rules held | #2819, #2820 |
| K | Council Review Gate's spec, then its move | I, #2788 |
| L | Vims's spec, then its move | K |
| M | Council's spec, then its move | L |
| N | Director's spec, then its move | M |

A to F and H are the first release, and ship with none of the others. C, D and F need drawn frames before they are filed. Foundry's own pages are drawn. A script's page, its **Project overrides**, and the Scripts section are not, in light, dark and on a phone.

## Testing

- A fake script does what it is told to: a hang, a crash, bad JSON, too much output, a child process left behind, a late answer. With each, a recorded run has the same steps as with no script.
- A coordinator that takes over sends each event that is not settled, goes on with the count of tries, and shows the badge.
- One that takes over with only some of the records answers a newer event, and the older machine comes back: every machine shows the newer badge, and a badge that was taken away stays away.
- An event that fails and is tried again never covers the answer to a later one, or to a press made while it waited. After a takeover, a later press covers an earlier one.
- An older coordinator's lines sync after the new one has sent events of its own. No `id` changes, no two events have the same one, nothing settled is sent again, the late public events are sent once, and their answers cover no newer badge.
- A daemon that dies in the middle of a press and starts again on the same machine, with the lease still its own, ends that press as not known and gives the buttons back.
- A daemon that is killed in the middle of an event takes the script and its children with it, and the next one sends that event again only once they are gone. A keeper that is killed takes its script with it too. A script that ends the daemon each time is started five times for an event and no more.
- An event is dropped and the next one is answered: the item for the drop still stands, and the one for failures is gone. It stands when a new version answers a later event of the same run, and another machine shows it with its reason. After it is dismissed, another drop raises it again.
- A version changed between two tries, or while events wait: the new version gets each unanswered event, with one that syncs late, and none that was answered or dropped. An answer that syncs after another machine dropped the event takes it off the list. An event only the new version asks for is sent from the change on.
- A machine that does not hold a script draws its page and buttons and refuses a value that breaks its manifest, also while the machines that hold it are offline.
- A machine that loses the lease stops its scripts, and a press it was running is not run again. When it dies in the middle of a press, the buttons come back and say what is not known.
- The environment a script gets has only the names listed. Its secrets are in no log, record or answer.
- A saved value that breaks the manifest is refused by the daemon, not only by the page. A new version that drops a setting or narrows it falls back to the default.
- The values of a secret are in no page, setting or answer of the API.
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
11. A script that is turned off or removed shows nothing on a run, and one that is turned on gets nothing from before.
12. Each of the five passes "What makes one a plugin", Roadmap in J and the others in the change that moves them.
13. A script with a setting of each type has a page that shows and saves them, on a computer and a phone, and its next start gets the saved values. A project with its own value gets that one.
14. A script's page and its menu entry are there as soon as it is added, with no change to Foundry and no restart.
15. A plugin in the one table is in the menu, on the Plugins page and in Jump to, and a test fails when another file of Settings names one.

## Open questions

None block A to J.
