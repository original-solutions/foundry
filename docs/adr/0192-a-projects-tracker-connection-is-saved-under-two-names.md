# 192. A project's tracker connection is saved under two names

Status: accepted, 2026-12-31

## Context

A project's factory settings hold a tracker connection: its address, scope, key prefix, id and connected person, and whose tickets the project takes (`docs/specs/plugins.md`, PL8 to PL11). The connection is made once. Whose tickets it takes changes often, and taking another person's ticket is the mistake it must never make. A save can come from a copy that is behind, and a machine that does not know the field drops it from a copy or a save it passes on.

## Decision

- A save names what it chooses in `fields`, as decision [96](0096-a-settings-merge-keeps-every-copy-in-step.md) says for a field that older builds cannot hold. `tracker` names the whole connection. `tracker_tickets` names only whose tickets it takes, and holds only for the connection the save was made for, by its id. So a list of people saved from a copy that is behind never moves a project back to an old connection, nor lands on a new one. A save of whose tickets for a connection the project does not hold is refused, so a narrower choice is never dropped with an answer of success. Each machine that passes the save on or numbers it judges it by its own copy, so a passing machine whose copy is behind refuses a save the numbering machine would take. The person saves again once the copies meet.
- A save that changes the tracker is refused while the acting coordinator speaks a protocol below `TRACKERS_SINCE`. A save that leaves it alone goes. A machine at or above it puts the connection it holds back into a copy or a save that came through a machine below it, and takes no name for it from that save.
- The tracker has a change stamp of its own for each project, `tracker_stamps`, set only by an edit that changes the tracker. When two copies meet, the later stamp decides the tracker, whichever copy has the later change of the rest of the project. So a later save that left the tracker alone neither widens whose tickets it takes nor erases it. A copy that lost the connection in an older build lost its stamp too, so the connection comes back. Removing a connection sets a stamp, so a removal stays. Two choices made apart keep the later one, and the overwritten setting names the other.
- The page's route changes only whose tickets a held connection takes. Until a person can connect a tracker, it refuses a new connection, and a change to any other part of the held one, with a reason. The coordinator does not refuse a connection for being one. It refuses one that is not well formed, by a sentence that never repeats what was sent.
- Whose tickets a project takes is judged by the ids the tracker gives. A choice that a later build added reads as unknown and takes nothing, and a save that sends one is refused.
- The token is a machine secret, `tracker:<project>`, with the project's id in the one spelling Foundry writes. A machine's record lists the projects it holds one for, read from the names in the store and never from a value. When the names cannot be read, the record leaves the list out, which means unknown and not none.

## Code

- `crates/foundry-proto/src/factory.rs`: `tracker_with`
- `crates/foundry-proto/src/tracker.rs`: `TrackerConnection`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `tracker_verdict`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `held_back_for_tracker`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `tickets_for_another`
- `crates/foundryd/src/coordinator/merge.rs`: `later_tracker_first`
- `crates/foundryd/src/api/factory/settings.rs`: `whose_tickets_only`
- `crates/foundryd/src/secrets.rs`: `tracker_projects`
