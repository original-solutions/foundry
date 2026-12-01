# 64. A component remounts when its starting state must follow a value

Status: accepted, 2026-12-01

## Context

`FileDiff` sets its open state from the file's standing when it mounts. The next-up strip's glow animation plays once, when its element is new.

## Decision

The parent remounts `FileDiff` when its standing changes, so ticking Viewed folds it and a change since opens it. `NextUp` keys its `Link` on its answered state, so the glow plays once when it fills.

## Code

- `web/src/ChangesPanel.tsx`: `FileDiff`
- `web/src/NextUp.tsx`: `NextUp`
