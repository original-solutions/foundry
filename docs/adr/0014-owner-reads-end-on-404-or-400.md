# 14. Owner-held reads are bodyless POSTs, and a 404 or 400 ends them

Status: accepted, 2026-12-01

## Context

A workspace's changes, commits and shipping state, and a session's trail, live on the machine that owns them. The serving daemon carries only POSTs to the owner. A 404 from the owner means it no longer has the thing. A 400 means the owner runs an older Foundry that does not carry the route.

## Decision

`workspaceChanges`, `workspaceCommit`, `workspaceShipping` and `sessionTrail` POST with no body. An unreachable owner answers 503 or 504.

`gone` treats 404 and 400 as final, and `pollEvery` stops polling for good on them. The rule covers every polled read. The daemon never answers its own query-less reads (attention, placements, briefs) with 404 or 400, so in practice only carried reads stop. `NextSteps` keeps the error in the cache indefinitely, so a remount after the cache let go still knows. `StepsFiles` does not ask again, on the timer or on a state change. `closeTerminal` counts a 404 as the terminal already ended.

## Code

- `web/src/api.ts`: `workspaceChanges`
- `web/src/api.ts`: `workspaceCommit`
- `web/src/api.ts`: `workspaceShipping`
- `web/src/api.ts`: `sessionTrail`
- `web/src/api.ts`: `closeTerminal`
- `web/src/poll.ts`: `gone`
- `web/src/poll.ts`: `pollEvery`
- `web/src/NextSteps.tsx`: `NextSteps`
- `web/src/StepsFiles.tsx`: `StepsFiles`
