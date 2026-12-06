# 99. The factory waits on a spent pool and never on an unread one

Status: accepted, 2026-12-06

## Context

The factory claimed a ready issue whenever a run slot was free, and a claim into a spent model pool starts a run that is rate limited at its first call and holds its slot and machine through the cooldown. Every machine with a gateway already reads the gateway's account health every 10 seconds. The spec `docs/specs/pool-pressure.md` lets the claim step read it. These decisions are the ones a later change could undo by accident, since each looks like a simplification.

## Decision

- Whether the check applies is decided from the gateway URL, never from a health value (PP2). `NotSet` is a URL with no management key, so it reads as unknown, not as no gateway. A machine with no URL never checks, whatever its store holds.
- Only a fresh `CoolingDown` or a fresh `NoAccounts` reads as spent (PP5). A reading older than `STALE_AFTER` is stale, and every other health (none yet, `NotSet`, `KeyUnreadable`, `KeyRefused`, `KeyReadStuck`, `Unanswered`) is unknown. A failure to read never holds a claim back and never paces claims. The reason an unknown pool gives is a fixed sentence, never the gateway's answer, its error text or a key.
- A Vims project is checked like a fleet project (PP7). Vims's proxy is logged in to the accounts the gateway pools, and the lease holder's gateway URL decides whether the check applies, whichever host the run goes to.
- The check sits in `Pass::claims` right after the `postponed` check, before the host-room, no-machine and run-slot checks (PP9). It is a wait, not a leave: the host-room check asks Vims for a count, which a held issue must not spend, and a held issue must not mark its project waiting in the `Book`, since keeping machines back for a project the pool holds back would not help it. It writes nothing to GitHub, asks for no workspace and reads no blockers. An issue whose kept blocker verdict still holds shows that verdict's text, and any other held issue shows the pool's reason.
- A gate, a feedback round and a resume are never held by the pool: they finish work already started.

## Code

- `crates/foundryd/src/factory/pressure.rs`: `hold`
- `crates/foundryd/src/gateway.rs`: `Reader::pool`
- `crates/foundryd/src/factory/pass.rs`: `Pass::claims`
