# 114. A link below the protocol floor is refused at the hello

Status: accepted, 2026-12-17

## Context

ADR 0002 gates each message form on the protocol that introduced it, and ADR 0110 keeps a retired protocol's constant. Until now no protocol was too old to link with, so every gate stayed for as long as any build could still speak below it, and each one kept a branch and tests for a peer that no machine in the fleet runs. The gates of `EDITS_SINCE`, `CALLS_SINCE`, `ANSWERS_SINCE` and `FACTORY_SINCE` guarded only peers on a release before v0.9.0. On 2026-12-17 every listed machine reported v0.67.0.

## Decision

`MIN_PROTOCOL` in `foundry-proto` is the oldest protocol a peer link may speak. The first floor was `UPDATES_SINCE`. It was raised to `LESSONS_SINCE` on 2026-12-31.

A link whose peer speaks below `MIN_PROTOCOL` is refused at the hello on both ends. The end that dialed ends the link after the peer's hello and notes the reason on its own dial, so the refused machine shows offline with a reason that says to update it. The end that accepted sends nothing and notes nothing: its own dial to that peer shows the reason. Listing a machine below the floor is not refused.

A floor is raised by one change that sets `MIN_PROTOCOL` and deletes every gate whose threshold is strictly below it, with the branch each one guarded for the older peer and the tests that exist only for such a peer. A raise never removes a constant: ADR 0110 still holds, and the order tests still pin each constant.

A raise is made only when every listed machine's sample reports a release at or above the new floor.

Above `UPDATES_SINCE`, a machine shut out by the floor needs a hand install or an install from its own UI, because a refused link carries no install call.

Each raise rewrites the floor sentence in `docs/install.md`'s `## Updates`.

## Code

- `crates/foundry-proto/src/messages.rs`: `MIN_PROTOCOL`
