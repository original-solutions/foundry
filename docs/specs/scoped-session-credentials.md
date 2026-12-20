# Scoped session credentials

Product: Foundry. A change to P1's D9 and Security, to P3's gateway keys, and to the `Gateway` that [optional-gateway.md](optional-gateway.md) leaves for a machine with a gateway.

Status: draft 2026-12-05. Drafted by Claude from Tom's brief, against `main` at `6ebf287`, with [optional-gateway.md](optional-gateway.md) taken as built (it is, since #983). The read-only pool endpoint, first drafted in [pool-pressure.md](pool-pressure.md), moved here on 2026-12-05 when that spec was trimmed to the health `gateway.rs` already reads. Not reviewed. See [docs/specs/README.md](README.md) for build status.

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

- no machine's secret store holds `gateway` or `gateway-management`, and no Mac's login keychain holds them under service `foundry`;
- `env` run inside a manual session and inside a factory session shows no `ANTHROPIC_AUTH_TOKEN` and no `ANTHROPIC_API_KEY`;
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
| SK3 | What a key is for | One machine and one session. The request names the session id and nothing else. It names no account, run, issue or project. The gateway may bind a key to an account internally, or meter by machine, since each key names its machine. Foundry neither asks for a binding nor learns one, as [pool-pressure.md](pool-pressure.md)'s invariants say |
| SK4 | How long a key lasts | Between 1800 and 3600 seconds, as the issuer chooses. An answer outside that range is read as a failed issue. The daemon asks for a new one when the one it holds has under 900 seconds left, when the pool shows a higher epoch, or, with no fresh pool reading, at a helper call once the held key is over 5 minutes old (see "Renewal") |
| SK5 | Fixed at start or renewed | Renewed, through Claude Code's `apiKeyHelper`. See "Renewal" for why, and for what happens if the contract tests say Claude Code does not behave as this needs |
| SK6 | A machine that gets no key | Refuses every start, manual and factory, with a sentence that names the issuer's reason. The machine shows "Gateway refuses session keys". It never falls back to a static key unless its install set `FOUNDRY_GATEWAY_KEYS=issued-or-static` |
| SK7 | How a machine's key mode is chosen | `FOUNDRY_GATEWAY_KEYS`, read from the install environment as `FOUNDRY_GATEWAY_URL` is, with three values: `issued`, `issued-or-static` and `static`. Absent is `static` in the release that builds this, which is today's behaviour. A later release makes absent mean `issued`, once every machine of Tom's fleet has run `issued` for the exit criterion's week. `static` stays a supported value in every release: it is the key mode for a gateway with no Foundry issuer, such as a provider's own endpoint ([onboarding-personas.md](onboarding-personas.md), PC). The later release changes only what absent means. `FOUNDRY_GATEWAY_KEYS` applies whichever source gives the URL, the install environment or the machine page's `gateway-url` ([ai-accounts.md](ai-accounts.md), A12). This spec calls this axis the **key mode**, to keep it apart from the gateway mode, on or off, that [optional-gateway.md](optional-gateway.md) and ai-accounts name |
| SK8 | The management key | Not read in `issued` key mode. Gateway health comes from a read-only pool endpoint this spec adds ("The pool endpoint"), read with a signed request. The `auth-files` read with the management key is used only in `static` key mode. A `static` gateway with no `gateway-management` key reads no health and raises no item: Foundry takes it as a gateway that is not CLIProxyAPI ([onboarding-personas.md](onboarding-personas.md), OP7) |
| SK9 | Revoking a machine | The operator's only, on the gateway, as enrolling is. No fleet machine can revoke another, so one compromised machine can revoke nobody: any machine can write a removal into the fleet's settings, so a removal is no proof that a person asked for it. Foundry's removal raises an item until the gateway reports the machine revoked |
| SK10 | Revoking everything | The gateway's own operation, which raises the issuer's `epoch`. Machines see the new epoch in the pool reading within 60 seconds and drop the keys they hold. Running sessions take a new key at their next helper call |
| SK11 | Where a session's keys are kept | In the daemon's memory only. The given file keeps `GH_TOKEN` and no model key. A daemon that adopts a session after a restart does not know its old key, so it issues a new one at the session's next helper call and leaves the old one to expire. This departs from P3's S8 for model keys alone: S8 kept a replaced static key on disk so it stayed hidden. A model key lasts at most an hour, so one a restarted daemon no longer knows is left to expire rather than kept on disk to hide |

## How it works

### Today's touchpoints

Every place in `crates/` that reads or passes on `ANTHROPIC_AUTH_TOKEN` or the `gateway` secret, after optional-gateway (#983). These are the build's touchpoints, named by symbol rather than line, so the list holds as `main` moves.

Production code:

1. `crates/foundryd/src/secrets.rs`: `GATEWAY`, `storable`, `is_hidden_name`, `KEYCHAIN_NAMES`, the name lists in the `secret set` refusals, `stored_message`.
2. `crates/foundryd/src/daemon.rs`: the read of `GATEWAY` at start and the start's log through `gateway::gateway_key` and `gateway::gateway`.
3. `crates/foundryd/src/gateway.rs`: `Gateway`, whose `env` gives the child `ANTHROPIC_AUTH_TOKEN`; `gateway()`; `stored_gateway`, which a session start and a review round both read. `crates/foundryd/src/sessions/mod.rs`: `Inner::start`, which calls `gateway_now`, writes the given file through `given_json`, and holds the key for hiding (the `secrets.hold`); `gateway_now`; `launch`, which puts the pair in the child's environment; `given_or_write`, which writes a given file from the store's current key for a session started by an older release.
4. `crates/foundryd/src/sessions/claude.rs`: `given_json`, which writes `{"ANTHROPIC_AUTH_TOKEN": <key>}`; `read_given`.
5. `crates/foundryd/src/sessions/turns.rs`: `Hider`, which hides the gateway key in what a factory session's turns keep on disk.
6. `crates/foundryd/src/terminals.rs`: `start`, which writes the environment, the key in it, to `{id}.env` and passes `--env-file` (`launch`); `remove_env_files`.
7. `crates/foundry-holder/src/pty.rs`: `read_env_file`, which reads and deletes the file, and `spawn`, which puts its variables in the child's environment; `main.rs`.
8. `crates/foundryd/src/factory/held.rs`: `GatewayKeys.key`, whether `gateway` is set, which every machine reports in `MachineHeld`.
9. `crates/foundryd/src/api/machine_settings.rs`: `store`, P3's secrets route, which stores `gateway` from any machine's UI through `secrets::store_value`.
10. `secrets::hide_known`'s callers, which hide the key in text the daemon sends out: `daemon.rs`, `api/mod.rs`, `api/factory.rs`.

The management key, beside them: `secrets.rs` (`GATEWAY_MANAGEMENT`), `gateway.rs` (the reader's key), `api/machine_settings.rs`, `factory/held.rs`.

Tests and tools that name the variable: `crates/foundry-fake-agent/src/main.rs` (`print_env`), and every test `git grep -n ANTHROPIC_AUTH_TOKEN crates/` lists, in `sessions/tests.rs`, `terminals.rs`, `tests/daemon.rs` and `tests/claude_contract.rs`. `crates/foundryd/src/test_env.rs`'s `VARS` holds both names.

### The issuer's contract

Every request is signed (see "Signed requests"). Every answer that is not `2xx` has a JSON body `{"error": "<code>", "message": "<one line>"}`, and the message names no key.

**Issue.** `POST /v0/foundry/session-keys`, body `{"session": "<session id>"}`:

- `200` `{"key": "fsk_<at least 32 random bytes, base64url>", "expires_at": "<RFC 3339>", "ttl_seconds": <1800..3600>, "epoch": <u64>}`.
- `401` `bad-signature`, `stale-request` or `nonce-reused`; `403` `not-enrolled` or `revoked`; `429` `rate-limited`, with `Retry-After`; `503` `unavailable`.
- The issuer limits each machine to 300 keys an hour. A `ttl_seconds` under 1800 or over 3600 is read as a failed issue, so a held key always has more than the 900-second renewal threshold plus the helper's 5 minutes. A session therefore takes at most 4 keys an hour by renewal while its machine reads the pool, and 12 while it cannot, and one more each for its start, an adoption after a restart, and an epoch raise. A fleet machine with 20 sessions needs at most 80 for renewal and 60 for those, which leaves room for its new starts in the same hour. While it cannot read the pool it needs up to 240 for renewal, so it can reach the limit; a `429` then starts the back-off, and the key route answers the keys it holds.
- After a refused or failed issue, the daemon asks the issuer nothing more for that machine until the `Retry-After` it was given has passed, or 30 seconds with none. In that time the key route answers from what it holds, and `503` when it holds no valid key, without calling the issuer, so the helper's retries never reach it. A start in that time gets the outcome of the refusal that began it: after a `403 revoked`, `revoked`, so a revoked machine never falls back to the static key; after any other refusal or failure, that refusal.
- A second issue for the same session before the first expires is allowed, and both stay valid until they expire. That is what renewal is.

**Revoke a session.** `POST /v0/foundry/session-keys/revoke`, body `{"session": "<session id>"}`: every key the signing machine was issued for that session stops working. `204`. A session the issuer does not know is `204` too. The daemon sends it once when a session ends, as a best effort: a failure is logged with its status and not retried, and the keys' expiry, at most an hour, is the bound.

**Revoke a machine.** The operator's own operation on the gateway, never a fleet machine's: there is no route for it under `/v0/foundry/`. Every key issued to the machine stops working, and it can issue no more until the operator enrolls it again. Its own requests are then `403` `revoked`. An issue is allowed only for oneself.

**Epoch.** The issuer keeps a number that only rises. The gateway's own "revoke all" raises it, and every key issued under a lower epoch stops working. The pool endpoint (below) carries it as `keys_epoch`.

**Enroll.** Gateway-side only, never from a fleet machine: an operator registers a machine id and its public key. `foundryd keys show` prints this machine's id and public key in the form the issuer takes, so the operator copies one line.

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

The issuer refuses a time more than 120 seconds from its own clock (`stale-request`), and a nonce it has seen from that machine within 300 seconds (`nonce-reused`). The signing context string differs from the one `join.rs` uses for peer proofs, so a signature made for one can never be replayed as the other.

### Renewal

Claude Code reads `ANTHROPIC_AUTH_TOKEN` once, from its environment, when it starts. A key fixed at start therefore has to outlive the session. Manual sessions run for days ([P2e-vims-pool.md](P2e-vims-pool.md) runs one for a day on purpose), so it would have to last for days. It would also sit in the environment of every process the session starts, for anyone to print, which is exactly what this spec is for.

Claude Code also has `apiKeyHelper`: a setting naming a command whose standard output is the key, run again after `CLAUDE_CODE_API_KEY_HELPER_TTL_MS` (5 minutes by default). It sends that output as both `X-Api-Key` and `Authorization: Bearer`. `ANTHROPIC_AUTH_TOKEN` comes before the helper in Claude Code's order, so the helper only works with that variable unset.

So in `issued` key mode:

- `launch` sets `ANTHROPIC_BASE_URL` and `CLAUDE_CODE_API_KEY_HELPER_TTL_MS=300000` in the child's environment, and neither `ANTHROPIC_AUTH_TOKEN` nor `ANTHROPIC_API_KEY`. The variable is set in the environment rather than in the settings file because some Claude Code releases ignored it there.
- The settings file Foundry already writes for each session (`claude::settings_json`) gains `"apiKeyHelper"`, a command like the hook's: `curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K <the session's key curl config>`. `-f` makes curl print nothing on any answer that is not `2xx`, so an error body can never reach Claude Code as a key. That config is a new `{id}.keycurl` file beside the hook's `{id}.curl`, `0600`, with the same session bearer token and the URL `http://127.0.0.1:<hook port>/hooks/<session>/key`.
- `GET /hooks/{session}/key` (`sessions/hooks.rs`) answers the session's current key as plain text, with the same bearer check as the hook route. Before it answers, the daemon issues a new key when the one it holds has under 900 seconds left, when the pool reading's `keys_epoch` is above the held key's epoch, or when there is no fresh pool reading (none within pool-pressure's `STALE_AFTER`) and the held key was issued over 5 minutes ago, so a machine that cannot read the pool still takes a new epoch within the helper's 5 minutes. An issue answer whose `epoch` is above a held key's drops every held key of a lower epoch. If a renewal fails while the held key is still valid, it answers the held key and logs the failure. If no valid key is held, it answers `503` with an empty body, the helper prints nothing, and Claude Code reports the failed call as it reports any credential error.
- The first key is issued before anything of the session is written, where `gateway_now` is called today, so a machine the issuer refuses starts nothing.
- Each key issued joins what `Secrets::hold` keeps for the session, so `hide_known` and the turns' `Hider` hide it in text as they hide the gateway key today, and `release` lets it go when the session ends.

With these numbers, a key Claude Code sends always has at least 10 minutes left: at least 15 when the daemon handed it over, less at most 5 in Claude Code's cache. A daemon restart shorter than the helper's TTL is not seen by the session at all. A longer one fails the model calls made while it is down, and the session carries on once the daemon is back. An update restart takes seconds.

A daemon that adopts a session (`Sessions::adopt`) holds no key for it, so it issues a new one on the session's next helper call. It sends no revoke: the key Claude Code holds from before the restart keeps working until its helper TTL runs out, which is what keeps a short restart unseen. That old key expires within its lifetime, at most an hour, and the session revoke at the session's end stops it too, since that revoke covers every key issued for the session. A session that called the helper during the restart, and got nothing, gets a key on its next call.

A session started with the static key, under `static` key mode or the opt-in, has that key in its environment until it ends. A restart, or a move of the machine to `issued`, changes nothing for it: the adopting daemon issues it no key and the helper is not in its settings. It shows on the "Sessions use the static gateway key" item until it ends.

**If Claude Code does not behave this way.** The contract tests (see "Testing") are written and run before any code. They check that the helper's output reaches `ANTHROPIC_BASE_URL` as a bearer token with the two variables unset, and that the helper runs again after the TTL. If either fails, the build stops and asks on the issue. The fallback is a key fixed at start, set as `ANTHROPIC_AUTH_TOKEN`, with a TTL of 24 hours. That gives up the "never in the environment" goal, and a session older than 24 hours fails its calls until a person restarts it. A third test checks whether a `401` makes Claude Code run the helper again before its TTL. If it does not, a revoke still reaches every session through the epoch, within 60 seconds plus the helper's 5 minutes.

### When the issuer refuses

`gateway_now` becomes `issue_now`. Its outcomes, in `issued` key mode:

- A key: the start goes ahead.
- `403 not-enrolled`: refused, "sessions cannot start: this machine is not enrolled with the gateway (run `foundryd keys show` and enroll it)".
- `403 revoked`: refused, "sessions cannot start: the gateway has revoked this machine".
- `401 stale-request`: refused, "sessions cannot start: this machine's clock is more than 2 minutes off the gateway's".
- Any other refusal, a timeout of 5 seconds, or no answer: refused, "sessions cannot start: the gateway did not issue a session key; see the daemon log". The log line names the status and the error code, and never the body.

Each is `SessionError::Refused`. A manual start shows the sentence where a refused start shows it today. A factory start that is refused goes the way one refused for a missing gateway key goes today, so the run waits and the coordinator's pass says why.

While the last issue failed, the machine raises "Gateway refuses session keys" on its own attention list, with the reason and what to do, from `gateway.rs` as "Gateway unhealthy" is. It clears at the next key issued.

**The opt-in.** With `FOUNDRY_GATEWAY_KEYS=issued-or-static`, a refusal other than `revoked` starts the session the old way, with the `gateway` secret as `ANTHROPIC_AUTH_TOKEN`. The machine then raises "Sessions use the static gateway key" for as long as any session it started that way runs, including a session started with the static key before the machine moved to `issued`, which keeps that key until it ends, naming the risk in one line: "a key in a session's environment can be copied and spends the whole pool until it is replaced everywhere". A `revoked` answer never falls back, since a revoke is a person's decision that this machine must stop. `service.rs` copies `FOUNDRY_GATEWAY_KEYS` into the service environment beside `FOUNDRY_GATEWAY_URL`.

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

The `auth-files` read is used only in `static` key mode. [pool-pressure.md](pool-pressure.md)'s check reads the same `Health`, and `saturated` means what a `CoolingDown` from `auth-files` means, so the check holds the same claims on either read. So once every machine is `issued`, the management key can be deleted from every machine, and the runbook does that. The secret name stays storable, so an older script that sets it does not fail.

Foundry has no way to delete a secret today, only to set one. This spec adds it: `Secrets::remove(name)` in `secrets.rs`, `foundryd secret delete <name>`, and a **Remove** button beside Set or Replace on a machine's page, through P3's secrets route. It deletes any name `storable` accepts, and deleting a name that is not set is not an error. A removed `gateway` or `gateway-management` is read as not set from the next read, as a set one is read today. It removes the entry from the machine's secrets file only. A Mac that once ran a keychain-era release still holds the old copies in its login keychain under service `foundry`, which `secrets.rs` leaves in place for a rollback and copies back if the secrets file is ever missing; the runbook deletes those by hand.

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

While the acting coordinator reads the pool (`issued` or `issued-or-static` key mode), and any machine `SharedSettings::removed` lists is also in its last pool reading's `enrolled_machines`, the acting coordinator raises "Removed machine not revoked at the gateway", naming the machine and saying to revoke it on the gateway. It clears at the first pool reading that no longer lists the machine. A machine removed before it was ever enrolled, such as one removed before this spec, is never in that list, so it raises nothing. An acting coordinator in `static` key mode reads no pool and raises nothing: a removal made then has to be revoked on the gateway by hand, as the runbook says. Both inputs are synced or read fresh, so a coordinator that takes over raises the same item. With no pool reading yet, an `Unanswered` one, or one older than 30 seconds ([pool-pressure.md](pool-pressure.md)'s `STALE_AFTER`, on the read time its reader keeps), the item stays as it was: only a fresh reading that parsed can clear it.

## The rotation runbook

The brief asks for `docs/runbooks/credential-rotation.md`. Its outline is in that file, drafted with this spec. The drill it describes is "revoke every key", which in `issued` key mode is quick and stops nothing:

1. Check every machine's Settings page shows "issued" and one epoch.
2. Raise the epoch on the gateway.
3. Watch every machine's page show the new epoch. Machines see it within 60 seconds, with or without sessions. Sessions take their next key within their helper's 5 minutes.
4. Check, from the gateway's own refusal counts by machine, that each machine's refusals stopped within 60 seconds plus the helper's 5 minutes of the raise, and that no session stopped or needed a person.

On a fleet with any machine on `static`, the drill is the old one: replace `gateway` on the gateway and on each machine through P3's machine page, and every running session on that machine fails its calls until it is restarted. The runbook times both, so the difference is measured, not claimed.

## Invariants

- A fleet machine in `issued` key mode holds no credential shared with another machine that can spend the pool, and none that can read the gateway's accounts. It holds its own Ed25519 key, which can only ask for keys while the gateway enrolls that machine.
- A session's issued key is never in its environment, never written to disk, and never logged. It reaches Claude Code only as the helper's output. A session a machine in `static` or `issued-or-static` key mode started with the static key is the exception, and its machine's attention list says so.
- Nothing Foundry sends the issuer names an account, a run, an issue or a project.
- Without the opt-in, a machine that gets no key starts no session. It never uses a static key without saying so on its attention list.

## Changes to other documents

- `AGENTS.md`, Invariants, the session line as [optional-gateway.md](optional-gateway.md) leaves it: "(`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on the session)" becomes "(`ANTHROPIC_BASE_URL` is set on the session, and its key comes from the daemon through `apiKeyHelper`, see [scoped-session-credentials.md](docs/specs/scoped-session-credentials.md); a machine in `static` key mode sets `ANTHROPIC_AUTH_TOKEN` instead)". A new line in "Rules for a build": "A session's model key never goes in its environment or on disk, except on a machine in `static` or `issued-or-static` key mode that started the session with the static key".
- `AGENTS.md`, the area table: the row below.
- `P1-core.md`: D9, and the Security line on the gateway keys, gain the same words as the invariant.
- `P3-settings.md`: under "Kept on this machine", the gateway key rows gain "not used" in `issued` key mode, and the "Session keys" line is added.
- `docs/install.md`: deleting a secret with `foundryd secret delete`; enrolling a machine, `FOUNDRY_GATEWAY_KEYS`, and that `issued-or-static` is an opt-in with its risk in one sentence.
- `docs/claude-code-contract.md`: the `apiKeyHelper` section, with the three measured behaviours.
- `docs/code-map.md`: a row for `crates/foundryd/src/session_keys.rs`, "Session keys from the gateway's issuer: signed requests, the cache per session, renewal and revokes".
- `docs/specs/README.md`: in task 8, the row moves to `built`, and "every machine moved to `issued`" and "absent `FOUNDRY_GATEWAY_KEYS` made `issued`" go under the steps that are not code.
- A new ADR, with the next free number on `main`, `session-keys-are-issued-per-session-and-renewed-through-the-helper`, records SK2, SK5, SK6 and SK11. Its `## Code` list names `crates/foundryd/src/session_keys.rs`, `crates/foundryd/src/sessions/mod.rs` and `crates/foundryd/src/sessions/hooks.rs`.

The `AGENTS.md` row:

| Area | Code | What to build | Area rules | Plan |
|------|------|---------------|------------|------|
| Session credentials | `crates/foundryd/src/session_keys.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/secrets.rs` | `docs/specs/scoped-session-credentials.md`, on `docs/specs/optional-gateway.md` | the "Global constraints" of `docs/specs/scoped-session-credentials-plan.md` | `docs/specs/scoped-session-credentials-plan.md` |

## Testing

Tests come first, as for every change.

- Contract (`crates/foundryd/tests/claude_contract.rs`, `#[ignore]`, `FOUNDRY_CONTRACT=1`), written and run before any code. Each runs Claude Code through the holder against a local stub at `ANTHROPIC_BASE_URL` that records each request's headers and forwards it to the real gateway with the real key, with `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` removed from the child and an `apiKeyHelper` that prints a fake key and counts its runs:
  - the stub sees the helper's key as `Authorization: Bearer` on the first model call;
  - with `CLAUDE_CODE_API_KEY_HELPER_TTL_MS=20000` in the child's environment, a second turn 30 seconds later runs the helper again;
  - after the stub answers one call `401`, whether the helper runs again before the next call. The answer is recorded in `docs/claude-code-contract.md`, and either answer lets the build go on.

  If either of the first two fails, the build stops and asks on the issue.
- `session_keys.rs`, against a stub issuer:
  - the signature verifies with the machine's public key over the exact byte string, and fails with a different context string;
  - a key with 901 seconds left is answered as held, and one with 899 is renewed; an answer with `ttl_seconds` 1799 or 3601 is a failed issue; a renewal that fails while the held key is valid answers the held key; one that fails with no valid key answers `503`;
  - a pool reading with a higher `keys_epoch` drops the held keys; with the pool reading `Unanswered` or stale, a helper call more than 5 minutes after the last issue renews, and an issue answer with a higher `epoch` drops the lower-epoch keys of other sessions;
  - a session's end sends a session revoke, and the held keys go;
  - the client has no request that names another machine: `issue` and `revoke_session` are its only calls to the issuer;
  - after a `429` with `Retry-After: 60`, key-route requests within 60 seconds on the `FakeClock` make no issuer call and answer the held key, or `503` with none; the first request after that calls it. After a `503` with no `Retry-After`, the same holds for 30 seconds;
  - no log line or error holds a key, a signature or the issuer's body.
- Sessions, with the fake agent (`sessions/tests.rs` prints the child's environment):
  - in `issued` key mode the child has `ANTHROPIC_BASE_URL` and `CLAUDE_CODE_API_KEY_HELPER_TTL_MS`, and neither `ANTHROPIC_AUTH_TOKEN` nor `ANTHROPIC_API_KEY`; its settings file names the helper; the `{id}.env` file is gone, and no file under the daemon's data directory holds the key;
  - `GET /hooks/{session}/key` with the session's token answers the key, and with another session's token or none answers `401`; the helper command, run against a `503` and a `401`, prints nothing;
  - each refusal of the issuer refuses the start with its sentence, and writes no session file and no record; a `401 stale-request` gives the clock sentence; a second start within the 30-second back-off after a `403 revoked` is refused as `revoked`, with no issuer call;
  - `static` key mode is today's behaviour, and never calls the issuer;
  - in `issued` key mode, with a secret store that fails any read of `gateway` or `gateway-management`, a manual session and a factory session each start, and neither start reads either secret. That the whole daemon reads neither is the `gateway.rs` bullet's, which task 6 builds.
- Adoption: a session started on the static key and adopted by a daemon now in `issued` key mode, without the opt-in, keeps its environment and gets no helper. A session started in `issued` key mode and adopted by a restarted daemon sends no revoke, and has a new key issued at its next helper call; its given file holds `GH_TOKEN` on a factory session and no model key; a key held in memory is hidden in factory text as the gateway key is today.
- The opt-in and the items: `issued-or-static` with a `503` from the issuer starts with `ANTHROPIC_AUTH_TOKEN` and raises "Sessions use the static gateway key"; with `403 revoked` it refuses, and so does a second start within the back-off that follows, with no static key. "Gateway refuses session keys" is raised by a refused issue, names the clock after a `401 stale-request`, and clears at the next key issued. The static-key item is raised for a static-key session adopted on an `issued` machine, and clears when it ends.
- `gateway.rs`: in `issued` and in `issued-or-static` key mode, health from the pool endpoint, with a signed request and no read of `gateway-management` (a store that fails that read leaves health unchanged): `free` is `Healthy`, `saturated` is `CoolingDown` with `free_in` from `horizon` and no account count, `no_accounts` is `NoAccounts`, another `state` is `Unanswered`, `enrolled_machines` is kept with the reading, and `version: 2`, a `401` or a body that is not JSON are each `Unanswered` with no body or key in the reason; in `static` key mode as today. A daemon in `issued` key mode, with a store that fails any read of `gateway` or `gateway-management`, starts and reads health with no such read.
- `factory/held.rs`: `session_keys` for each mode, and `None` parsed from an older peer. Its `epoch` follows a pool read's higher `keys_epoch` on a machine that issues no key (task 6).
- Removal: a machine `SharedSettings::removed` lists and the pool's `enrolled_machines` also lists raises the item on the acting coordinator, and the first reading without it clears it; a removed machine the pool never lists raises nothing; an `issued-or-static` coordinator raises it as an `issued` one does, and a `static` one never; with the item raised, an `Unanswered` reading (a `401`, a body that is not JSON, `version: 2`), no reading yet, and a reading older than the 30-second staleness bound each leave it raised, and only a fresh, parsed reading without the machine clears it; a new acting coordinator raises the same item; no fleet machine sends the gateway any revoke.
- Secrets: `Secrets::remove` deletes the entry and leaves the others; deleting a name not set succeeds; `foundryd secret delete` refuses a name `storable` refuses; the secrets route removes a name and the next read sees it unset.
- Web: the "Session keys" line for each state, "not used" on the two gateway key rows in `issued` key mode, and Remove on a set secret row.

## Acceptance criteria

1. On a machine in `issued` key mode, a manual session and a factory run start, reach idle and run to the end. Neither child's environment holds `ANTHROPIC_AUTH_TOKEN` or `ANTHROPIC_API_KEY`.
2. A session runs past three key lifetimes, set to 30 minutes on a test issuer, with no refused model call.
3. A machine the issuer refuses starts no session, says why on start and on its attention list, and never uses the `gateway` secret unless its install set `issued-or-static`.
4. Raising the epoch on the gateway moves every online machine's reported epoch within 2 minutes, a machine with no sessions included. Running sessions keep working once their next helper call takes a new key, so each refuses model calls for at most 60 seconds plus the helper's 5 minutes, and for none if the contract records that a `401` makes Claude Code run the helper again.
5. While the acting coordinator is on `issued` or `issued-or-static`, removing an enrolled machine from the fleet raises "Removed machine not revoked at the gateway" until the operator revokes it on the gateway. A key copied from one of its sessions is then refused by the gateway, and the item clears. A removed machine that was never enrolled raises nothing.
6. In `issued` key mode no machine reads `gateway-management`, and health and pool pressure still work.

## Cut

See [scoped-session-credentials-plan.md](scoped-session-credentials-plan.md). It builds on [optional-gateway.md](optional-gateway.md), whose `Option<Gateway>` it extends. The issuer and the pool endpoint are gateway work, built to the contracts above.

## Risks

- **The issuer is new gateway code.** A bug there stops every session in the fleet at once, as a gateway outage does today. `issued-or-static` is the escape hatch, and it says on every machine that it is in use.
- **`apiKeyHelper` is Claude Code's behaviour, not ours.** It has had bugs in its TTL handling. The contract tests run with every Claude Code update, as the others do, and the fixed-at-start fallback is written down.
- **A compromised daemon can still issue keys** for as long as its machine is enrolled, and it can read every key of its own sessions. Revoking the machine stops it. It cannot revoke another machine, since only the operator revokes machines (SK9). It can still remove machines from the fleet's settings, which closes their peer links but leaves their gateway keys working. That is the bound this spec gives, and it is one machine rather than the fleet.
- **The session can still read its own key.** Its helper command is in its settings file, and its bearer token is in a file its user can read, so a session that wants its current key can fetch it from localhost. What that gets it is one key, for at most an hour, usable only until its session or machine is revoked. Another process of the same user could read the old secrets file just as easily before this spec.
- **A session can copy the machine's identity key.** Sessions run as the daemon's user, which can read the secret store that holds it. A session that copies it, a prompt-injected factory session for one, can ask for keys from anywhere, up to the issuer's 300 an hour, until the operator revokes that machine. That is the leak runbook's "One machine is suspected of a leak": one revoke, with no other machine or session touched, where the static key today needs a fleet-wide rotation. Running sessions as a user that cannot read the store would close it, and is a follow-up, not this spec.
- **Clock skew.** A machine whose clock is more than 120 seconds off is refused as `stale-request`. The refusal says so, and the attention item names it.
