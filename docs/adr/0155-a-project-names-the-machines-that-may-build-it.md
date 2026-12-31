# 155. A project names the machines that may build it, and what is placed decides whether the list applies

Status: accepted, 2026-12-24

## Context

Placement knew a machine's logins, skills, load and disk, and nothing about what it can build. An iOS project was placed on Linux machines and on a Mac without Xcode nine times in a week, and each run stuck before its gate. Foundry does not find out what a machine can build. A person names the machines.

## Decision

- `ProjectFactory.machines` is a set of machine ids. Empty is `Any machine`. There is no separate "any" value, so a copy without the field reads as today.
- What is placed decides whether the list applies, in one place, `Need::keeps_to_allowed_machines`. A run, a gate and a gate session keep to it. **Resume** on a stuck run, by the card or by a comment, places nothing: it starts the next attempt on the machine that holds the stuck session, whatever the list says, because the session's work is only there. **Retry** places the run again and keeps to the list. A shadow council, a ruling, the Director and its conversation, and the Release Manager do not. A review session is not placed: it starts in the gate's workspace, so it is on the gate's machine.
- A caller that has a project passes it with `For::project` and leaves the choice to `Need`. `For::any` is left for the two calls with no project, the Director and its conversation, and for the check that the machine of a council already placed is paused.
- `Need::Council` keeps to it too. With `review: council` that need places the gate workspace, and its first occupant is the gate session (`docs/specs/gate-session.md`, G1). `Need::Shadow` is its own need because a shadow council has a workspace with no gate session in it.
- The list is stored as the person gave it. A machine that leaves the fleet stays on it, and placement crosses the list with the fleet each time. So a list whose machines all left allows none, and is never taken for `Any machine`.
- A project with a list waits whenever it is refused. A gate that no machine could run ends a run of any other project, because no machine of the fleet would ever do. Here a person chose the machines and can change them, so the gate waits and says why.
- A wait for an allowed machine is not work, so it does not use up `limits.minutes`. The run writes `machine-waiting` once when the wait begins, and the wait ends at its next step. When no other step follows because the reason is no longer the list, as when a gate then waits for a gate slot, its session goes back to work, or a resume archives its old workspace first, the run writes `machine-wait-over`. `limits.minutes` then counts again, except while the gate waits for its slot: the machine wait is over, but the wait in the gate queue keeps the clock stopped (`docs/specs/P2-factory.md`). The wait has no cap, because its end is not in the run's hands: it ends when an allowed machine has room, comes online or is un-paused, or when a person changes the list. The card says what it waits for all along.
- A run that waits for an allowed machine has no session, so it holds none of `max_runs` while it waits. With no cap on the wait, a slot held through it would keep other projects from their claims for as long as one machine is away. A run with no reported pull request that still stands takes a slot again before it is placed or goes on without a machine, and goes on waiting while none is free. Waiting for that slot is part of the same wait, so it stays out of `limits.minutes` though the list was cleared or the machine is back: the run still has no session and does no work. A run whose reported pull request still stands, whose gate or resume waits, held no slot before the wait and needs none after it: it goes on at once, whatever the other runs hold. A gate failure sent back and a feedback round each have a new report to make, so the run takes a slot.
- A claim made again avoids the machines that keep its branch in an archived workspace. When that is every machine on the list, waiting cannot help, so the run ends stuck with `claim-branch-kept`. A list whose machines all left the fleet still waits, because a person can tick another.
- A waiting project keeps back only the machines on its own list. Without that, a project waiting for one Mac would hold every machine from weaker projects.
- A project with a list has no overflow host. A host is not a machine of the fleet, so no list can name it.
- The list is read when something is placed and at no other time, so a run already going keeps its machine.
- A save that changes the list is refused while the acting coordinator speaks a protocol below `ALLOWED_MACHINES_SINCE`. A save that leaves it alone goes. A machine at or above it puts the list it holds back into a copy or an edit that came through a machine below it, since that machine drops the field without knowing.
- When two copies carry the same change and one lost the list on the way, the copy that has a list wins.

## Code

- `crates/foundry-proto/src/factory.rs`: `ProjectFactory`, `ClaimBranchKept`
- `crates/foundry-proto/src/messages.rs`: `ALLOWED_MACHINES_SINCE`
- `crates/foundryd/src/factory/placing.rs`: `For`, `allowed_machines`, `keeps_to_allowed_machines`, `Allowed`, `Kept`, `NO_ALLOWED_MACHINE_LEFT`
- `crates/foundryd/src/factory/runs/building.rs`: `note_machine_wait`, `machine_waits`, `waits_for_a_machine`, `end_machine_wait`
- `crates/foundryd/src/factory/runs/resume.rs`: `nowhere_to_move`, `CLAIM_BRANCH_KEPT`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `changes_machines`, `held_back_for_machines`, `keep_unnamed`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_in_factories`, `restore_machines`
- `crates/foundryd/src/api/factory/settings.rs`: `ProjectEdit`
- `web/src/SettingsProjects.tsx`: `AllowedMachines`
