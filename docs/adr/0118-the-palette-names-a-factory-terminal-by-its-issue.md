# 118. The palette names a factory terminal by its issue

Status: accepted, 2026-12-18

## Context

A factory workspace is named `fac/<issue>-<attempt>` (ADR 0055), so in the jump palette a run's session, shell and gate read `fac/1759-1 / opus`, `fac/1759-1 / shell` and `fac/1759-1-g1 / gate`. On a fleet with several runs the person cannot tell which work a row is without opening it, and typing words of the issue found nothing. The daemon already sends each live and held run's issue title in the factory status.

## Decision

`factoryRuns` carries the run's title. A terminal in a run's workspace whose issue and title are known is titled `#<issue> <title>` in the palette and its preview, with its `<workspace> / <name>` path under the title, and the title's words find it. Its row button and its preview keep the path in their names (`Actions for <path>`, `Preview of <path>`), since a run's terminals share one title. Every other terminal keeps its path as its title.

## Code

- `web/src/fleet.ts`: `FactoryRun.title`, `factoryRuns`
- `web/src/jump.ts`: `workOf`, `Work`, `destinations`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/Peek.tsx`: `Head`
