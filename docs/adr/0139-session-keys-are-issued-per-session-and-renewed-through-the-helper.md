# 139. Session keys are issued per session and renewed through the helper

Status: accepted, 2026-12-23

## Context

Every session on a machine with a gateway used to run on one static key, the `gateway` secret, set in its environment as `ANTHROPIC_AUTH_TOKEN`. Any process in the session could copy it. A copy spent the whole pool until the key was replaced on every machine and every session was restarted. `docs/specs/scoped-session-credentials.md` has the gateway issue each session its own short key instead. This record keeps the five choices in it that shape the code: SK2, SK5, SK6, SK11 and SK12.

## Decision

- A machine proves who it is with its own key (SK2). It signs each request to the issuer with the Ed25519 identity key it already has for its peers, which it sends to no one. The gateway holds the public keys of the machines an operator enrolled. No new shared secret is sent or stored.
- A session's key is renewed, not fixed at start (SK5). Claude Code runs the `apiKeyHelper` in the session's settings file, which asks the daemon's hook server for the current key with the session's own token. The daemon renews a key that is close to its end, so a key can be short and a session can be long.
- A machine that gets no key refuses every start, manual and factory, with a sentence that names the reason (SK6). It never falls back to the static key by itself. Only an install that set `FOUNDRY_GATEWAY_KEYS=issued-or-static` falls back, its attention list says so while such a session runs, and it never does so after the gateway revoked the machine. That revoke stands across the back-off, a later failure and a restart, until the gateway issues the machine a key.
- A session's issued keys are kept in the daemon's memory only (SK11). The session's given file keeps `GH_TOKEN` and no issued key. This departs, for model keys alone, from the rule in `docs/specs/P3-settings.md` (S8) that a given secret is kept on disk so that it stays hidden. An issued key lasts at most an hour and is hidden by its form.
- A review round gets its own issued key (SK12). The worker asks for it just before it starts the round's `review` child and gives it in that child's environment only. review-gate runs its `claude` reviewers as processes, so no helper reaches them. The key is asked for with a lifetime of at least 3600 seconds, because a round may run for 50 minutes.

## Consequences

- A gateway that cannot issue keys stops new sessions on every machine in `issued` key mode, as a gateway that is down does.
- A daemon that adopts a session after a restart does not know its old key. It issues a new one at the session's next helper call and leaves the old one to expire.
- A review round's key can be read from its child's environment while the round runs. That path goes when the council's seats, which are sessions, replace review-gate's round.
- A session started on the static key keeps it until it ends, whatever the machine's key mode becomes.

## Code

- `crates/foundryd/src/session_keys.rs`: `SessionKeys`, `sign`, `static_key_allowed`, `standing`, `RENEW_UNDER`
- `crates/foundryd/src/sessions/mod.rs`: `issue_now`, `round_keys`, `Credential`, `HELPER_TTL_MS`
- `crates/foundryd/src/sessions/hooks.rs`: `key`, `caller`
- `crates/foundryd/src/api/review_round.rs`: `issue_round`, `HeldKey`, `ROUND_KEY_MIN_TTL`
