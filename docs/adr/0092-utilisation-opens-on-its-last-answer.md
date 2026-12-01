# 92. Utilisation opens on its last answer, and a row shows as soon as it has one

Status: accepted, 2026-12-01

## Context

The Machines page's Utilisation section reads every machine's history for a range. It showed nothing until every machine had answered, so one slow machine blanked it, and it read everything again on each visit. The guide covers what the table shows (`docs/guide/machines.md`, Utilisation). These choices sit behind it.

## Decision

- Each machine's answer for each range is kept in this browser, with when it was read, and is pruned to the machines listed. The section opens on what it kept, says "Updating…", and reads again at once.
- A machine's row shows as soon as it has an answer, kept or new. Only a section with nothing to show says it is loading.
- A failed refresh still wins over an earlier answer, kept or not: a machine that cannot be read says so instead of showing old numbers as current.
- The range last picked is kept in this browser. Until one is picked it is 7 days.
- The pointer picks a bucket by the daemon's rule: buckets start at multiples of their size since the Unix epoch. Every row's numbers become that bucket's.
- The fleet row's peak is the busiest bucket of the fleet's average, as its summary said before. Its line has no peaks to band, so a bucket picked under the pointer shows no peak for the fleet.

## Code

- `web/src/usage.ts`: `keepUsage`
- `web/src/usage.ts`: `keptUsage`
- `web/src/usage.ts`: `USAGE_KEY`
- `web/src/Utilisation.tsx`: `RANGE_KEY`
- `web/src/Utilisation.tsx`: `keptRange`
- `web/src/Utilisation.tsx`: `atHover`
