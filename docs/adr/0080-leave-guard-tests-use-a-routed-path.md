# 80. Leave-guard tests navigate to a routed path

Status: accepted, 2026-12-01

## Context

TanStack Router asks no navigation blocker about leaving for a path it has no route for. A test that leaves for an unrouted path skips the unsaved-changes prompt it means to test.

## Decision

`withWayOut` opens the machine page at its own registered path, and the leaving tests in `SettingsProjects.test.tsx` route to a real path.

## Code

- `web/src/SettingsMachine.test.tsx`: `withWayOut`
- `web/src/SettingsProjects.test.tsx`: `describe("leaving"`
