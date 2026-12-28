# 32. A dropped factory status is unknown, not absent

Status: accepted, 2026-12-01

## Context

When the daemon stops believing a status, it resends the whole state and then each status it still believes. Between the two, every factory status is missing.

## Decision

`apply` drops every factory status on a full state, and `withFactory` marks a project's workspaces `statusUnknown` until its status follows. `alertsFor` keeps a tended session tended through the gap, until the status arrives or the factory is turned off. `ArchiveDialog` keeps a run as last seen while its status is unknown.

A state sent because relay records became unreadable is followed by each status still believed, even while the secret store can't be read: `send_factory` sends again the text it last hid and sent on that connection, and the status as it is now once it can be hidden.

## Code

- `web/src/fleet.ts`: `apply`
- `web/src/fleet.ts`: `withFactory`
- `web/src/fleet.ts`: `WorkspaceView.statusUnknown`
- `web/src/alerts.ts`: `alertsFor`
- `web/src/Archive.tsx`: `ArchiveDialog`
- `crates/foundryd/src/api/events.rs`: `send_factory`
