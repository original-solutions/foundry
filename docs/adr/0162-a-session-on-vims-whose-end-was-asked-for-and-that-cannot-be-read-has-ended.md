# 162. A session on Vims whose end was asked for and that cannot be read has ended

Status: accepted, 2026-12-26

## Context

A run on Vims reads its session's state from the relay's owner of that session, which lives in the coordinator's memory. Two things take the state away while the workspace is still shown:

- the run recorded a stop or a removal of the workspace. The view then no longer reads the session from the relay, whether or not an owner is still in memory, and after a restart no owner is made for it;
- the coordinator restarted after the turn was ended, and nothing on the stopped workspace can be taken up again.

The resume step read a session with no state and a shown workspace as one whose machine is away. It resumed the run only once that machine had been unreachable for 15 minutes. A workspace on Vims belongs to the coordinator, which is never unreachable to itself, so the run waited until `limits.minutes`, held its slot, and said nothing.

## Decision

- The record Foundry keeps of the hosted run decides, not the time that has passed. A session with no state has ended when its workspace has an `end-turn`, a `stop` or a `remove` attempted. While an owner still shows a state, the session has not ended, whatever is recorded.
- A workspace that sleeps between turns, or rests while its gate runs, has only `pause` and `start` recorded, so it is never read as ended.
- Vims must answer in the same read. In an outage nothing is read as ended, and the run waits.
- The run goes stuck at once, with `session-ended-badly` and the reason that the session on Vims ended without a result. No resume is spent, and the workspace is stopped and kept. A passing gate, a merged or closed pull request and a closed issue also record such an end on a run that is still building, but the gate step or the closed-issue step finishes those before this rule applies. What is left for the resume step is a stop to stuck that was cut short before its decision was written. A resume would undo that decision, and it would remove the workspace the stop was keeping for a person.
- The reason of the stop that was cut short was never written, so the resume step looks for it again. It reads the issue live, not from the snapshot, and when the issue's text changed, the `factory:building` label was removed or someone else was assigned, the run goes stuck with that code and reason. The same holds for a text whose edit history cannot be judged (`edits-unverifiable`) and for a run with no approval on record (`approval-unconfirmed`). The text is judged first, because a run stopped for its text or its approval must not be retried on the old approval. When GitHub cannot be read, nothing is written and the next pass reads again. A cause that cannot be read again is lost, and the run says that the session on Vims ended without a result.
- A result that was captured before the end and not read is not acted on. Its files stay on the kept workspace for the person who takes the run up.
- Ending a session whose workspace already has a stop or a removal recorded, and that no owner holds, has nothing left to do. It answers done, so the stuck stop is written and the slot is freed.

## Code

- `crates/foundryd/src/factory/runs/resume.rs`: `SESSION_ON_VIMS_ENDED`
- `crates/foundryd/src/factory/runs/stop.rs`: `standing_cause`
- `crates/foundryd/src/factory/worker.rs`: `session_ended`
- `crates/foundryd/src/factory/vims/worker.rs`: `VimsView`, `end_recorded`
- `crates/foundryd/src/factory/vims/worker/relay.rs`: `relay_end`
