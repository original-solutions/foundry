# 94. The room count reads an ended run's host run once per start

Status: accepted, 2026-12-01

## Context

Every Vims room check, and one tidy pass per factory pass, reads the newest `host_run` record of every run of every other repo. Nothing prunes a run's records once it ends, and the rows are synced, so a peer catching up from zero would send a pruned row back. Without a memo every count decodes the newest record of every run the fleet has made (#744). The memo bounds that decoding and nothing else: each count still scans every `host_run` row's key and version, looks each up in the memo, and keeps one entry per run.

## Decision

- A run has ended when its newest generation's `host_run` record holds no workspace. That is the rule the room count already counts by. Run events are not read.
- `Store::host_runs_beside` remembers each such row by its `(id, version)` in the `TEMP` table `factory_host_runs_ended`, on the store's one connection, and does not decode a remembered row again. The table goes when the connection closes, so each daemon start decodes every ended row once more.
- So `host_runs_beside` returns an ended run on the first count after a start and leaves it out of every later count, with nothing in the store changed. Its callers read only the records' workspaces, and an ended run has none, so both answers count the same. A new caller that needs every run, ended ones too, calls `Store::host_runs` once for each repo it needs: that reads every run of one repo each time.
- A remembered row keeps its run's newest-generation slot, and only its record is left out. Leaving the row out of the read instead would let an older generation of the same run, which may hold workspaces, be counted in its place.
- A newer generation or a stored record at a new version does not match the remembered `(id, version)`, so it is decoded and counts again.
- When the connection cannot make the table, the count reads every row with no memo.

## Code

- `crates/foundryd/src/store/factory.rs`: `host_runs_beside`
- `crates/foundryd/src/store/factory.rs`: `newest_host_runs`
- `crates/foundryd/src/store/factory.rs`: `ended_host_runs_memo`
- `crates/foundryd/src/store/factory.rs`: `remember_ended_host_run`
- `crates/foundryd/src/store/factory.rs`: `holds_no_workspace`
