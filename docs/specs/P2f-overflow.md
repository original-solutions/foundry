# P2f: Overflow

Product: Foundry, a dark software factory that also runs manual sessions.

Status: amended 2026-12-14, building. Drafted by Claude on 2026-12-09 from Tom's brief in #1186. Amended on 2026-12-14 from Tom's decisions that day, against `main` at `ca1e77a3a`: Vims is overflow only, so the choice of Vims alone goes; a project shows one Factory switch and no pause; and there is no cap per project. It changes P2 (`docs/specs/P2-factory.md`), P2c (`docs/specs/P2c-vims-host.md`), and P2e (`docs/specs/P2e-vims-pool.md`), and cites pool pressure (`docs/specs/pool-pressure.md`), which it leaves unchanged. Each rule it changes is cited where it changes it. See [docs/specs/README.md](README.md) for build status.

## Why

Today a project builds on one host. Its fleet switch (`factory:<project>`) builds it on Tom's machines. Its Vims switch (`host:<project>`) builds it on Vims. Turning both on leaves the project idle (P2c, "Settings and sync"), and the coordinator refuses the second switch: "cannot turn vims on while the fleet switch (factory:<project>) is on".

On 2026-12-08 the supplier portal sat idle. Its Vims switch was on and its fleet switch off. `host:vims.vcpu_limit` was 2, and its template's machine takes 4 vCPU, more than the limit. So no Vims workspace of it could ever start, and the machines had room but were not asked.

Vims is overflow compute. The machines cost nothing extra, so they build first. Vims adds room for a project that has more ready issues than the machines can take, and only for a project that has a Vims template. A workspace exists only while its run needs it: it is made at the claim and removed when the run reaches `pr-open` (P2c, "How a run maps"). No workspace is kept waiting for work.

Settings also shows a project two switches that say nearly the same thing: Factory on or off, and Pause claims. A person reads "paused" as "off". They differ in one way: a paused project's runs carry on, and an off project's runs are left where they are, with nothing driving them. Nobody wants the second.

## Goal

A project shows one Factory switch. On, it claims. Off, it claims nothing new and its runs carry on to their end.

A project with a Vims template has a second switch, Overflow to Vims. With it on, each claim goes to a fleet machine when one has room, and to Vims when no machine has room and Vims has. A claim whose only machine with room is kept for a stronger waiting project waits instead. A run stays on the host it was claimed on until it ends.

Exit criterion: tc-supplier-portal-v2 runs with Factory on and Overflow to Vims on for a day, with `max_runs` above what its machines hold and `host:vims.vcpu_limit` at least its template's vCPU. In that day, at least one claim goes to a machine and at least one goes to Vims, each of those runs reaches `pr-open` or `stuck`, and no ready issue waits while a run slot is free and either host has room, except behind a stronger waiting project a machine with room is kept for. On the same day its Factory is turned off in Settings while a run is building, and that run still reaches `pr-open` or `stuck`.

## Scope

In:

- One Factory switch per project in the web, which writes the project's pause, and an Overflow to Vims switch beside it.
- The claim of a project with Overflow to Vims on, reusing the pass's machine pick and P2c's Vims room check.
- A project with runs on both hosts at once, each driven by its own host and its own host's login.
- Vims runs that finish on Vims after Overflow to Vims is turned off.
- The rules for turning Overflow to Vims on.
- Settings → Projects and the Projects modal.

Out:

- Building a project on Vims alone. Vims is overflow, and machines always go first.
- A cap on Vims workspaces per project. `host:vims.vcpu_limit` stays the one limit, for the whole account (P2c V10).
- Per-project weighting between the hosts.
- Keeping a Vims workspace for the next issue. Each run gets a fresh one, as P2c has it.
- Moving a live run between hosts.
- A third host.
- Driving the runs of a project whose `factory:<project>.on` is false. That stays as P2 has it. The web no longer writes it ("The shape").
- The fleet's own pause (`factory.paused`, Settings · Factory), Settings · Factory's status lines and the Flow board, which are unchanged ("UI").

## Decisions

| # | Question | Decision |
|---|---|---|
| O1 | Switches | The web shows one Factory switch per project, on or off, and no pause. An Overflow to Vims switch beside it. With the Factory off, Overflow to Vims is kept and claims nothing |
| O2 | Stored form | No new field. The Factory switch reads on while `factory:<project>` is on and not paused. Turning it off writes the project's pause, so its runs carry on, as P2 has a pause. Turning it on writes `on` true and the pause off. `host:<project>.on` is Overflow to Vims. While the Factory switch reads Off, the factory sends no merge of its own ([council.md](council.md), CN8, 11). |
| O3 | Where a claim goes | With Overflow to Vims on, a claim goes to a fleet machine when one has room. Otherwise it goes to Vims when Vims has room under `host:vims.vcpu_limit`. Otherwise it waits. A paused machine has no room, like a full one: overflow is about load, and it does not matter which machines are paused (Tom, 2026-12-20; settings-clarity SC10). A machine with room that is only kept for a stronger waiting project does not send the claim to Vims: the claim waits (#2319) |
| O4 | When the host is chosen | At the claim. The run keeps it for its whole life, every round included: its gate, its resumes, its feedback rounds and its wakes |
| O5 | The gate | A Vims run's gate keeps P2c V6: a fresh closed-egress workspace with no credential, at the pull request's head. A fleet run's gate stays as P2 has it, with CI as the gate where `ci-gate.md` applies. A run built on Vims is never a CI attempt, so the factory never merges it ([council.md](council.md), CN8, 3). |
| O6 | A lost Vims create | Settled, and its workspace removed, before the work goes anywhere else. An issue whose last run has a Vims create unsettled or a Vims workspace still to be removed is not claimed again on either host until both are done |
| O7 | Limits | `max_runs` and `max_gates` stay one fleet-wide limit, which runs and gates on both hosts count against (P2c V9, unchanged). Vims adds machine room, not run slots: it is used only when `max_runs` is above what the machines hold |
| O8 | Both switches on | The project builds on the machines and overflows to Vims. P2c's rule that a project with both switches on is left idle goes |
| O9 | Protocol | `OVERFLOW_SINCE`, `PROTOCOL + 1` on the day it is built. Turning Overflow to Vims on is refused unless every machine in the machine list speaks it |
| O10 | Turning Overflow to Vims off while Vims runs are live | Allowed. Each Vims run finishes on Vims. No run moves |
| O11 | ADR 0023 | Kept. Its order stands with a new reason, and the Settings cut rewrites its Context |
| O12 | Vims alone | Gone as a choice. A copy with only `host:<project>` on claims nothing and says why |

## Settings and sync

### The shape

- No field is added. `factory:<project>` keeps `on` and `paused`, and `host:<project>` keeps `on` and `paused`.
- **The Factory switch.** It reads on while `factory:<project>.on` is true and `factory:<project>.paused` is false. Turning it off writes `paused` true and leaves `on` as it is. Turning it on writes `on` true and `paused` false. So a project a person turned off in the web is, in storage, on and paused: the pass watches it, claims nothing for it, and drives its runs, as P2 has a paused project ("Paused claims stop new claims for a project or the fleet. Runs already going carry on").
- `factory:<project>.on` false still means what P2 says: the project is not watched and its fleet runs are not driven. It is the state of a project never turned on. The web no longer writes it. An older build's web and the API still can.
- **Overflow to Vims.** It reads on while `host:<project>.on` is true and `host:<project>.paused` is false. Turning it on writes `on` true and `paused` false. Turning it off writes `on` false and `paused` false. A copy with `host:<project>` on and paused, which an older build's web can write, makes no claim to Vims ("Claiming").
- The four states of the two `on` fields read as: both off, the project is not watched; only `factory:<project>` on, it builds on the machines; both on, it builds on the machines and overflows to Vims; only `host:<project>` on, it is watched as P2c watches it today, claims nothing, and its status gives the idle reason "only its vims switch (host:<project>) is on, and vims is overflow only, so nothing is claimed; turn its factory on". Its Vims runs that have not ended are driven on Vims.
- No project on Tom's fleet has only `host:<project>` on (read 2026-12-14).
- `OVERFLOW_SINCE` is a protocol constant, set to `PROTOCOL + 1` as `main` has it on the day it is built, and `PROTOCOL` rises to it. It names the build that reads both switches on as a project that overflows, reads only `host:<project>` on as a project that claims nothing, and judges edits by this spec.

### What an older peer sees, and may write

A peer below `OVERFLOW_SINCE` and at `MIN_PROTOCOL` or above reads the switches as P2c says:

- Only `factory:<project>` on is a fleet project, as today, paused or not.
- Both on: such a peer, as coordinator, leaves the project idle and says why (P2c, "Settings and sync"). So an older build never builds an overflow project's Vims share on the fleet, and P2c's rule that a build which does not know about Vims never builds a Vims project on the fleet holds.
- Only `host:<project>` on: such a peer, as coordinator, builds the project on Vims alone, as P2c has it. The operating rule below keeps such a coordinator out of the fleet.
- An older peer may turn either switch on or off, or write a pause. Its edit is judged by the acting coordinator. A coordinator at `OVERFLOW_SINCE` judges it by this spec. One below judges it by P2c, and refuses both "cannot turn the fleet switch (factory:<project>) on while the vims switch (host:<project>) is on" and "cannot turn vims on while the fleet switch (factory:<project>) is on".

### The operating rule

P2c's operating rule (while any Vims switch is on, every machine stays on `HOST_GATES_SINCE`) is extended: while any project's `host:<project>` is on, every machine in the fleet stays on `OVERFLOW_SINCE`. A machine is added only on a build that speaks it. That is an operating rule, since an older coordinator can enforce nothing about a rule it does not know.

## Turning Overflow to Vims on

The edit that turns `host:<project>.on` from off to on is refused unless all of these hold. They are P2c's turn-on checks in the order `coordinator.rs` makes them today, with two of today's refusals taken out, that of a fleet switch that is on and that of a fleet run that has not ended, and two checks added. Each refusal is the first that fails, and names the field it is about:

1. `NOT_ON_GITHUB`, unchanged.
2. `LOGIN_EDITED`, unchanged.
3. A Vims template that is not blank: "cannot have vims on with a blank template", unchanged.
4. P2c's dashed template check, unchanged.
5. `host:vims.login` is set: `NO_FLEET_LOGIN`, unchanged.
6. **The login rule** (new). The same GitHub login on both hosts: `factory:<project>.logins` is exactly one login, and it is `host:vims.login`, compared without case. Refused as "cannot overflow to vims while factory:<project>.logins is not host:vims.login alone", field `on`, so that Settings shows it under the Overflow to Vims switch.
7. Every machine on `HOST_GATES_SINCE`, and its protocol known, unchanged. Replaced by the protocol floor ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)): a machine below `HOST_GATES_SINCE` is refused at the hello, so this check is gone. Step 8 still refuses a machine whose protocol is not known.
8. **Every machine speaks `OVERFLOW_SINCE`** (new), read from each machine's open link, else its last copy of the settings, else the protocol its last link noted (ADR 0098). Refused as "cannot overflow to vims while machine {machine} speaks protocol {speaks}, below {OVERFLOW_SINCE}", or "cannot overflow to vims while the protocol of machine {machine} is not known", field `on`.
9. `NO_TOKEN`, unchanged.
10. The ask of Vims, unchanged: `vims github` for the repo's organisation, the template and gate template checks, and the `factory-build` skill. The skill check is dropped by [machine-skills.md](machine-skills.md) issue B (#1909, Tom 2026-12-20): the placing host's hub delivers `factory-build` (MS6).

They run whatever `factory:<project>` holds. An edit of `factory:<project>` that turns it on, or changes its pause, makes none of these checks: each pass checks Vims's conditions again ("Claiming").

While `host:<project>` is on, an edit of `factory:<project>` that leaves its `on` true and would store logins other than `host:vims.login` alone is refused as "cannot change factory:<project>.logins from host:vims.login alone while overflow to vims is on", field `logins`. That covers a turn-on that would write the coordinator's default login. An edit that leaves `on` false is not judged by it. An edit of `host:vims.login` is not refused for it.

### P2 and P2c's refusals, one by one

| Rule | Fate |
|---|---|
| "cannot turn vims on while the fleet switch (factory:<project>) is on" and "cannot turn the fleet switch (factory:<project>) on while the vims switch (host:<project>) is on" (P2c) | **Go** at `OVERFLOW_SINCE`. Both on is a project that overflows |
| "A coordinator at `HOSTS_SINCE` that finds both of a project's switches on leaves the project idle and says why" (P2c) | **Goes**. Both on builds on the machines and overflows to Vims |
| "Turning Vims on is refused while the project has a fleet run that has not ended" (P2c, "Settings and sync"), with its list of runs | **Goes** at `OVERFLOW_SINCE`: the fleet run finishes on its machine ("Live runs"). `REFUSED_RUNS_SINCE` and `Refusal.runs` stay on the wire, since a coordinator below `OVERFLOW_SINCE` still makes this refusal, and Settings still shows the list when a refusal carries one ("UI") |
| "Removing a project, turning Vims off or changing either template is refused while the project has a run that has not ended, `pr-open` and `stuck` included, or a workspace still to be removed" (P2c, "When things go wrong") | **Changes**, split by what the edit does: |
| — turning Vims off while `factory:<project>` is on | **Changes**: allowed with live Vims runs, which finish on Vims (O10). This is what the web's Overflow to Vims switch sends |
| — turning Vims off while `factory:<project>` is off | **Stays**: refused while any run has not ended or a workspace is still to be removed, with P2c's text. Nothing else would drive those runs |
| — changing either template | **Changes**: refused only while a Vims run has not ended, as "cannot change {kind}'s templates while the project has a {kind} run that has not ended", or a Vims workspace is still to be removed, as `still_to_remove` words it with the action "change its templates". It is judged whether or not the Vims switch is on. Today the check runs only while the stored Vims switch is on; it moves out from behind it, since a Vims run that is finishing still makes its gate from the gate template. A fleet run uses no template |
| — removing a project | **Changes**: refused, as `coordinator.rs` has it today, while its Vims switch is on, while a machine holds a live workspace made from the project, or while a workspace of it is still to be removed, and also while the project has a Vims run that has not ended, as "cannot remove a project while it has a vims run that has not ended". A Vims run can now outlive the Vims switch, and its workspaces cost money by the hour until something removes them. A fleet run that has not ended does not refuse it, as today |
| Turning `factory:<project>.on` off while the Vims switch is off (new) | Made only when the stored `on` is true. Refused while the project has a Vims run that has not ended, as "cannot turn the factory off while the project has a vims run that has not ended", or a Vims workspace still to be removed, as `still_to_remove` words it with the action "turn the factory off". Field `on`. The web does not send this edit; an older build's web and the API can |
| Turning `factory:<project>.on` off while the Vims switch is on | **Stays** allowed, as today. It leaves only `host:<project>` on ("The shape") |
| "A project is not removed while its Vims switch is on" | **Stays** |
| "Turning Vims on needs a template that is not blank" | **Stays** |
| `login` written at turn-on from `host:vims.login`, and checked again each pass | **Stays**, and the login rule adds to it. A failed check rules Vims out and leaves the machines building ("Claiming") |
| "Turning Vims on is refused unless every machine in the machine list speaks `HOST_GATES_SINCE`" | **Stayed**, until the protocol floor took its place ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)) |
| "cannot change a project's repo while its vims switch is on" | **Stays** |
| The operating rule on `HOST_GATES_SINCE` | **Stays**, extended ("The operating rule") |
| "Paused claims stop new claims for a project" (P2, "When things go wrong") | **Stays**. It is what the Factory switch writes when it is turned off |

## Claiming

`Pass::claims` keeps its order (pool pressure PP9). For a project with only `factory:<project>` on, the claim is P2's, unchanged, its pause included. A project with only `host:<project>` on claims nothing ("The shape"). For one with both on it changes as follows.

- **Vims's steps rule Vims out, not the project.** P2c's waits before the loop ("host vims does not answer, so nothing is claimed" and "a step waits on Vims, so nothing new is claimed: {why}"), and any of P2c's claiming conditions that fails ("Claiming": the sign-in, the login, the templates, the skill), take Vims out of this pass's claims and nothing else. The login rule ("Turning Overflow to Vims on", step 6) is checked here too, and so is that `host:<project>.login` is `host:vims.login`. Machine claims go on. This narrows P2c V10 and P2c "When things go wrong" ("While any step of the project waits on such a refusal, no new claim starts for it"): no new claim goes to Vims while a Vims step waits on a refusal, and claims go on to machines.
- **A pause.** `factory:<project>.paused`, which the Factory switch writes, stops the project's claims on both hosts, as P2 has it. `host:<project>.paused` rules Vims out, with the reason "its Vims claims are paused".
- **The pool.** Pool pressure's gateway hold applies unchanged, before either host is asked (PP7: one check whichever host the run goes to; PP9: right after `postponed`). A held issue goes to neither host, keeps PP's text, and does not make the project waiting.
- **The run slot.** Unchanged (P2c V9, O7). Without one the issue is left with P2's reason.
- **The pick.** Machines go first. The claim asks `placing::place_claim` as P2 does, with the machines kept for stronger waiting projects kept as P2 has it. On `Ok` the claim goes to that machine. On `Err`, when some machine was kept for a stronger project, the pick is asked again with none kept for one, and holds no machine. If that finds a machine, Vims is not asked: the slot is given back and the issue is left ("Machines kept for a stronger project" below). Otherwise the claim asks Vims for room with P2c's `host.room(false)`, unless Vims is ruled out. With room it goes to Vims (`Target::Host(Vims)`), as a Vims project's claim does today. Without, the slot is given back and the issue is left, so the project is waiting and machines are kept for it. This changes P2 F7 and P2's "Claim" step ("Only when placement has a machine under its limits that holds the project's login"), and P2c's "Placement is not asked for a Vims project": the claim needs a machine, or Vims's room.
- **Room on Vims.** Vims's room is the account-wide count against `host:vims.vcpu_limit`, granted by the acting coordinator as [P2e](P2e-vims-pool.md) "Admission" has it (P2e replaced P2c's count). When Vims has room for two workspaces where four issues wait, two are claimed and the other two wait for a machine or for Vims. A create Vims refuses for credit, a member's limit or quota waits and is sent again, as P2c V10 has it, and never makes the run stuck.
- **Machines kept for a stronger project.** When a machine has room and is only kept for a stronger waiting project, the claim does not go to Vims. It waits, gives its run slot back for the stronger project to take, and its project is waiting. Its reason is the one `no_machine_reason` gives, with nothing added about Vims. When no machine would have room even with none kept for a stronger project (each is full, paused, offline or kept for a waiting gate), the claim goes to Vims when Vims has room, whether or not a stronger project is waiting. A machine that says it has not heard from the coordinator about the stronger project cannot take that project's claim (P2 G10), so it is not kept for it from a project with Overflow to Vims on: such a claim takes the machine when it has room. A project without Overflow to Vims is held off it as before. Vims is not kept for anyone.
- **The pass's memory.** A pass that found no machine (P2's cached `no_machine`) asks Vims next for each later issue, instead of leaving it. When the machine it did not get has room and is only kept for a stronger project, each later issue that needs a new run slot is left with the same reason, and Vims is not asked. A claim that reuses its own cut-short triage run's slot is not held back by a kept machine. A pass that found no Vims room (P2c's cached `no_room`) does not ask Vims again. Otherwise an issue is left without a read of its blockers only once both are cached.
- **Waiting.** A claim that went to Vims does not make the project waiting. This adds to P2's rule ("A claim that placement gave a machine … does not make it wait"). An issue left for want of both hosts does.
- **The reason.** While an issue waits on both hosts, the ready issue's reason in the status gains ", and Vims cannot take it: {why}". That is each form `no_machine_reason` gives: "no machine can take it now: {reasons}", "waiting behind {names}" and "waiting behind {n} gate(s)". `{why}` is P2c's room reason, "host vims does not answer", "a step waits on Vims: {why}", "its Vims claims are paused", or the text of the condition that failed. For example, with every machine full and a 4 vCPU template against a limit of 2: "no machine can take it now: {reasons}, and Vims cannot take it: the build template's machine takes 4 vCPU, more than host:vims.vcpu_limit (2)".
- **Room order.** A Vims claim still comes last in a pass's room, after wakes, gates, resumes and feedback rounds (P2c "Claiming", P2e "Admission"). Unchanged.
- **Priority.** P2's score counts the project's runs on both hosts.
- **Factory idle.** P2's "factory idle" item is raised for a project that overflows by P2c's rules on Vims (unreachable for three passes, or a step waiting on a refusal for three passes), naming Vims, since a Vims run of it may be held. A Vims condition that fails alone does not raise it while machines take claims: it is the reason on the ready issues.
- **A lost create (O6).** An issue whose last run has a Vims create that Vims has not answered, or a Vims workspace still to be removed, is not claimed on either host. It waits with "its last run's Vims workspace is still to be removed".

## Live runs

- **A run is driven by its own host.** Each run's host is the target of its claim: a machine, or `vims`. The pass reads it from the run's own records, the `claimed` event in its ledger and its `host_run` record, which the claim marker (`<!-- foundry:claim <run> <target> -->`) also names. Its gate, resumes, feedback rounds and wakes go to that host: through placement, or CI as the gate, for a fleet run, and through Vims under V6 and P2e's room order for a Vims run. This replaces the project-wide `host` the pass reads today for a run's pause, its claim mode, its order and its gate, and that each step reads from `runs::RunProject`.
- **A run acts as its own host's login.** A fleet run is placed and acts as the fleet's acting login, as a fleet project's run does today: the first of `factory:<project>.logins` the lease holder holds a usable token for (`Host::acting_login`), else the first. A Vims run acts as `host:<project>.login`. Each is read from its own key, which keeps its login while its switch is off. This replaces the one project-wide login every round reads today (`Watched.login` and `RunProject`'s: feedback, resumes, gates, wakes and the session's `github_user`). The project's `identity()`, by which a comment or a claim is read as the factory's own, covers both hosts' logins, so a Vims run's own comments are never read as another's. P2c's claiming condition that a Vims run's login is the project's is read against `host:<project>.login`.
- **A project's Vims host.** The pass builds a watched project's Vims worker and view while its `host:<project>` is on, or while its `host_run` records hold a run that has not ended or a workspace still to be removed. It reads them from the store (`store.host_runs`, as `coordinator.rs`'s `left_on_host` and `run_not_ended` do), with no read of GitHub. A Vims run of a project whose `host:<project>` is off is finishing: it goes on to its end, its workspaces are removed, and no new claim goes to Vims.
- **Whose claim is whose.** A claim naming `vims` on a project whose `host:<project>` is off is the project's own while that run has not ended. `pass.rs` and `runs/start.rs` read the project's switches and its finishing runs, not its Vims switch alone, before they call a claim another factory's.
- **The status.** `LiveRun.host` is set for each Vims run and absent for each fleet run, as P2c has it. A project that overflows has both in its `runs`. `FactoryStatus` keeps its list of workspaces still to be removed.
- **The pause.** A paused project's live runs carry on, on both hosts, as P2 has it.

## UI

### Settings → Projects

The project's own page, opened from the list ([P3-settings.md](P3-settings.md), Projects):

- **Factory**: one setting, "Enabled" or "Disabled", with the label "Factory for <project>" ([P3-settings.md](P3-settings.md), Projects). It reads and writes as "The shape" says.
- **Claims**: the column, its help and its "Paused"/"Claiming" switch go.
- The review bar lists a change of the Factory switch once, as "{name} factory", and never as "{name} pause claims".

The Vims block, on the same page:

- The "Host" readout row, its help and its text "Both switches are on, so the project is idle until one is turned off. Turn one off." go.
- The "Vims" row becomes **Overflow to Vims**: a switch that reads "On" or "Off", labelled "Overflow to Vims for <project>". Its help reads "When no machine has room, build this project's issues on Vims. It needs a Vims template. A run stays on the host it started on." It reads and writes as "The shape" says. The review bar lists its change as "{name} overflow to vims".
- While that switch reads "Off" and the project's status has runs whose `host` is set, the row adds "1 run still finishing on Vims", or "{n} runs still finishing on Vims".
- The "Vims pause claims" row goes, with its review bar entry.
- "Vims template" keeps its label, with the help "The Vims template a run's workspace is made from. Overflow to Vims needs one."
- "Vims gate template" stays as it is.
- "Vims login" keeps its label, with the help "The login Vims runs act as, written when Overflow to Vims is turned on from the Vims integration's login. It is not edited here." and, while it is blank, "written when Overflow to Vims is turned on".
- When the project's status has an idle reason, the block shows "Idle: <reason>" in amber, as the readout did.

Saving. `saveOne` keeps ADR 0023's order: when a save turns Overflow to Vims off, the Vims edit goes first; otherwise the factory edit goes first. A refused first edit sends no second, as today. Refusals show under the field they name, as P3's "Saving" has it.

A refusal that carries `runs` is made only by a coordinator below `OVERFLOW_SINCE`. Settings shows its list of runs, and in place of P2c's steps: "A machine in the fleet runs an older Foundry, which cannot build one project on machines and Vims at once. Update every machine, then save again."

### The Projects modal

The Projects modal (`web/src/Projects.tsx`) shows each project's `ProjectFactoryControls` (`web/src/FactorySettings.tsx`). Its switch reads "Factory on" or "Factory off", and reads and writes as "The shape" says. Its "Pause claims" checkbox goes. Its GitHub logins field stays, and a save of it carries the stored `on` and `paused` unchanged, as today. The modal shows no Overflow to Vims switch: that is changed in Settings → Projects.

### Settings · Factory and the Flow board

Unchanged. Both read the stored pause, so for a project whose Factory switch reads "Off" the Flow board's Slots strip still says "claims paused in {names}". `web/e2e/flow-visual.spec.ts` compares the resting board with an exported design frame, so nothing is added to it here. A card already shows its run's host (P2e).

## ADR 0023

ADR 0023 (`docs/adr/0023-turning-vims-off-goes-first.md`) is not retired. Its decision, that `saveOne` sends the Vims edit first when a save turns Vims off and the factory edit first otherwise, stands. The refusal its Context cites, Vims turned on while the project has a fleet run that has not ended, is no longer made at `OVERFLOW_SINCE`. The order still matters for a new reason: one save can turn Overflow to Vims off and change `factory:<project>.logins`, and the logins edit is refused while Overflow to Vims is still on ("Turning Overflow to Vims on"). The Settings cut rewrites its Context to say this, citing P2f, and keeps its `## Code` list.

## Cut

In dependency order. Each cut ships alone and leaves `main` working.

1. **Each run on its own host.** `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/runs/start.rs`, `crates/foundryd/src/factory/runs/mod.rs` (`RunProject`), `crates/foundryd/src/factory/runs/round.rs` (`own_host`), `crates/foundryd/src/factory/runs/feedback.rs`, `crates/foundryd/src/factory/mod.rs` (`one_pass` building the Vims worker and view for a project with Vims runs finishing) and `crates/foundryd/src/factory/worker.rs` (`Routed`): "A run is driven by its own host", "A project's Vims host" and "Whose claim is whose". Nothing on the wire. On its own it changes nothing a person sees, since the coordinator still refuses every edit that would leave a Vims run finishing.
2. **Each run as its own host's login.** `crates/foundryd/src/factory/mod.rs` (`Watched`, with a login for each host), `crates/foundryd/src/factory/runs/mod.rs` (`RunProject` and its `identity()`), `crates/foundryd/src/factory/runs/resume.rs`, `crates/foundryd/src/factory/runs/gating.rs`, `crates/foundryd/src/factory/runs/gating/ci.rs` and `crates/foundryd/src/factory/runs/feedback.rs`: "A run acts as its own host's login". Nothing on the wire. Needs cut 1. On its own it changes nothing a person sees, since no project yet has runs on both hosts.
3. **Claims go to a machine, then to Vims.** `crates/foundry-proto/src/messages.rs` (`OVERFLOW_SINCE`, and `PROTOCOL` raised to it), `Pass::claims` in `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/mod.rs` (`watched_and_left_out` and `both_on_reason`, which leave a project with both switches on idle today) and `crates/foundryd/src/attention.rs` (the "factory idle" item for both switches on): both switches on overflows; only `host:<project>` on claims nothing, with its idle reason; Vims's steps, a stored Vims pause and the login rule rule Vims out; machines first, then Vims's room; "Room on Vims", "Machines kept for a stronger project" and "Waiting". Needs cut 2. On its own it builds a project whose switches are both on, which only a copy written before this change, or crossed saves, can leave.
4. **Why a ready issue waits on both hosts.** `crates/foundryd/src/factory/pass.rs` and `crates/foundryd/src/attention.rs`: "The pass's memory", "The reason", "Priority", "Factory idle" and "A lost create". Needs cut 3.
5. **The coordinator's rules.** `crates/foundryd/src/coordinator.rs` and `crates/foundryd/src/factory/vims/rules.rs`: "Turning Overflow to Vims on" and "P2 and P2c's refusals, one by one". Needs cut 3, since it lets a person turn both switches on, and turn Overflow to Vims off with a Vims run still going.
6. **Settings → Projects and the Projects modal.** `web/src/SettingsProjects.tsx`, `web/src/projectApi.ts`, `web/src/FactorySettings.tsx` (`ProjectFactoryControls`), `web/src/Projects.tsx` and their tests: "UI". Rewrites ADR 0023's Context. Updates `docs/feature-map/settings-projects.md` with steps driven on the branch's own build. Needs cut 5.

## Tests

Each cut adds these, on the fake Vims host and the fake fleet P2c's tests use. None spends Vims credit.

### Cut 1

- A Vims run of a project whose Vims switch is off and whose `factory:<project>` is on gates on Vims under V6, wakes and resumes there, takes a feedback round there, its workspaces are removed, and its claim is not read as another factory's.
- While a run finishes on Vims with the Vims switch off, no new claim goes to Vims.
- A project with `host:<project>` off and no `host_run` record that holds a live run or a workspace builds no Vims worker, and the check makes no GitHub read.
- A project with a fleet run and a Vims run, both live: the fleet run's gate, resume and feedback round go through placement, and the Vims run's go to Vims.
- A Vims run's turn mode, pause and order come from the run's host, not the project's switches.

### Cut 2

- With `factory:<project>.logins` and `host:<project>.login` different, a fleet run is placed on a machine holding the fleet's acting login and its session's `github_user` is that login, also with two fleet logins of which the lease holder holds a token only for the second.
- With them different, a finishing Vims run acts as `host:<project>.login`, also after `factory:<project>.logins` is edited.
- A comment and a claim marker written by either host's login are read as the factory's own, and one by a third login is not.

### Cut 3

- With both switches on and a machine with room, a claim goes to that machine and does not ask Vims for room.
- With no machine with room and Vims with room, the claim goes to Vims, and the project is not waiting.
- With four ready issues, no machine with room and Vims room for two workspaces, two claims go to Vims and two issues wait.
- With neither, the issue is left, the project is waiting and machines are kept for it.
- With a machine with room kept for a stronger project and Vims with room, nothing is claimed on either host, Vims is not asked for room and the run slot is given back.
- With a stronger project waiting, every machine at its session limit and Vims with room, the claim goes to Vims.
- With a stronger project waiting that the only machine with room has not heard about, the claim goes to that machine.
- Vims not answering, a Vims step waiting on a refusal, a failed claiming condition and logins that are not `host:vims.login` alone each rule Vims out, and the claim goes to a machine with room.
- With both switches on, `factory:<project>.logins` exactly `host:vims.login` and `host:<project>.login` another login, a pass rules Vims out, and the claim goes to a machine with room.
- With both switches on and `host:<project>` paused, a claim goes to a machine with room, and none goes to Vims.
- With both switches on and `factory:<project>` paused, nothing is claimed on either host, and a live run on each host carries on.
- A project with only `host:<project>` on claims nothing, its status gives the idle reason as quoted, and a Vims run of it that has not ended is still driven.
- A pool hold (PP7) holds the issue from both hosts with PP's text, and asks neither.
- With no run slot, nothing is claimed on either host, with P2's reason.

### Cut 4

- With no machine and no Vims room, the reason reads "no machine can take it now: {reasons}, and Vims cannot take it: {why}", "waiting behind {names}, and Vims cannot take it: {why}" when the machines were kept and none of them has room, and "waiting behind {n} gate(s), and Vims cannot take it: {why}" for that form.
- `{why}` reads "its Vims claims are paused" for a stored Vims pause, and the failed condition's text for a failed condition.
- After the pass finds no machine with room, a later issue asks Vims; after it finds no Vims room, a later issue does not ask again; with both cached, the issue is left without a blockers read.
- Priority counts a project's runs on both hosts.
- "factory idle" is raised, naming Vims, after three passes of Vims not answering, and after three passes of a Vims step waiting on a refusal while machines go on taking claims, and not for a failed Vims condition while machines take claims.
- An issue whose last run has an unanswered Vims create, or a Vims workspace still to be removed, waits with O6's reason on both hosts.

### Cut 5

- Each step of "Turning Overflow to Vims on" refuses with its text and field, in order, with `factory:<project>` on and with it off, and the `OVERFLOW_SINCE` check for a machine below it and for one whose protocol is not known.
- With every step met, Overflow to Vims turns on while `factory:<project>` is on, and while a fleet run has not ended.
- `factory:<project>` turns on while `host:<project>` is on and its logins are `host:vims.login` alone, and is refused with the quoted text when the turn-on would store another login.
- An edit of `factory:<project>.logins` that breaks the login rule is refused while `host:<project>` is on, and allowed while it is off. An edit that writes only the pause is allowed.
- Vims turned off while `factory:<project>` is on is allowed with a Vims run not ended; while it is off, it is refused with P2c's text.
- A template change is refused with the quoted text with a Vims run not ended, with the Vims switch on and with it off, and allowed with only fleet runs.
- `factory:<project>.on` turned off while the Vims switch is off is refused with a Vims run not ended, and with a Vims workspace still to be removed, and allowed with only fleet runs.
- Removing a project is refused while its Vims switch is on, while a workspace made from it is live, and while a workspace of it is still to be removed, as today, and with both switches off while it has a Vims run that has not ended, `pr-open` included; it is allowed with only `factory:<project>` on and none of those, a fleet run not ended included.
- An edit judged by a coordinator below `OVERFLOW_SINCE` keeps P2c's refusals (the fake older coordinator of P2c's tests).

### Cut 6

- The Factory switch reads On with `factory:<project>` on and not paused, and Off with it off and with it on and paused. Turning it on sends `on` true and `paused` false, from off and from on and paused. Turning it off sends `paused` true with `on` unchanged.
- The table has no Claims column, and the review bar lists a Factory change once, as "{name} factory".
- The Overflow to Vims switch reads On with `host:<project>` on and not paused. Turning it on sends `on` true and `paused` false, and turning it off sends `on` false and `paused` false. Its row shows the Vims count while Off with Vims runs in the status, and nothing while On.
- The Vims block has no Host readout and no Vims pause claims row; the help of each row reads as quoted.
- A save that turns Overflow to Vims off and changes the logins sends the Vims edit first. A refused first edit sends no second.
- The login rule's refusal shows under the Overflow to Vims switch.
- A refusal carrying `runs` shows the list and the quoted text, and not P2c's steps.
- The Projects modal's switch reads and sends as the Settings switch does, the modal has no Pause claims checkbox, and a save of its logins for a project that is on and paused sends `on` true and `paused` true.
- ADR 0023's Context cites P2f and the logins edit.
