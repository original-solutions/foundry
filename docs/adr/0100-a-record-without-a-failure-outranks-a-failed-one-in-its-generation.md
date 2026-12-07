# 100. A record without a failure outranks a failed one in its generation

Status: accepted, 2026-12-07

## Context

A relay session's first fence can exit with a code other than 0 or 3, a full disk for one. That is a result: the owner records the session's end with the fence's output (#1068). In a split fleet two machines can hold one generation for a moment. The fence lets the first through, and the second's fence exits 3 and writes nothing. But the second's fence can also exit with another code before it reaches that check, a full disk again, and that failure is written beside the first machine's live record of the same generation. The store ranked one generation's records by the lower machine id alone, so a failure written by the lower machine hid the machine whose fence passed from the board, from attention, from carry, and from an owner restarting to settle.

## Decision

- A record without a failure at a generation comes only from the machine whose fence passed. Any other machine's record of that generation records a fence failure.
- `newest_host_sessions` and `newest_host_session` rank one session's records by generation, then a record without a failure above one with a failure, then the lower machine id. Every reader goes through that one rank: the board, attention, carry, the owner's newest read and settle. Of two failed records of one generation, the lower machine id wins, as before. That has a cost we accept: when the machine whose fence passed later fails its launch or prompt, a split-fleet fence failure of a lower machine id shows in place of that failure. The session ends either way, but the reason shown is the fence's output, and a reader that follows the record's owner, carry for one, follows that machine. #1068 fixes the rank's keys, so a tie between failures is left to the machine id. `live_manual_host_sessions` is unchanged: it still takes the lower machine id of the highest generation, which is safe because a manual session has one owner, so one writer per generation.
- An owner settling ignores another machine's failed record of its own generation entirely, and settles from the newest record left, below its generation when that was the only one. Settle reads every record of the generation it settles from in its one store read, `newest_host_session_generation`, so a restart whose own first write never landed is not ended by a split-fleet failure. When this machine already wrote its own ended record of its generation, settle starts from that record rather than the live one that outranks it, so a restart does not write the failure again.
- An owner whose fence failed always writes its failure, even beside another machine's record without a failure of its generation, which outranks it. Its `record()` shows the written failure until the owner has seen such a record in the store, and never after; `Owner::note_outranked` keeps that, from the same read that tells the owner of a newer generation. A fence that exits 3 still writes nothing and shows the session as owned elsewhere.
- A takeover owner whose fence fails writes its failure on its newer generation. That ends the session, and the older owner, which may still have been running, hears of the newer generation and stops. A takeover settles from the generation below it as ranked, so in a split fleet it can settle from the losing machine's fence failure: from progress that machine copied before the winner moved on, when the winner's record failed too, or from that failure alone, when the winner's record has not arrived. That needs factory runs on the relay (#1093's setting), and #1105 fixes it before that setting is turned on.

## Code

- `crates/foundryd/src/store/factory.rs`: `host_session_rank`, `Store::newest_host_session_generation`
- `crates/foundryd/src/factory/vims/relay/owner.rs`: `Owner::settle`, `Owner::note_outranked`, `Owner::record`
