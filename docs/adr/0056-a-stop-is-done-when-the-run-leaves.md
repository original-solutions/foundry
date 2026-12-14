# 56. A run's stop is done when the run leaves the list

Status: accepted, 2026-12-01

## Context

The daemon accepts a stop, and the run goes stuck on the holder's next pass. A run can stop being dead while a bulk stop runs, for example when the factory relaunches it. A gate-only row's build session may be over while its gate runs. A host run's session belongs to the host, not the fleet.

## Decision

`Stop` shows "Stop pending" on success. `runDead` never marks as dead a run that holds only a gate, a relaunching run, or a host run whose session record is missing.

## Code

- `web/src/FactoryStop.tsx`: `Stop`
- `web/src/slots.ts`: `runDead`
