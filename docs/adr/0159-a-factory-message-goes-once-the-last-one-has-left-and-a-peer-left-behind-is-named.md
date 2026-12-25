# 159. A factory message goes once the last one has left, and a peer left behind is named

Status: accepted, 2026-12-26

## Context

A record link sent factory records only in a round that began with an empty send queue, so that a P1 record, a settings change or a heartbeat never waited behind more than one factory message. On a path slow enough that something is always queued, no round began with an empty queue. The link stayed up, P1 records crossed, and factory records stopped with nothing in the log. A worker whose records do not arrive ends its factory sessions.

A link has no acknowledgement. The only word on what a peer holds is the version in its hello, which it says once, as the link opens.

## Decision

- The sending task counts the messages it queues after each factory message. The queue is first in, first out, so when it holds no more than that count, the factory message has left it and the next one may go, whatever else waits. The pieces of one message are one factory message. Heartbeats sent on a tick, edits and answers are not counted, which can only make a factory message wait longer.
- For each peer, `Delivery` keeps the versions this machine had as its newest and when each was first seen. The oldest one the peer is not presumed to hold says how long records have waited. The record's version says what is delivered; the clock only measures the wait.
- A peer is presumed to hold what its hello said, and what an open link's writer has taken. What a link took is forgotten when that link closes or a newer one opens, unless it was taken `SETTLED_AFTER` earlier, longer than a link lives after the peer refuses records (`RETRY_REFUSED`) or goes silent. A redial therefore brings the first wait back instead of starting it again.
- Records of a kind the link's protocol does not carry count as held when the peer's next hello, in the same protocol, has all that were carried.
- A wait of `WARN_EVERY` for a peer heard within `OFFLINE_AFTER` is a warning, at most one each `WARN_EVERY`. It holds the peer's id, two versions and a number of seconds, and nothing from a record. An offline peer's wait starts when it is back.

## Consequences

- Factory records cross a link whose queue never empties, one message at a time.
- A stalled queue is named after a minute. Records that a link's writer took and the peer never stored are named only after that link closes, so up to about a link's life later than a minute.
- What the operating system has buffered counts as taken.

## Code

- `crates/foundryd/src/sync/delivery.rs`: `Delivery`, `SETTLED_AFTER`
- `crates/foundryd/src/sync/link.rs`: `Cursors`, `at_most`, `drained`
- `crates/foundryd/src/sync/pieces.rs`: `send_counted`
- `crates/foundryd/src/sync/factory.rs`: `watch_own`
