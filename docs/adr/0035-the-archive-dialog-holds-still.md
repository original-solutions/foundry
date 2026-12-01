# 35. The archive dialog does not change under the pointer

Status: accepted, 2026-12-01

## Context

A person aims at the dialog's buttons, so they must not move. The run stage captured when the dialog opened goes stale once the run leaves the view.

## Decision

Once `ArchiveDialog` has asked about a live run, it only moves toward asking while it is open. `FactoryPart` shows a run's stage only while the run is live or held.

## Code

- `web/src/Archive.tsx`: `ArchiveDialog`
- `web/src/Archive.tsx`: `FactoryPart`
