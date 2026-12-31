# 102. A Retry trusts instructors only, and closing pull requests are read onto the default branch

Status: accepted, 2026-12-08

## Context

Two choices in the factory's GitHub calls were recorded only in code comments. One was on code that moved from `runs/start.rs` into `factory/github/read.rs`, the other on `retry_stuck` in `factory/github/write.rs`. Both comments are gone under ADR 0001, so the choices are recorded here.

A run's text checks let the project's GitHub App bot edit an approved issue without refusing it. Retry of a stuck issue runs on whichever machine is asked. That machine may not hold the App, and it knows only the project's login.

GitHub's `closedByPullRequestsReferences` links a closing pull request only when the pull request is onto the repo's default branch. A pull request onto another base is not in that list.

## Decision

- `retry_stuck` passes no App bot to `text_check`: it checks with `approved_text`, which the label route also uses. Only the instructors' approval keeps the text unchanged for a Retry. This is stricter than a run's text checks. Being stricter can only refuse a retry; it never approves text.
- `open_pull_requests_closing` reads the open pull requests that close an issue with `CLOSING_PRS_QUERY`, in one call. It finds pull requests onto the default branch only. A pull request onto another base is found only through the ledger: `existing_pull_request` first reads, by number, the newest pull request each earlier run of the issue recorded with `pr_opened`, then that run's newest `pr_left`, before it asks this query. A bot author's login is written `app/<login>`, as `gh pr list` writes it.

## Consequences

- An issue the App bot edited after an instructor approved it cannot be retried until an instructor approves it again.
- Dropping the ledger lookup in `existing_pull_request` as redundant would miss an open pull request onto a base that is not the default.
- An open pull request onto another base that no earlier run recorded as its newest is not found, and the run does not resume it. It may continue the previous attempt's branch (`resume_from`), else it starts from the base.

## Code

- `crates/foundryd/src/factory/github/write.rs`: `retry_stuck`, `approved_text`
- `crates/foundryd/src/factory/github/read.rs`: `CLOSING_PRS_QUERY`, `open_pull_requests_closing`
- `crates/foundryd/src/factory/runs/start.rs`: `existing_pull_request`
