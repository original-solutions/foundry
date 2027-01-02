# 166. A failed Codex request is read as a StopFailure of a seat or a build

Status: accepted, 2026-12-27

## Context

Codex sends no `Stop` after a turn whose last model call failed. The spec (`docs/specs/agent-providers.md`, "A failed turn") says which failed call of the turn's own thread is the failed turn of a seat or a build, that Foundry acts on that one event, and that a later `Stop` or `Interrupt` does not write the turn again. It leaves four things open: how the reader knows a seat or a build, how a later `Stop` is told from a new turn's, where the status is in Codex's text, and what "the message says the quota is spent" means.

## Decision

- The hook's door turns such a call into the payload of a Claude `StopFailure` with only the kind of failure, so one path writes the turn and marks the account for both agents. The vendor's message is dropped there, before anything can record it.
- The call's `kind` is `sampling` or `foreground_compaction`. Codex 0.180.0 sends no `Stop` after a failed compaction in the foreground, so without its `kind` the session would stay Working. Any other kind, the plain `compaction` included, changes nothing, because the turn may go on after it.
- Such a call is the failed turn at once, whatever its `error`, and its `attempt_number` is not read. That holds for a dead connection too, a call whose `error` is `Connection failed: error sending request`, because the profile sets `unbounded_connection_retries = false` beside the two retry settings at 0. While that feature of Codex is on, as it is by default, Codex tries a dead connection again without a limit, so no attempt is the last one and a rule that counts attempts cannot be right. If Codex does try again after a failed attempt, a second failure has the same `turn_id` and does not write the turn again.
- A Codex session with any factory mark counts as a seat or a build. The other marked sessions, such as a gate or a reader, always run on Claude.
- The failed turn leaves Codex's `turn_id` on the second line of the `counts` file in the session's folder, under the counts themselves. The next prompt or turn writes the file without it. A `Stop` or a second failure with that same `turn_id` is read as an `Interrupt`: the session is Idle, no turn is written, no account changes, its brief and trail stay as they are, and the log has a warning. One with another `turn_id` is a new turn's and is written, because the post of its prompt can be lost. So a Codex factory session's hook goes into the brief only after that check, in the order the hooks arrived. While the file cannot be read, such a hook is answered with an error, no turn is written and no account changes.
- The counts and the `turn_id` are one file, put in place at once, so no restart leaves a failed turn counted without its `turn_id`. The account is marked Failed before the turn is counted, so a restart between the two leaves a Failed account and a turn not counted, never a counted turn whose account still looks ready. When the store refuses the account's record, the turn is still counted and the hook is answered with an error, as for Claude. While the file cannot be written, the hook is answered with an error and the turn is not counted. Codex normally sends nothing after a failed turn, and the hook command posts again only when its connection is refused, so that turn is lost, and a `Stop` that did come for it would be written as a completed turn. A field in memory would be lost in a restart, and a late `Stop` would then clear an account that had just failed. A session's folder is not a record, so nothing is sent to other machines.
- A status is read only after the two openings Codex itself writes, `unexpected status ` and `exceeded retry limit, last status: `. A number anywhere else is the vendor's text or part of a URL.
- A 429 is a spent quota only when its text says so: it holds the exact text on the contract page, or `exceeded your current quota`. The word `quota` alone is not enough, because a limit per minute and the URL at the end of the text can hold it. Some vendors write that second text for a limit per minute too, so a text that also names a limit per second, minute or hour, or says when to retry, is not a spent quota. It says when to retry only when `retry in`, `retry after` or `try again in` is followed straight away by a number, or within four words by a moment, second, minute or hour, so `try again in a few seconds` passes and `Retry after adding credits` is still a spent quota. Whole words are compared, so `before retrying` is not a time to retry. Any other 429 is a `server_error`. With no status, only the exact text on that page (`docs/codex-contract.md`, "The exact error texts (C4)") is a spent quota, because a guess in this row stops an account that works.
- On a ChatGPT plan, a text that says a plan's usage limit is reached is a `billing_error` too, with or without a status. [ADR 0216](0216-a-chatgpt-plan-pays-for-factory-work.md) says which words count.

## Consequences

- A text Codex changes in a later version reads as `unknown`, which ends the turn and leaves the account alone.
- A text newly recorded on the contract page goes where its failure belongs:
  - `CODEX_PASSING_TEXTS`, only when the failure can pass and the whole text is Codex's own, such as an answer cut off partway;
  - `CODEX_SPENT_QUOTA`, when it says the quota is spent;
  - a match on its fixed part, when it is a server error sent as an event, because the rest of that text is the vendor's;
  - nowhere, when it cannot pass, such as a refused prompt or a conversation that is too long. It stays `unknown`.

## Code

- `crates/foundryd/src/sessions/hooks.rs`: `answered`, `codex_failed_turn`, `codex_api_error`, `codex_status`, `says_the_plan_is_at_its_limit`, `says_the_quota_is_spent`, `says_the_limit_passes`, `turn_id_of`, `already_failed`, `mark_account`, `CODEX_TURN_KINDS`, `CODEX_LOST_CONNECTION`, `CODEX_PASSING_TEXTS`, `CODEX_SPENT_QUOTA`, `CODEX_PLAN_LIMITS`, `CODEX_SHORT_WINDOWS`, `CODEX_TIME_FOLLOWS`, `CODEX_SHORT_TIMES`, `CODEX_STATUS_FOLLOWS`
- `crates/foundryd/src/sessions/turns.rs`: `save_counts`, `turn_failed`
