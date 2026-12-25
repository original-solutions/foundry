# 158. A large message on a record link goes in pieces

Status: accepted, 2026-12-25

## Context

An end of a record link that hears nothing for `OFFLINE_AFTER` closes it, and the other end dials again. A message was heard only once all of it had arrived. The first message on every link is the whole of the shared settings, about 106 KB on 25 December 2026, most of it skill lessons. On a path too slow to carry that within `OFFLINE_AFTER`, a link closes before its first message ends, the next one starts the same message again, and no record crosses. Workers' links seen that day closed every 15 to 20 seconds after at most 38 KB. A worker cut off this way for long enough ends its factory sessions. A factory batch, up to `FACTORY_BATCH_BYTES`, fails the same way.

## Decision

- From `PIECES_SINCE`, settings, P1 records and factory records longer than a small limit are deflated and sent as `piece` messages of about 4 KB. The reader puts them together and takes the message as if it had come whole.
- Each piece restarts the reader's wait. Silence means that nothing arrived, not that a message has yet to finish.
- A piece counts as hearing from the peer only after one whole message was taken on that link. A machine is still never shown online on a link before its settings are taken.
- Only the task that sends rounds sends pieces, one message at a time. Heartbeats, edits and answers go whole and may come between two pieces.
- A peer below `PIECES_SINCE` is sent whole messages, as before.
- A link that closes for silence is a warning in the log. It was a debug line, so the loop above left no trace.

## Consequences

- A link works on a path that carries one piece within `OFFLINE_AFTER`, whatever the size of the settings.
- Both machines must run this build before a link between them gains anything.
- Settings are still sent whole on every new link and after every edit. Pieces make that safe on a slow path, and deflating makes it smaller, but it still grows with the lessons.

## Code

- `crates/foundryd/src/sync/pieces.rs`: `send`, `Assembling`
- `crates/foundryd/src/sync/link.rs`: `reading`, `send_in_pieces`
- `crates/foundry-proto/src/messages.rs`: `PIECES_SINCE`
