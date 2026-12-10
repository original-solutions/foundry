# 106. Live machine samples stay out of the fleet state

Status: accepted, 2026-12-10

## Context

Each machine keeps sending samples. When each one changed the fleet state, every view that reads the fleet rendered again, though only `/machines` shows load, memory, disk and session counts. The other views read only a sample's version, its waiting update and its refused update.

## Decision

`useFleet` hands every sample to the telemetry store, and puts a sample into the fleet state only when its `SampleFacts` change: `version`, `update_ready` or `update_refused`. A sample in `FleetState.records` can therefore be older than the newest one seen, and only its facts are current. `MachineView.sample` carries only `SampleFacts`, so a view that reads a live figure from it fails the type check. `/machines` reads `LiveMachine` rows, which `liveMachines` builds from the records and the telemetry store. `withLatest` writes the newest sample per machine into the remembered fleet. Every reader that picks the newest sample per machine (`fleet`, `liveMachines`, the telemetry store, `useFleet` and `withLatest`) compares versions through `newerSample`. Two other version checks stay apart from it: `remember` in `samples.ts` adds a chart point only for a newer version, and `supersedes` decides whether `apply` replaces a record in the fleet state.

## Code

- `web/src/fleet.ts`: `SampleFacts`
- `web/src/fleet.ts`: `newerSample`
- `web/src/fleet.ts`: `supersedes`
- `web/src/samples.ts`: `remember`
- `web/src/fleet.ts`: `liveMachines`
- `web/src/fleet.ts`: `LiveMachine`
- `web/src/useFleet.ts`: `useFleet`
- `web/src/memory.ts`: `withLatest`
- `web/src/pages.tsx`: `MachinesRoute`
