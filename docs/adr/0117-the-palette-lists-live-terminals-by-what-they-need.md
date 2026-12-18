# 117. The palette lists live terminals by what they need

Status: accepted, 2026-12-18

## Context

The jump palette listed live terminals machine by machine, in record order, under one heading. On a fleet of about 45 terminals the two or three that need the person sat wherever their machine and workspace put them, and the person read every state label to find them. The machine is already a column on each row.

## Decision

`destinations` gives each live terminal a standing from the state the daemon reports and orders the terminals by it: `need` (the board's own `needsYouIn`, so a session a live factory run tends never needs you), then `busy` (the `busy` glyphs left over), `rest`, and `away` (unreachable). Within `need` the most urgent glyph comes first; within each standing the record order stays. The palette heads each standing `Needs you`, `Working`, `Idle` and `Unreachable` with how many it holds, empty query or not, so the first option on open is the first thing that needs the person. Views and actions still go first once something is typed (ADR 0063).

## Code

- `web/src/jump.ts`: `destinations`, `standingHeading`, `Standing`
- `web/src/JumpPalette.tsx`: `section`, `headTone`, `runLength`
