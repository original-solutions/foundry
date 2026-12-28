# 169. A close or an archive ends a person's session as finished

Status: accepted, 2026-12-28

## Context

Closing a terminal kills its agent with a signal. The session's record then read `failed`, the same as an agent that crashed, though someone had chosen to end it. A scheduled session whose workspace the tidy archived raised a failure nobody had to look at.

A session can be closed while it is starting, at work, waiting for a person or stuck, as well as at rest. Its state says what the agent was doing, not whether its end was chosen.

## Decision

- `POST /api/terminals/{id}/close` and an archive, by a person or by the tidy, end a live session outside the factory as `finished`, with exit code 0, whatever its state. The close is the reason it ended, so work it cut short is not a failure.
- The tidy archives no workspace with a session that is starting, at work, waiting or stuck. So only a person's close or archive ends one in those states.
- A factory session closed or archived this way still ends `failed`. The factory marks the ends it chose itself, and any other end is one its run has to hear about.
- An agent that ended on its own keeps the end its exit code gives it, and a later close or archive does not change it.

## Code

- `crates/foundryd/src/sessions/mod.rs`: `close_terminal`
- `crates/foundryd/src/sessions/factory.rs`: `close_on_purpose`
- `crates/foundryd/src/workspaces/mod.rs`: `close_terminals_with`
- `crates/foundryd/src/workspaces/archive.rs`: `archive`
