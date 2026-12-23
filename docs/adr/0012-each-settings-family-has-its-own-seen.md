# 12. Each settings family after protocol 4 has its own seen map

Status: accepted, 2026-12-01

## Context

`seen` holds the highest number each coordinator gave an edit that a copy includes. A machine on an older protocol passes `seen` on without the newer family's edits that it counts, so `seen` alone cannot say which of those edits a copy includes.

## Decision

Each family is a `Family` variant (factory, host, schedule, skill, lesson and account), and its seen map (`factory_seen`, `host_seen`, `schedule_seen`, `skill_seen`, `lesson_seen` and `account_seen`) counts that family alone. Only numbering that family's edit, or a copy from a peer on that family's protocol or later, raises one. None is sent to an older peer or written when empty. A copy that holds a factory stamp but no `factory_seen` came from an earlier build, and its `seen` is read in its place. Each map is boxed so a settings message stays within the size other peer messages are held to.

The account family comes under `ACCOUNTS_SINCE`, the protocol of the account record (`docs/specs/ai-accounts.md`, A19), and takes no number of its own: v0.50.0 speaks `SETTLE_SINCE`, and the first release that speaks `ACCOUNTS_SINCE` carries the record and the family together.

Codex's account order, Disabled set and Removed set are a family of their own, `Family::Codex`, under `AGENT_PROVIDERS_SINCE`, and `codex_seen` counts them. A copy sent to a machine below that protocol leaves them out (`docs/specs/agent-providers.md`, AP4), so that machine can pass on `account_seen` but not a Codex edit. With one map for both, the next machine would count a Codex edit it never received as seen, and its own later edit would undo a Disable without an overwritten entry.

## Code

- `crates/foundry-proto/src/settings.rs`: `SharedSettings::factory_seen`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::host_seen`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::schedule_seen`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::skill_seen`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::lesson_seen`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::account_seen`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::codex_seen`
- `crates/foundry-proto/src/settings.rs`: `Family`
