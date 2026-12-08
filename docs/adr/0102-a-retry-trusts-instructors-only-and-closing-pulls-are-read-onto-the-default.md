# 102. A Retry trusts instructors only, and closing pull requests are read onto the default branch

Status: accepted, 2026-12-08

## Context

Two choices in the factory's GitHub reads were recorded only in code comments. Moving the code into `factory/github/` removed the comments, as ADR 0001 requires, so the choices are recorded here.

A run's text checks let the project's GitHub App bot edit an approved issue without refusing it. Retry of a stuck issue runs on whichever machine is asked. That machine may not hold the App, and it knows only the project's login.

GitHub's `closedByPullRequestsReferences` links a closing pull request only when the pull request is onto the repo's default branch. A pull request onto another base is not in that list.

## Decision

- `retry_stuck` passes no App bot to `text_check`. Only the instructors' approval keeps the text unchanged for a Retry. This is stricter than a run's text checks. Being stricter can only refuse a retry; it never approves text.
- `open_pull_requests_closing` reads the open pull requests that close an issue with `CLOSING_PRS_QUERY`, in one call. It finds pull requests onto the default branch only. A pull request onto another base is found by its branch: `existing_pull_request` reads the pull requests the run's ledger recorded before it asks this query. A bot author's login is written `app/<login>`, as `gh pr list` writes it.

## Consequences

- An issue the App bot edited after an instructor approved it cannot be retried until an instructor approves it again.
- Dropping the ledger lookup in `existing_pull_request` as redundant would miss an open pull request onto a base that is not the default.

## Code

- `crates/foundryd/src/factory/github/write.rs`: `retry_stuck`
- `crates/foundryd/src/factory/github/read.rs`: `CLOSING_PRS_QUERY`, `open_pull_requests_closing`
- `crates/foundryd/src/factory/runs/start.rs`: `existing_pull_request`
