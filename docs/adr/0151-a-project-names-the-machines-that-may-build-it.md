# 151. A project names the machines that may build it, and what is placed decides whether the list applies

Status: accepted, 2026-12-24

## Context

Placement knew a machine's logins, skills, load and disk, and nothing about what it can build. An iOS project was placed on Linux machines and on a Mac without Xcode nine times in a week, and each run stuck before its gate. Foundry does not find out what a machine can build. A person names the machines.

## Decision

- `ProjectFactory.machines` is a set of machine ids. Empty is `Any machine`. There is no separate "any" value, so a copy without the field reads as today.
- What is placed decides whether the list applies, in one place, `Need::keeps_to_allowed_machines`. A run, a gate and a gate session keep to it. A shadow council, a ruling, the Director and its conversation do not, and a review session is placed for any machine.
- `Need::Council` keeps to it too. With `review: council` that need places the gate workspace, and its first occupant is the gate session (`docs/specs/gate-session.md`, G1). `Need::Shadow` is its own need because a shadow council has a workspace with no gate session in it.
- The list is stored as the person gave it. A machine that leaves the fleet stays on it, and placement crosses the list with the fleet each time. So a list whose machines all left allows none, and is never taken for `Any machine`.
- A project with a list waits whenever it is refused. A gate that no machine could run ends a run of any other project, because no machine of the fleet would ever do. Here a person chose the machines and can change them, so the gate waits and says why.
- A waiting project keeps back only the machines on its own list. Without that, a project waiting for one Mac would hold every machine from weaker projects.
- A project with a list has no overflow host. A host is not a machine of the fleet, so no list can name it.
- The list is read when something is placed and at no other time, so a run already going keeps its machine.
- A save that changes the list is refused while the acting coordinator speaks a protocol below `ALLOWED_MACHINES_SINCE`. A save that leaves it alone goes. A machine at or above it puts the list it holds back into a copy or an edit that came through a machine below it, since that machine drops the field without knowing.
- When two copies carry the same change and one lost the list on the way, the copy that has a list wins.

## Code

- `crates/foundry-proto/src/factory.rs`: `ProjectFactory`
- `crates/foundry-proto/src/messages.rs`: `ALLOWED_MACHINES_SINCE`
- `crates/foundryd/src/factory/placing.rs`: `For`, `allowed_machines`, `keeps_to_allowed_machines`, `Allowed`, `Kept`, `NO_ALLOWED_MACHINE_LEFT`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `changes_machines`, `held_back_for_machines`, `keep_machines`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_in_factories`, `restore_machines`
- `crates/foundryd/src/api/factory.rs`: `ProjectEdit`
- `web/src/SettingsProjects.tsx`: `AllowedMachines`
