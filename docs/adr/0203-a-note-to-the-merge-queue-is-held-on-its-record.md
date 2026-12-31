# 203. A note to the merge queue is held on its record

Status: accepted, 2027-01-01.

## Context

A person can ask a project's merge queue, through the Director, to think again about its order ([director-acts.md](../specs/director-acts.md), DA14). The other actions press a button and are answered at once ([ADR 0199](0199-the-director-acts-by-pressing-the-cards-own-buttons.md)). A note is answered minutes later, by a Release Manager session that the project's coordinator starts, and that coordinator need not be the machine the Director acts on. A coordinator that takes over must not send the note in a second request.

## Decision

- The note is a field of the project's merge queue record, beside the presses. It is keyed by the reply and the place in its list that asked for it, so the same press made twice is one note.
- The route `POST /api/projects/{id}/merge-queue/note` writes it as `waiting`, or refuses with the reason when the queue or the Release Manager is off, or the factory, the project or the queue's machine is paused.
- The note is marked `sent` before the session starts, not after. When the session is known not to have started, it goes back to `waiting`.
- Each move names the note by its key. A note that took the place of the one that was read is never marked in its stead.
- When an order is due and no machine can take a request with a note, the request goes without it and the note keeps waiting. A fleet part way through an update still orders its queues.
- A note that has waited 8 minutes, whatever the reason, is refused with that reason. The limit is short enough that a session started just before it still answers inside the Director's 15 minutes. The wait is counted in the coordinator's memory: a takeover ends the note, and a restart on the same lease begins the 8 minutes again.
- A record adopted from another lease generation ends a `waiting` or `sent` note as `failed`. So a takeover never sends it again, and the Director's action reads `Not known`.
- The Director reads the result from the record, which reaches it by the same sync as every factory record. It does not press again after a lost answer: a note that never shows on the record is `Not known` after 2 minutes, and one with no reply is `Not known` after 15.
- The reply is read apart from the order. One that stands beside an order the queue cannot use is still the action's result.
- A request started only for a note that brings no usable order leaves the last order as it was.

## Consequences

- One note is held for each project. A second one is refused while the first is with the Release Manager, and the Director sends its own notes to one project in turn.
- A takeover can lose a note that was never sent. A person asks again. This is chosen over sending it twice.
- A note gives no new power over the queue: it is text in the request, and the answer goes through the checks every order goes through.

## Code

- `crates/foundry-proto/src/factory.rs`: `QueueNote`, `QueueNoteState`
- `crates/foundryd/src/factory/queue_records.rs`: `QueueRecords`, `NOTE_MOVED`
- `crates/foundryd/src/factory/queue/drive/ordering.rs`: `end_the_note`, `refuse_a_late_note`
- `crates/foundryd/src/factory/release_manager.rs`: `noted`, `body_with_a_note`
- `crates/foundryd/src/factory/director_thread/acts.rs`: `Acting`
