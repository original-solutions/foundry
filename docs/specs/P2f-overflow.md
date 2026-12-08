# P2f: Overflow

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft 2026-12-09. Drafted by Claude from Tom's brief in #1186, against `main` at `37b7f789`. It changes P2 (`docs/specs/P2-factory.md`), P2c (`docs/specs/P2c-vims-host.md`), P2e (`docs/specs/P2e-vims-pool.md`) and pool pressure (`docs/specs/pool-pressure.md`). Each rule it changes is cited where it changes it. See [docs/specs/README.md](README.md) for build status.

## Why

Today a project builds on one host. Its fleet switch (`factory:<project>`) builds it on Tom's machines. Its Vims switch (`host:<project>`) builds it on Vims. Turning both on leaves the project idle (P2c, "Settings and sync").

On 2026-12-08 the supplier portal sat idle. Its Vims switch was on and its fleet switch off. `host:vims.vcpu_limit` was 2, and its template takes 4 vCPU. So Vims never had room, and the machines had room but were not asked.

P2e's "Later: overflow" waited for a project that had shown, on the Factory view, that it waited for machine room while a run slot was free. That entry condition was dropped on 2026-12-08: the idle supplier portal is the case it waited for, the other way round.

## Goal

A project chooses where it builds: **Machines**, **Vims** or **Machines and Vims**. With Machines and Vims, each claim goes to a fleet machine when one has room, and to Vims when no machine has room and Vims has. A run stays on the host it was claimed on until it ends.

Exit criterion: tc-supplier-portal-v2 runs on Machines and Vims for a day with `max_runs` above what its machines hold. In that day, at least one claim goes to a machine and at least one goes to Vims, each of those runs ends at `pr-open` or `stuck`, and no ready issue waits while a run slot is free and either host has room.

## Scope

In:

- One factory switch per project, with its pause, and a host choice beside it.
- The claim of a Machines and Vims project, reusing the pass's machine pick and P2c's Vims room check.
- Runs that finish on their host after the choice changes.
- The rules for saving each choice, and for changing it while runs are live.
- Settings → Projects and the Factory view.

Out:

- Per-project weighting between the hosts.
- A Vims-first preference. Machines always go first.
- Moving a live run between hosts.
- A third host. The choice is written for the fleet and Vims.

## Decisions

| # | Question | Decision |
|---|---|---|
| O1 | Switches | One factory switch per project, on or off, with its pause, and a host choice: Machines, Vims, or Machines and Vims. With the factory off the choice is kept and does nothing. The Settings → Projects "Factory" switch means the factory is on, whichever host is chosen |
| O2 | Stored form | The two `on` fields stay the stored form, so an older build reads each choice as it reads today's switches. With the factory on, the choice is Machines while only `factory:<project>` is on, Vims while only `host:<project>` is on, and Machines and Vims while both are on. A new field, `ProjectFactory.hosts`, keeps the choice while both are off |
| O3 | Where a claim goes | With Machines and Vims, a claim goes to a fleet machine when one has room. Otherwise it goes to Vims when Vims has room under `host:vims.vcpu_limit`. Otherwise it waits |
| O4 | When the host is chosen | At the claim. The run keeps it for its whole life, every round included: its gate, its resumes, its feedback rounds and its wakes |
| O5 | The gate | A Vims run's gate keeps P2c V6: a fresh closed-egress workspace with no credential, at the pull request's head. A fleet run's gate stays as P2 has it, with CI as the gate where `ci-gate.md` applies |
| O6 | A lost Vims create | Settled, and its workspace removed, before the work goes anywhere else. An issue whose last run has a Vims create unsettled or a Vims workspace still to be removed is not claimed again on either host until both are done |
| O7 | Limits | `max_runs` and `max_gates` stay one fleet-wide limit, which runs and gates on both hosts count against (P2c V9, unchanged) |
| O8 | Both switches on | The project builds on both hosts. P2c's rule that a project with both switches on is left idle goes |
| O9 | Protocol | `OVERFLOW_SINCE`, `PROTOCOL + 1` on the day it is built. Making Machines and Vims is refused unless every machine in the machine list speaks it |
| O10 | Changing the choice while runs are live | Each live run finishes on its host. No run moves |
| O11 | ADR 0023 | Kept. Its decision stands with a new reason, and the Settings cut updates its Context |

## Settings and sync

### The shape

- `factory:<project>` (`ProjectFactory`) gains `hosts`, the choice kept while the factory is off: `machines`, `vims` or `machines_and_vims`. It is `#[serde(default)]`, skipped when it is `None`, and optional in TypeScript. It is read only while both switches are off. While either switch is on, the switches give the choice and `hosts` is ignored.
- A copy with both switches off and no `hosts` reads as Machines. That is every copy written before this change with both off, since P2 had no other host.
- A copy written before this change with both switches on reads as Machines and Vims. P2c left such a project idle; with this change it builds on both hosts, under the checks each pass makes ("Claiming").
- The pause. The project is paused while the switch that is on is paused. With Machines and Vims the web keeps both pauses the same by sending both. When they differ, as an older build's save can leave them, the project is paused if either is paused. The pause is read from `factory:<project>.paused` while both switches are off, which is what Settings shows. An edit that turns a switch on carries the pause Settings shows.
- `OVERFLOW_SINCE` is a protocol constant, set to `PROTOCOL + 1` as `main` has it on the day it is built, and `PROTOCOL` rises to it. It names the build that reads both switches on as Machines and Vims, drives each run by its own host and judges edits by this spec. `hosts` needs no stripping for an older peer: a field an older build does not know parses there and is dropped.

### What an older peer sees, and may write

A peer below `OVERFLOW_SINCE` and at `HOSTS_SINCE` or above reads the switches as P2c says:

- Machines is a fleet project and Vims is a Vims project, as today.
- Machines and Vims has both switches on. Such a peer, as coordinator, leaves the project idle and says why (P2c, "Settings and sync"). Its Settings shows "both" and its idle text. So an older build never builds a project whose choice includes Vims on the fleet, and P2c's rule that a build which does not know about Vims never builds a Vims project on the fleet holds. Vims alone still keeps `factory:<project>` off (P2c, "Settings and sync": "Its P2 switch, `factory:<project>`, stays off"), and Machines and Vims has it on only for builds that read both switches.
- An older peer that saves `factory:<project>` drops `hosts`. Its save leaves a project with both switches off reading as Machines. That is a stated limit, as P2's priority reset by an older build is: no strip and no merge rule.
- An older peer may turn either switch off, or turn one on. Its edit is judged by the acting coordinator. A coordinator at `OVERFLOW_SINCE` judges it by this spec. One below judges it by P2c and drops `hosts`, and refuses both "cannot turn the fleet switch (factory:<project>) on while the vims switch (host:<project>) is on" and "cannot turn vims on while the fleet switch (factory:<project>) is on", so no edit passed to an older coordinator makes Machines and Vims.
- An older peer can never make Machines and Vims through a coordinator at `OVERFLOW_SINCE` either, since that coordinator refuses it while any machine in the list speaks below `OVERFLOW_SINCE`, the older peer included.

### The operating rule

P2c's operating rule (while any Vims switch is on, every machine stays on `HOST_GATES_SINCE`) is extended: while any project's choice is Machines and Vims, or any project has a run that has not ended on a host its choice no longer includes, every machine in the fleet stays on `OVERFLOW_SINCE`. A machine is added only on a build that speaks it. A coordinator below it leaves a project with both switches on idle, and reads a claim naming `vims` on a project whose Vims switch is off as another factory's (`pass.rs` and `runs/start.rs` check the claim's target against the project's host). That is an operating rule, since an older coordinator can enforce nothing about a choice it does not know.

## Saving a choice

### What Machines and Vims needs

The edit that makes Machines and Vims is the one that turns the second switch on. It is refused unless all of these hold. Each refusal is the first that fails, in this order, and names the field it is about:

1. A Vims template that is not blank. P2c's "cannot have vims on with a blank template", field `template`.
2. `host:vims.login` is set. P2c's `NO_FLEET_LOGIN`, "cannot turn vims on while host:vims.login is blank", field `login`.
3. The same GitHub login on both hosts: `factory:<project>.logins` is exactly one login, and it is `host:vims.login`, compared without case. Refused as "cannot build on machines and vims while factory:<project>.logins is not host:vims.login alone", field `logins`.
4. P2c's turn-on checks, unchanged and in P2c's order: `NO_TOKEN`, `vims github` for the repo's organisation, the template and gate template checks, the `factory-build` skill, `NOT_ON_GITHUB`, and every machine on `HOST_GATES_SINCE`.
5. Every machine in the machine list speaks `OVERFLOW_SINCE`, read as P2c's `HOST_GATES_SINCE` check reads it. Refused as "cannot turn machines and vims on while machine {machine} speaks protocol {speaks}, below {OVERFLOW_SINCE}", or "cannot turn machines and vims on while the protocol of machine {machine} is not known", field `on`.

These run whichever switch is the second. When the second is the fleet switch, the Vims checks of steps 1, 2 and 4 are made again, since the stored Vims switch passed them at its own turn-on and may no longer.

While the choice is Machines and Vims, an edit of `factory:<project>.logins` that breaks step 3 is refused with the same text. An edit of `host:vims.login` is not refused for it. Each pass checks step 3 again ("Claiming").

### Changing the choice

The web sends each change as edits of single keys, since each edit writes one key (`Edit::key()`). It keeps ADR 0023's order: when the change turns Vims off, the Vims edit goes first; otherwise the factory edit goes first. A refused first edit sends no second. So a swap between Machines and Vims passes through off, never through Machines and Vims, and never needs that choice's checks. A pass that falls between the two edits sees the project off and claims nothing for it.

| From | To | Edits, in order | While runs are live |
|---|---|---|---|
| off | Machines | factory on | P2, unchanged |
| off | Vims | Vims on | Allowed. A fleet run that has not ended finishes on its machine |
| off | Machines and Vims | factory on, then Vims on | The Vims edit needs "What Machines and Vims needs" |
| Machines | Vims | factory off, then Vims on | Allowed. Fleet runs finish on their machines |
| Machines | Machines and Vims | Vims on | Needs "What Machines and Vims needs" |
| Vims | Machines | Vims off, then factory on | Vims off is refused while the project has a run that has not ended or a workspace still to be removed, and nothing changes. To move now, choose Machines and Vims, save, then choose Machines |
| Vims | Machines and Vims | factory on | Needs "What Machines and Vims needs" |
| Machines and Vims | Machines | Vims off | Allowed. Vims runs finish on Vims |
| Machines and Vims | Vims | factory off | Allowed. Fleet runs finish on their machines |
| Machines | off | factory off | Refused while the project has a Vims run that has not ended or a Vims workspace still to be removed. Otherwise P2, unchanged |
| Vims | off | Vims off | Refused while the project has a run that has not ended or a workspace still to be removed, as P2c has it |
| Machines and Vims | off | Vims off, then factory off | Vims off is allowed. Factory off is refused while a Vims run has not ended, which leaves the project on Machines, with the refusal shown |

Turning the factory off also sends `hosts` with the choice Settings shows, in the factory edit, after the Vims edit when Vims goes off.

### P2c's refusals, one by one

| P2c rule | Fate |
|---|---|
| "Turning Vims on is refused while the project has a fleet run that has not ended" ("Settings and sync"), with its list of runs and the steps Settings gives | **Goes** at `OVERFLOW_SINCE`. A fleet run that has not ended finishes on its machine ("Live runs"). `REFUSED_RUNS_SINCE` and `Refusal.runs` stay on the wire, since a coordinator below `OVERFLOW_SINCE` still makes this refusal, and Settings still shows the list and its steps when a refusal carries one |
| "A protocol 8 coordinator that finds both of a project's switches on leaves the project idle and says why" | **Goes**. Both on is Machines and Vims |
| "cannot turn vims on while the fleet switch (factory:<project>) is on" and "cannot turn the fleet switch (factory:<project>) on while the vims switch (host:<project>) is on" | **Go** at `OVERFLOW_SINCE`. The turn-on makes Machines and Vims, under "What Machines and Vims needs" |
| "Removing a project, turning Vims off or changing either template is refused while the project has a run that has not ended, `pr-open` and `stuck` included, or a workspace still to be removed" ("When things go wrong") | **Changes**, split by what the edit does: |
| — removing a project | **Stays**: refused while any run of the project has not ended, on either host, or a workspace is still to be removed |
| — turning Vims off while the fleet switch is on | **Changes**: allowed with live Vims runs, which finish on Vims |
| — turning Vims off while the fleet switch is off | **Stays**: refused while any run has not ended or a workspace is still to be removed, with P2c's text |
| — changing either template | **Changes**: refused only while a Vims run has not ended or a Vims workspace is still to be removed, with P2c's text. A fleet run uses no template |
| — turning the fleet switch off while the Vims switch is off (new) | Refused while the project has a Vims run that has not ended, as "cannot turn the factory off while the project has a vims run that has not ended", or a Vims workspace still to be removed, as `still_to_remove` words it with the action "turn the factory off". Field `on`. Nothing else would drive those runs or remove their workspaces, which cost money by the hour |
| "A project is not removed while its Vims switch is on" | **Stays**, and covers Machines and Vims |
| "Turning Vims on needs a template that is not blank" | **Stays**, for Vims and for Machines and Vims |
| `login` written at turn-on from `host:vims.login`, and checked again each pass | **Stays**. With Machines and Vims, a failed check rules Vims out and leaves the machines building ("Claiming") |
| "Turning Vims on is refused unless every machine in the machine list speaks `HOST_GATES_SINCE`" | **Stays** |
| "cannot change a project's repo while its vims switch is on" | **Stays** |
| The operating rule on `HOST_GATES_SINCE` | **Stays**, extended ("The operating rule") |

## Claiming

`Pass::claims` keeps its order (pool pressure PP9). For a project on Machines it is P2's, unchanged. For one on Vims it is P2c's, unchanged. For one on Machines and Vims it changes as follows.

- **Vims's steps rule Vims out, not the project.** P2c's waits before the loop ("host vims does not answer, so nothing is claimed" and "a step waits on vims, so nothing new is claimed: {why}"), and any of P2c's claiming conditions that fails ("Claiming": the sign-in, the login, the templates, the skill), take Vims out of this pass's claims and nothing else. Step 3 of "What Machines and Vims needs" is checked here too. Machine claims go on. This narrows P2c V10 and P2c "When things go wrong" ("While any step of the project waits on such a refusal, no new claim starts for it"): no new claim goes to Vims while a Vims step waits on a refusal, and claims go on to machines.
- **The pool.** Pool pressure's gateway hold applies unchanged, before either host is asked (PP7: one check whichever host the run goes to; PP9: right after `postponed`). A held issue goes to neither host, keeps PP's text, and does not make the project waiting.
- **The run slot.** Unchanged (P2c V9, O7). Without one the issue is left with P2's reason.
- **The pick.** Machines go first. The claim asks `placing::place_claim` as P2 does, with the machines kept for stronger waiting projects kept as P2 has it. On `Ok` the claim goes to that machine. On `Err`, the claim asks Vims for room with P2c's `host.room(false)`, unless Vims is ruled out. With room it goes to Vims (`Target::Host(Vims)`), as a Vims project's claim does. Without, the slot is given back and the issue is left, so the project is waiting and machines are kept for it. This changes P2 F7 and P2's "Claim" step ("Only when placement has a machine under its limits that holds the project's login"), and P2c's "Placement is not asked for a Vims project": a Machines and Vims claim needs a machine, or Vims's room.
- **Machines kept for a stronger project.** When every machine was kept for a stronger waiting project, the claim may still go to Vims. Vims is not kept for anyone.
- **The pass's memory.** A pass that found no machine (P2's cached `no_machine`) asks Vims next for each later issue, instead of leaving it. A pass that found no Vims room (P2c's cached `no_room`) does not ask Vims again. An issue is left without a read of its blockers only once both are cached.
- **Waiting.** A claim that went to Vims does not make the project waiting. This adds to P2's rule ("A claim that placement gave a machine … does not make it wait"). An issue left for want of both hosts does.
- **The reason.** While an issue waits on both hosts, the ready issue's reason in the status, which P2 gives as "no machine can take it now: {reasons}" or "waiting behind {names}", gains ", and Vims cannot take it: {why}". `{why}` is P2c's room reason, "host vims does not answer", "a step waits on vims: {why}", or the text of the condition that failed. For example, with every machine full and the supplier portal's 4 vCPU template against a limit of 2: "no machine can take it now: {reasons}, and Vims cannot take it: host:vims.vcpu_limit: 0 of 2 vCPU in use by running workspaces, and the template takes 4".
- **Room order.** A Vims claim still comes last in a pass's room, after wakes, gates, resumes and feedback rounds (P2c "Claiming", P2e "Admission"). Unchanged.
- **Priority.** P2's score counts the project's runs on both hosts.
- **Factory idle.** P2's "factory idle" item is raised for a Machines and Vims project by P2c's rules on Vims (unreachable for three passes, or a step waiting on a refusal for three passes), naming Vims, since a Vims run of it may be held. A Vims condition that fails alone does not raise it while machines take claims: it is the reason on the ready issues.
- **A lost create (O6).** An issue whose last run has a Vims create that Vims has not answered, or a Vims workspace still to be removed, is not claimed on either host. It waits with "its last run's Vims workspace is still to be removed".

## Live runs

- **A run is driven by its own host.** Each run's host is the target its claim marker names (`<!-- foundry:claim <run> <target> -->`): a machine, or `vims`. Its gate, resumes, feedback rounds and wakes go to that host: through placement, or CI as the gate, for a fleet run, and through Vims under V6 and P2e's room order for a Vims run. This replaces the project-wide `host` the pass reads today for a run's pause, its claim mode, its order and its gate.
- **A project's hosts.** The pass watches a project with its Vims host while its choice includes Vims, or while it has a Vims run that has not ended or a Vims workspace still to be removed. It drives the fleet runs of a project whose choice is Vims, as it drives a fleet project's. A run on a host the choice no longer includes is draining: it goes on to its end, and no new claim goes to that host.
- **Whose claim is whose.** A claim naming `vims` on a project whose choice is not Vims, and a fleet claim on a project whose choice is Vims, are the project's own while that run has not ended. `pass.rs` and `runs/start.rs` read the project's choice and its draining runs, not its Vims switch alone, before they call a claim another factory's.
- **The status.** `LiveRun.host` is set for each Vims run and absent for each fleet run, as P2c has it. A Machines and Vims project has both in its `runs`. `FactoryStatus` keeps its list of workspaces still to be removed.
- **The pause.** Pausing claims stops new claims on both hosts. Live runs carry on, as P2 has it.

## UI

### Settings → Projects

The project's table row:

- **Factory**: the switch reads "On" while either switch is on, else "Off". Its label stays "Factory for <project>", and its help stays "Build this project's labelled issues."
- **Pause claims**: one switch, "Paused" or "Claiming", read as "The pause" says. Its help stays "Stop this project from claiming new issues. Runs already going carry on." A change sends each switch that is on, or `factory:<project>` when both are off.
- **Host**: a new select after Factory, labelled "Host for <project>", with the options "Machines", "Vims" and "Machines and Vims". It shows the choice "The shape" gives, also while the factory is off. A repo not on GitHub offers only "Machines". Its help: "Where this project's runs build. Machines and Vims takes a machine when one has room, and Vims when none has. A run stays on the host it started on."

The Vims block, shown when the row is opened:

- The "Host" readout row, its help "Where this project's runs build, read from the two switches: the fleet's, and Vims's." and its text "Both switches are on, so the project is idle until one is turned off. Turn one off." go. The Host select replaces them.
- The "Vims" row with its "Vims on" and "Vims off" switch, and the "Vims pause claims" row, go. The Factory switch, the Host select and the one Pause claims switch replace them.
- "Vims template" keeps its label, with the help "The Vims template a run's workspace is made from. Building on Vims needs one."
- "Vims gate template" and "Vims login" stay as they are.
- When the project's status has an idle reason, the block shows "Idle: <reason>" in amber, as the readout did.

Refusals show under the field they name, as P3's "Saving" has it. When the change from Vims to Machines is refused because a run has not ended, Settings adds: "Vims runs are still going. To move this project to Machines now, choose Machines and Vims and save, then choose Machines and save again. Each run finishes on the host it started on." The list of runs and its steps ("These runs end only while this project's Factory is on. …") show only for a refusal that carries `runs`, which only a coordinator below `OVERFLOW_SINCE` makes.

### The Factory view

- Each project on shows a line under its name: "Builds on Machines", "Builds on Vims" or "Builds on Machines and Vims". When it has draining runs, the line adds the count, as in "Builds on Machines. 2 runs still finishing on Vims."
- "Claims paused" shows when the project is paused as "The pause" says.
- Each run keeps its place as P2c and P2e show it: the machine's name and workspace link for a fleet run, "Vims" and its workspace name for a Vims run.
- A ready issue waiting on both hosts shows its reason from the status ("Claiming").

## ADR 0023

ADR 0023 (`docs/adr/0023-turning-vims-off-goes-first.md`) is not retired. Its decision, that `saveOne` sends the Vims edit first when a save turns Vims off and the factory edit first otherwise, stands. The refusal its Context cites, Vims turned on while the project has a fleet run that has not ended, goes with this spec. The order still matters for a new reason: it keeps a swap between Machines and Vims passing through off, so a swap never needs the checks for Machines and Vims, and a refused first edit leaves nothing half done. The Settings cut rewrites its Context to say this, citing P2f, and keeps its `## Code` list.

## Cut

In dependency order. Each cut ships alone and leaves `main` working.

1. **Each run on its own host.** `crates/foundryd/src/factory/pass.rs` and `crates/foundryd/src/factory/runs/start.rs`: a run is driven by its claim's target; a project's hosts are its switches and its draining runs; the checks of whose claim is whose read them. Nothing on the wire. On its own it changes nothing a person sees, since no change of choice yet leaves a run draining.
2. **Claims on both hosts.** `Pass::claims` in `crates/foundryd/src/factory/pass.rs`: both switches on is Machines and Vims; Vims's steps rule Vims out; machines first, then Vims's room; the pass's memory, the waiting rule, the reason, priority, factory idle and O6. On its own it builds a project whose switches are both on, which only a copy written before this change, or crossed saves, can leave.
3. **The settings shape and the coordinator's rules.** `crates/foundry-proto/src/messages.rs` (`OVERFLOW_SINCE`), `crates/foundry-proto/src/settings.rs` (`ProjectFactory.hosts`), `crates/foundryd/src/coordinator.rs` and `crates/foundryd/src/factory/vims/rules.rs`: "What Machines and Vims needs", the refusals "P2c's refusals, one by one" keeps, changes or drops, and the new one. Regenerates `web/src/generated/wire.ts`. Needs cuts 1 and 2, since it lets a choice change leave runs draining and lets a person make Machines and Vims.
4. **Settings → Projects.** `web/src/SettingsProjects.tsx`, `web/src/projectApi.ts` and their tests: the one Factory switch, the Host select, the one pause, `saveOne`'s edits, the copy, the refusal's added text. Rewrites ADR 0023's Context. Updates `docs/feature-map/settings-projects.md` with steps driven on the branch's own build. Needs cut 3.
5. **The Factory view.** `web/src/FactoryView.tsx`, `web/src/factory.ts` and their tests: the "Builds on" line, the pause and the draining count. Updates `docs/feature-map/factory.md` with steps driven on the branch's own build. Needs cut 1.

## Tests

No test spends a model call or Vims credit. Vims is the fake P2c's tests use.

### Cut 1

- A fleet run of a project whose choice is now Vims gates through placement, resumes and takes feedback on its machine, and its claim is not read as another factory's.
- A Vims run of a project whose choice is now Machines gates on Vims under V6, wakes and resumes there, its workspaces are removed, and its claim is not read as another factory's.
- While a run drains on Vims, no new claim goes to Vims.
- A Vims run's turn mode, pause and order come from the run's host, not the project's switches.

### Cut 2

- With both switches on and a machine with room, a claim goes to that machine and does not ask Vims for room.
- With no machine with room and Vims with room, the claim goes to Vims, and the project is not waiting.
- With neither, the issue is left, the project is waiting, machines are kept for it, and the reason reads "no machine can take it now: {reasons}, and Vims cannot take it: {why}", and "waiting behind {names}, and Vims cannot take it: {why}" when the machines were kept.
- With every machine kept for a stronger project and Vims with room, the claim goes to Vims.
- Vims not answering, a Vims step waiting on a refusal, a failed claiming condition and logins that are not `host:vims.login` alone each rule Vims out, and the claim goes to a machine with room.
- A pool hold (PP7) holds the issue from both hosts with PP's text, and asks neither.
- With no run slot, nothing is claimed on either host, with P2's reason.
- After the pass finds no machine, a later issue asks Vims; after it finds no Vims room, a later issue does not ask again; with both cached, the issue is left without a blockers read.
- Priority counts a project's runs on both hosts.
- "factory idle" is raised after three passes of Vims not answering, and not for a failed Vims condition while machines take claims.
- An issue whose last run has an unanswered Vims create, or a Vims workspace still to be removed, waits with O6's reason on both hosts.
- A project with both switches on, one paused, claims nothing.

### Cut 3

- `ProjectFactory` with `hosts` round-trips; a copy without it parses as `None`; one from a later build with an unknown field parses; `None` is not written.
- The choice read from each of the four on and off states, and from `hosts` while both are off, with no `hosts` read as Machines.
- Each step of "What Machines and Vims needs" refuses with its text and field, in order, whichever switch is turned on second, and the `OVERFLOW_SINCE` check for a machine below it and for one whose protocol is not known.
- An edit of `factory:<project>.logins` that breaks the login rule is refused while the choice is Machines and Vims, and allowed otherwise.
- Vims turned on with a fleet run not ended is allowed at `OVERFLOW_SINCE`.
- Vims turned off while the fleet switch is on is allowed with a Vims run not ended; while it is off, it is refused with P2c's text.
- A template change is refused with a Vims run not ended, and allowed with only fleet runs.
- The fleet switch turned off while the Vims switch is off is refused with a Vims run not ended, and with a Vims workspace still to be removed, and allowed with only fleet runs.
- Removing a project is refused with a run not ended on either host.
- An edit judged by a coordinator below `OVERFLOW_SINCE` keeps P2c's refusals (the fake older coordinator of P2c's tests).
- `wire.ts` is regenerated and the wire test passes.

### Cut 4

- The Factory switch reads On for each choice and Off with both switches off; the Host select shows the choice, also while off; a repo not on GitHub offers only Machines.
- Each row of "Changing the choice" sends its edits in its order, and a refused first edit sends no second.
- Turning the factory off sends `hosts`.
- The pause shows as "The pause" says, and a change sends each switch that is on.
- The Vims block has no Host readout, no Vims switch and no Vims pause; the template help reads as quoted.
- The refused change from Vims to Machines shows the added text; a refusal carrying `runs` still shows the list and its steps.
- The help and labels read as quoted.

### Cut 5

- The "Builds on" line for each choice, and the draining count.
- "Claims paused" for a project paused on either switch while both are on.
- A Machines and Vims project's runs show a machine for a fleet run and "Vims" for a Vims run.
