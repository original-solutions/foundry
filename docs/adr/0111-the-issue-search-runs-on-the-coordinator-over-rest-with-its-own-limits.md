# 111. The issue search runs on the coordinator over REST with its own limits

Status: accepted, 2026-12-14

## Context

The palette needs to find an issue or pull request by its number or its words across every project of a fleet. GitHub answers that through its search API, which is limited apart from REST: 30 searches a minute for a login, against 5,000 REST calls an hour. The factory already spends those REST calls on the coordinator, each login in one budget (`docs/specs/P2d-issue-cache.md`), and a spent budget pauses every call of that login until GitHub's reset.

Three things could go wrong. A search sent from any machine would spend a login's limits on a machine that does not count them. A search with no login set would fall back to the machine's own `gh` login, which is a person's, not the project's. A burst of searches that hit GitHub's search limit would pause the login's REST budget for up to an hour, and with it the factory's claims, its listings and every run's PR reads.

## Decision

`POST /api/issues/search` runs on the acting coordinator. Any other machine carries the call there with the same path and body, and a coordinator older than `ISSUE_SEARCH_SINCE` is not sent the call.

Each project is searched with the credential `Trackers::tracker` picks for its repo: the repo owner's App when it reaches the repo, else the first of the project's logins this machine holds a token for. The logins are the project's factory logins, then its host login. A project with none of these is skipped and says so. No search falls back to the machine's own `gh` login.

Every call goes through that credential's `GhCli` and is REST: `search/issues` for words, `repos/<owner>/<repo>/issues/<n>` for a number. None is GraphQL, so the search spends nothing from the GraphQL hour the factory's listings need.

The search has two limits of its own, kept per credential label on the injected clock: at most 20 searches in any 60 seconds, which stays under GitHub's 30 so a login used elsewhere at the same time keeps room, and a 60-second hold after GitHub answers a search with its rate limit. While either holds, the label's projects are skipped with the reason that GitHub's search limit is spent. A number read is not a search and is never held.

GitHub's primary rate limit on a `search/` call ends that call as failed and does not pause the label's REST budget. GitHub keeps the search limit apart from the REST limit and resets it each minute, so pausing REST on it would stop the factory for nothing. A secondary limit or HTTP 429 on a `search/` call is GitHub throttling the login as a whole, so it still pauses the label's REST budget, as it does for any other REST call. A REST pause that is already in force still refuses a search, since the search is a REST call.

## Code

- `crates/foundryd/src/api/search.rs`: `Searcher`, `router`, `IssueSearch`, `FoundIssue`, `SkippedProject`, `SEARCHES_PER_WINDOW`, `HOLD`, `fn admit`, `fn hold`
- `crates/foundryd/src/factory/github/gh.rs`: `path.starts_with("search/")`
- `crates/foundryd/src/factory/credential.rs`: `pub(crate) fn tracker`
- `crates/foundryd/src/sync/call.rs`: `ISSUE_SEARCH_SINCE`
- `crates/foundry-proto/src/messages.rs`: `ISSUE_SEARCH_SINCE`
- `crates/foundryd/src/daemon.rs`: `impl api::search::Searcher for FactoryRetrier`
