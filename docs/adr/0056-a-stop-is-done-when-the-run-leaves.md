# 56. A run's stop is done when the run leaves the list

Status: accepted, 2026-12-01

## Context

The daemon accepts a stop, and the run goes stuck on the holder's next pass. A run can stop being dead while a bulk stop runs, for example when the factory relaunches it. A gate-only row's build session may be over while its gate runs. A host run's session belongs to the host, not the fleet.

## Decision

`Stop` shows "Stop pending" on success. `StopDead` sends one stop at a time and re-checks each run against the latest rows just before sending. A stop with no answer in `STOP_WAIT_MS` is reported, and the next is sent. `slotRows` never marks as dead a gate-only row, a relaunching run, or a host run whose session record is missing.

## Code

- `web/src/FactoryStop.tsx`: `Stop`
- `web/src/FactorySlots.tsx`: `StopDead`
- `web/src/FactorySlots.tsx`: `STOP_WAIT_MS`
- `web/src/slots.ts`: `slotRows`
