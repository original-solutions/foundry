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
- While the acting coordinator speaks a protocol before `POOL_SINCE` (and at or after `FACTORY_SINCE`), an `Edit::SetFactory` that changes the pool from the held fleet pool is refused with the older-peer text: turning `defer_bulk` on, which the older coordinator cannot carry, and turning it off, which the older coordinator would number without the field and `keep_pool` would then undo. An edit that keeps the held pool goes, as relay's turn-on rule does, so pausing the factory or changing `max_runs` is never blocked by the pool during a rollout.
- A `SetFactory` forwarded by a peer whose protocol is below `POOL_SINCE` has its pool set to the held one before it is numbered or passed on (`pool_kept`), since that peer's form has no pool and would read as `ignore`. "Below" is the protocol of that peer's last copy (`speaks`), with the same gap between the last copy and the link that `Coordinator::uncarried` names. A peer with no known protocol is trusted as current: an accepted gap, since a peer's copy arrives before its edits.
- The fleet pool carries its own stamp (`SharedSettings.pool_stamp`). Every `SetFactory` numbered at `POOL_SINCE` stamps the pool, whether or not it changes it, since the whole factory value is last-writer-wins and a save carries every field it shows. Only a copy numbered below `POOL_SINCE` keeps the held pool and the held pool stamp. A merge takes the pool from the copy with the newer pool stamp, so a pool guessed from an older peer's copy never outranks the one a newer machine numbered. A factory "Setting overwritten" item names only a pool someone chose at `POOL_SINCE`. A side counts as chosen when its copy's pool stamp is that value's own stamp. Any other side takes the pool the merge holds, and so does each side of an item an older peer recorded, unless this machine holds that same item (the same lost stamp).
- `POST /api/factory/settings` takes `pool`, refuses a value other than `ignore` or `defer_bulk` with `field` `pool`, and keeps the held pool when a save leaves `pool` out. A form that sends no pool would otherwise turn `defer_bulk` off on every save; every other field is still sent whole.

## Code

- `crates/foundryd/src/factory/pressure.rs`: `hold`
- `crates/foundryd/src/gateway.rs`: `Reader::pool`
- `crates/foundryd/src/factory/pass.rs`: `Pass::claims`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `changes_pool`
- `crates/foundryd/src/coordinator/merge.rs`: `merge`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings`
