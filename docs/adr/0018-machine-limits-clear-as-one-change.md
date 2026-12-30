# 18. Machine limits are cleared as one change

Status: accepted, 2026-12-01

## Context

The daemon takes three blank limit boxes as clearing the limits, and one blank box beside a set limit as no limit for that box. It refuses Clear limits as one change keyed `limits`, not per field.

## Decision

A machine's blank limit follows the fleet's, as [decision 186](0186-a-machine-with-no-limit-of-its-own-follows-the-fleets.md) says, and its row reads "Inherited". Three blank limits send one clear, shown as one change to "fleet defaults". A refusal of the clear shows on every limit row.

## Code

- `web/src/SettingsMachine.tsx`: `Limits`
- `web/src/SettingsMachine.tsx`: `limitKeys`
- `web/src/SettingsMachine.tsx`: `blankIsDefault`
