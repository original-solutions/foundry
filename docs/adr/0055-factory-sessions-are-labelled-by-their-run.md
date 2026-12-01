# 55. A factory session is labelled by its run

Status: accepted, 2026-12-01

## Context

In a live run the factory still has the session, so "Ready" must not read as done (#394). A stuck session in a live run is watched by the factory. A factory workspace is named `fac/<issue>-<attempt>`, which only repeats the issue shown beside it. `gate_retries_used` counts tries that passed as well as tries sent back.

## Decision

A terminal at rest in a run's workspace, ended, failed or ready, shows the run's stage, while its full label leads with its own state. `sessionLabelIn` labels a live run's stuck session Quiet and keeps P1's stuck glyph. `SessionRow` shows a factory session's project, not its workspace name. `runStage` shows a building run's gate attempt as `gateTries + 1`, and no count past building.

## Code

- `web/src/fleet.ts`: `atRest`
- `web/src/fleet.ts`: `sessionLabelIn`
- `web/src/fleet.ts`: `runStage`
- `web/src/fleet.ts`: `FactoryRun.gateTries`
- `web/src/SessionList.tsx`: `SessionRow`
