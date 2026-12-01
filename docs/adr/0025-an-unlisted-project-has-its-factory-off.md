# 25. A project with no factory entry has its factory off

Status: accepted, 2026-12-01

## Context

The factory is opt-in per project. The shared settings carry an entry only for projects that were switched on.

## Decision

The page reads a project missing from `project_factory` as off.

## Code

- `crates/foundry-proto/src/settings.rs`: `SharedSettings.project_factory`
