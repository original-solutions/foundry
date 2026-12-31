# 206. A script for an event is started beside the factory, under a keeper

Status: accepted, 2027-01-01

## Context

A script that is on is started for the events of real runs (`docs/specs/plugin-architecture.md`, "A run of a script"). It is a person's program: it can hang, crash, flood its output or end the daemon. None of that may change a run. It also may not outlive the daemon that started it, or the next daemon would start the same event beside it. The service unit uses `KillMode=process`, so systemd does not end what a killed daemon leaves.

What a script answered has to be the same on every machine, and the machine that coordinates changes. So no machine can own the state of a script.

## Decision

`Service` is a part of the daemon of its own. It shares no lock step, thread pool or queue with the factory's pass, and it writes nothing to the ledger. It reads the ledger's public events, and gets what it needs through `Parts`. The module graph test holds that the factory, the digest and the Director do not read what a script showed.

Each start runs under a keeper: `foundryd script-keeper`, a hidden subcommand, since a machine has one binary. The daemon holds the keeper's stdin open. When that closes, however the daemon ended, the keeper kills the script's group, waits until it is gone, and then lets go of a file lock named for the script and run. A start waits for that lock. No process number is written down. The script's secrets go to the keeper through the pipe, never in an argument or a file.

What a script has done is kept as one `ScriptRun` record for each script, run and machine. A machine writes only its own. `Standing` reads them together: an event any machine has as answered is settled, and the badge with the highest place wins. A place is the event's generation, version and machine, so late lines do not move it. The count of tries is written before the script starts, so a script that ends the daemon each time still runs out of tries.

A project's entry has an id, and a time for each event the script asks for. An event from before its time is never sent. `changed` makes each change to the list. A new version gives the entry a new id and keeps the times of the events the old one asked for, so it takes over what was not settled and starts its own count of tries. A project added again, or a script turned on again, has new times too, so what was waiting is given up. What a record keeps under another id is not read, and `carried` says which values a new version still takes.

Safe mode is first a file on the machine, a `Wish`, so `foundryd plugin safe-mode on` works when the daemon's web does not answer. The daemon reads it on its own loop, stops its scripts, says so in `Told`, and then asks the coordinator to put it in the fleet's settings.

The last 20 starts and their logs stay on the machine that ran them. The attention item for a script that fails three times in a row is read from those starts.

## Consequences

An event can be sent twice: when a machine loses the lease while its script runs, and when a daemon is killed. A script has to accept the same `id` again, as the spec says.

After a takeover the item for a failing script goes away until the script has failed three times on the new machine. The dropped events' item is read from the synced records and stays.

A script that leaves its process group, or a keeper killed at the same moment as the daemon, is not followed.

## Code

- `crates/foundryd/src/script_runs/mod.rs`: `Service`, `Runner`, `Starter`, `Parts`
- `crates/foundryd/src/script_runs/looks.rs`: `Turn`
- `crates/foundryd/src/script_runs/items.rs`: `Items`
- `crates/foundryd/src/script_runs/shown.rs`: `Shown`
- `crates/foundryd/src/scripts/keeper.rs`: `Keeper`, `Ask`, `lock_of`
- `crates/foundryd/src/scripts/standing.rs`: `Standing`
- `crates/foundryd/src/scripts/listed.rs`: `changed`, `carried`
- `crates/foundryd/src/scripts/safe_mode.rs`: `Wish`, `Told`
- `crates/foundryd/src/scripts/starts.rs`: `Start`, `Outcome`, `CUT_OFF`
- `crates/foundryd/tests/module_graph.rs`: `reaches_no_brief_no_director_question_and_no_digest`
