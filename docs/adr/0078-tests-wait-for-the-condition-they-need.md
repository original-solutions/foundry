# 78. Tests wait for the condition they depend on

Status: accepted, 2026-12-01

## Context

An assertion made before its condition holds can pass for the wrong reason, or fail by timing. An absence asserted before a read answers passes vacuously. Radix restores focus only once a closed dialog has left the page. TanStack Query notifies observers on the next tick. A page already on a terminal URL passes a check of the URL's shape before it moves. Keys typed before a shell prompt shows can reach a terminal not yet attached.

## Decision

The absence tests in `App.test.tsx` wait for the attention and placements reads to answer and render first. Focus-return tests wait one macrotask through `settled` after a dialog closes. `overviewChanges` waits one tick after `setQueryData`. The e2e journey waits for the URL to leave the session's terminal URL, and for the shell prompt before it types.

## Code

- `web/src/App.test.tsx`: `with ${screenIs} on ${path}, puts neither the fleet alerts nor the waiting list in the strip`
- `web/src/App.test.tsx`: `settled`
- `web/src/SettingsFactory.test.tsx`: `overviewChanges`
- `web/e2e/ui.spec.ts`: `start a task, use its workspace's shell, and see the same screen after a reload`
