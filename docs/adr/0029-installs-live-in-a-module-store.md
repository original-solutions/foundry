# 29. Install state lives in a module store until the page reloads

Status: accepted, 2026-12-01

## Context

The update checklist and each machine's page show the same installs. A person can leave one for the other, or press Done, while the serving machine restarts.

## Decision

Sent installs and the hold on sending more live in a module-level `Installs` store, read through `useInstalls`, not in component state. Leaving either page keeps what was sent and still blocks a second install during a restart.

## Code

- `web/src/UpdateChecklist.tsx`: `Installs`
- `web/src/UpdateChecklist.tsx`: `useInstalls`
