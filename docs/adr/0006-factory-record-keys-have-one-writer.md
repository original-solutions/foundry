# 6. Each factory record key has one writer

Status: accepted, 2026-12-01

## Context

Factory records are single-writer, as P1's are. A key two machines share would let one machine replace the other's record.

## Decision

`FactoryRecord::key` keys each kind so only one machine writes it.

- A run event is `<run>/<owner>/<version>`. No event is rewritten.
- A status is `<project>/<owner>`.
- A machine's held logins are keyed by the machine.
- A session turn is `<session>/<owner>`. The reader takes the turn written by the machine that owns the session's P1 record.
- A host run is `<run>/<generation>`. Each lease generation has one holder.

## Code

- `crates/foundry-proto/src/factory.rs`: `FactoryRecord::key`
