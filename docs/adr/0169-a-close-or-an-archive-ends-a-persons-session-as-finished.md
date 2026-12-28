# 169. A close or an archive ends a person's session as finished

Status: accepted, 2026-12-28

## Context

Closing a terminal kills its agent with a signal. The session's record then read `failed`, the same as an agent that crashed, though someone had chosen to end it. A scheduled session whose workspace the tidy archived raised a failure nobody had to look at.

A session can be closed while it is starting, at work, waiting for a person or stuck, as well as at rest. Its state says what the agent was doing, not whether its end was chosen.

## Decision

- `POST /api/terminals/{id}/close` and an archive, by a person, by the tidy or by the factory, end a live session outside the factory as `finished`, with exit code 0, whatever its state. The close is the reason it ended, so work it cut short is not a failure.
- The tidy passes over a workspace with a session that is starting, at work, waiting or stuck. A person's close or archive can end one in those states, and so can the factory: it archives a run's workspaces by force, without looking at who else is in them. A person's session still at work in a factory workspace therefore ends `finished` when the factory archives it.
- `finished` alone does not say who ended the session.
- A factory session closed or archived this way still ends `failed`. The factory marks the ends it chose itself, and any other end is one its run has to hear about.
- A machine cut off from the lease holder closes its own factory sessions, and that close is not marked as on purpose. Such a session ends `failed`, with `cut_off` set, and its run resumes without using one of its interruption resumes (P2-factory G10).
- An agent that ended on its own keeps the end its exit code gives it, and a later close or archive does not change it.

## Code

- `crates/foundryd/src/sessions/mod.rs`: `close_terminal`
- `crates/foundryd/src/sessions/factory.rs`: `close_on_purpose`, `cut_off_factory`
- `crates/foundryd/src/workspaces/mod.rs`: `close_terminals_with`
- `crates/foundryd/src/workspaces/archive.rs`: `archive`
- `crates/foundryd/src/factory/fleet.rs`: `archive`, `archive_request`
