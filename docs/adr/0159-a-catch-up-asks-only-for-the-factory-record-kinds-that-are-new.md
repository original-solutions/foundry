# 159. A catch-up asks only for the factory record kinds that are new

Status: accepted, 2026-12-26

## Context

A machine's factory records share one version per owner, and a link sends them in version order from one cursor. A record of a kind the link's protocol does not carry is held back, and the cursor still moves past it. So a machine that updates may have missed records of a new kind below the version it holds. It used to ask the peer for every factory record from zero, until one catch-up ran to its end.

On a machine that had run for months that was 127,188 records, nearly all of them `run_event` records it already held. The cursor went back to zero, so a record the peer wrote during the replay waited behind all of it, and a link that closed started the replay again.

## Decision

- From `NEWER_KINDS_SINCE`, a hello can carry `newer_kinds`: `done`, the protocol at which this machine noted its last catch-up from the peer as done, and `held`, the highest version it holds of the peer's records.
- A machine names `newer_kinds` when a catch-up is noted as done at a protocol older than the newest kind the link may carry. With none noted it asks for every record from zero, as before.
- The sender keeps two cursors for such a peer. The first starts at `held` and sends every record above it. The second starts at zero and sends only the records at or below `held` of the kinds that came after `done`, up to the protocol the link speaks. It sends only in a round where the first had nothing to send, so a new record never waits for the catch-up.
- The sender ends the catch-up with one `factory_records` message that holds no record. The records sent again are below the peer's highest version, so no version can mark the end, and there may be none of them. The sender does not send it while a record of the newer kinds cannot be read.
- The receiver then notes the catch-up as done at the link's protocol. A link that closes first, or that refused a factory message, notes nothing, and the next link asks again.
- The hello leaves the peer out of `factory_versions` in the same cases as before. The dialer says hello before it knows what the peer speaks, and an older peer ignores `newer_kinds` and sends every record.

## Consequences

- Both machines must run this build before a link between them gains anything. The first update to it still replays in full from a peer that is older.
- A new record kind still needs its row in `HELD_BACK`. A kind that is missing there is never asked for again.
- A machine that lost records below the version it holds, for a reason other than a new kind, no longer gets them back from the next kind's catch-up.

## Code

- `crates/foundryd/src/sync/factory.rs`: `HELD_BACK`, `Asks`, `Catching`, `Feed`, `feed`
- `crates/foundryd/src/sync/link.rs`: `hello`, `own_hello`, `round`
- `crates/foundryd/src/store/factory.rs`: `factory_of_kinds_since`
- `crates/foundry-proto/src/messages.rs`: `NEWER_KINDS_SINCE`, `NewerKinds`
