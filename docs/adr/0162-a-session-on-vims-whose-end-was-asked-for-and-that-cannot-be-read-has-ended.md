# 162. A session on Vims whose end was asked for and that cannot be read has ended

Status: accepted, 2026-12-26

## Context

A run on Vims reads its session's state from the relay's owner of that session, which lives in the coordinator's memory. Two things take the state away while the workspace is still shown:

- the run recorded a stop or a removal of the workspace, and the relay then keeps no owner for it;
- the coordinator restarted after the turn was ended, and nothing on the stopped workspace can be taken up again.

The resume step read a session with no state and a shown workspace as one whose machine is away. It resumed the run only once that machine had been unreachable for 15 minutes. A workspace on Vims belongs to the coordinator, which is never unreachable to itself, so the run waited until `limits.minutes`, held its slot, and said nothing.

## Decision

- The record Foundry keeps of the hosted run decides, not the time that has passed. A session with no state has ended when its workspace has an `end-turn`, a `stop` or a `remove` attempted.
- A workspace that sleeps between turns, or rests while its gate runs, has only `pause` and `start` recorded, so it is never read as ended.
- Vims must answer in the same read. In an outage nothing is read as ended, and the run waits.
- Such an end is an interruption. It uses one of `interruption_resumes`, and the old workspace is archived before a new one is made. After the last resume the run is stuck with `session-ended-badly` and the reason that the session on Vims ended without a result.
- Ending a session whose workspace already has a stop or a removal recorded, and that no owner holds, has nothing left to do. It answers done, so the stuck stop is written and the slot is freed.

## Code

- `crates/foundryd/src/factory/runs/resume.rs`: `SESSION_ON_VIMS_ENDED`
- `crates/foundryd/src/factory/worker.rs`: `session_ended`
- `crates/foundryd/src/factory/vims/worker.rs`: `VimsView`
- `crates/foundryd/src/factory/vims/worker/relay.rs`: `relay_end`
