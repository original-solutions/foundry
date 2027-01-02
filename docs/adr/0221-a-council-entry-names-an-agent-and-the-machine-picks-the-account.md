# 221. A council entry names an agent, and the machine picks the account

Status: accepted, 2027-01-02

Amends [ADR 0195](0195-the-council-s-members-lenses-and-gate-are-stored-before-they-work.md) and [ADR 0209](0209-the-factory-follows-the-council-s-gate.md).

## Context

A council member and a review seat could each name one account. The pages then listed every account of the fleet, and for Grok, whose accounts belong to one machine each, the same label once per machine. A member that named one was bound to the one machine that account was signed in on, so the council could not answer although another machine was signed in to the same agent. ADR 0195 and ADR 0209 kept that account safe from older pages and older machines, and sent such a Claude seat past its machine's gateway.

Tom decided on 2027-01-02: "It should not connect to a specific account here. It should add it as an abstract member, which then gets invoked on that machine if it's connected."

## Decision

- A member and a seat are an agent, a model and an effort. They name no account.
- The machine that runs one uses its own sign-in. For Claude that is its gateway when it has one, else the first account in the AI accounts order that is not disabled. For Codex it is the first account in that order that is not disabled. There is no fallback past it: when that account is signed out, the start is refused and the next account is not tried. For Grok it is a Ready account of that machine. Settings → AI accounts is the one place that says which account comes first and which is disabled.
- A list is ready while one listed machine can run every agent in it and has an account, or for Claude a gateway, for each.
- An `account` a settings copy still holds is read and ignored, and the next save drops it. A request that still sends one, from an older page or an older coordinator, is taken and the key is ignored. So nothing refuses an older page for leaving it out.
- No protocol constant marks the change, because every build reads settings without an account. An older machine can hold or obey an account it stored until it updates.
- A session record keeps `past_gateway`. A Claude session that started on a named account before this change is resumed on that account, and nothing starts a new one that way.
- Both pages list each agent once, by name. A line under the field says which machines can run it, from what the machines report. An agent that no machine can run can still be saved, as a list that is not ready can.

## Consequences

- A person can no longer pin a member or a seat to one account. Two seats on one agent share its machine's account, and its limit.
- Signing one account out stops a review or a question only when no other machine can run that agent.
- Every new Claude session on a machine with a gateway goes through it.

## Code

- `crates/foundry-proto/src/settings.rs`: `CouncilSeat`
- `crates/foundry-proto/src/record.rs`: `past_gateway`
- `crates/foundryd/src/factory/council/ready.rs`: `Wanted`, `no_account`
- `crates/foundryd/src/sessions/account_choice.rs`: `choose_grok_for_a_seat`
- `crates/foundryd/src/sessions/mod.rs`: `past_the_gateway`
- `crates/foundryd/src/factory/worker.rs`: `CouncilSeatStart`
- `web/src/runsOn.ts`: `runsOn`
