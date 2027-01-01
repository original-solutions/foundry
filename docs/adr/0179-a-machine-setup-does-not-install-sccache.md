# 179. A machine's setup does not install sccache

Status: accepted, 2026-12-30. Amended by [ADR 0210](0210-a-rust-compile-waits-for-memory-behind-one-wrapper.md): Foundry may set one wrapper, `foundry-hold`.

## Context

Each factory run and each worktree builds the whole workspace from cold. sccache could let a new worktree reuse crates the machine has already compiled. It was to join the machine setup in `docs/guide/` only if a second build with it was at least 30% faster than a build without it (#2583).

Measured on 2026-12-30 on `foundry-w4`, a worker with 8 cores and 31 GB of memory, at commit `38107ae2a`, with sccache 0.23.0. Every row is one cold `cargo build --workspace --tests --locked --offline` in a new copy of the source with no `target/`. The first sccache build starts with an empty cache. The second is another new copy, at another path, with the cache the first one filled.

| Build | `CARGO_INCREMENTAL` | Wall time | Against no sccache | CPU time | Cache hits | CPU time of other work | `target/` |
|---|---|---|---|---|---|---|---|
| No sccache | default | 489 s | | 1100 s | | 681 s | 9.8 GB |
| sccache, first | default | 464 s | 5% faster | 1158 s | 0% | 125 s | 9.8 GB |
| sccache, second | default | 482 s | 1% faster | 1108 s | 91% | 377 s | 9.8 GB |
| No sccache | `0` | 399 s | | 994 s | | 539 s | 3.6 GB |
| sccache, first | `0` | 507 s | 27% slower | 1068 s | 0% | 2452 s | 3.6 GB |
| sccache, second | `0` | 415 s | 4% slower | 959 s | 90% | 677 s | 3.6 GB |
| sccache with `SCCACHE_BASEDIRS`, first | `0` | 408 s | 2% slower | 1031 s | 0% | 680 s | 3.6 GB |
| sccache with `SCCACHE_BASEDIRS`, second | `0` | 390 s | 2% faster | 735 s | 100% | 563 s | 3.6 GB |

`SCCACHE_BASEDIRS` named each copy's own root, so the workspace's own library crates could hit from another path. The other second builds compiled those again.

Each row is one run, and the worker's own builds ran beside it, so a difference of a few percent means nothing. The first build with `0` shared the machine with the most other work.

The cause does not depend on the load. sccache does not cache a crate that is linked into a binary, and the unit tests of the `foundryd` library are one such crate, compiled by one `rustc`. After a change to `crates/foundryd/src/lib.rs`, with every dependency already built, `cargo build --timings` gave that crate 375 s of a 376 s build. A cold build adds only the dependencies that come before it, which leaves sccache a few tens of seconds to save.

## Decision

- **The machine setup does not include sccache.** The best second build was 2% faster, not 30%.
- **Nothing in the repo sets `rustc-wrapper`.** A machine builds with no setting changed.

## Consequences

- A new worktree still builds the workspace from cold.
- Measure again if the `foundryd` unit tests stop being one crate. With every cacheable crate returned from the cache, the build used 26% less CPU time, which wall time cannot show while that crate decides it.
- A person who sets `rustc-wrapper = "sccache"` on a worker anyway can break the builds of its factory sessions. In a factory session's sandbox sccache could not start its server (`Operation not permitted`), and both builds tried that way failed at once. The measurement ran the server in the foreground, with `SCCACHE_NO_DAEMON=1`.
- `CARGO_INCREMENTAL=0` without sccache built 18% faster and left a `target/` 63% smaller. This record does not adopt it: it was not measured on a rebuild after an edit, which is what incremental builds are for.
