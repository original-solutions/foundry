# 7. A start after Vims put a workspace to sleep is not a wake

Status: accepted, 2026-12-01

## Context

Foundry rests a Vims workspace between turns and wakes it with `start:<k>`. Vims can also put a workspace to sleep on its own while a turn runs, for example when credit runs low. The step keys alone cannot tell a start after Vims' sleep from a wake after Foundry's rest.

## Decision

`VimsWorkspace::sleep_starts` keeps the `k` of each `start:<k>` sent for a workspace Vims put to sleep during a turn. Those starts do not count as wakes after a rest.

## Code

- `crates/foundry-proto/src/factory.rs`: `VimsWorkspace::sleep_starts`
