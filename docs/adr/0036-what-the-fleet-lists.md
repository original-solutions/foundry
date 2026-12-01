# 36. The fleet lists by machine membership and record order

Status: accepted, 2026-12-01

## Context

A removed machine's records stay in the state, but the UI served by that machine must still reach its own sessions. A closed terminal's session record stays behind it, failed. A running terminal's record is written when it opens and again only when it exits.

## Decision

Once the machine list holds a machine, `fleet` shows no workspaces for machines it does not hold, except the machine serving the page. A session whose terminal was closed is not listed. `byOpening` orders terminals by record version, which keeps their opening order across reloads.

## Code

- `web/src/fleet.ts`: `fleet`
- `web/src/fleet.ts`: `byOpening`
