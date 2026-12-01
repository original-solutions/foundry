# 8. A run waiting on its gate carries a gating flag

Status: accepted, 2026-12-01

## Context

The issue label stays `building` until the gate passes, so the step alone cannot say whether a run waits on its gate or on its checks. A daemon built before the flag does not send it.

## Decision

`LiveRun::gating` is set on a building run whose session has reported its pull request. The page reads it as `FactoryRun.gating`. For an older daemon, `gateUnsaid` and `withFactory` take a building run to be at its gate when one of its gate workspaces is on a machine that is not offline. A gate workspace on an offline machine may be one a gate sent back left behind, so it does not count.

## Code

- `crates/foundry-proto/src/factory.rs`: `LiveRun::gating`
- `web/src/fleet.ts`: `FactoryRun.gating`
- `web/src/fleet.ts`: `gateUnsaid`
- `web/src/fleet.ts`: `withFactory`
