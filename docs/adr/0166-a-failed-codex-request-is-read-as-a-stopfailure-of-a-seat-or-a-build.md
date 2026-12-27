# 166. A failed Codex request is read as a StopFailure of a seat or a build

Status: accepted, 2026-12-27

## Context

Codex sends no `Stop` after a turn whose last model call failed. The spec (`docs/specs/agent-providers.md`, "A failed turn") says a failed call of the turn's own thread is the failed turn of a seat or a build, that Foundry acts on that one event, and that a later `Stop` or `Interrupt` does not write the turn again. It leaves four things open: how the reader knows a seat or a build, how a later `Stop` is told from a new turn's, where the status is in Codex's text, and what "the message says the quota is spent" means.

## Decision

- The hook's door turns such a call into the payload of a Claude `StopFailure` with only the kind of failure, so one path writes the turn and marks the account for both agents. The vendor's message is dropped there, before anything can record it.
- A Codex session with any factory mark counts as a seat or a build. The other marked sessions, such as a gate or a reader, always run on Claude.
- The failed turn leaves an empty `failed` file in the session's folder, and the next prompt removes it. While it is there, a `Stop` or a second failure is read as an `Interrupt`: the session is Idle, no turn is written and no account changes. A field in memory would be lost in a restart, and a late `Stop` would then clear an account that had just failed. A session's folder is not a record, so nothing is sent to other machines.
- A status is read only after the two openings Codex itself writes, `unexpected status ` and `exceeded retry limit, last status: `. A number anywhere else is the vendor's text or part of a URL.
- A 429 is a spent quota when its text has the word `quota`. With no status, only the exact text on the contract page (`docs/codex-contract.md`, "The exact error texts (C4)") is one, because a guess in this row stops an account that works.

## Consequences

- A text Codex changes in a later version reads as `unknown`, which ends the turn and leaves the account alone.
- A text newly recorded on the contract page is added to `CODEX_PASSING_TEXTS`.

## Code

- `crates/foundryd/src/sessions/hooks.rs`: `answered`, `codex_failed_turn`, `codex_api_error`, `codex_status`, `names_a_quota`, `already_failed`, `CODEX_PASSING_TEXTS`, `CODEX_SPENT_QUOTA`, `CODEX_STATUS_FOLLOWS`
- `crates/foundryd/src/sessions/turns.rs`: `failed_file`, `turn_failed`
