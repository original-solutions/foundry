# 15. A host token row locks unless the peer reports the host's token flag

Status: accepted, 2026-12-01

## Context

A peer can speak a host's protocol and still not know the host's name, and such a peer refuses the token. A peer built before the flag was reported omits it or sends null.

## Decision

`hostTokenAccess` locks a host's token row on another machine as older when the machine's protocol is below the host's `since`, or when its held record lacks the host's token flag. `HostTokens` shows the lock. `Integration.held` reads a missing or null flag as unknown.

## Code

- `web/src/machineAccess.ts`: `hostTokenAccess`
- `web/src/MachineKept.tsx`: `HostTokens`
- `web/src/integrations.ts`: `Integration.held`
