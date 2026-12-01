# 4. A secret value never outlives its send or reaches a log

Status: accepted, 2026-12-01

## Context

A call's body can hold a secret, such as a token on its way to a machine's store. `Debug` output reaches logs. An error that wraps a failed request can carry its body into the page. A typed token left in a form outlives the section locking around it.

## Decision

`Call`'s `Debug` impl leaves out the body. `send` in `machineSecrets.ts` throws a bare `Unconfirmed` when a secret or login call fails, and drops the underlying error. `AddToken` stays mounted when its section locks, so its result line survives a send still out, and it clears the typed login and token on the lock.

## Code

- `crates/foundry-proto/src/messages.rs`: `Call`
- `web/src/machineSecrets.ts`: `send`
- `web/src/MachineKept.tsx`: `AddToken`
