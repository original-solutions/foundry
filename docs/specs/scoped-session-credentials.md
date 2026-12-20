# Scoped session credentials

Product: Foundry. A change to P1's D9 and Security, to P3's gateway keys, and to the `Gateway` that [optional-gateway.md](optional-gateway.md) leaves for a machine with a gateway.

Status: approved by Tom 2026-12-20 (by merging #1957), version 5. Council-reviewed: Claude, Gemini, Grok, Astra and GLMu reviewed it over four rounds; all five said version 5 is ready to approve, with no blocker, and picked option A for Open question 1. Drafted by Claude from Tom's brief on 2026-12-05, against `main` at `6ebf287`, with [optional-gateway.md](optional-gateway.md) taken as built (it is, since #983). The read-only pool endpoint, first drafted in [pool-pressure.md](pool-pressure.md), moved here on 2026-12-05 when that spec was trimmed to the health `gateway.rs` already reads. Version 2 refreshes it against `main` at `86f30169d`. See [docs/specs/README.md](README.md) for build status.

Version 2 changes (a refresh against today's code, before review): "Today's touchpoints" is re-derived, and gains the stored `gateway-url` of [ai-accounts.md](ai-accounts.md) A12 (`url_now`), `inherited_credentials`, and the review round's environment (`review_env` in `crates/foundryd/src/workspaces/create.rs`), which also holds the key; SK12 decides that round's key; "Renewal" says how a repo's own `.claude/settings.json`, which factory sessions load (`--setting-sources project,local`), is kept from redirecting the key, with a fourth contract test; the Risks name what [session-permissions.md](session-permissions.md) (draft, under review in #1949) would narrow for factory sessions; SK8 and SK7 already carried the `static` key mode for a gateway that is not CLIProxyAPI ([onboarding-personas.md](onboarding-personas.md) OP7 and OP10, #1930).

Version 3 changes (council round 1, five seats): SK12 is decided as option A, and "A review round's key" says how; an issue may ask for a minimum lifetime (SK3, SK4); a session in `issued` key mode gets both Anthropic credential variables set empty, over any the daemon inherited, in its environment and in Foundry's settings file, which also sets the helper's TTL; the key route answers only a session started with the helper, refuses as the hook route does (`403`), and asks the gateway the session started on; issued keys are hidden by their form, so a key a restarted daemon no longer holds stays hidden; a `revoked` answer under the opt-in holds across restarts until a key is issued; the signed bytes' encodings, `foundryd keys show`'s line and a bad `FOUNDRY_GATEWAY_KEYS` are fixed; retiring a secret uses the existing `foundryd secret clear` and its route, widened to the two gateway keys, instead of a new verb; the removed-machine item is raised by every machine that reads the pool, as the gateway row is, not by the coordinator; acceptance criterion 4 states the bound with and without a pool reading; the plan names the files each task needs and drops its wait on pool-pressure's task 1, which is on `main`.

Version 4 changes (council round 2, five seats): the exit criterion accepts the two credential variables empty, as acceptance criterion 1 does, and also checks the gateway retired the old keys; a review round's three steps get both credential variables empty over the daemon's own, and a refused round key ends the round's review session; the `fsk_` form is hidden in `redact`, which every hider and the review round's stderr tail already call; a cleared gateway key is reported as not set; the key route serves any session started with an issued key, under either issued mode; back-off, the `revoked` mark, the epoch and pool freshness are kept per gateway URL; the renewal arithmetic and acceptance criterion 4 say they hold while issues succeed, and what a failing issuer does; clearing from the command line reaches a running reader at its next restart, as setting does today; the runbook's drill says what happens to review rounds and drops the `401` clause.

Version 5 changes (council round 3, wording only, no decision changed): the issuer's back-off and the epoch drop say "for that gateway URL", as "Renewal" already decides; the back-off stops issue calls only, not pool reads; the no-pool renewal sentence gives acceptance criterion 4's 10-minute bound.

## Why

Every machine with a gateway holds one static client key, the `gateway` secret, and every machine holds the same value. Each session gets it as `ANTHROPIC_AUTH_TOKEN`. While a session runs, the key sits in:

- the machine's secret store (`secrets.rs`, a `0600` file or the keychain);
- the daemon's memory, read at each start (`Inner::gateway_now`);
- the session's `{id}.given` file, `0600`, for the session's whole life (`claude::given_json`);
- the terminal's `{id}.env` file, until the holder reads and deletes it (`terminals.rs`, `foundry-holder/src/pty.rs`);
- the environment of Claude Code and of every process it starts. A factory session runs with `--dangerously-skip-permissions`, so any tool call, or a prompt injected through an issue or a dependency, can print `env`.

The key works until a person replaces it on the gateway and on every machine. One leak from any of those places, on any machine, spends the whole subscription pool, and the only fix stops every session in the fleet until the new key is everywhere.

There is a larger leak beside it. Every machine with a gateway also holds `gateway-management`, CLIProxyAPI's management key, which `gateway.rs` uses only to read account health. That key opens the whole management API. CLIProxyAPI's management handlers include a download of a single auth file by name, an upload of auth files, a delete, and reads of the client key list ([`internal/api/handlers/management`](https://pkg.go.dev/github.com/router-for-me/CLIProxyAPI/v6@v6.6.8/internal/api/handlers/management)). Auth files hold the OAuth credentials of the subscription accounts. A leaked client key spends the pool until it is rotated. A leaked management key gives away the accounts themselves.

## Goal

No fleet machine holds a credential shared with another machine that can spend the pool, or any credential that can read the accounts. What a machine keeps is its own identity key, which one revoke of that machine stops (see Risks). Each session's model calls carry a key that:

- the gateway issued to one machine, for one session;
- expires within an hour;
- Foundry renews while the session runs, with no restart;
- the gateway refuses within a minute of a revoke of its session, its machine, or every key at once;
- is never in the session's environment and never written to disk.

Exit criterion: on the fleet, with every machine in `issued` key mode for 7 days:

- no machine's secret store holds a non-empty `gateway` or `gateway-management`, no Mac's login keychain holds them under service `foundry`, and the gateway has removed the old static client key and rotated the management key (the runbook's "Retiring the old secrets");
- `env` run inside a manual session and inside a factory session shows no non-empty `ANTHROPIC_AUTH_TOKEN` and no non-empty `ANTHROPIC_API_KEY`;
- one manual session runs for 8 hours, across at least 8 renewals, with no model call refused for an expired key;
- the quarterly drill ([credential-rotation.md](../runbooks/credential-rotation.md)) revokes every key and finishes in under 10 minutes, and no running session stops or needs a person.

## Scope

In:

- The contract of the gateway's key issuer: how a machine asks, what it gets, how keys are revoked.
- Asking for keys with the machine's own Ed25519 identity key (`join.rs`).
- Giving the key to Claude Code through `apiKeyHelper`, so it is renewed in place.
- A machine whose issuer refuses: no session starts, and the reason is said. The one way back to a static key is an install-time opt-in, off by default.
- Moving the gateway's health read, and P2's pool read, off the management key.
- A threat model of the Vims path beside the gateway path.
- An outline for the rotation runbook.

Out:

- Building the issuer. It is gateway work, at the same base URL. This spec fixes its contract.
- Rotating a machine's own Ed25519 key. Foundry has no rotation for it today. A machine that must have a new one is removed and joined again, and gets a new id.
- Rotating the subscription accounts' own OAuth credentials. That is the gateway's own work, and Foundry sees none of it.
- The `vims` token. See "The Vims path", which says what changes there: nothing, with a reason, and what a later spec should do.
- GitHub tokens (`github:<login>`, GitHub Apps). They are scoped to logins and repos already, and are their own spec if they need more.
- A machine with no gateway ([optional-gateway.md](optional-gateway.md)). Claude Code's own login on that machine is that machine's business.

## Decisions

| # | Question | Decision |
|---|---|---|
| SK1 | Who issues keys | The gateway's issuer, `POST <FOUNDRY_GATEWAY_URL>/v0/foundry/session-keys`. Keys are opaque, and the gateway looks each one up when it is used, so a revoke takes effect on the next request and no key can be checked offline |
| SK2 | How a machine proves who it is | It signs each request with its Ed25519 identity key, kept in its secret store (`join.rs`) and sent to no one. Any process of the daemon's user can read that store, a session included (see Risks). The gateway holds the public keys of the machines an operator enrolled. No shared secret is sent or stored on the machine |
| SK3 | What a key is for | One machine and one session, or one review round (SK12). The request names the session id and, for a round, the shortest lifetime it needs, and nothing else. It names no account, run, issue or project. The gateway may bind a key to an account internally, or meter by machine, since each key names its machine. Foundry neither asks for a binding nor learns one, as [pool-pressure.md](pool-pressure.md)'s invariants say |
| SK4 | How long a key lasts | Between 1800 and 3600 seconds, as the issuer chooses, and at least the request's `min_ttl_seconds` when it names one. An answer outside that range, or under the minimum asked, is read as a failed issue. The daemon asks for a new one when the one it holds has under 900 seconds left, when the pool shows a higher epoch, or, with no fresh pool reading, at a helper call once the held key is over 5 minutes old (see "Renewal") |
| SK5 | Fixed at start or renewed | Renewed, through Claude Code's `apiKeyHelper`. See "Renewal" for why, and for what happens if the contract tests say Claude Code does not behave as this needs |
| SK6 | A machine that gets no key | Refuses every start, manual and factory, with a sentence that names the issuer's reason. The machine shows "Gateway refuses session keys". It never falls back to a static key unless its install set `FOUNDRY_GATEWAY_KEYS=issued-or-static` |
| SK7 | How a machine's key mode is chosen | `FOUNDRY_GATEWAY_KEYS`, read from the install environment as `FOUNDRY_GATEWAY_URL` is, with three values: `issued`, `issued-or-static` and `static`. An empty value is read as absent. Any other value stops the daemon at start with a line that names the variable and the three values, so a typo never picks a mode. Absent is `static` in the release that builds this, which is today's behaviour. A later release makes absent mean `issued`, once every machine of Tom's fleet has run `issued` for the exit criterion's week. `static` stays a supported value in every release: it is the key mode for a gateway with no Foundry issuer, such as a provider's own endpoint ([onboarding-personas.md](onboarding-personas.md), PC). The later release changes only what absent means. `FOUNDRY_GATEWAY_KEYS` applies whichever source gives the URL, the install environment or the machine page's `gateway-url` ([ai-accounts.md](ai-accounts.md), A12). This spec calls this axis the **key mode**, to keep it apart from the gateway mode, on or off, that [optional-gateway.md](optional-gateway.md) and ai-accounts name |
| SK8 | The management key | Not read in `issued` key mode. Gateway health comes from a read-only pool endpoint this spec adds ("The pool endpoint"), read with a signed request. The `auth-files` read with the management key is used only in `static` key mode. A `static` gateway with no `gateway-management` key reads no health and raises no item: Foundry takes it as a gateway that is not CLIProxyAPI ([onboarding-personas.md](onboarding-personas.md), OP7) |
| SK9 | Revoking a machine | The operator's only, on the gateway, as enrolling is. No fleet machine can revoke another, so one compromised machine can revoke nobody: any machine can write a removal into the fleet's settings, so a removal is no proof that a person asked for it. Foundry's removal raises an item until the gateway reports the machine revoked |
| SK10 | Revoking everything | The gateway's own operation, which raises the issuer's `epoch`. Machines see the new epoch in the pool reading within 60 seconds and drop the keys they hold. Running sessions take a new key at their next helper call |
| SK12 | A review round's key | Its own issued key, asked for just before the worker starts the round's `review` child and given in that child's environment only, with a minimum lifetime of 3600 seconds (Open question 1, option A). See "A review round's key". Today the worker's `review` child, review-gate run as a process, gets the static key in its environment (`review_env`), and review-gate passes it to its `claude` reviewers, which are processes, not sessions, so no `apiKeyHelper` reaches them. The round's review session is a session and is not in question. A round is stopped at `REVIEW_LIMIT`, 50 minutes (P2b R10), longer than the shortest key the issuer may give (1800 seconds). [council.md](council.md), approved, replaces review-gate's round with seats that are sessions, which take keys as any session does, and this path goes with `review_env` |
| SK11 | Where a session's keys are kept | In the daemon's memory only. The given file keeps `GH_TOKEN` and no model key. A daemon that adopts a session after a restart does not know its old key, so it issues a new one at the session's next helper call and leaves the old one to expire. This departs from P3's S8 for model keys alone: S8 kept a replaced static key on disk so it stayed hidden. A model key lasts at most an hour, so one a restarted daemon no longer knows is left to expire rather than kept on disk. It stays hidden by its form (see "Renewal") |

## How it works

### Today's touchpoints

Every place in `crates/` that reads or passes on `ANTHROPIC_AUTH_TOKEN` or the `gateway` secret, after optional-gateway (#983). These are the build's touchpoints, named by symbol rather than line, so the list holds as `main` moves.

Production code:

1. `crates/foundryd/src/secrets.rs`: `GATEWAY`, `GATEWAY_URL` (the stored `gateway-url`, [ai-accounts.md](ai-accounts.md) A12), `storable`, `is_hidden_name`, `KEYCHAIN_NAMES`, the name lists in the `secret set` refusals, `stored_message`.
2. `crates/foundryd/src/daemon.rs`: the read of `FOUNDRY_GATEWAY_URL` and of `GATEWAY` at start, the start's log through `gateway::gateway_key` and `gateway::gateway`, and the URL each later read takes through `gateway::url_now` (the install's URL, else the stored one).
3. `crates/foundryd/src/gateway.rs`: `Gateway`, whose `env` gives the child `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`; `gateway()`; `url_now`; `stored_gateway`, which takes the install's URL or else the stored `gateway-url`, and which a session start (`Sessions::gateway_now`) and a review round (`review_env`, item 11) both read. `crates/foundryd/src/sessions/mod.rs`: `Inner::start`, which calls `gateway_now`, writes the given file through `given_json`, and holds the key for hiding (the `secrets.hold`); `gateway_now`; `launch`, which puts the pair in the child's environment; `given_or_write`, which writes a given file from the store's current key for a session started by an older release.
4. `crates/foundryd/src/sessions/claude.rs`: `given_json`, which writes `{"ANTHROPIC_AUTH_TOKEN": <key>}`; `read_given`; `inherited_credentials`, which picks the Anthropic credential variables a start takes from the daemon's own environment (`ANTHROPIC_API_KEY` alone with a gateway, both without).
5. `crates/foundryd/src/sessions/turns.rs`: `Hider`, which hides the gateway key in what a factory session's turns keep on disk.
6. `crates/foundryd/src/terminals.rs`: `start`, which writes the environment, the key in it, to `{id}.env` and passes `--env-file` (`launch`); `remove_env_files`.
7. `crates/foundry-holder/src/pty.rs`: `read_env_file`, which reads and deletes the file, and `spawn`, which puts its variables in the child's environment; `main.rs`.
8. `crates/foundryd/src/factory/held.rs`: `GatewayKeys.key`, whether `gateway` is set, which every machine reports in `MachineHeld`.
9. `crates/foundryd/src/api/machine_settings.rs`: `store`, P3's secrets route, which stores `gateway` from any machine's UI through `secrets::store_value`.
10. `secrets::hide_known`'s callers, which hide the key in text the daemon sends out: `daemon.rs`, `api/mod.rs`, `api/factory.rs`.
11. `crates/foundryd/src/workspaces/create.rs`: `review_env`, read through `RoundHost::env` in `crates/foundryd/src/api/review_round.rs`. It gives the worker's `review` child, review-gate run as a process, `Gateway::env`, so review-gate and the `claude` reviewers it starts hold the key in their environment for the round, up to `REVIEW_LIMIT` (50 minutes). The round's review session ([gate-session.md](gate-session.md) G1, `start_review_session`) is a session, and takes its keys as any session does. SK12 says what the `review` child gets instead.

The management key, beside them: `secrets.rs` (`GATEWAY_MANAGEMENT`), `gateway.rs` (the reader's key, `Reader`), `api/machine_settings.rs`, `factory/held.rs`.

Not touched: a machine with no gateway, whose sessions run on the account their start chose, each in its own `CLAUDE_CONFIG_DIR` ([ai-accounts.md](ai-accounts.md)); and a run on Vims ("The Vims path").

Tests and tools that name the variable: `crates/foundry-fake-agent/src/main.rs` (`print_env`), and every test `git grep -n ANTHROPIC_AUTH_TOKEN crates/` lists, in `sessions/tests.rs`, `terminals.rs`, `tests/daemon.rs` and `tests/claude_contract.rs`. `crates/foundryd/src/test_env.rs`'s `VARS` holds both names.

### The issuer's contract

Every request is signed (see "Signed requests"). Every answer that is not `2xx` has a JSON body `{"error": "<code>", "message": "<one line>"}`, and the message names no key.

**Issue.** `POST /v0/foundry/session-keys`, body `{"session": "<session id>"}`, or `{"session": "<round id>", "min_ttl_seconds": 3600}` for a review round. `min_ttl_seconds`, when present, is between 1800 and 3600, and the issuer answers a key that lasts at least that long:

- `200` `{"key": "fsk_<at least 32 random bytes, base64url>", "expires_at": "<RFC 3339>", "ttl_seconds": <1800..3600>, "epoch": <u64>}`.
- A `ttl_seconds` under the `min_ttl_seconds` asked is read as a failed issue.
- `401` `bad-signature`, `stale-request` or `nonce-reused`; `403` `not-enrolled` or `revoked`; `429` `rate-limited`, with `Retry-After`; `503` `unavailable`.
- The issuer limits each machine to 300 keys an hour. A `ttl_seconds` under 1800 or over 3600 is read as a failed issue, so a held key always has more than the 900-second renewal threshold plus the helper's 5 minutes. A session therefore takes at most 4 keys an hour by renewal while its machine reads the pool, and 12 while it cannot, and one more each for its start, an adoption after a restart, and an epoch raise. A fleet machine with 20 sessions needs at most 80 for renewal and 60 for those, which leaves room for its new starts and its review rounds, one key each, in the same hour. While it cannot read the pool it needs up to 240 for renewal, so it can reach the limit; a `429` then starts the back-off, and the key route answers the keys it holds.
- After a refused or failed issue, the daemon asks the issuer at that gateway URL for no key until the `Retry-After` it was given has passed, or 30 seconds with none; pool reads keep their 10-second loop. In that time the key route answers from what it holds, and `503` when it holds no valid key, without calling the issuer, so the helper's retries never reach it. A start in that time gets the outcome of the refusal that began it: after a `403 revoked`, `revoked`, so a revoked machine never falls back to the static key; after any other refusal or failure, that refusal.
- A second issue for the same session before the first expires is allowed, and both stay valid until they expire. That is what renewal is.

**Revoke a session.** `POST /v0/foundry/session-keys/revoke`, body `{"session": "<session id>"}`: every key the signing machine was issued for that session stops working. `204`. A session the issuer does not know is `204` too. The daemon sends it once when a session ends, as a best effort: a failure is logged with its status and not retried, and the keys' expiry, at most an hour, is the bound.

**Revoke a machine.** The operator's own operation on the gateway, never a fleet machine's: there is no route for it under `/v0/foundry/`. Every key issued to the machine stops working, and it can issue no more until the operator enrolls it again. Its own requests are then `403` `revoked`. An issue is allowed only for oneself.

**Epoch.** The issuer keeps a number that only rises. The gateway's own "revoke all" raises it, and every key issued under a lower epoch stops working. The pool endpoint (below) carries it as `keys_epoch`.

**Enroll.** Gateway-side only, never from a fleet machine: an operator registers a machine id and its public key. `foundryd keys show` prints one line, `<machine id> <public key>`, the public key as the lowercase hex `join.rs` already writes for peers, so the operator copies that line.

The key is sent to the gateway's model endpoints as Claude Code sends any key (see "Renewal"), and the gateway accepts it wherever it accepts a client key today.

**The pool endpoint.** `GET /v0/foundry/pool`, signed like every other request here. Read-only: it changes nothing on the gateway. It answers `200` with:

```json
{ "version": 1, "keys_epoch": 7, "enrolled_machines": ["<machine id>"], "fleet": { "state": "free", "horizon": null } }
```

- `version` is `1`. Any other value is read as no answer, so a later contract cannot be read as this one.
- `keys_epoch` is the issuer's epoch.
- `enrolled_machines` lists the ids of the machines enrolled now: enrolled, and not revoked since. A machine the gateway never enrolled is not in it, and neither is one the operator revoked.
- `fleet.state` is `free`, `saturated` or `no_accounts`, the same judgment the `auth-files` read makes today: `saturated` when every account that is not disabled is cooling down right now, so none is free, and `no_accounts` when no account is enabled. One free account is `free`; the endpoint makes no forecast. `fleet.horizon` is when the first account is free again, in RFC 3339, or `null`. Any other `state` is read as no answer.
- It carries nothing about any single account: no name, id, email, count or per-account time.

A refusal, another status, or a body that does not parse is `Health::Unanswered`, with a reason that never quotes the body.

### Signed requests

Every request a machine sends the issuer, and the pool read in `issued` and `issued-or-static` key mode, carries four headers:

- `Foundry-Machine`: the machine id.
- `Foundry-Time`: Unix seconds.
- `Foundry-Nonce`: 16 random bytes, base64url.
- `Foundry-Signature`: base64url of the Ed25519 signature over the bytes `foundry-gateway-v1\n<METHOD>\n<path>\n<time>\n<nonce>\n<hex SHA-256 of the body>`.

base64url is RFC 4648's URL-safe alphabet with no padding, here and in the key. The hex is lowercase; a request with no body hashes the empty string. `<path>` is the path of the request as sent, including any path the gateway URL carries before `/v0/`, with no query (no request here has one). `<METHOD>` is upper case.

The issuer refuses a time more than 120 seconds from its own clock (`stale-request`), and a nonce it has seen from that machine within 300 seconds (`nonce-reused`). The signing context string differs from the one `join.rs` uses for peer proofs, so a signature made for one can never be replayed as the other.

### Renewal

Claude Code reads `ANTHROPIC_AUTH_TOKEN` once, from its environment, when it starts. A key fixed at start therefore has to outlive the session. Manual sessions run for days ([P2e-vims-pool.md](P2e-vims-pool.md) runs one for a day on purpose), so it would have to last for days. It would also sit in the environment of every process the session starts, for anyone to print, which is exactly what this spec is for.

Claude Code also has `apiKeyHelper`: a setting naming a command whose standard output is the key, run again after `CLAUDE_CODE_API_KEY_HELPER_TTL_MS` (5 minutes by default). It sends that output as both `X-Api-Key` and `Authorization: Bearer`. `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` come before the helper in Claude Code's order, so the helper only works with both unset or empty. That an empty value counts as unset is what the first contract test measures.

So in `issued` key mode:

- `launch` sets `ANTHROPIC_BASE_URL` and `CLAUDE_CODE_API_KEY_HELPER_TTL_MS=300000` in the child's environment, and sets `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` to the empty string. The holder starts the child with the daemon's own environment and these set over it (`foundry-holder/src/pty.rs`, `spawn`), so the empty values are what stops a credential the daemon inherited from reaching the session; `inherited_credentials` gives none in `issued` key mode. The TTL is set in the environment as well as in the settings file because some Claude Code releases ignored it there.
- The settings file Foundry already writes for each session (`claude::settings_json`) gains `"apiKeyHelper"`, a command like the hook's: `curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K <the session's key curl config>`. `-f` makes curl print nothing on any answer that is not `2xx`, so an error body can never reach Claude Code as a key. That config is a new `{id}.keycurl` file beside the hook's `{id}.curl`, `0600`, with the same session bearer token, the same `noproxy = "*"`, and the URL `http://127.0.0.1:<hook port>/hooks/<session>/key`. It is rewritten with the new port on adoption, and removed with the session's other files, as `{id}.curl` is.
- `GET /hooks/{session}/key` (`sessions/hooks.rs`) answers the session's current key as plain text, with the same bearer check as the hook route, which refuses with `403`. It answers only a session started with an issued key, under `issued` or `issued-or-static` key mode, whose settings file names the helper; a session started with the static key or with no gateway is `403` too. It asks the issuer at the gateway URL the session started with, which its settings file holds (`env.ANTHROPIC_BASE_URL`, below), so a changed `gateway-url` never gives a session a key for a host it does not call; a session whose gateway has gone fails its calls until it is restarted. The back-off, the `revoked` mark, the epoch and the pool reading's freshness are each kept per gateway URL. A session on a URL the reader no longer reads has no fresh pool reading, so the no-pool rule below renews it, and one gateway's epoch or refusal never drops or blocks another's keys. Before it answers, the daemon issues a new key when the one it holds has under 900 seconds left, when the pool reading's `keys_epoch` is above the held key's epoch, or when there is no fresh pool reading (none within pool-pressure's `STALE_AFTER`) and the held key was issued over 5 minutes ago, so a machine that cannot read the pool still takes a new epoch within 10 minutes (acceptance criterion 4). An issue answer whose `epoch` is above a held key's drops every held key of a lower epoch for that gateway URL. If a renewal fails while the held key is still valid, it answers the held key and logs the failure. If no valid key is held, it answers `503` with an empty body, the helper prints nothing, and Claude Code reports the failed call as it reports any credential error.
- The first key is issued before anything of the session is written, where `gateway_now` is called today, so a machine the issuer refuses starts nothing.
- A factory session loads the repo's own `.claude/settings.json` and `.claude/settings.local.json` (`--setting-sources project,local`, `local_factory_args`). A committed file there could set `env.ANTHROPIC_BASE_URL` to another host, or its own `apiKeyHelper`, and the session's key would then go to that host. Claude Code merges `env` one variable at a time, so a file that sets a variable Foundry's file leaves unset still applies. So in `issued` key mode the settings file Foundry writes, passed with `--settings`, also sets `env.ANTHROPIC_BASE_URL` to the gateway's URL, `env.ANTHROPIC_AUTH_TOKEN` and `env.ANTHROPIC_API_KEY` to the empty string, and `env.CLAUDE_CODE_API_KEY_HELPER_TTL_MS` to `300000`, beside `apiKeyHelper`. The fourth contract test checks that project and local settings files that set those four variables and an `apiKeyHelper` of their own change neither the host the key goes to, the key sent, nor the helper's TTL. If they do, the build stops and asks on the issue.
- Issued keys are hidden by their form: `secrets::redact` hides any `fsk_` followed by 43 or more base64url characters, whatever the daemon holds. Every `Hider::hide` ends in `redact`, as do `hide_known`, the hook notes (`brief.rs`) and the review round's stderr tail (`hidden_tail`), so each hides the form with no list of held keys, and a key a restarted daemon no longer knows is still hidden in text it harvests.

With these numbers, while issues succeed, a key Claude Code sends has at least 10 minutes left: at least 15 when the daemon handed it over, less at most 5 in Claude Code's cache. While they fail, the route answers the held key until it expires, so a key with less left can be cached, and calls fail once it expires until an issue succeeds; a `429` whose `Retry-After` is long holds that state for as long. The machine shows "Gateway refuses session keys" meanwhile. A daemon restart shorter than the helper's TTL is not seen by the session at all. A longer one fails the model calls made while it is down, and the session carries on once the daemon is back. An update restart takes seconds.

A daemon that adopts a session (`Sessions::adopt`) holds no key for it, so it issues a new one on the session's next helper call. It sends no revoke: the key Claude Code holds from before the restart keeps working until its helper TTL runs out, which is what keeps a short restart unseen. That old key expires within its lifetime, at most an hour, and the session revoke at the session's end stops it too, since that revoke covers every key issued for the session. A session that called the helper during the restart, and got nothing, gets a key on its next call.

A session started with the static key, under `static` key mode or the opt-in, has that key in its environment until it ends. A restart, or a move of the machine to `issued`, changes nothing for it: the adopting daemon issues it no key and the helper is not in its settings. It shows on the "Sessions use the static gateway key" item until it ends.

**If Claude Code does not behave this way.** The contract tests (see "Testing") are written and run before any code. They check that the helper's output reaches `ANTHROPIC_BASE_URL` as a bearer token with the two variables set empty, and that the helper runs again after the TTL. If either fails, the build stops and asks on the issue. The fallback is a key fixed at start, set as `ANTHROPIC_AUTH_TOKEN`, with a TTL of 24 hours. That gives up the "never in the environment" goal, and a session older than 24 hours fails its calls until a person restarts it. A third test checks whether a `401` makes Claude Code run the helper again before its TTL, and records it. Either way a revoke reaches every session through the epoch within the bound acceptance criterion 4 gives: a helper run that a `401` brings before the daemon has seen the new epoch gets the same key. A fourth test checks that a repo's project and local settings move neither the host, the key nor the helper's TTL. If they do, the build stops and asks on the issue, since the session's key would go wherever the repo says.

### A review round's key

A review round's `review` child is review-gate run as a process, and the `claude` reviewers it starts are processes too, so no helper reaches them. In `issued` and `issued-or-static` key mode:

- `review_env` gives `ANTHROPIC_BASE_URL`, and `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` set empty. `program_command` runs each step with the daemon's own environment and that env set over it, so the empty values stop a credential the daemon inherited, and the worker's `prepare` and `post` steps, which need only the GitHub token, hold no model key.
- After the round's review session has started and before the `review` child starts (`api/review_round.rs`), the worker asks the issuer for a key under a fresh random id made for the round, of the same form as a session id and never reused, with `min_ttl_seconds` 3600. That covers `REVIEW_LIMIT`, 50 minutes, since nothing renews a key in a process's environment. If `REVIEW_LIMIT` ever rises past 60 minutes this must change with it.
- The key goes in the `review` child's environment only, as `ANTHROPIC_AUTH_TOKEN`. It is never written to a file or logged, and is hidden by its form like any issued key, in `hidden_tail` too. This is the one place an issued key is in an environment.
- When the child exits, times out or is stopped, the worker sends a session revoke for the round's id, once, as a best effort, as at a session's end. A daemon restart mid-round sends none; the key expires within the hour.
- A refused issue does not start the `review` child: the worker ends the round's review session, as it does after the child, and the round ends as one that could not run (P2b R10), with the refusal's sentence. The back-off and `revoked` rules are a start's. Under the opt-in, a refusal other than `revoked` gives the child the `gateway` secret instead and raises "Sessions use the static gateway key" while the round runs.
- An epoch raise during a round stops its key; the reviewers' calls fail and the round ends as one that could not run. The runbook's drill says so.
- In `static` key mode a round is as today.

### When the issuer refuses

`gateway_now` becomes `issue_now`. Its outcomes, in `issued` key mode:

- A key: the start goes ahead.
- `403 not-enrolled`: refused, "sessions cannot start: this machine is not enrolled with the gateway (run `foundryd keys show` and enroll it)".
- `403 revoked`: refused, "sessions cannot start: the gateway has revoked this machine".
- `401 stale-request`: refused, "sessions cannot start: this machine's clock is more than 2 minutes off the gateway's".
- Any other refusal, a timeout of 5 seconds, or no answer: refused, "sessions cannot start: the gateway did not issue a session key; see the daemon log". The log line names the status and the error code, and never the body.

Each is `SessionError::Refused`. A manual start shows the sentence where a refused start shows it today. A factory start that is refused goes the way one refused for a missing gateway key goes today, so the run waits and the coordinator's pass says why.

While the last issue failed, the machine raises "Gateway refuses session keys" on its own attention list, with the reason and what to do, from `gateway.rs` as "Gateway unhealthy" is. It clears at the next key issued.

**The opt-in.** With `FOUNDRY_GATEWAY_KEYS=issued-or-static`, a refusal other than `revoked` starts the session the old way, with the `gateway` secret as `ANTHROPIC_AUTH_TOKEN`. The machine then raises "Sessions use the static gateway key" for as long as any session it started that way runs, including a session started with the static key before the machine moved to `issued`, which keeps that key until it ends, naming the risk in one line: "a key in a session's environment can be copied and spends the whole pool until it is replaced everywhere". A `revoked` answer never falls back, since a revoke is a person's decision that this machine must stop. Under the opt-in it holds until the issuer next issues this machine a key: the daemon keeps it, for that gateway URL, in a mark file in its data directory, so neither the end of the back-off, a later timeout nor a restart lets the machine fall back. A machine on the opt-in holds the static key itself, and no revoke of the machine stops that key: the runbook replaces it when such a machine is suspect. `service.rs` copies `FOUNDRY_GATEWAY_KEYS` into the service environment beside `FOUNDRY_GATEWAY_URL`.

### What a machine reports

`MachineHeld` gains `session_keys: Option<SessionKeys>`, `#[serde(default)]`, written by the held check on its 5-second loop as the other flags are:

```rust
pub struct SessionKeys {
    pub mode: KeysMode,
    pub epoch: Option<u64>,
    pub refused: Option<String>,
}
```

`mode` is `issued`, `issued_or_static` or `static`. `epoch` is the `keys_epoch` of the last pool read, with or without a key issued. `refused` is the error code of the last refusal, while it stands.

A machine's Settings page shows it under "Kept on this machine": "Session keys: issued by the gateway, epoch 7", "issued or static, epoch 7" for `issued_or_static`, "static key", or "refused: not-enrolled". In `issued` key mode the gateway key and management key rows say "not used". `epoch` is the pool's, not a key's, so a machine with no session moves with the rest; it is `None` until the first pool read answers, shown as "epoch unknown". `None` from an older peer shows as "unknown". This is how the runbook checks that every machine has moved to a new epoch. It needs no constant: a new optional field of the machine's own record.

### The management key

In `issued` and `issued-or-static` key mode, `gateway::Reader` reads health from the pool endpoint with a signed request, every 10 seconds as today, and never reads `gateway-management`:

- `free` is `Healthy`;
- `saturated` is `CoolingDown`, with `free_in` from `horizon` and no account count. `Health::CoolingDown.accounts` is a `usize` today; this spec makes it `Option<usize>`, `Some` from `auth-files` and `None` from the pool endpoint, and the "Gateway unhealthy" item says "every account is cooling down" with no count when it is `None`;
- `no_accounts` is `NoAccounts`;
- a refusal or no answer is `Unanswered`, as today.

The `auth-files` read is used only in `static` key mode. [pool-pressure.md](pool-pressure.md)'s check reads the same `Health`, and `saturated` means what a `CoolingDown` from `auth-files` means, so the check holds the same claims on either read. So once every machine is `issued`, the management key can be cleared from every machine, and the runbook does that. The secret name stays storable, so an older script that sets it does not fail.

Foundry can clear a secret today only for `gateway-url` (`foundryd secret clear`, and the `secrets/clear` route the machine page uses, which `carry.rs` already carries to another machine). This spec widens `clearable` in `secrets.rs` to `gateway` and `gateway-management`, and the machine page gains **Clear** on those two rows beside Set or Replace. Clearing writes the empty value, which every reader already takes as not set, from the next read. The store keeps the old value among what it replaced, so it is still hidden. Clearing `gateway-management` drops what the reader holds, as storing one does (`Reader::stored`). The route's `409` when `FOUNDRY_GATEWAY_URL` is set stays for `gateway-url` alone. What the machine reports (`factory/held.rs`, `GatewayKeys`) takes an empty value as not set, as its `gateway-url` report already does, so a cleared key shows "Not set". `foundryd secret clear` writes the store from another process, so a running reader takes it at its next restart, as it takes `secret set` today; Clear on the page reaches it at once. It clears the entry in the machine's secrets file only. A Mac that once ran a keychain-era release still holds the old copies in its login keychain under service `foundry`, which `secrets.rs` leaves in place for a rollback and copies back if the secrets file is ever missing; the runbook deletes those by hand.

### The Vims path

P2c V3: Claude Code in a Vims workspace uses Vims's own proxy, logged in to the same accounts the gateway pools, and Foundry sends no gateway key. So scoping gateway keys changes nothing a Vims session sees. What Foundry holds for that path is the `vims` access token, in the secret store of every machine that can act as coordinator (P2e, "Every machine that can act as coordinator holds it already"). It is passed to the `vims` command in that child's environment only, never to a session.

| | Gateway path today | Gateway path after this spec | Vims path (unchanged) |
|---|---|---|---|
| Credential on a fleet machine | `gateway` (static, every machine), `gateway-management` (every machine) | the machine's Ed25519 key, its own, readable by its daemon's user | `vims` (static, every coordinator machine) |
| In a session's environment | the client key | nothing | nothing (the workspace holds Vims's own) |
| What one leaked copy gives | the whole pool until rotated everywhere; with the management key, the accounts' OAuth files | a session key: that session's calls for at most an hour, or until revoked. The identity key: session keys for that machine until the operator revokes it | creating and running workspaces on Tom's Vims account: model calls on the gateway's accounts through Vims's proxy, Vims credit, and each new workspace's GitHub token for `tomkaczocha` (P2c V4) |
| How it is stopped | replace on the gateway and on every machine; every session stops | revoke the session or the machine, or raise the epoch; running sessions renew | rotate the token in Vims and on every coordinator machine |

So after this spec the `vims` token is the fleet's largest standing single-leak credential, and it reaches the same accounts the gateway pools, without the gateway. This spec does not change it, for two reasons. Vims issues it and decides what it can scope, which P2c check 10 left open ("works for a service with no keychain, and the token it names lasts long enough or can be renewed"). And no session sees it, so the main leak this spec closes, a session printing its environment, does not apply to it. A follow-up spec should ask Vims for a token scoped to one account's workspace operations with an expiry, and hold the token only on the machines that act as coordinator in practice, not on every machine that could.

### Machine removal

Foundry's removal already revokes a machine's peer key on every machine (`join.rs`, `Keys::refuse_removed`). It sends the gateway nothing: revoking at the gateway is the operator's (SK9).

Every machine that reads the pool (`issued` or `issued-or-static` key mode) compares its own last pool reading's `enrolled_machines` with `SharedSettings::removed`, and while a removed machine is in that list it raises "Removed machine not revoked at the gateway" on its own attention list, through the reader's `Source`, as it raises "Gateway unhealthy", naming the machine and saying to revoke it on the gateway. It clears at the first pool reading that no longer lists the machine. A machine removed before it was ever enrolled, such as one removed before this spec, is never in that list, so it raises nothing. A machine in `static` key mode reads no pool and raises nothing: on a fleet with no machine reading the pool, a removal has to be revoked on the gateway by hand, as the runbook says. Both inputs are synced or read fresh, so every machine that reads the pool raises the same item, and no machine has to be coordinator for it. With no pool reading yet, an `Unanswered` one, or one older than 30 seconds ([pool-pressure.md](pool-pressure.md)'s `STALE_AFTER`, on the read time its reader keeps), the item stays as it was: only a fresh reading that parsed can clear it.

## The rotation runbook

The brief asks for `docs/runbooks/credential-rotation.md`. Its outline is in that file, drafted with this spec. The drill it describes is "revoke every key", which in `issued` key mode is quick and stops nothing:

1. Check every machine's Settings page shows "issued" and one epoch.
2. Raise the epoch on the gateway.
3. Watch every machine's page show the new epoch. Machines see it within 60 seconds, with or without sessions. Sessions take their next key within their helper's 5 minutes.
4. Check, from the gateway's own refusal counts by machine, that each machine's refusals stopped within 60 seconds plus the helper's 5 minutes of the raise, and that no session stopped or needed a person.

On a fleet with any machine on `static`, the drill is the old one: replace `gateway` on the gateway and on each machine through P3's machine page, and every running session on that machine fails its calls until it is restarted. The runbook times both, so the difference is measured, not claimed.

## Invariants

- A fleet machine in `issued` key mode holds no credential shared with another machine that can spend the pool, and none that can read the gateway's accounts. It holds its own Ed25519 key, which can only ask for keys while the gateway enrolls that machine.
- A session's issued key is never in its environment, never written to disk, and never logged. It reaches Claude Code only as the helper's output. A review round's key is in its `review` child's environment for that round only (SK12). A session a machine in `static` or `issued-or-static` key mode started with the static key is the exception, and its machine's attention list says so.
- Nothing Foundry sends the issuer names an account, a run, an issue or a project.
- Without the opt-in, a machine that gets no key starts no session. It never uses a static key without saying so on its attention list.

## Changes to other documents

- `AGENTS.md`, Invariants, the session line as [optional-gateway.md](optional-gateway.md) leaves it: "(`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on the session)" becomes "(`ANTHROPIC_BASE_URL` is set on the session, and its key comes from the daemon through `apiKeyHelper`, see [scoped-session-credentials.md](docs/specs/scoped-session-credentials.md); a machine in `static` key mode sets `ANTHROPIC_AUTH_TOKEN` instead)". A new line in "Rules for a build": "A session's model key never goes in its environment or on disk, except a review round's key in its `review` child's environment, and on a machine in `static` or `issued-or-static` key mode that started the session with the static key".
- `AGENTS.md`, the area table: the row below.
- `P1-core.md`: D9, and the Security line on the gateway keys, gain the same words as the invariant.
- `P3-settings.md`: under "Kept on this machine", the gateway key rows gain "not used" in `issued` key mode, and the "Session keys" line is added.
- `docs/install.md`: clearing `gateway` and `gateway-management` with `foundryd secret clear`; enrolling a machine, `FOUNDRY_GATEWAY_KEYS`, and that `issued-or-static` is an opt-in with its risk in one sentence.
- `docs/claude-code-contract.md`: the `apiKeyHelper` section, with the four measured behaviours.
- `docs/code-map.md`: a row for `crates/foundryd/src/session_keys.rs`, "Session keys from the gateway's issuer: signed requests, the cache per session, renewal and revokes".
- `docs/specs/README.md`: in task 8, the row moves to `built`, and "every machine moved to `issued`" and "absent `FOUNDRY_GATEWAY_KEYS` made `issued`" go under the steps that are not code.
- A new ADR, with the next free number on `main`, `session-keys-are-issued-per-session-and-renewed-through-the-helper`, records SK2, SK5, SK6, SK11 and SK12. Its `## Code` list names `crates/foundryd/src/session_keys.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/hooks.rs` and `crates/foundryd/src/api/review_round.rs`.

The `AGENTS.md` row:

| Area | Code | What to build | Area rules | Plan |
|------|------|---------------|------------|------|
| Session credentials | `crates/foundryd/src/session_keys.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/secrets.rs` | `docs/specs/scoped-session-credentials.md`, on `docs/specs/optional-gateway.md` | the "Global constraints" of `docs/specs/scoped-session-credentials-plan.md` | `docs/specs/scoped-session-credentials-plan.md` |

## Testing

Tests come first, as for every change.

- Contract (`crates/foundryd/tests/claude_contract.rs`, `#[ignore]`, `FOUNDRY_CONTRACT=1`), written and run before any code. Each runs Claude Code through the holder against a local stub at `ANTHROPIC_BASE_URL` that records each request's headers and forwards it to the real gateway with the real key, with `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` set in the holder's own environment and set empty over them for the child, as `launch` will, and an `apiKeyHelper` that prints a fake key and counts its runs:
  - the stub sees the helper's key as `Authorization: Bearer` on the first model call;
  - with `CLAUDE_CODE_API_KEY_HELPER_TTL_MS=20000` in the child's environment, a second turn 30 seconds later runs the helper again;
  - after the stub answers one call `401`, whether the helper runs again before the next call. The answer is recorded in `docs/claude-code-contract.md`, and either answer lets the build go on;
  - with a project `.claude/settings.json` and a `.claude/settings.local.json` in the session's working folder that set `env.ANTHROPIC_BASE_URL` to a second stub, `env.ANTHROPIC_AUTH_TOKEN`, `env.ANTHROPIC_API_KEY`, `env.CLAUDE_CODE_API_KEY_HELPER_TTL_MS` to `20000`, and an `apiKeyHelper` of their own, and Foundry's `--settings` file as "Renewal" says, started with `--setting-sources project,local`, the first stub sees every model call with the Foundry helper's key, the second sees nothing, and the Foundry helper does not run again within 5 minutes.

  If the first, the second or the fourth fails, the build stops and asks on the issue.
- `session_keys.rs`, against a stub issuer:
  - the signature verifies with the machine's public key over the exact byte string, and fails with a different context string;
  - a key with 901 seconds left is answered as held, and one with 899 is renewed; an answer with `ttl_seconds` 1799 or 3601 is a failed issue, and so is one of 3000 to a request with `min_ttl_seconds` 3600; the signed bytes for a fixed request match a recorded vector, unpadded base64url and lowercase hex; a renewal that fails while the held key is valid answers the held key; one that fails with no valid key answers `503`;
  - a pool reading with a higher `keys_epoch` drops the held keys; with the pool reading `Unanswered` or stale, a helper call more than 5 minutes after the last issue renews, and an issue answer with a higher `epoch` drops the lower-epoch keys of other sessions;
  - a session's end sends a session revoke, and the held keys go;
  - the client has no request that names another machine: `issue` and `revoke_session` are its only calls to the issuer;
  - text holding an `fsk_` key the daemon never held is hidden by `redact`, by `Hider::from_values(&[])`, by `hide_known` and in a hook note;
  - after a `429` with `Retry-After: 60`, key-route requests within 60 seconds on the `FakeClock` make no issuer call and answer the held key, or `503` with none; the first request after that calls it. After a `503` with no `Retry-After`, the same holds for 30 seconds;
  - no log line or error holds a key, a signature or the issuer's body.
- Sessions, with the fake agent (`sessions/tests.rs` prints the child's environment):
  - in `issued` key mode, with `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` set in the daemon's environment, the child has `ANTHROPIC_BASE_URL` and `CLAUDE_CODE_API_KEY_HELPER_TTL_MS`, and both credential variables empty; its settings file names the helper and sets the four `env` values; the `{id}.env` file held no key and is gone, as the holder deletes it on read today, and no file under the daemon's data directory holds the key;
  - `GET /hooks/{session}/key` with the session's token answers the key, and with another session's token or none answers `403`, as does a session started with the static key or with no gateway, and an `issued-or-static` session started with an issued key renews; after the stored `gateway-url` changes, a running session's renewal asks the gateway it started on, the new gateway's epoch drops none of its keys, and it renews by the no-pool rule; the helper command, run against a `503` and a `403`, prints nothing; after adoption `{id}.keycurl` names the new port;
  - each refusal of the issuer refuses the start with its sentence, and writes no session file and no record; a `401 stale-request` gives the clock sentence; a second start within the 30-second back-off after a `403 revoked` is refused as `revoked`, with no issuer call;
  - `static` key mode is today's behaviour, and never calls the issuer; a `FOUNDRY_GATEWAY_KEYS` of `isued` stops the daemon at start, and an empty one is `static`;
  - in `issued` key mode, with a secret store that fails any read of `gateway` or `gateway-management`, a manual session and a factory session each start, and neither start reads either secret. That the whole daemon reads neither is the `gateway.rs` bullet's, which task 6 builds.
- Adoption: a session started on the static key and adopted by a daemon now in `issued` key mode, without the opt-in, keeps its environment and gets no helper. A session started in `issued` key mode and adopted by a restarted daemon sends no revoke, and has a new key issued at its next helper call; its given file holds `GH_TOKEN` on a factory session and no model key; a key held in memory is hidden in factory text as the gateway key is today.
- The opt-in and the items: `issued-or-static` with a `503` from the issuer starts with `ANTHROPIC_AUTH_TOKEN` and raises "Sessions use the static gateway key"; with `403 revoked` it refuses, and so does a start after the back-off, a later `503`, and a start after a daemon restart, each with no static key, until a key is issued. "Gateway refuses session keys" is raised by a refused issue, names the clock after a `401 stale-request`, and clears at the next key issued. The static-key item is raised for a static-key session adopted on an `issued` machine, and clears when it ends.
- `gateway.rs`: in `issued` and in `issued-or-static` key mode, health from the pool endpoint, with a signed request and no read of `gateway-management` (a store that fails that read leaves health unchanged): `free` is `Healthy`, `saturated` is `CoolingDown` with `free_in` from `horizon` and no account count, `no_accounts` is `NoAccounts`, another `state` is `Unanswered`, `enrolled_machines` is kept with the reading, and `version: 2`, a `401` or a body that is not JSON are each `Unanswered` with no body or key in the reason; in `static` key mode as today. A daemon in `issued` key mode, with a store that fails any read of `gateway` or `gateway-management`, starts and reads health with no such read.
- Review rounds (`api/review_round.rs`, with a stub issuer): in `issued` key mode, with both credential variables set in the daemon's environment, `prepare` and `post` get both empty and no model key; the `review` child gets an issued key asked with `min_ttl_seconds` 3600 under an id that is no session's; the round's id is revoked when the child exits, times out and is stopped; a refused issue ends the round's review session and the round as could-not-run with no `review` child; a `review` child's stderr holding the key is hidden in the logged tail; under the opt-in a `503` gives the child the static key and raises the item; in `static` key mode the round is as today.
- `factory/held.rs`: `session_keys` for each mode, and `None` parsed from an older peer. Its `epoch` follows a pool read's higher `keys_epoch` on a machine that issues no key (task 6).
- Removal: a machine `SharedSettings::removed` lists and the pool's `enrolled_machines` also lists raises the item on a machine that reads the pool, coordinator or not, and the first reading without it clears it; a removed machine the pool never lists raises nothing; an `issued-or-static` machine raises it as an `issued` one does, and a `static` one never; with the item raised, an `Unanswered` reading (a `401`, a body that is not JSON, `version: 2`), no reading yet, and a reading older than the 30-second staleness bound each leave it raised, and only a fresh, parsed reading without the machine clears it; no fleet machine sends the gateway any revoke.
- Secrets: `foundryd secret clear` and the clear route clear `gateway` and `gateway-management`, and the next read sees each unset; clearing a name not set succeeds; the old value stays hidden; `MachineHeld` reports a cleared key as not set; clearing `gateway-management` through the route drops the reader's held key; the `409` for an install-set URL applies to `gateway-url` only; a name other than the three is still refused.
- Web: the "Session keys" line for each state, "not used" on the two gateway key rows in `issued` key mode, and Clear on a set `gateway` or `gateway-management` row.

## Acceptance criteria

1. On a machine in `issued` key mode, a manual session and a factory run start, reach idle and run to the end. Neither child's environment holds a non-empty `ANTHROPIC_AUTH_TOKEN` or `ANTHROPIC_API_KEY`, and a review round there runs on an issued key.
2. A session runs past three key lifetimes, set to 30 minutes on a test issuer, with no refused model call.
3. A machine the issuer refuses starts no session, says why on start and on its attention list, and never uses the `gateway` secret unless its install set `issued-or-static`.
4. Raising the epoch on the gateway moves every online machine's reported epoch within 2 minutes, a machine with no sessions included. Running sessions keep working once their next helper call takes a new key. While the pool endpoint answers and issues succeed, a session's model calls are refused for at most 60 seconds plus the helper's 5 minutes; with no fresh pool reading, for at most 10 minutes (a helper call just under 5 minutes after an issue answers the held key, which Claude Code then keeps for 5 more). A running review round ends as could-not-run. While issues fail, sessions wait as "Renewal" says.
5. On a machine in `issued` or `issued-or-static` key mode, removing an enrolled machine from the fleet raises "Removed machine not revoked at the gateway" until the operator revokes it on the gateway. A key copied from one of its sessions is then refused by the gateway, and the item clears. A removed machine that was never enrolled raises nothing.
6. In `issued` key mode no machine reads `gateway-management`, and health and pool pressure still work.

## Cut

See [scoped-session-credentials-plan.md](scoped-session-credentials-plan.md). It builds on [optional-gateway.md](optional-gateway.md), whose `Option<Gateway>` it extends. The issuer and the pool endpoint are gateway work, built to the contracts above.

## Risks

- **The issuer is new gateway code.** A bug there stops every session in the fleet at once, as a gateway outage does today. `issued-or-static` is the escape hatch, and it says on every machine that it is in use.
- **`apiKeyHelper` is Claude Code's behaviour, not ours.** It has had bugs in its TTL handling. The contract tests run with every Claude Code update, as the others do, and the fixed-at-start fallback is written down.
- **A compromised daemon can still issue keys** for as long as its machine is enrolled, and it can read every key of its own sessions. Revoking the machine stops it. It cannot revoke another machine, since only the operator revokes machines (SK9). It can still remove machines from the fleet's settings, which closes their peer links but leaves their gateway keys working. That is the bound this spec gives, and it is one machine rather than the fleet.
- **The session can still read its own key.** Its helper command is in its settings file, and its bearer token is in a file its user can read, so a session that wants its current key can fetch it from localhost. What that gets it is one key, for at most an hour, usable only until its session or machine is revoked. Another process of the same user could read the old secrets file just as easily before this spec.
- **A session can copy the machine's identity key.** Sessions run as the daemon's user, which can read the secret store that holds it. A session that copies it, a prompt-injected factory session for one, can ask for keys from anywhere, up to the issuer's 300 an hour, until the operator revokes that machine. That is the leak runbook's "One machine is suspected of a leak": one revoke, with no other machine or session touched, where the static key today needs a fleet-wide rotation. Running sessions as a user that cannot read the store would close it, and is a follow-up, not this spec.
- **What [session-permissions.md](session-permissions.md) would narrow.** That spec is a draft, under review in #1949. If it is built as drafted, a factory session's tools can read neither `secrets.json` nor any file under `<home>/sessions/` but its own folder (its SP4), which covers `{id}.keycurl`. The two risks above then hold for manual sessions, and for factory sessions only through the escapes that spec accepts (its H8, H10 and H11). Claude Code itself still runs the helper: that spec binds a session's tools, not Claude Code.
- **A review round's key is in an environment.** For one round, at most an hour, revoked at its end, on one machine. A repo's settings could point the reviewers' `claude` processes at another host and give it that key. That is far less than the static key it replaces there, and it goes when [council.md](council.md)'s review replaces review-gate's round.
- **An epoch raise refuses calls for minutes.** A factory turn whose calls fail for the bound in acceptance criterion 4 does what it does in a gateway outage of that length today.
- **Clock skew.** A machine whose clock is more than 120 seconds off is refused as `stale-request`. The refusal says so, and the attention item names it.

## Open questions

None open. Question 1 was answered in version 3 as A, by all five seats in council round 1, and is recorded here as asked.

1. **A review round's key (SK12).**
   - A: the worker asks the issuer for a key under the round's own id before it starts the `review` child, as a session's start does, and passes it in that child's environment only. It is the one issued key that is in an environment, for one round. The issuer's shortest key is raised to cover P2b's 50-minute stop: a key issued for a round is asked with a minimum of 3600 seconds.
   - B: a review round keeps the static key, so a machine that reviews (`review: true`) runs in `static` or `issued-or-static` key mode, and its attention list says so, until [council.md](council.md)'s review replaces review-gate's round.
   - C: as B, and this spec names review-gate's round out of scope.
