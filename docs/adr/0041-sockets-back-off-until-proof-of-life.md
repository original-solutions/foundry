# 41. Sockets retry with a backoff that resets only on proof of life

Status: accepted, 2026-12-01

## Context

Terminals outlive daemon restarts. The daemon lists a terminal a moment before its holder serves the socket. A holder that keeps cutting off a slow client with 1013 must not be hammered. A socket that opens and fails at once would otherwise be retried every 500 ms.

## Decision

`TerminalPane` ends a socket for good only on 1000, when the child exited, and 1011, when the daemon gave a reason. Every other end is retried, including 1013, a drop with no code, and a socket that never opened. The wait starts at 500 ms, doubles up to 5 s, and resets only after a connection has stayed up for `STEADY_AFTER`. Retrying stops only when the synced state says the terminal is not running.

`useFleet` resets its backoff once the daemon has sent a message, not when the socket opens. `useFleet` drops an events socket that has sent nothing for `EVENTS_SILENT_SECONDS`, without waiting for its close, and retries it with the same backoff.

## Code

- `web/src/TerminalPane.tsx`: `TerminalPane`
- `web/src/TerminalPane.tsx`: `STEADY_AFTER`
- `web/src/useFleet.ts`: `useFleet`
