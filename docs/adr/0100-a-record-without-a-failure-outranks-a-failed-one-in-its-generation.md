# 100. A record without a failure outranks a failed one in its generation

Status: accepted, 2026-12-07

## Context

A relay session's first fence can exit with a code other than 0 or 3, a full disk for one. That is a result: the owner records the session's end with the fence's output (#1068). In a split fleet two machines can hold one generation for a moment. The fence lets the first through and fails the second, so the second's failure can be written beside the first machine's live record of the same generation. The store ranked one generation's records by the lower machine id alone, so a failure written by the lower machine hid the machine whose fence passed from the board, from attention, from carry, and from an owner restarting to settle.

## Decision

- A record without a failure at a generation comes only from the machine whose fence passed. Every other machine's record of that generation is a fence failure.
- `newest_host_sessions` and `newest_host_session` rank one session's records by generation, then a record without a failure above one with a failure, then the lower machine id. Every reader goes through that one rank: the board, attention, carry, settle and the re-own. `live_manual_host_sessions` is unchanged: it already leaves out failed records.
- An owner settling ignores another machine's failed record of its own generation entirely, and settles from the newest record left, below its generation when that was the only one. Settle reads that record in its one store read, `newest_host_session_skipping`, so a restart whose own first write never landed is not ended by a split-fleet failure.
- An owner whose fence failed writes its failure unless another machine's record without a failure of its generation is already held. Its `record()` shows the written failure until one is, and never after. A fence that exits 3 still writes nothing and shows the session as owned elsewhere.
- A takeover owner whose fence fails writes its failure on its newer generation. That ends the session, and the older owner, which may still have been running, hears of the newer generation and stops.

## Code

- `crates/foundryd/src/store/factory.rs`: `host_session_rank`, `Store::newest_host_session_skipping`
- `crates/foundryd/src/factory/vims/relay/owner.rs`: `Owner::settle`, `Owner::end_fence`, `Owner::record`
