# Pool pressure implementation plan

**Goal:** with the fleet's switch on, the acting coordinator's claim step holds back issues without `priority:high` while its gateway's fresh health reads spent, and never holds anything back because the gateway could not be read.

**Architecture:** `gateway::Reader` already reads the gateway's account health every 10 seconds. It keeps the time of each reading and answers one `Pool` value. The factory's pass reads that value on its own machine, the lease holder's, once a pass, and a pure function in `factory/pressure.rs` decides for each ready issue in `Pass::claims` whether it waits. The switch is one field of the shared factory settings, behind `POOL_SINCE`. The lease holder writes the pool's state into its `FactoryStatus`, which the Factory view shows.

**Tech stack:** as P2. Rust with tokio, axum and serde. Web: React, TanStack Query.

**Spec:** [pool-pressure.md](pool-pressure.md). Each task names the sections it builds.

**How this plan is executed:** each task is one GitHub issue on `original-solutions/foundry`, filed with the `factory-issue` skill and built by the factory, as the P2e plan's tasks are.

## Global constraints

- P2's constraints still hold (the "Global constraints" of `P2-factory-plan.md`). Every age uses the sleep-counting clock (`clock.rs`), and tests move a `FakeClock`.
- No rule names a protocol number. Code and tests use `POOL_SINCE`. The task that adds it sets it to `PROTOCOL + 1` as `main` has it on the day it is built, and raises `PROTOCOL` to it.
- Only a fresh `CoolingDown` or `NoAccounts` holds a claim back. Every failure to read, and every stale reading, claims as today.
- Whether the check applies is decided from the lease holder's gateway URL, never from a `Health` value.
- Neither a key nor the gateway's answer body reaches a log line, an item, a reason or a record.
- No test calls a real gateway.
- Edit only the files a task names, plus `crates/foundryd/tests/comment_baseline.txt`. A task that adds a field fixes every full literal and exhaustive match the compiler then breaks, and the pull request names each.
- The gate is the one in `AGENTS.md`.

## Review focus

1. A reading that is unknown, stale or missing and still holds a claim back, or slows claims (task 1).
2. `NotSet` or `None` treated as "no gateway" (task 1).
3. A held issue written to anywhere: a claim comment, a label, a workspace asked for, or the project marked waiting in the `Book` (task 1).
4. The `pool` field dropped by an older acting coordinator that rewrites the settings row (task 1).

## Tasks

#### 1. The reading, the switch and the check

- **Spec:** PP1 to PP11, "The reading", "The check", "Where it is called", "What the Factory view shows" (the Rust side), "The constant".
- **Files:** `crates/foundryd/src/gateway.rs` (the read time, `Pool`, `Reader::pool`, `PoolView`), `crates/foundry-proto/src/{factory,messages,settings}.rs`, `web/src/generated/wire.ts`, `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/coordinator/merge.rs`, `crates/foundryd/src/factory/pressure.rs` (new), `crates/foundryd/src/factory/mod.rs` (`pub mod pressure;`, `World` filled), `crates/foundryd/src/factory/pass.rs` (`World.pool`, the check, `kept_blocked` pulled out of the run-slot check and the blocker read, `PoolLine` in the written status), `crates/foundryd/src/factory/pass/tests.rs` (a `mod pool_pressure` block, and every `World` literal), `crates/foundryd/src/daemon.rs` (the reader handed to the factory), `crates/foundryd/tests/fleet/factory/mod.rs` (the fleet test and its `FactorySettings` literal), `crates/foundryd/tests/fleet/coordinator.rs` (its `FactorySettings` literal), `docs/code-map.md`, `AGENTS.md` (the area row), `docs/specs/P2-factory-plan.md` (the pass's step 6), the ADR.
- **Produces:** `Pool` and its freshness, `PoolMode`, `FactorySettings.pool`, `POOL_SINCE` with its refusal, strip and keep, `PoolLine` and `FactoryStatus.pool`, `hold`, the check right after the `postponed` check, before the host-room, no-machine and run-slot checks, the status line.
- **Tests:** every bullet of the spec's "Testing" but the web one.

#### 2. The setting and the Factory view line [1]

- **Spec:** "Settings", "What the Factory view shows" (the web side).
- **Files:** `web/src/SettingsFactory.tsx`, `web/src/FactoryView.tsx`, `web/src/api.ts` and their tests, `docs/guide/factory.md`, `docs/guide/settings.md`, `docs/specs/README.md` (the row to `built`, and the step that is not code).
- **Produces:** the select, the pool line.
- **Tests:** the web bullet of the spec's "Testing".

## Not factory issues

- **Turning `defer_bulk` on for the fleet.** A settings change by Tom once task 2 has merged, after the line has shown a spent pool at least once. It starts the exit criterion's week.

## Order

```
1 ── 2
```

[scoped-session-credentials-plan.md](scoped-session-credentials-plan.md)'s task 6 waits on task 1 here: it reuses the reader's read time and `STALE_AFTER` for the pool endpoint's reading.
