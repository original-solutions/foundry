# 216. A ChatGPT plan pays for factory work

Status: accepted, 2027-01-01

Amends [ADR 0166](0166-a-failed-codex-request-is-read-as-a-stopfailure-of-a-seat-or-a-build.md) and [ADR 0209](0209-the-factory-follows-the-council-s-gate.md).

## Context

A Codex build and a Codex council seat ran on an OpenAI API key or an endpoint only. A person whose one Codex account was a ChatGPT plan could set the build agent to Codex, and no issue was ever built. Tom decided on 2027-01-01: "any account that we connect should be able to run builds" ([agent-providers.md](../specs/agent-providers.md), AP24 and AP-Q1).

OpenAI recommends an API key for automation. It allows a plan for "trusted private automation", not for public repositories, and says not to share one sign-in file "across concurrent jobs or multiple machines" ([CI guide](https://learn.chatgpt.com/docs/auth/ci-cd-auth)).

Two things were left to settle. Codex tries a failed call again by itself, while Foundry reads the first failed attempt of a build or a seat as the failed turn (ADR 0166). On a key, Foundry's own provider table turns those retries off. A plan had no such table, and Codex ignores retry settings given for its built-in `openai` provider. And nobody has recorded the text a real plan at its limit sends.

## Decision

- The factory picks a Codex account as a person's start does when nothing is picked: by the order of the account list, whatever the account's kind. One outside the order comes after every one in it, and there a sign-in still comes before a key, as for Claude.
- Foundry does not enforce OpenAI's conditions. It does not limit a plan to one build at a time and does not check whether a repository is public. The sign-in form says what OpenAI says, and the person decides.
- A build's and a seat's profile on a plan names a provider `foundry` that is Codex's own in all but the retries: `name = "OpenAI"`, `requires_openai_auth = true`, and both retry settings at 0. It has no URL and no key, so Codex uses the sign-in in the account's folder and OpenAI's own address. A manual session on a plan keeps the built-in provider and its retries.
- A failed call whose text says a usage limit or a plan limit is reached is a `billing_error`, so the account is Failed after one ended run and the next issue is not claimed on it. The words are `usage` or `plan` followed by `limit` or `limits`, as the contract test looks for them, with any status but 401, 402 and 403, or none. The URL at the end of the text is not read. The words count only when the session runs on a plan: the vendor of a key or an endpoint can use them for a limit that passes in a minute, and one such answer must not fail the account. A bare 429 stays a `server_error` and is retried.
- A worker from before this change refuses a seat or a build on a plan. So a run that a plan would pay for is placed only on a machine that speaks `CODEX_PLANS_SINCE`. An older machine is passed over with that reason and still takes work on a key or an endpoint.

## Consequences

- A person can go outside OpenAI's exception without Foundry stopping them. This is the accepted risk.
- A plan at its limit is Failed and not At limit, so it does not become Ready when the limit resets. A turn completed after a person's "Try again" clears it, as for a key.
- The provider table was run with Codex 0.180.0 against a stand-in with an invented sign-in. With the built-in provider one dead connection gave 11 or more failed attempts, and with the table it gave one. No run has used the table with a real plan.
- If a real plan's limit text has none of the words above, it reads as `unknown` or `server_error`, and the next issue is claimed on the same plan. The fix is a new entry in `CODEX_PLAN_LIMITS`.

## Code

- `crates/foundryd/src/sessions/account_choice.rs`: `factory_candidate`
- `crates/foundryd/src/sessions/codex.rs`: `PROVIDER`, `PLAN_PROVIDER_NAME`
- `crates/foundryd/src/sessions/hooks.rs`: `says_the_plan_is_at_its_limit`, `CODEX_PLAN_LIMITS`
- `crates/foundryd/src/factory/placing.rs`: `ready_for`, `plan_below`
- `crates/foundry-proto/src/messages.rs`: `CODEX_PLANS_SINCE`
- `web/src/AddAccount.tsx`
