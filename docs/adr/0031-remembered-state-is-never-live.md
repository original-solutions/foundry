# 31. The page never treats remembered or missing state as live

Status: accepted, 2026-12-01

## Context

The page can show a fleet the browser remembered, or a frozen one while the link is lost. Both are stale. A machine's first sample may be an offline machine's last word, synced long ago. Before any state arrives, an empty list does not mean an empty fleet.

## Decision

`useAlerts` raises news from the daemon's own states only, never from the difference between the remembered fleet and them. `Tidy` waits while the fleet shown is stale, since what it lists as ended or empty may not be. `remember` does not count a machine's first sample as heard. With no state received and no remembered fleet, `Unreachable` replaces the whole page, so the board never shows an empty fleet as no work.

## Code

- `web/src/App.tsx`: `Layout`
- `web/src/FleetView.tsx`: `FleetViewProvider`
- `web/src/AlertsBell.tsx`: `useAlerts`
- `web/src/Board.tsx`: `Tidy`
- `web/src/samples.ts`: `remember`
- `web/src/Connection.tsx`: `Unreachable`
