# Pool pressure

Product: Foundry. A change to P2's claim step, reading the gateway health that `gateway.rs` already reads on every machine with a gateway.

Status: approved 2026-12-05 by Tom, merged in #986, and cut into #1000 and #1001. Drafted by Claude from Tom's brief, against `main` at `e212657`. Trimmed the same day on a council's advice (Gemini, Grok, Sol and GLMu; the Claude seat failed to start): the new gateway endpoint, `strict`, headroom, the per-project override and the off-peak weighting were cut. The council agreed on everything else. On what an unknown reading does, it split 3 to 1, and this spec takes the majority. Vims was first left out; Tom then confirmed that Vims's proxy uses the gateway's accounts, and PP7 includes it. See [docs/specs/README.md](README.md) for build status.

## Why

The factory claims a ready issue whenever a run slot is free, claims are not paused and placement has a machine (P2 F7, `factory/pass.rs` step 6). It never asks whether the model pool behind the gateway can serve the run.

When the pool is spent, a claim still goes ahead. The issue moves to `factory:triage`, a workspace is made, the build session starts, and its first model call is rate limited. The run then waits out the cooldown with its run slot and its machine held (`session_rate_limited`, `factory/runs/progress.rs`). Every other ready issue claimed in that window does the same. On a day the whole pool was exhausted by midday, the fleet's slots filled with runs that could not take a turn, while issues that were not yet claimed sat in the queue.

Foundry already knows when the pool is spent. Every machine with a gateway reads CLIProxyAPI's `GET /v0/management/auth-files` every 10 seconds (`gateway.rs`, `READ_EVERY`) and judges it `Health::CoolingDown` when every account is cooling down, or `Health::NoAccounts` when none is enabled. That raises "Gateway unhealthy" on the machine's own attention list. The factory's claim step never reads it.

## Goal

With the fleet's switch on, the acting coordinator's claim step holds back issues without `priority:high` while its own gateway reads spent, and claims them once it reads free. An unreadable gateway never holds a claim back.

Exit criterion: on foundry, with `defer_bulk` on for 7 days:

- no issue without `priority:high` is claimed while the lease holder's fresh health is `CoolingDown` or `NoAccounts`;
- each issue held back shows the reason in the Factory view's ready queue;
- a `priority:high` issue is claimed in that state;
- a gateway that stops answering for 10 minutes changes nothing about which issues are claimed.

## Scope

In:

- A read time stored beside the reader's health, and a staleness bound.
- One fleet setting with two values, `ignore` and `defer_bulk`, in Settings → Factory.
- The check in the claim step, and the reason it gives in the ready queue.
- One line in the Factory view that says the pool's state, shown whatever the setting.

Out:

- A new endpoint on the gateway. [scoped-session-credentials.md](scoped-session-credentials.md) adds one when it retires the management key, and this check can read it then.
- Headroom, a `strict` mode, or anything that holds back while some account is still free. With one account free, health is `Healthy` and claims go on. That is the case a later headroom signal would answer, once the switch has run long enough to show it is needed.
- A per-project setting, and off-peak weighting.
- Holding back a gate, a feedback round, a resume, a manual session or a scheduled task. Each finishes work already started, as `pass.rs` step 6 says, or is a person's own choice.
- Choosing an account, routing by credential, or telling the gateway which run a request belongs to.
- A new attention item. "Gateway unhealthy" already covers a spent pool and every failure to read it.

## Decisions

| # | Question | Decision |
|---|---|---|
| PP1 | Where the signal comes from | The `Health` that `gateway::Reader` already reads every 10 seconds on the machine the pass runs on, the project's lease holder. It is not a record, does not cross the wire and needs no constant of its own |
| PP2 | When the check applies | Only when the lease holder has a gateway URL (`Reader`'s URL, as [optional-gateway.md](optional-gateway.md) G1 decides it). With no URL the check does not run and claims go on as today. This is decided from the URL, never from a `Health` value: `NotSet` means a URL with no management key, not "no gateway" |
| PP3 | What reads as spent | A fresh `CoolingDown` or a fresh `NoAccounts`. Nothing else |
| PP4 | Fresh | The reader stores the time of each health it keeps, on the sleep-counting clock. A health older than 30 seconds (`STALE_AFTER`, three reads) is stale. A gateway that does not answer within 5 seconds (`ANSWER_WITHIN`) is already kept as `Unanswered`, and a management-key read stuck past 10 seconds as `KeyReadStuck`, so the bound only catches a reader that stopped writing, or a laptop that slept |
| PP5 | What does not read as spent | Everything else is `Unknown` and claims as today: no health yet, `NotSet`, `KeyUnreadable`, `KeyRefused`, `KeyReadStuck`, `Unanswered`, or any stale health, `CoolingDown` included. A failure to read never holds a claim back and never paces claims. Every one of those but the first, `NotSet` and the last already raises "Gateway unhealthy" |
| PP6 | Which issues are urgent | Those labelled `priority:high`, the label `pass.rs` already orders by (`PRIORITY_HIGH`). Every other ready issue is bulk. A project's `Priority` keeps deciding which project gets a free machine (`Book`) and is not read here |
| PP7 | Projects that overflow to Vims | Checked like every other project. Vims's proxy (P2c V3) is logged in to the same accounts the gateway pools (Tom, 2026-12-05), so an account the gateway reads as cooling down is cooling down for a Vims run too. The lease holder's gateway URL decides whether the check applies (PP2), whichever host the run goes to |
| PP8 | The setting | `FactorySettings.pool: PoolMode`, `ignore` or `defer_bulk`, default `ignore`. Fleet only |
| PP9 | Where the check goes | `Pass::claims` in `crates/foundryd/src/factory/pass.rs`, right after the `postponed` check and before the host-room, no-machine and run-slot checks. The host-room check asks Vims for a count, which the code spends only on an issue that could be claimed, so a held issue asks nothing. The no-machine and run-slot checks `leave`, which marks the project waiting in the `Book`, so `stronger_waiting` keeps machines back for it; a held issue never reaches them, since keeping machines back for a project the pool holds back would not help it, the same reasoning `pass.rs` gives for a host's refusal. It is a `wait`, and costs no blocker read: an issue whose kept blocker verdict (`memo.blockers`, still valid) says it is blocked shows that reason, and any other held issue shows the pool's, in place of a room, machine or slot reason. Its blockers are read once the pool frees |
| PP10 | Wire | `FactorySettings.pool` gets a constant, `POOL_SINCE`, `PROTOCOL + 1` on the day it is built. `FactoryStatus` gains an optional field, `#[serde(default)]`, which needs none, as `LiveRun.host`'s power did in P2e. `SharedSettings.pool_stamp`, `#[serde(default)]`, skipped when it is the none stamp, is the stamp of the last `SetFactory` a machine at `POOL_SINCE` numbered; a merge takes the pool from the copy with the newer pool stamp |
| PP11 | One gateway | Every machine that runs factory builds uses the same gateway today, so the lease holder's reading is the pool a placed run will use. A lease holder with no gateway skips the check even if placement puts the run on a machine with a spent gateway. Both are stated limits, not handled |

## How it works

### The reading

`gateway::Reader` keeps `(Health, read_at)` instead of `Health`, where `read_at` is the sleep-counting clock's reading when the health was kept. It gains:

```rust
pub enum Pool {
    NoGateway,
    Spent { horizon: Option<Duration>, no_accounts: bool },
    Free,
    Unknown { reason: String },
}

impl Reader {
    pub fn pool(&self, now: Duration) -> Pool;
}
```

- `NoGateway`: the machine has no gateway URL, so the check does not apply.
- `Spent`: a fresh `CoolingDown` or `NoAccounts`.
- `Free`: a fresh `Healthy`.
- `Unknown`: anything else, with why, for the Factory view's line.

The sketches in this spec carry no comments, as `AGENTS.md` bans them in code (ADR 0001); what each part means is in the prose beside it.

`horizon` is `CoolingDown`'s `free_in`, less the time since `read_at`. The `reason` is a fixed sentence for each case: "the gateway has not been read yet", "the gateway's last reading is N seconds old", "the gateway does not answer" for `Unanswered`, and one fixed sentence each for `NotSet`, `KeyUnreadable`, `KeyRefused` and `KeyReadStuck`. It never reuses the attention item's `what`, which can carry the gateway's error text, and never quotes the gateway's answer or a key.

### The check

A pure function in a new module, `crates/foundryd/src/factory/pressure.rs`:

```rust
pub fn hold(mode: PoolMode, pool: &Pool, urgent: bool, now: Timestamp, zone: &TimeZone) -> Option<String>
```

It returns the reason the issue waits, or `None` to let the claim go on. It holds only under `defer_bulk`, only a `Spent` pool, and only an issue that is not urgent. `now` is the wall time and `zone` the coordinator's time zone, which turn the horizon into the local time the reason names; the pass passes its own, and tests pin both.

The reasons, which the ready queue shows as they are:

- "the model pool is spent; capacity expected around 14:00 (defer_bulk holds issues without priority:high)", with the horizon in the coordinator's local time, or "capacity time unknown" with no horizon;
- "the gateway has no enabled accounts (defer_bulk holds issues without priority:high)".

### Where it is called

In `Pass::claims`, in the loop over ready issues, right after the `postponed` check:

```rust
if let Some(why) = pressure::hold(self.settings.fleet.pool, &pool, high_priority(&issue), wall, zone) {
    wait(self, kept_blocked(n).unwrap_or(why));
    continue;
}
```

`kept_blocked(n)` is the blocked-by text of a kept verdict that still holds (`KeptRead::holds` against the snapshot's `updated_at`), and `None` otherwise. It reads nothing. It is pulled out of the two places `Pass::claims` decides this today, and both use it: the run-slot check asks whether it is `Some`, and the blocker read takes its text in place of its own filter. One helper then decides whether a kept verdict holds.

`pool` is read once per pass, before the loop, from the reader `World` now carries: `World` gains `pool: &'a dyn PoolView`, which `factory/mod.rs` fills from the daemon's `gateway::Reader` where it builds `pass::World`. Tests pass a fixed value.

`wait` keeps the issue in `factory:ready`. It writes nothing to GitHub, makes no workspace, and does not mark the project as waiting in the `Book`.

### Where run-start commits today

It commits in three steps, and only the first is free to undo:

1. `Pass::claims` picks the issue and asks `placing::place_claim` for a machine. Nothing is written. This is where the check goes.
2. `start::claim` (`factory/runs/start.rs`) writes Foundry's claim comment, then the `factory:triage` label, the assignee and the status comment. From here a wait would leave the issue claimed with a slot held.
3. `start::advance` → `build` → `start_session` → `Worker::start_session` → `Sessions::start_factory` → `Inner::start` → `Inner::launch` → `Terminals::start`. This launches Claude Code.

### What the Factory view shows

`FactoryStatus` gains `pool: Option<PoolLine>`, `#[serde(default)]`, skipped when `None`. The lease holder writes it with each status, whatever the setting, so the line can be watched before the switch is turned on. It is `None` on a lease holder with no gateway URL.

```rust
pub struct PoolLine {
    pub state: PoolState,
    pub horizon: Option<String>,
    pub reason: Option<String>,
}
```

`state` is `free`, `spent`, `no_accounts` or `unknown`; `horizon` is RFC 3339; `reason` is set for `unknown`.

`web/src/FactoryView.tsx` shows it above the ready queue as one line, with what the setting does:

> Model pool: spent · capacity expected around 14:00 · issues without priority:high wait

or "Model pool: free", "Model pool: no enabled accounts · issues without priority:high wait", "Model pool: unknown (the gateway's last reading is 95 seconds old) · claims as usual". Under `ignore`, the second half reads "not held back (Settings → Factory)". The line is a status, not an alert.

### Settings

Settings → Factory has the select "Hold back" under the heading "When the model pool is spent", with the options "Nothing" (`ignore`) and "Issues without priority:high" (`defer_bulk`). It joins the review bar and saves through today's `POST /api/factory/settings`, as P3's "Saving" says.

### The constant

`POOL_SINCE` is `PROTOCOL + 1` on the day it is built, and `PROTOCOL` rises to it (code-map, "Adding a feature that crosses the wire").

- An edit that changes `pool` (turning `defer_bulk` on, or off) is refused in `coordinator.rs` while the acting coordinator speaks a protocol before `POOL_SINCE`, with the older-peer text, as `passed_on_refusal` does for schedules. An edit that keeps the held `pool` is not, since the older coordinator drops the field and only a change would be undone by the held value put back.
- `for_protocol` strips `pool` from the factory values it sends to a peer below `POOL_SINCE`, and a copy merged from such a peer keeps the held `pool`, as `keep_keys` (`coordinator/merge.rs`) keeps a machine's key that an older peer's copy leaves out. `for_protocol` also strips `pool_stamp` below `POOL_SINCE`, and a copy merged from such a peer keeps the held `pool_stamp` with the held `pool`, so a pool it could not carry never outranks one a newer machine numbered.
- A pass on a build before this spec claims as `ignore` does, which is today's behaviour.

## Invariants

- Only a fresh `CoolingDown` or `NoAccounts` holds a claim back. A gateway that cannot be read, has not been read or was read too long ago never holds a claim back and never slows claims.
- Pressure holds back only new claims of issues without `priority:high`. A gate, a feedback round, a resume, a manual session and a scheduled task are never held back by it.
- Pressure never names, picks or routes by an account. Foundry sends the gateway nothing new.

## Accepted risks

- **An unknown pool claims as today.** While the reading is unknown, one pass may fill every free slot with runs that then sit rate limited, as before this spec. Every unknown cause but a cold start, a URL with no management key and a reader that stopped writing already raises "Gateway unhealthy", and the Factory view's line says "unknown" in every case. The council weighed a cap of one claim a pass and rejected it 3 to 1: a cooldown lasts hours, so a cap only delays the fill, and it would throttle a healthy pool whenever the management key is missing.
- **One free account reads `Healthy`.** `defer_bulk` then claims into the last account, and the runs may soon wait. A later headroom signal answers this, once the switch has shown it is needed.
- **`priority:high` still claims into a spent pool,** and that run holds its slot through the cooldown. That is intended: it is first in line when an account frees.
- **The gateway sees only its own calls.** Vims's proxy spends the same accounts, but the gateway learns an account is cooling down only when one of its own calls is refused. A pool Vims has spent can read `Healthy` until the gateway next calls each account, and claims go on as today. The error runs the safe way: Vims use never makes the pool read spent when it is not.
- **PP11's limits:** a lease holder without a gateway, or a fleet with two gateways, is not covered. Either one turning up is the trigger for checking the machine placement picks rather than the lease holder.

## Changes to other documents

- `AGENTS.md`: a row for the area, added by the issue that builds the check:

  | Area | Code | What to build | Area rules | Plan |
  |------|------|---------------|------------|------|
  | Pool pressure | `crates/foundryd/src/factory/pressure.rs`, `crates/foundryd/src/gateway.rs`, `Pass::claims` in `crates/foundryd/src/factory/pass.rs` | `docs/specs/pool-pressure.md` | the "Global constraints" of `docs/specs/P2-factory-plan.md` and of `docs/specs/pool-pressure-plan.md` | `docs/specs/pool-pressure-plan.md` |

- `docs/code-map.md`: a row for `crates/foundryd/src/factory/pressure.rs`, "Whether a ready issue waits for the model pool". `gateway.rs`'s row gains "and whether the pool is spent".
- Step 6 of the pass in `P2-factory-plan.md` ("Claims ready issues while a slot is free, claims are not paused and `place_run` has a machine") gains "the pool does not hold the issue back ([pool-pressure.md](pool-pressure.md))" before the machine, and names `place_claim`, the function the claim path calls. `pass.rs`'s module text is Rust comment text, which `AGENTS.md` bans adding to (ADR 0001), so it is left as it is; the ADR below holds the decision.
- `docs/guide/factory.md`: the pool line and the setting. `docs/guide/settings.md`: the setting.
- `docs/specs/README.md`: the spec's row moves to `built`, and "turning `defer_bulk` on for foundry" goes under the steps that are not code, in task 2.
- A new ADR, with the next free number on `main`, `the-factory-waits-on-a-spent-pool-and-never-on-an-unread-one`, records PP2, PP5, PP7 and PP9. Its `## Code` list names `crates/foundryd/src/factory/pressure.rs`, `crates/foundryd/src/gateway.rs` and `Pass::claims` in `crates/foundryd/src/factory/pass.rs`.

## Testing

Tests come first, as for every change.

- `gateway.rs`, with a `FakeClock` and the stub gateway its tests use today:
  - no URL is `NoGateway`, whatever the store holds;
  - a URL with no read yet is `Unknown`; `NotSet`, `KeyUnreadable`, `KeyRefused`, `KeyReadStuck` and `Unanswered` are each `Unknown`, and no reason holds the answer body or a key;
  - an auth-files answer with every account cooling down is `Spent` with `free_in` as horizon, less the time since the read; one with no enabled account is `Spent` with `no_accounts`; one with an account free is `Free`;
  - a `CoolingDown` 31 seconds old is `Unknown`, and one 29 seconds old is `Spent`; an hour's sleep between reads makes the reading stale.
- `factory/pressure.rs`: `ignore` never holds; `defer_bulk` holds a bulk issue on `Spent` and lets an urgent one go; `defer_bulk` lets every issue go on `Free`, `Unknown` and `NoGateway`. Each reason's text, with and without a horizon.
- `factory/pass/tests.rs`, in a `mod pool_pressure` block:
  - `defer_bulk` with a spent pool: a `priority:high` issue is claimed, and a plain one waits with the reason, with no GitHub write for it and no workspace asked for;
  - a held issue does not make the project waiting in the `Book`, so another project's claim gets the machine, both with a free slot and with every run slot full, and with no machine free;
  - a postponed issue in a spent pool shows "postponed", not the pool's reason; a held issue of a project that overflows to Vims makes no room call to Vims; an issue with a kept blocked verdict shows its blocked-by reason; a held issue with no kept verdict shows the pool's reason and has no blocker read;
  - `defer_bulk` with an unknown pool claims every issue a free slot allows;
  - a plain issue of a project that overflows to Vims waits on a spent pool like any other, and its `priority:high` issue is claimed;
  - a feedback round, a gate and a resume go ahead with a spent pool;
  - the status carries the pool line under `ignore` and under `defer_bulk`, and none on a lease holder with no gateway.
- `foundry-proto`: `FactorySettings` written before this spec parses with `ignore`, and one with `pool` parses with a reader from before it. A `FactoryStatus` with `pool` parses with the reader from before it. `POOL_SINCE` is pinned as the other constants are in `messages.rs`.
- `coordinator.rs`: an edit that changes the pool is refused while the acting coordinator is below `POOL_SINCE`, and one that keeps it is not; a copy merged from a peer below `POOL_SINCE` keeps the held `pool`.
- Web: the select in Settings → Factory joining the review bar; the pool line for each state and each setting, and none when `pool` is absent.
- Fleet (`crates/foundryd/tests/fleet/factory/mod.rs`): with a stub gateway answering every account cooling down, the acting coordinator holds a bulk issue in `ready`; the stub then answering an account free lets a later pass claim it.

## Acceptance criteria

1. Under `defer_bulk`, with the gateway reading every account cooling down, an issue without `priority:high` stays in `factory:ready`, no comment or workspace is made for it, and the ready queue shows the reason. A `priority:high` issue is claimed.
2. With the gateway stopped, or its management key removed, claims go on as before this spec under either setting, and the Factory view says the pool's state is unknown.
3. Under `ignore`, claims are as before this spec, and the Factory view still shows the pool line.
4. A lease holder with no gateway URL claims as today and shows no pool line.
5. A project that overflows to Vims is held back the same way as any other project.

## Cut

See [pool-pressure-plan.md](pool-pressure-plan.md). Two issues.
