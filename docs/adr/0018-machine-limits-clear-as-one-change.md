# 18. Machine limits are cleared as one change

Status: accepted, 2026-12-01

## Context

The daemon takes three blank limit boxes as clearing the limits and refuses a partial blank. It refuses Clear limits as one change keyed `limits`, not per field.

## Decision

Three blank boxes show "No limit". One blank box beside a set limit shows nothing. A refusal of Clear limits shows on every limit row.

## Code

- `web/src/SettingsMachine.tsx`: `Shared`
- `web/src/SettingsMachine.tsx`: `limitKeys`
- `web/src/SettingsMachine.tsx`: `blankIsNone`
- `web/src/SettingsMachine.tsx`: `checkLimits`
