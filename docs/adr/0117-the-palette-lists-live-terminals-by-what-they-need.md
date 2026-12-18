# 117. The palette lists live terminals by what they need

Status: accepted, 2026-12-18

## Context

The jump palette listed live terminals machine by machine, in record order, under one heading. On a fleet of about 45 terminals the two or three that need the person sat wherever their machine and workspace put them, and the person read every state label to find them. The machine is already a column on each row.

## Decision

`destinations` gives each live terminal a standing from the state the daemon reports and orders the terminals by it: `need` (the board's own `needsYouIn`, so a session a live factory run tends never needs you), then `busy` (the `busy` glyphs left over), `rest`, and `away` (unreachable). Within `need` the most urgent glyph comes first; within each standing the record order stays. The palette heads each standing `Needs you`, `Working`, `Idle` and `Unreachable` with how many it holds, empty query or not, so the first option on open is the first thing that needs the person. Views and actions still go first once something is typed (ADR 0063).

## Amended 2026-12-18: one piece of work stays together

Ordering each terminal on its own split a workspace across the heads: `fix-login-redirect / opus` under `Needs you` and its shell under `Idle`, and a factory run's session, shell and gate under two heads with one long issue title repeated three times. The person thinks in pieces of work, not terminals. So `destinations` now keys each terminal by its piece of work (the factory run for a run's workspaces, its gate workspace included, else the workspace), lists a piece's terminals together, most urgent first and sessions before shells on a tie, places the piece by that first terminal, and gives every terminal of the piece that terminal's standing. The palette draws the first as a full row and the others as indented short options that show only their own name (or their path when they are in another workspace of the run), each with its own state glyph and label, its path kept in its accessible name. A head counts the pieces of work under it, not the terminals. Every terminal stays an option, reached by the arrows and opened by Enter. With nothing typed, ADR 0120 shortens each heading but `Needs you` to three pieces of work and a row that lists the rest.

## Code

- `web/src/jump.ts`: `destinations`, `standingHeading`, `Standing`, `byWork`, `joined`, `under`
- `web/src/jumpBrief.ts`: `section`, `tally`
- `web/src/JumpPalette.tsx`: `headTone`
