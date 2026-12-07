# 101. One factory identity decides who is the factory

Status: accepted, 2026-12-07

## Context

A project's factory acts on GitHub as the first login of its ordered list that the machine holds a token for (ADR 0024), and as the repo owner's GitHub App bot when the App is held. When the token for the first login goes away, the factory falls back to a later login. The issues it claimed, the status comments it wrote and the pull requests it opened under the earlier login are still its own.

Each check of "is this the factory" took the acting login and the bot as loose arguments. Only the assignee check also read the earlier logins. A claim comment, a status comment, a hold comment, a claim's removal of `factory:ready` or a pull request by an earlier login read as someone else's. After a fallback the pass found no claim of the factory's on an issue it had claimed, a second status comment was posted beside the first, and a claim's own removal of `factory:ready` read as a stranger's, so the approval it was made on was refused.

Whose comments, claims and pull requests count as the factory's is a trust boundary, like whose records a machine accepts (ADR 0006). One value should hold it, so no check can see less of it than another.

## Decision

`FactoryIdentity` holds every login of the project's factory and its App bot. `RunProject::identity` builds it: the acting login, then every login of the project's list, deduplicated ignoring ASCII case with the first spelling kept, and the bot.

- `FactoryIdentity::is_factory` is true for any of its logins, ignoring ASCII case, unless GraphQL names the author a `Bot`, and for its App bot by `is_app_bot`'s spellings.
- `FactoryIdentity::is_own_comment` is `is_factory` for a REST comment author. A deleted author is never the factory.
- `FactoryIdentity::is_own_login` is true for any of its logins and never for the bot. An assignee is a login.
- Every check of who the factory is takes `&FactoryIdentity`: claim comments, the status comment, the hold comment, a claim's removal of `factory:ready`, the factory's own comments, its pull requests and its assignees.
- Instructor trust is not part of it. The bot is trusted as an instructor through `approval` and `text_check`, which take the bot alone. A login of the factory is an instructor only when the instructors list names it.

## Code

- `crates/foundryd/src/factory/github/read.rs`: `FactoryIdentity`, `FactoryIdentity::is_factory`, `FactoryIdentity::is_own_comment`, `FactoryIdentity::is_own_login`, `judge_claimed_approval`, `claimed_approval`
- `crates/foundryd/src/factory/github/write.rs`: `upsert_status_comment`, `newest_claim`
- `crates/foundryd/src/factory/github/mod.rs`: `Tracker::claimed_approval`, `Commenting::upsert_status_comment`
- `crates/foundryd/src/factory/runs/mod.rs`: `RunProject::identity`, `RunContext::unassign`, `RunContext::upsert_status`, `newest_own`
- `crates/foundryd/src/factory/runs/start.rs`: `is_own_pull`, `takeover`, `existing_pull_request`
- `crates/foundryd/src/factory/runs/building.rs`: `release_old_claim`
- `crates/foundryd/src/factory/runs/stop.rs`: `persons_move`
- `crates/foundryd/src/factory/pass.rs`: `found_claim`, `announce_hold`
