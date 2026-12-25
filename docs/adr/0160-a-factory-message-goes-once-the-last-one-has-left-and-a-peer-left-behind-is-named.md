# 160. A factory message goes once the last one has left, and a peer left behind is named

Status: accepted, 2026-12-26

## Context

A record link sent factory records only in a round that began with an empty send queue, so that a P1 record, a settings change or a heartbeat never waited behind more than one factory message. On a path slow enough that something is always queued, no round began with an empty queue. The link stayed up, P1 records crossed, and factory records stopped with nothing in the log. A worker whose records do not arrive ends its factory sessions.

A link has no acknowledgement. The only word on what a peer holds is the version in its hello, which it says once, as the link opens.

## Decision

- The sending task counts the messages it queues after each factory message. The queue is first in, first out, so when it holds no more than that count, the factory message has left it and the next one may go, whatever else waits. The pieces of one message are one factory message. Heartbeats sent on a tick, edits and answers are not counted, which can only make a factory message wait longer.
- For each peer, `Delivery` keeps the versions this machine had as its newest among the records the peer's protocol carries, and when each was first seen. The oldest one the peer is not presumed to hold says how long records have waited. The record's version says what is delivered; the clock only measures the wait.
- A peer is presumed to hold what its last hello said, and what a link's writer has taken since. Only a hello, or the peer going offline, ends a wait: until the next hello, a wait for records a link took is hidden, not dropped. A hello that does not hold those records brings the first wait back, however long ago they were taken.
- A link that closes proves nothing, so what it took stays presumed until the next hello. The exception is a peer that has another link open which has yet to take the same records: no hello is due then, so they count as waiting, unless they were taken `SETTLED_AFTER` before the close, longer than a link lives after the peer refuses records (`RETRY_REFUSED`) or goes silent.
- A hello that names a lower version than the hello before it, or a link in another protocol, starts the wait at that hello. The peer asks for records it held or was not due before.
- A hello that asks only for newer kinds ([ADR 0159](0159-a-catch-up-asks-only-for-the-factory-record-kinds-that-are-new.md)) leaves the peer out of `factory_versions`, and the peer still holds what it held. On a link that answers it, the version the hello said is its `held`, not zero. The messages of that catch-up count as factory messages, so the next one waits for each of them to leave the queue. The empty message that ends the catch-up is one of them: it goes only once the last batch has left.
- The records sent again in such a catch-up are at or below the version the peer holds, so no version says they wait. `Delivery` keeps one wait for the whole catch-up, from the hello that first asked for it, when this machine has a record of those kinds to send. The wait outlasts the link while each next hello asks for the same kinds. It is hidden once a link has taken the whole catch-up, and a hello that asks again brings it back. A hello that no longer asks ends it. A hello in another protocol, one that names a lower version, or one that asks from other kinds starts it anew.
- A record of a kind the peer's protocol does not carry never waits. `watch` reads the newest version each peer's protocol carries, so such a record makes no wait and lends no age to a record written later. It asks the store once for each protocol an online peer speaks, and again only when this machine has written a factory record, so an idle machine and a peer that is gone cost no read.
- A record is rewritten in place, so a newer version of it replaces the older one, which no link can send any more. The wait the older version began stays, so a record rewritten every 30 seconds that never arrives is named. It ends as any other does, when the peer holds that version or a later one.
- The list of waits stays short under steady writing. Of the waits over `WARN_EVERY` old, one goes when the waits either side of it are no further apart than a tenth of the later one's age. The oldest wait and the oldest the peer is not presumed to hold always stay.
- A wait of `WARN_EVERY` for a peer heard within `OFFLINE_AFTER` is a warning, at most one each `WARN_EVERY`. It holds the peer's id, versions and a number of seconds, and nothing from a record. When a catch-up of newer kinds waits, the warning says so, because the last version sent to the peer can then equal this machine's newest. An offline peer's wait starts when it is back.

## Consequences

- Factory records cross a link whose queue never empties, one message at a time.
- A stalled queue is named after a minute. Records that a link's writer took and the peer never stored are named only at the peer's next hello, so later than a minute by up to the rest of that link's life and the redial. The warning then says how long they have waited, as exactly as the next point says.
- The wait named is exact while the oldest waiting record stays the same, however much is written meanwhile. Once a hello or the link's own progress moves past that record, the wait named for the rest can be short by up to a tenth of itself. A wait of a minute is still named after a minute.
- A healthy peer whose link closes is not named before its next link opens.
- What the operating system has buffered counts as taken.
- A catch-up of newer kinds has one wait, so a long one that is still moving is named after a minute, until its end has been queued. The records it still has to send have waited that long.

## Code

- `crates/foundryd/src/sync/delivery.rs`: `Delivery`, `SETTLED_AFTER`
- `crates/foundryd/src/sync/link.rs`: `Cursors`, `at_most`, `drained`
- `crates/foundryd/src/sync/pieces.rs`: `send_counted`
- `crates/foundryd/src/sync/factory.rs`: `Feed`, `Carried`, `watch`, `watch_own`
