# 190. A machine with no limit of its own follows the fleet's

Status: accepted, 2026-12-31

## Context

Each machine had its own three limits, and a limit left blank was no limit. The same numbers were typed on every machine, and a new machine started with none.

## Decision

The shared settings hold one optional set of limits for the fleet, `fleet_limits`. `Limits::or` takes a machine's own value where it has one, and the fleet's where the machine's is at the no-limit value. `limits_in_effect` is what placement, the pause at Max sessions 0 and the alerts read.

The machines' own records do not change shape, and nothing is migrated: with no fleet limits, every machine keeps the limits it had. So the no-limit value now means "follow the fleet", and a machine cannot turn a fleet limit off. The page and `POST /api/machines/{id}/limits` refuse an own value that would read back as following. A resume of a stuck run ignores the fleet's limits as it ignores the machine's own, except a Max sessions of 0, which pauses the machine, because the run can resume on no other machine.

An older machine drops `fleet_limits` and places work by each machine's own limits. The edit is refused until the acting coordinator speaks `FLEET_LIMITS_SINCE`.

## Code

- `crates/foundry-proto/src/messages.rs`: `FLEET_LIMITS_SINCE`
- `crates/foundry-proto/src/settings.rs`: `fleet_limits`, `limits_in_effect`
- `crates/foundryd/src/api/machine_limits.rs`: `set_fleet`, `turned_off`
- `crates/foundryd/src/factory/runs/resumed.rs`: `machine_allows`
- `web/src/machineLimits.ts`: `limitsInEffect`
- `web/src/LimitStepper.tsx`: `LimitStepper`
