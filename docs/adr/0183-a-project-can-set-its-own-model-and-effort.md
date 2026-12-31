# 183. A project can set its own model and effort

Status: accepted, 2026-12-30

## Context

The model and effort a factory run starts with were the fleet's alone. A small project paid for the model a hard one needed, or a hard one made do with the fleet's. Settings → Projects shows every project against the fleet's values and marks the ones that differ.

## Decision

- `ProjectFactory.model` and `ProjectFactory.effort` are strings. Empty is the fleet's. There is no separate "default" value, so a copy without the fields reads as today, and each field stands alone.
- The override is applied in one place, where a pass builds a run's settings (`run_settings`): the fleet copy it hands the run carries the project's model and effort in place of the fleet's. Every build, review and gate session of the project's runs reads that copy, so none needs its own rule. A council seat is not one of them: its model and effort are a fleet setting (Settings → Council), and a seat with none of its own takes the fleet's ([council.md](../specs/council.md), CN1). The Director's conversation and hand-off read the fleet's settings directly, belong to no project and keep the fleet's.
- A Codex build keeps the fleet's Codex model and effort. A Codex choice per project is not part of this.
- A save that changes either field is refused while the acting coordinator speaks a protocol below `PROJECT_MODEL_SINCE`. A save that leaves them alone goes. A machine at or above it puts the values it holds back into a copy or an edit that came through a machine below it, since that machine drops the fields without knowing. Once that machine is upgraded, the fields come from the copy that changed them last (`own_stamps`, [project-defaults.md](../specs/project-defaults.md), PD7).

## Code

- `crates/foundry-proto/src/factory.rs`: `ProjectFactory`
- `crates/foundry-proto/src/messages.rs`: `PROJECT_MODEL_SINCE`
- `crates/foundryd/src/factory/pass.rs`: `run_settings`
- `crates/foundryd/src/api/factory/settings.rs`: `ProjectEdit`
