# Scoped session credentials implementation plan

**Goal:** no fleet machine holds a credential shared with another machine that can spend the model pool, or any that can read the gateway's accounts. Each session's model key is issued by the gateway for that one session, lives at most an hour, is renewed in place through Claude Code's `apiKeyHelper`, and is never in the session's environment or on disk.

**Architecture:** a new module, `session_keys.rs`, signs requests to the gateway's issuer with the machine's Ed25519 identity key (`join.rs`) and keeps each live session's key in memory. A session start asks it for a first key before anything is written. Claude Code gets the key from a helper command in its settings file, which calls a new localhost route beside the hook route, `GET /hooks/{session}/key`, and the daemon renews behind that route. The gateway reader moves its health and pool reads to signed requests, so the management key is no longer read. A machine's mode comes from its install environment, `FOUNDRY_GATEWAY_KEYS`.

**Tech stack:** as P1. Rust with tokio, axum, serde, `ureq` for the gateway, the Ed25519 crate `join.rs` already uses, and `sha2` if the scaffold declares it (else the task says why it adds it).

**Spec:** [scoped-session-credentials.md](scoped-session-credentials.md), on top of [optional-gateway.md](optional-gateway.md). Each task names the sections it builds.

**How this plan is executed:** each task is one GitHub issue on `original-solutions/foundry`, filed with the `factory-issue` skill and built by the factory. Task 1 is run by hand before any other is readied.

## Global constraints

- P1's constraints still hold (the "Global constraints" of `P1-core-plan.md`), and [optional-gateway.md](optional-gateway.md) is built first. Every age and wait uses the sleep-counting clock (`clock.rs`), and tests move a `FakeClock`. An expiry the issuer gives is turned into a sleep-counting deadline when it arrives, and never compared with the wall clock after.
- A model key, a signature, a nonce and the issuer's answer body never reach a log line, an error, an item, a record, a file or an API response other than `GET /hooks/{session}/key`. Each key issued is held for hiding with `Secrets::hold` and released with the session.
- In `issued` key mode no code path reads the `gateway` or `gateway-management` secret, once task 6 has merged. Until then the health read in `gateway.rs` still reads `gateway-management`, so no machine moves to `issued` before task 8, which waits on task 6. A test pins each.
- Without `issued-or-static`, no refusal of the issuer leads to a static key. A test pins each refusal.
- No test calls a real gateway or spends a model call, except task 1's contract tests. They run with `FOUNDRY_CONTRACT=1`, and the pull request pastes the run, or says it is owed and uses `Refs #N`, as `AGENTS.md` says.
- Edit only the files a task names, plus `crates/foundryd/tests/comment_baseline.txt`. A task that adds a field fixes every full literal and exhaustive match the compiler then breaks, and the pull request names each.
- The gate is the one in `AGENTS.md`.

## Review focus

1. A static key used without the opt-in, after any refusal, timeout or restart (tasks 4 and 5).
2. A model key that reaches the child's environment, the env file, the given file, a log line or a record (task 4).
3. A session that stops working across a daemon restart, a renewal failure with a valid key still held, or an epoch raise (tasks 4 and 6).
4. A signature that a peer link's proof, or another request, could replay (task 2).

## File structure

```
crates/foundry-proto/src/
  factory.rs                  SessionKeys, KeysMode, MachineHeld.session_keys
crates/foundryd/src/
  session_keys.rs             signing, issue, session revoke, the per-session cache, renewal (new)
  sessions/mod.rs             issue_now in place of gateway_now; launch env in issued mode
  sessions/claude.rs          apiKeyHelper in the settings file; the key curl config; given_json without the key
  sessions/hooks.rs           GET /hooks/{session}/key
  gateway.rs                  health from the signed pool endpoint; keys_epoch and enrolled_machines; the two attention items
  factory/held.rs             session_keys in MachineHeld; its epoch from the pool reading
  coordinator.rs              the "Removed machine not revoked at the gateway" item
  secrets.rs                  Secrets::remove
  daemon.rs, service.rs       FOUNDRY_GATEWAY_KEYS
  main.rs                     foundryd keys show, foundryd secret delete
  api/machine_settings.rs     remove a secret through the secrets route
web/src/
  MachineKept.tsx, machineSecrets.ts
```

## Tasks

Dependencies are in brackets.

#### 1. Contract tests for `apiKeyHelper`

- **Spec:** "Renewal" (its last paragraph), "Testing" (the contract bullets).
- **Files:** `crates/foundryd/tests/claude_contract.rs`, `docs/claude-code-contract.md`.
- **Produces:** the three measurements. If either of the first two fails, the plan stops and the choice goes back to Tom, as the spec says.
- **Tests:** the three contract tests, run by hand and pasted.

#### 2. Signed requests and the issuer client

- **Spec:** SK1 to SK4, SK9, "The issuer's contract", "Signed requests".
- **Files:** `crates/foundryd/src/session_keys.rs` (new), `crates/foundryd/src/lib.rs` (`pub mod session_keys;`), `crates/foundryd/src/join.rs` (a signing method on `Keys` with its own context string, if none fits), `crates/foundryd/src/main.rs` (`foundryd keys show`), `docs/code-map.md` (the row).
- **Produces:** `sign(method, path, body)`, `issue(session)` and `revoke_session(session)`, each over a stub-friendly transport, with every answer of the contract mapped to a typed outcome. The machine's back-off after a refused or failed issue (`Retry-After`, else 30 seconds). The per-session cache with the 900-second rule.
- **Tests:** the `session_keys.rs` bullets of the spec's "Testing", but for the epoch, which is task 6.

#### 3. The mode and what a machine reports

- **Spec:** SK7, "What a machine reports".
- **Files:** `crates/foundry-proto/src/factory.rs`, `web/src/generated/wire.ts`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/daemon.rs` (read `FOUNDRY_GATEWAY_KEYS`), `crates/foundryd/src/service.rs` (copy it).
- **Produces:** `KeysMode`, `SessionKeys`, `MachineHeld.session_keys`, the mode read once at start and logged.
- **Tests:** the `factory/held.rs` bullet but for the epoch, which is task 6; `service.rs` copies the variable and keeps one an existing service file has.

#### 4. Sessions on issued keys [1, 2, 3]

- **Spec:** SK5, SK11, "Renewal", "When the issuer refuses" (the start's refusals).
- **Files:** `crates/foundryd/src/sessions/{mod,claude,hooks,tests,factory}.rs`, `crates/foundryd/src/session_keys.rs`, `crates/foundryd/src/test_env.rs` (`CLAUDE_CODE_API_KEY_HELPER_TTL_MS` joins `VARS`), `crates/foundry-fake-agent/src/main.rs` (a script step that runs the settings file's `apiKeyHelper` and prints its output's length, never the output).
- **Produces:** `issue_now`; `launch` in `issued` key mode; the helper in the settings file and `{id}.keycurl`; `GET /hooks/{session}/key`; a session revoke at the session's end; a fresh key at adoption, with no revoke; `given_json` without the model key in `issued` key mode.
- **Tests:** the sessions and adoption bullets of the spec's "Testing". The opt-in and the items are task 5's.

#### 5. Refusals, the opt-in and their items [4]

- **Spec:** SK6, "When the issuer refuses" (the items and the opt-in).
- **Files:** `crates/foundryd/src/sessions/mod.rs` (the `issued-or-static` path), `crates/foundryd/src/gateway.rs` (the "Gateway refuses session keys" and "Sessions use the static gateway key" items through its `Source`), `crates/foundryd/src/raise.rs` (the two `Kind` variants), `crates/foundryd/src/attention.rs` (its `//!` table is left as it is, since ADR 0001 allows no new comments), `web/src/attention/attention.ts` and `web/src/attention/attention.test.ts`, `docs/guide/board.md`.
- **Produces:** the opt-in, the two items.
- **Tests:** the opt-in and items bullet of the spec's "Testing".

#### 6. Health and epoch from the pool endpoint [2, 3, pool-pressure 1]

- **Spec:** SK8, SK10, "The issuer's contract" (the pool endpoint), "The management key".
- **Files:** `crates/foundryd/src/gateway.rs`, `crates/foundryd/src/session_keys.rs` (drop on a higher epoch), `crates/foundryd/src/factory/held.rs` (the pool's `keys_epoch` into `SessionKeys.epoch`), `crates/foundryd/src/daemon.rs` (the reader built with the mode and the machine's keys, and handed to `held::run`), `crates/foundryd/src/api/machine_settings.rs` (no reader key cache in `issued` key mode).
- **Produces:** the pool endpoint read, signed, as health in `issued` and `issued-or-static` key mode; `keys_epoch` and `enrolled_machines` read; `Health::CoolingDown.accounts` made `Option<usize>`, with every match on it and the item's text updated; the held keys dropped on a higher epoch; the reported epoch taken from the pool reading.
- **Tests:** the `gateway.rs` bullet, the epoch bullet of the spec's "Testing", and the epoch part of the `factory/held.rs` bullet.

#### 7. The removed-machine item [6]

- **Spec:** SK9, "Machine removal".
- **Files:** `crates/foundryd/src/coordinator.rs` (the item), `crates/foundryd/src/daemon.rs` (the reader handed to where the coordinator's items are raised), `crates/foundryd/src/raise.rs` (the `Kind` variant), `crates/foundryd/src/attention.rs` (its `//!` table is left as it is), `web/src/attention/attention.ts` and `web/src/attention/attention.test.ts`, `docs/guide/board.md`, `crates/foundryd/tests/fleet/coordinator.rs`.
- **Produces:** the acting coordinator's "Removed machine not revoked at the gateway" item, from `SharedSettings::removed` and the pool reading's `enrolled_machines`. No machine sends the gateway a machine revoke.
- **Tests:** the removal bullet.

#### 8. Settings and docs [3, 5, 6, 7, 9]

- **Spec:** "What a machine reports" (the page), "Changes to other documents".
- **Files:** `web/src/MachineKept.tsx` and its test, `docs/install.md`, `docs/guide/settings.md`, `AGENTS.md`, `docs/specs/P1-core.md`, `docs/specs/P3-settings.md`, `docs/specs/README.md`, the ADR.
- **Produces:** the "Session keys" line, "not used" on the gateway key rows in `issued` key mode, the document changes.
- **Tests:** the web bullet.

#### 9. Deleting a secret

- **Spec:** "The management key" (deleting a secret).
- **Files:** `crates/foundryd/src/secrets.rs` (`Secrets::remove`), `crates/foundryd/src/main.rs` (`secret delete`), `crates/foundryd/src/api/machine_settings.rs` (remove through the secrets route), `web/src/MachineKept.tsx`, `web/src/machineSecrets.ts` and their tests, `docs/install.md`.
- **Produces:** `Secrets::remove`, `foundryd secret delete <name>`, Remove on a machine's page.
- **Tests:** the secrets bullet, and the Remove part of the web bullet.

## Not factory issues

- **The issuer and the pool endpoint on the gateway,** built to the contract, with enrolment and "revoke all".
- **Enrolling each machine,** from `foundryd keys show`, once task 2 merges.
- **Moving each machine to `issued`,** then deleting `gateway` and `gateway-management` from its store with `foundryd secret delete` (task 9), as the runbook says. The exit criterion's week starts when the last machine moves.
- **Making absent `FOUNDRY_GATEWAY_KEYS` mean `issued`,** a one-line change filed after that week.
- **The first drill,** from [credential-rotation.md](../runbooks/credential-rotation.md), with its timings recorded there.

## Order

```
1, 2, 3 ── 4 ── 5
2, 3, pool-pressure 1 ── 6
6 ── 7
3, 5, 6, 7, 9 ── 8
9
```

Task 1 runs first, by hand. Tasks 2 and 3 build side by side. Task 4 waits on all three. Task 6 needs tasks 2 and 3: it reads the mode task 3 adds and writes the epoch into what task 3 reports. It also needs [pool-pressure-plan.md](pool-pressure-plan.md)'s task 1, whose reader keeps each reading's read time and `STALE_AFTER`: task 6 keeps `enrolled_machines` and `keys_epoch` with that same reading, and task 7's staleness rule reads that time. Neither adds a read time of its own. Task 7 needs task 6. Task 8 waits on 6, 7 and 9 as well, since it says the management key is "not used" and marks the spec built. Task 9 needs nothing and lands before any machine retires its old secrets.
