# 64. A component remounts when its starting state must follow a value

Status: accepted, 2026-12-01

## Context

`FileDiff` sets its open state from the file's standing when it mounts.

## Decision

The parent remounts `FileDiff` when its standing changes, so ticking Viewed folds it and a change since opens it.

## Code

- `web/src/ChangesPanel.tsx`: `FileDiff`
