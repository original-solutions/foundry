# 34. An archive runs outside its dialog

Status: accepted, 2026-12-01

## Context

The archive dialog should close as soon as the archive is sent. A read of the workspace's changes during the archive would see its worktree's files as deleted.

## Decision

`useArchive` runs each archive on its own `MutationObserver`, reset once answered, so the mutation finishes with no view attached. `useLeaving` marks a workspace being archived, and its changes are not read.

## Code

- `web/src/Archive.tsx`: `useArchive`
- `web/src/Archive.tsx`: `useLeaving`
