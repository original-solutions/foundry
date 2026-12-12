# 91. A session says when its state began, by its owner's clock, for showing only

Status: accepted, 2026-12-01

## Context

A board card shows how long each session has held its state, such as `Working 14m`. No time reached the page before: a session record carried its state and nothing about when it began. The guide says how the time reads (`docs/guide/board.md`, Terminals).

## Decision

- A session record carries `since`: when it entered its state, in milliseconds since the Unix epoch, by its owner machine's wall clock. The owner sets it when the session starts and on every change of state. A write that keeps the state, such as a rename, keeps it.
- `since` is shown and never ordered by. Records are ordered by their version (`AGENTS.md`). The page reads it against its own clock, so a skew between the two shows as under a minute, never as a negative time.
- A record from a peer that does not write `since` reads as not known, and its session shows no time. Peers ignore the field they do not know, so a fleet in the middle of an update still syncs.
- A Vims session's record is written again on each pass from what Vims says, which gives no time its state began, so it carries none.
- A session that started before its machine was updated carries none until its state next changes.
- A session whose owner is offline is shown as unreachable with no time, since when it became unreachable is not known and the time it carries is for the state it had. The exception is an ended session with a `conversation`: it keeps its state and time (`docs/specs/settled-sessions.md`, "The tidy and the offline view").
- A row that shows its factory run's step in place of its session's state shows no time, since the time is the session's and not the step's.
- A state that needs you takes its colour once it has held for 30 minutes.

## Code

- `crates/foundry-proto/src/record.rs`: `Session::since`
- `crates/foundryd/src/sessions/mod.rs`: `wall_ms`
- `crates/foundryd/src/sync/mod.rs`: `as_seen`
- `crates/foundryd/src/factory/vims/worker/turns.rs`: `since`
- `web/src/trail.ts`: `inState`
- `web/src/fleet.ts`: `rows`
- `web/src/WorkspaceCard.tsx`: `InState`
- `web/src/WorkspaceCard.tsx`: `LONG_WAIT`
