# 59. Fleet factory settings show as a summary in the Factory view

Status: accepted, 2026-12-01

## Context

Factory settings change seldom. The Factory view leads with what the factory is doing.

## Decision

`SettingsSummary` shows the fleet's factory settings as a read-only line that links to Settings, Factory. It has no inline control.

## Code

- `web/src/FactoryLine.tsx`: `SettingsSummary`
