# 25. A project with no factory entry has its factory off

Status: accepted, 2026-12-01

## Context

The factory is opt-in per project. The shared settings carry an entry only for projects that were switched on.

## Decision

The page reads a project missing from `project_factory` as off.

## Code

- `web/src/api.ts`: `SharedSettings.project_factory`
